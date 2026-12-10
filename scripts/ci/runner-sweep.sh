#!/usr/bin/env bash
#
# Reap what the last job left behind, and keep the disk from rotting.
# phase-395 W6; design: docs/development/multi-agent-ci-workflow.md
# ("Scripts to own the procedure").
#
# A self-hosted runner is fast because it is PERSISTENT. That is the same
# property that lets it rot, and both halves of the rot look like code failures
# to whoever's PR is running when they finally bite.
#
# HALF ONE — LEAKED PROCESSES.
#
# This session found **71 orphaned `add_two_ints_server` processes**, the oldest
# ten days old, each holding a DDS participant. Issue 0659 recorded 59 of the
# same in August. On a developer's box that is wasted RAM; on a shared runner it
# is worse than that — a leaked peer still discovers, still answers, and still
# publishes, so the NEXT job's test sees a participant it did not start. The
# symptom is a flake in somebody else's change.
#
# Why they leak at all is already written down in scripts/build/subtree-guard.sh
# (issue 0762): killing the top of a build chain kills ONE process; everything
# below is reparented and keeps running, and SIGKILL is not trappable, so no
# amount of trap discipline closes it. The honest fix is a reaper that runs
# between jobs — this one.
#
# What it kills, precisely, and why that rule is safe:
#
#   a process is reaped iff  (its exe or cwd resolves under a sweep root)
#                       AND  (it has been REPARENTED — ppid 1, or a subreaper)
#                       AND  (it is older than --older-than, default 600s)
#
# "Reparented" is the discriminator that makes this safe to run on a busy
# machine. A process belonging to a LIVE job has a live parent chain up to
# `Runner.Worker`; only a process whose parent died gets adopted by init. Age
# alone would not do: a legitimate fixture build runs for forty minutes, and a
# sweep keyed on age would kill it. Matching by process NAME would be worse
# still — `cargo`, `ninja` and `qemu-system-arm` are exactly what a live job is
# running.
#
# Process GROUPS, not processes: a group is inherited, so signalling the group
# reaches the whole subtree in one shot. The same reasoning as subtree-guard's,
# and its `nros_guard_reap` is reused here for the build guards that recorded a
# group id before dying.
#
# HALF TWO — DISK.
#
# "the persistence that makes a self-hosted runner fast is the same property
#  that lets it rot. A 9.2 GB SDK, per-coordinate fixture trees, sccache and
#  `build/` all grow without bound, and a runner that fills its disk fails in
#  ways that look like code failures. Budget per label, evict LRU, and report
#  the high-water mark."
#
# So each capability label owns an area with a byte budget; when an area is over
# budget its entries are evicted oldest-first until it is under. Pinned entries
# are never evicted — the Zephyr SDK version the current workspace's own
# `zephyr/SDK_VERSION` demands is the obvious one: evicting it makes the
# `nros-sdk-zephyr` label instantly false, which is precisely the state
# runner-doctor exists to prevent.
#
# The high-water mark is recorded across runs, because a budget you never
# breach and a budget you breach every time look identical in a single
# snapshot, and only the second one is telling you to buy a disk.
#
# COST NOTE. Measuring an area means `du` over it, and that is a real walk of a
# build tree — seconds to a minute or two, not free. It is a BETWEEN-JOBS
# operation and priced accordingly. It is not a `find` for tracked files (issue
# 0844): there is no index of disk usage to consult, and the roots walked are
# build output and SDK trees that git has never seen.
#
# usage:
#   scripts/ci/runner-sweep.sh [--check] [--processes|--disk] [--provision]
#                              [--older-than SECONDS] [--all] [--quiet]
#
#   --check          report everything; kill nothing, delete nothing. Exit 0 =
#                    clean, 1 = there is something to sweep.
#   --processes      only half one.  --disk  only half two.
#   --older-than N   reparented processes younger than N seconds are left alone
#                    (default 600).
#   --all            ignore the age floor. Only between jobs.
#   --force          sweep processes even while a Runner.Worker is alive. Only
#                    for a wedged job — see `_nros_sweep_job_running` below.
#   --provision      install the indexed `cargo-sweep` (`nros setup --tool
#                    cargo-sweep`) when it is absent, so the cargo-targets area
#                    is pruned rather than reported. What the workflow steps
#                    pass (issue 2191). Not under --check, which changes nothing.
#
# env:
#   NROS_RUNNER_REPO_ROOT        checkout to sweep (default: this file's own)
#   NROS_SWEEP_WORK              runner work dir (default: $RUNNER_WORK, else
#                                $NROS_RUNNER_DIR/_work, else ~/actions-runner/_work)
#   NROS_SWEEP_STATE_DIR         where the high-water mark is kept
#   NROS_SWEEP_BUDGET_ZEPHYR_GIB    default 14
#   NROS_SWEEP_BUDGET_FIXTURES_GIB  default 280, capped at 40% of the volume
#                                   holding the build root (issue 2191)
#   NROS_SWEEP_FIXTURES_FREE_RESERVE_GIB  default 120 — the fixtures area is
#                                   also evicted until this much is FREE on its
#                                   volume (issue 3081): a budget alone assumes
#                                   the volume has room for it, and a shared one
#                                   need not. 0 turns the clamp off.
#   NROS_SWEEP_BUDGET_WORK_GIB      default 40
#   NROS_SWEEP_CARGO_DAYS           default 21 — host target dirs: prune artifacts older
#   NROS_SWEEP_BUDGET_CARGO_TARGET_GIB  default 8 — then cap EACH host target dir
#                                   at this size, oldest artifacts first
#   NROS_SWEEP_UNBUDGETED_WARN_GIB  default 40 — warn when this much of the
#                                   checkout sits in no area (issue 1353)
#   NROS_SWEEP_UNBUDGETED_SHOW_MIB  default 1024 — name entries at least this big
#   NROS_SWEEP_RULES             `current` runs origin/main's copy of this
#                                script over the checkout (#5346); `local`
#                                runs this copy. Default `current` under CI
#                                (GITHUB_ACTIONS=true), `local` otherwise, so
#                                an edit here is what a developer's run tests.
set -euo pipefail

repo_root="${NROS_RUNNER_REPO_ROOT:-}"
if [ -z "$repo_root" ]; then
    repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fi
repo_root="${repo_root%/}"

# #5346 — on a runner, the CURRENT rules (scripts/lib/current-sweep.sh). A job
# on a release branch carries that branch's copy of this script, and its sweep
# would otherwise apply the release's older budgets to a volume every later
# job shares. NROS_SWEEP_RULES_FROM marks the copy that was handed the job, so
# it does not fetch again.
_rules="${NROS_SWEEP_RULES:-}"
if [ -z "$_rules" ]; then
    if [ "${GITHUB_ACTIONS:-}" = true ]; then _rules=current; else _rules=local; fi
fi
if [ "$_rules" = current ] && [ -z "${NROS_SWEEP_RULES_FROM:-}" ] && [ -e "$repo_root/.git" ]; then
    # shellcheck source=scripts/lib/current-sweep.sh
    . "$(dirname "${BASH_SOURCE[0]}")/../lib/current-sweep.sh"
    _cur="$(mktemp -d)"
    if _main_sweep="$(nros_current_sweep "$repo_root" "$_cur")"; then
        _rc=0
        NROS_SWEEP_RULES_FROM=origin/main NROS_RUNNER_REPO_ROOT="$repo_root" \
            "$_main_sweep" "$@" || _rc=$?
        rm -rf "$_cur"
        exit "$_rc"
    fi
    rm -rf "$_cur"
    echo "runner-sweep: origin/main unreadable — sweeping with this copy's rules" >&2
fi

# The store root and a tool's pinned version, read the way every store consumer
# reads them (issue 1546) — used to find `cargo-sweep` off PATH (issue 2191).
# shellcheck source=scripts/lib/store-root.sh
. "$(dirname "${BASH_SOURCE[0]}")/../lib/store-root.sh"
# shellcheck source=scripts/lib/sdk-pin.sh
. "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-pin.sh"

CHECK=0
DO_PROC=1
DO_DISK=1
OLDER_THAN=600
QUIET=0
FORCE=0
PROVISION=0

while [ "$#" -gt 0 ]; do
    case "$1" in
        --check|--dry-run) CHECK=1 ;;
        --processes)       DO_DISK=0 ;;
        --disk)            DO_PROC=0 ;;
        --all)             OLDER_THAN=0 ;;
        --force)           FORCE=1 ;;
        --provision)       PROVISION=1 ;;
        --quiet)           QUIET=1 ;;
        --older-than)      OLDER_THAN="${2:?--older-than needs seconds}"; shift ;;
        -h|--help)
            sed -n '2,106p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "runner-sweep: unknown argument '$1'" >&2
            exit 2
            ;;
    esac
    shift
done

_say()  { [ "$QUIET" -eq 1 ] || printf '%s\n' "$*"; }
_warn() { printf '%s\n' "$*" >&2; }

# `--check` and the real run must differ in exactly one way: whether the action
# runs. Routing every mutation through these two makes that true by
# construction, rather than by two code paths that are supposed to agree.
_would() { _say "  [would] $*"; }
_did()   { _say "  [did]   $*"; }

dirty=0   # 0 = nothing found to sweep; 1 = there was (or would be) work
attributed_paths=()  # every dir an area measured; _report_unbudgeted reports the rest
evict_free_reserve=0 # bytes `_evict` keeps free on the area's volume; 0 = no clamp (issue 3081)

# --- where the runner's work dir is ------------------------------------------
#
# Never a literal: this script runs on a machine that is not the one it was
# written on, under a user that is not the author, possibly with the runner
# installed somewhere the author never considered.
work_dir="${NROS_SWEEP_WORK:-${RUNNER_WORK:-${NROS_RUNNER_DIR:-$HOME/actions-runner}/_work}}"

# The build cache root, from the repo's ONE derivation (RFC-0070 R1). Sourced
# rather than spelled `$repo/build`, because NROS_BUILD_ROOT exists precisely so
# a runner can put the cache tree on a bigger or faster volume — and a sweep
# that measured the wrong volume would report a healthy budget while the real
# one filled.
build_root="$repo_root/build"
if [ -r "$repo_root/scripts/build/build-root.sh" ]; then
    # shellcheck source=/dev/null
    if . "$repo_root/scripts/build/build-root.sh" 2>/dev/null \
       && command -v nros_build_root >/dev/null 2>&1; then
        build_root="$(NROS_REPO_ROOT="$repo_root" nros_build_root)"
    fi
fi

# =============================================================================
# HALF ONE — processes
# =============================================================================

# Is `$1` a path under something this runner owns? Attribution is by PATH, not
# by name: what makes a process ours is that it was built or launched out of
# this checkout, and that survives renaming, wrappers and per-coordinate binary
# names (`add_two_ints_server` appears under a dozen fixture coordinates).
_under_sweep_root() {
    local p="$1"
    [ -n "$p" ] || return 1
    case "$p" in
        "$repo_root"/*)  return 0 ;;
        "$build_root"/*) return 0 ;;
        "$work_dir"/*)   return 0 ;;
    esac
    return 1
}

# Reparented = orphaned. See the header for why this, and not age or name, is
# the discriminator.
#
# `ppid == 1` is the classic form. A user systemd instance registers itself as a
# child subreaper, so on such a host an orphan is adopted by `systemd --user`
# instead — accepted too, by the parent's comm, because otherwise this whole
# half silently does nothing on a systemd-user machine and reports success.
_is_reparented() {
    local ppid="$1" pcomm
    [ "$ppid" = "1" ] && return 0
    pcomm="$(ps -o comm= -p "$ppid" 2>/dev/null | tr -d ' ')"
    case "$pcomm" in
        systemd|init|systemd-user) return 0 ;;
    esac
    return 1
}

# Is a job running RIGHT NOW?
#
# This matters because the reparented-ness test cannot tell a leaked peer from a
# deliberately daemonized one that a LIVE test is using. `ros2 daemon` is the
# case that proved it: run this script's `--check` on a developer box and it
# correctly finds `ros2cli.daemon.daemonize` processes with ppid 1 and a cwd
# inside the checkout — which is exactly right when the job that started them is
# over, and exactly wrong while a Cyclone test is mid-query against one. (This
# repo already learned that a blanket `ros2 daemon stop` under a parallel suite
# is a cross-test kill, not a reset — issue 0763.)
#
# So: between jobs, sweep. During a job, report and stop. `--force` overrides,
# because a wedged worker is a real reason to sweep anyway.
#
# `awk` rather than `grep -q`, deliberately: `grep -q` cannot tell a NON-MATCH
# (exit 1) from a grep that failed to START (exit >= 2), and this repo has
# already been bitten by exactly that under a 32-way fan-out (issue 0726, gated
# by `check-grep-q-error-conflation`). Here a conflation would mean "no job is
# running" whenever the fork failed — i.e. it would sweep during a live job,
# which is the one thing this function exists to prevent.
_nros_sweep_job_running() {
    local hit
    hit="$(ps -eo comm= 2>/dev/null | awk '$1 == "Runner.Worker" { print "y"; exit }' || true)"
    [ "$hit" = "y" ]
}

# Live PIDs in process group `$1`, one per line — the same idiom as
# subtree-guard's `_nros_guard_group_members`, for the same reason, INCLUDING
# the zombie exclusion: on a runner whose container PID 1 is `tail -f /dev/null`
# nothing ever reaps an orphan, so a dead group stays visible to `ps` at its
# original pgid forever (issue 0853). Counting corpses here would make the sweep
# report debris it cannot clear.
_nros_sweep_group_members() {
    ps -eo pid=,pgid=,stat= 2>/dev/null |
        awk -v g="$1" '$2 == g && $3 !~ /^Z/ { print $1 }' || true
}

_sweep_processes() {
    if ! ps -eo pid=,ppid=,pgid=,etimes=,stat=,comm= >/dev/null 2>&1; then
        _warn "runner-sweep: this \`ps\` has no \`etimes\` column — process sweep SKIPPED."
        _warn "  Needs procps-ng. Nothing was killed; the disk half still ran."
        return 0
    fi

    local own_pgid
    own_pgid="$(ps -o pgid= -p "$$" 2>/dev/null | tr -d ' ' || true)"

    # First, the build guards that recorded a process-group id before their
    # launcher was SIGKILLed. subtree-guard already knows how to distinguish
    # "a build is genuinely running" from "the launcher is gone and this is
    # debris", and that decision is subtle enough that a second implementation
    # here would be a second answer.
    local lock_dir="${NROS_GUARD_LOCK_DIR:-${NROS_HOST_TMPDIR:-${TMPDIR:-/tmp}}/nros-build-guards}"
    if [ -d "$lock_dir" ] && [ -r "$repo_root/scripts/build/subtree-guard.sh" ]; then
        # shellcheck source=/dev/null
        . "$repo_root/scripts/build/subtree-guard.sh" 2>/dev/null || true
        # `*/*.pgid` — the lock is per TREE since issue 1157 / phase-449 W6,
        # so the glob gained a segment. A shared runner legitimately wants
        # every tree's locks, which is why the tree is a directory rather than
        # part of the filename; the bare `*.pgid` form is kept beside it so a
        # lock written before that change is still swept rather than orphaned
        # forever by the very fix that tidied it.
        local lock name lock_pgid
        for lock in "$lock_dir"/*/*.pgid "$lock_dir"/*.pgid; do
            [ -f "$lock" ] || continue
            name="$(basename "$lock" .pgid)"
            # `<launcher-pid> <payload-pgid>`. A lock whose group has no live
            # members is just a leftover file — reporting it as "work to do"
            # would make every run look dirty and train the operator to ignore
            # the verdict, which is the failure mode a verdict has.
            lock_pgid="$(awk '{print $2}' "$lock" 2>/dev/null || true)"
            case "${lock_pgid:-}" in
                ''|*[!0-9]*) continue ;;
            esac
            [ -n "$(_nros_sweep_group_members "$lock_pgid")" ] || continue
            dirty=1
            if [ "$CHECK" -eq 1 ]; then
                _would "hand '$name' (pgid $lock_pgid) to subtree-guard's reaper ($lock)"
            else
                _did "subtree-guard reap: $name (pgid $lock_pgid)"
                # By LOCK PATH, not by name: the name no longer identifies
                # which tree's build this is, and recomputing the path from the
                # sweeper's own cwd would reap a different tree's lock.
                nros_guard_reap_lock "$lock" "$name" || true
            fi
        done
    fi

    # Then the general case: anything reparented, old enough, and ours.
    local pid ppid pgid age state comm exe cwd
    local -a victims=()
    local reported=0
    while read -r pid ppid pgid age state comm; do
        [ -n "${pid:-}" ] || continue
        [ "$pid" = "$$" ] && continue
        [ "$pid" -le 1 ] 2>/dev/null && continue
        # A zombie is not an orphan to sweep: it holds no CPU, no files and no
        # port, and it cannot be killed — only its parent can collect it, and
        # under a non-reaping container PID 1 nobody ever will. Left in, every
        # one of them would land in the `reported` branch below (a zombie's
        # /proc/<pid>/exe is unreadable) and the sweep would tell the operator
        # to re-run as another user, forever. → issue 0853.
        case "$state" in Z*) continue ;; esac
        [ -n "$own_pgid" ] && [ "$pgid" = "$own_pgid" ] && continue
        [ "$pgid" -le 1 ] 2>/dev/null && continue

        # The runner's own processes are never candidates even if something
        # about them looks orphaned: killing the listener takes the machine off
        # the fleet, and killing a worker fails the job that is running.
        case "$comm" in
            Runner.Listener|Runner.Worker|runsvc.sh|systemd*) continue ;;
        esac

        [ "$OLDER_THAN" -gt 0 ] && [ "$age" -lt "$OLDER_THAN" ] 2>/dev/null && continue
        _is_reparented "$ppid" || continue

        # /proc is readable only for our own processes unless root. An
        # unreadable one is REPORTED rather than silently skipped — "the sweep
        # cannot see half the machine" is something an operator must know, and
        # it is exactly the shape of a gate that quietly checks nothing.
        exe="$(readlink "/proc/$pid/exe" 2>/dev/null || true)"
        cwd="$(readlink "/proc/$pid/cwd" 2>/dev/null || true)"
        if [ -z "$exe" ] && [ -z "$cwd" ]; then
            if [ -d "/proc/$pid" ]; then
                reported=$((reported + 1))
            fi
            continue
        fi
        _under_sweep_root "$exe" || _under_sweep_root "$cwd" || continue

        dirty=1
        _say "  orphan pid=$pid pgid=$pgid age=${age}s comm=$comm"
        _say "         exe=${exe:-?}"
        victims+=("$pgid")
    done < <(ps -eo pid=,ppid=,pgid=,etimes=,stat=,comm= 2>/dev/null)

    if [ "$reported" -gt 0 ]; then
        _warn "runner-sweep: $reported reparented process(es) belong to another user —"
        _warn "  /proc/<pid>/exe is unreadable, so they cannot be attributed and were left."
        _warn "  A runner should own its machine; if these are yours, run the sweep as"
        _warn "  the runner user."
    fi

    if [ "${#victims[@]}" -eq 0 ]; then
        _say "  no orphaned process groups under $repo_root / $build_root / $work_dir"
        return 0
    fi

    # Unique groups. Signalling a group twice is harmless but the report should
    # say how many GROUPS, since that is the unit of the kill.
    local -a groups=()
    local g seen
    for g in "${victims[@]}"; do
        seen=0
        local h
        for h in ${groups[@]+"${groups[@]}"}; do
            if [ "$h" = "$g" ]; then seen=1; fi
        done
        if [ "$seen" -eq 0 ]; then groups+=("$g"); fi
    done

    _say "  ${#groups[@]} orphaned process group(s): ${groups[*]}"
    if [ "$CHECK" -eq 1 ]; then
        _would "kill -TERM -<pgid> then -KILL for: ${groups[*]}"
        return 0
    fi
    if [ "$FORCE" -eq 0 ] && _nros_sweep_job_running; then
        _warn "runner-sweep: a Runner.Worker is ALIVE — not killing anything."
        _warn "  This is a between-jobs operation. A daemonized helper the running job"
        _warn "  depends on (a ros2cli daemon, an XRCE agent) is indistinguishable from"
        _warn "  a leak while that job is still using it."
        _warn "  Re-run after the job, or override with --force."
        return 0
    fi

    for g in "${groups[@]}"; do
        _did "kill -TERM -$g"
        kill -TERM -"$g" 2>/dev/null || true
    done
    # TERM first, then KILL. A DDS participant that is given a chance to leave
    # announces its departure; one that is SIGKILLed leaves its peers to time it
    # out, which is a slower and noisier way to reach the same place.
    local waited=0
    while [ "$waited" -lt 10 ]; do
        local alive=0
        for g in "${groups[@]}"; do
            if [ -n "$(_nros_sweep_group_members "$g")" ]; then alive=1; fi
        done
        if [ "$alive" -eq 0 ]; then break; fi
        sleep 1
        waited=$((waited + 1))
    done
    for g in "${groups[@]}"; do
        if [ -n "$(_nros_sweep_group_members "$g")" ]; then
            _did "pgid $g ignored SIGTERM after ${waited}s — kill -KILL -$g"
            kill -KILL -"$g" 2>/dev/null || true
        fi
    done
}

# =============================================================================
# HALF TWO — disk
# =============================================================================

# Human-readable bytes. Integer GiB alone was the first spelling and it printed
# `0 GiB` for every eviction candidate under a gigabyte — so a report listing
# fifteen deletions summed visibly to less than it freed, which reads as a bug in
# the arithmetic rather than in the formatting.
_human() {
    awk -v b="${1:-0}" 'BEGIN {
        if (b >= 1073741824)   printf "%.1f GiB", b / 1073741824;
        else if (b >= 1048576) printf "%.0f MiB", b / 1048576;
        else if (b >= 1024)    printf "%.0f KiB", b / 1024;
        else                   printf "%d B", b;
    }'
}

# Bytes used by a path, one filesystem only (`-x`): a bind-mounted or
# separately-mounted subtree belongs to whoever owns that mount, not to this
# budget.
_du_bytes() {
    [ -e "$1" ] || { printf '0'; return 0; }
    local n
    # `|| true` on BOTH halves: `du` exits non-zero for a single unreadable
    # subdirectory, and under `pipefail` that would fail an assignment and, with
    # `set -e`, end the sweep — a partial measurement is worth far more here
    # than an abort.
    n="$(du -sx --block-size=1 "$1" 2>/dev/null | awk '{print $1; exit}' || true)"
    case "${n:-}" in
        ''|*[!0-9]*) printf '0' ;;
        *)           printf '%s' "$n" ;;
    esac
    return 0
}

# Bytes held by the UNION of the given paths, each inode counted once (issue
# 2661). One `du` invocation counts a hard-linked file once however many of
# its arguments reach it. A sum of per-path `_du_bytes` counts it once per
# path, and west workspaces and zephyr build trees are hard-linked
# (`cp -al`), so a summed "freed" overshot the real reclaim and the sweep
# stopped evicting while the area was still over budget. `END` rather than
# `tail -1`: no early pipe close (issue 1353's SIGPIPE noise).
_du_total() {
    local p have=()
    for p in "$@"; do [ -e "$p" ] && have+=("$p"); done
    [ "${#have[@]}" -gt 0 ] || { printf '0'; return 0; }
    local n
    n="$(du -scx --block-size=1 -- "${have[@]}" 2>/dev/null | awk 'END {print $1}' || true)"
    case "${n:-}" in
        ''|*[!0-9]*) printf '0' ;;
        *)           printf '%s' "$n" ;;
    esac
    return 0
}

state_dir="${NROS_SWEEP_STATE_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}/nros-runner-sweep}"
hwm_file="$state_dir/high-water.tsv"

# The high-water mark is the number that tells an operator whether a budget is
# comfortable or permanently breached. A single snapshot cannot: an area sitting
# at 90% might be steady or might be the trough between two evictions.
_hwm_get() {
    local n=""
    if [ -f "$hwm_file" ]; then
        n="$(awk -F'\t' -v a="$1" '$1 == a { print $2; exit }' "$hwm_file" 2>/dev/null || true)"
    fi
    case "${n:-}" in
        ''|*[!0-9]*) printf '0' ;;
        *)           printf '%s' "$n" ;;
    esac
    return 0
}
# Best-effort by design. A runner that cannot write its state dir should still
# sweep: losing the high-water history is an inconvenience, refusing to reap
# orphans over it is a failure.
_hwm_put() {
    local area="$1" bytes="$2" tmp
    if [ "$CHECK" -eq 1 ]; then
        return 0
    fi
    mkdir -p "$state_dir" 2>/dev/null || return 0
    tmp="$hwm_file.$$"
    {
        if [ -f "$hwm_file" ]; then
            awk -F'\t' -v a="$area" '$1 != a' "$hwm_file" || true
        fi
        printf '%s\t%s\t%s\n' "$area" "$bytes" "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    } > "$tmp" 2>/dev/null || true
    if [ -s "$tmp" ]; then
        mv -f "$tmp" "$hwm_file" 2>/dev/null || rm -f "$tmp"
    else
        rm -f "$tmp"
    fi
    return 0
}

# Newest mtime found ANYWHERE inside a candidate, as a unix timestamp.
#
# issue 1094 — the eviction order used `stat -c '%Y' "$child"`, and a DIRECTORY's
# mtime moves only when an entry is created or removed IN THAT DIRECTORY. A cargo
# `--target-dir` writes into `<profile>/deps/…` several levels down, so a group
# dir's mtime freezes near creation and stays there while the group is used every
# day.
#
# Measured across the 20 children of `build/cargo-fixtures` on 2026-09-05:
# ELEVEN were wrong by ~20 days (dir 2026-08-15, newest content 2026-09-04), and
# the error is not random — it is biased toward the LARGEST and most-used groups,
# because the group that has existed longest has both the oldest creation date
# and the most accumulated bytes. The two genuinely cold entries carried the SAME
# 08-15 stamp as the busiest one, so they sorted as ties.
#
# What that produced: 60 MiB over budget, and the sweep proposed deleting
# `cargo-fixtures/linux` — 12.8 GiB, the shared group for the NATIVE platform
# that every tier-1 run needs, written to the previous day. A 213x overshoot on
# the wrong entry.
#
# `find` is correct here and the file's own `_evict` comment says why: issue
# 0844's rule is about TRACKED files, and nothing under these roots has ever been
# in the index. The walk costs what `_du_bytes` already costs on the same tree,
# and this is a between-jobs operation the header prices at "seconds to a minute
# or two".
#
# Falls back to the directory's own mtime when the walk yields nothing (an empty
# candidate, or an unreadable one): ordering by a stale timestamp is bad, and
# ordering by 0 — which sorts FIRST and evicts hardest — is worse.
#
# The maximum is taken by `awk`, which reads its whole input, never by
# `sort -rn | head -1`: `head` closes the pipe after one line, and the job step
# runs with SIGPIPE IGNORED, so `sort` got EPIPE instead of dying quietly and
# printed `write error` for every entry holding more than a pipe's worth of
# files (a west build leaf: thousands). That was ~40 lines of noise in run
# 41784686434 and read like a full disk; the disk had 1060G free. Issue 1353
# fixed the same noise in `_evict` and left this second producer.
_newest_mtime() {
    local newest=""
    newest="$(find "$1" -type f -printf '%T@\n' 2>/dev/null \
        | awk -F. 'NR == 1 || $1 + 0 > m + 0 { m = $1 } END { if (NR) print m }' || true)"
    newest="${newest%%.*}"
    case "${newest:-}" in
        ''|*[!0-9]*) stat -c '%Y' "$1" 2>/dev/null || printf '0' ;;
        *)           printf '%s' "$newest" ;;
    esac
    return 0
}

# One walk over an area's members, answering three questions the sweep used
# to ask with three walks (issue 2661's `du`, then `_newest_mtime` per unit,
# then `_du_bytes` per evicted unit): 15.6 + 14.9 + most of 19.6 min on 241
# (run 44030238880, 598 GiB of fixtures).
#
#   _scan_area <member>...
#
# Fields are separated by `\x1f` (never in a path we build). Prints `T <bytes>` -- the area's total with every inode counted ONCE
# across all members, what `du -scx` over them reports (issue 2661) -- then one
# `U <bytes> <newest> <member>` per member: the member's own bytes
# (each inode once within it, what `du -sx <member>` reports, so evicting it
# frees AT MOST that much) and the newest mtime of any regular file inside it
# (`_newest_mtime`'s answer, issue 1094), empty when it holds none. `-xdev`
# matches du's `-x`; `%b` is st_blocks in 512-byte units, which is what du
# sums. Members are find's starting points, so `%H` attributes every entry.
_scan_area() {
    [ "$#" -gt 0 ] || { printf 'T\0370\n'; return 0; }
    find "$@" -xdev -printf '%H\t%D:%i\t%b\t%y\t%T@\n' 2>/dev/null | awk -F'\t' '
        { b = $3 * 512
          if (!($2 in seen)) { seen[$2] = 1; tot += b }
          k = $1 SUBSEP $2
          if (!(k in useen)) { useen[k] = 1; ub[$1] += b }
          if (!($1 in ub)) ub[$1] = 0
          if ($4 == "f") { t = int($5); if (!($1 in nm) || t > nm[$1]) nm[$1] = t } }
        END { printf "T\037%.0f\n", tot
              for (m in ub) printf "U\037%.0f\037%s\037%s\n", ub[m], ((m in nm) ? nm[m] : ""), m }' || true
    return 0
}

# Evict entries from an area, least-recently-WRITTEN first, until it fits its
# budget. "Recently written" means the newest file anywhere inside the entry —
# see `_newest_mtime` above for why the entry's own mtime cannot answer.
#
#   _evict <area> <budget-bytes> <pinned-glob-or-empty> <candidate-dir>... [-- <unit>...]
#
# Candidates are the CHILDREN of each candidate dir — one eviction unit each.
# Never the dir itself: deleting `build/cargo-fixtures` wholesale turns a
# budget overrun into a full rebuild of everything, when dropping the three
# coldest coordinates would have done. Anything after `--` is a unit itself:
# for build output that has no common parent, such as one `build/` per leaf
# under `examples/` (issue 2191).
_evict() {
    local area="$1" budget="$2" pinned="$3"
    shift 3
    local dirs=() units=()
    while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do dirs+=("$1"); shift; done
    [ "$#" -gt 0 ] && shift
    units=("$@")
    attributed_paths+=(${dirs[@]+"${dirs[@]}"} ${units[@]+"${units[@]}"})

    # Every unit and every pinned child, so the area is ONE measured set and its
    # remainder can be re-read the same way after each eviction (issue 2661).
    local members=() d sz child
    for d in ${units[@]+"${units[@]}"}; do
        [ -d "$d" ] && members+=("$d")
    done
    for d in ${dirs[@]+"${dirs[@]}"}; do
        [ -d "$d" ] || continue
        # Dot-named children too: never eviction units (the listing below globs
        # `*`), but they hold bytes the area's budget is about.
        for child in "$d"/* "$d"/.[!.]* "$d"/..?*; do
            [ -e "$child" ] && members+=("$child")
        done
    done
    # One walk for the total, every unit's size and every unit's age.
    local total=0 scan kind ub newest member
    local -A unit_bytes=() unit_newest=()
    scan="$(_scan_area ${members[@]+"${members[@]}"})"
    # `\x1f`, not a tab: a tab is IFS WHITESPACE, so an empty `newest` (a unit
    # holding no regular file) would collapse and shift the path into it.
    while IFS=$'\x1f' read -r kind ub newest member; do
        case "$kind" in
            T) total="$ub" ;;
            U) unit_bytes["$member"]="$ub"
               unit_newest["$member"]="$newest" ;;
        esac
    done <<< "$scan"
    case "${total:-}" in ''|*[!0-9]*) total=0 ;; esac
    if [ "$total" -eq 0 ]; then
        _say "  $area: nothing on disk"
        return 0
    fi

    local hwm
    hwm="$(_hwm_get "$area")"
    if [ "$total" -gt "$hwm" ]; then
        hwm="$total"
    fi
    _hwm_put "$area" "$hwm"

    _say "  $area: $(_human "$total") used / $(_human "$budget") budget (high-water $(_human "$hwm"))"

    # issue 3081 — the free-space clamp, for an area that sets one: what the
    # area may hold is also what it holds now plus what is free, less the
    # reserve. Measured on the volume of the area's first member (`_scan_area`
    # counts one filesystem, as `du -x` does).
    if [ "${evict_free_reserve:-0}" -gt 0 ] && [ "${#members[@]}" -gt 0 ]; then
        local avail room
        avail="$(df -P -B1 "${members[0]}" 2>/dev/null | awk 'NR==2 {print $4}' || true)"
        case "${avail:-}" in
            ''|*[!0-9]*) _say "  $area: free space unreadable — budget alone applies" ;;
            *)
                room=$(( total + avail - evict_free_reserve ))
                [ "$room" -lt 0 ] && room=0
                if [ "$room" -lt "$budget" ]; then
                    _say "  $area: $(_human "$avail") free on its volume; keeping $(_human "$evict_free_reserve") free caps it at $(_human "$room")"
                    budget="$room"
                fi
                ;;
        esac
    fi

    if [ "$total" -le "$budget" ]; then
        return 0
    fi
    dirty=1
    _say "  $area: OVER BUDGET by $(_human $((total - budget))) — evicting least-recently-modified entries"

    # A unit's age from the scan above; a unit it did not see (or that holds
    # no regular file) falls back to `_newest_mtime`'s own rule.
    _unit_age() {
        local n="${unit_newest[$1]:-}"
        if [ -n "$n" ]; then printf '%s' "$n"; else _newest_mtime "$1"; fi
    }
    # `<mtime>\t<path>` for every eviction unit, oldest first. Built with globs
    # rather than `find`: one level, no walk, and nothing here is a file git
    # tracks (issue 0844's rule is about tracked files; these are build output
    # and unpacked SDKs, which the index has never seen).
    local listing=""
    for child in ${units[@]+"${units[@]}"}; do
        [ -d "$child" ] || continue
        listing="${listing}$(_unit_age "$child")"$'\t'"$child"$'\n'
    done
    for d in ${dirs[@]+"${dirs[@]}"}; do
        [ -d "$d" ] || continue
        for child in "$d"/*; do
            [ -e "$child" ] || continue
            if [ -n "$pinned" ]; then
                case "$child" in
                    $pinned) _say "      pinned, never evicted: $child"; continue ;;
                esac
            fi
            listing="${listing}$(_unit_age "$child")"$'\t'"$child"$'\n'
        done
    done

    # Sorted into a variable first: the loop below stops at the budget, and a
    # `sort` still writing into the closed pipe printed ~25 `Broken pipe` lines
    # into every job log that evicted (issue 1353, runs of 10-17 and 10-21).
    local sorted
    sorted="$(printf '%s' "$listing" | sort -n)"
    # The stop test reads the MEASURED remainder, never a running sum of
    # per-unit sizes (issue 2661): after each eviction, one `du` over the
    # members not yet evicted. For a real sweep that is the area re-read, as
    # the evicted units are gone. For --check it is what WOULD remain, since a
    # file still linked from a kept member is not freed by evicting another.
    #
    # WHEN to re-read is the running sum's job, though: re-reading after EVERY
    # eviction made the loop O(evictions x area) — 340 evictions took 55 min
    # on 118 (job 137168454199), the step's whole cost. `estimate` is the last
    # measurement minus each unit's own `du` since. A unit's `du` counts every
    # block it holds, so evicting it frees AT MOST that much and the estimate
    # never exceeds the true remainder. So whenever the true remainder is
    # under budget the estimate is too, and the re-read happens on that very
    # eviction: the loop stops at exactly the unit the per-eviction re-read
    # stopped at, and the stop is still decided by a measurement. Re-reads
    # fall from one per eviction to one per time the estimate crosses the
    # budget, plus one at the end.
    local -A gone=()
    local mtime path remaining="$total" estimate="$total" unmeasured=0 m
    _remeasure_kept() {
        local kept=()
        for m in "${members[@]}"; do
            [ -n "${gone[$m]:-}" ] || kept+=("$m")
        done
        remaining="$(_du_total ${kept[@]+"${kept[@]}"})"
        estimate="$remaining"
        unmeasured=0
    }
    while IFS=$'\t' read -r mtime path; do
        [ -n "${path:-}" ] || continue
        [ "$remaining" -le "$budget" ] && break
        sz="${unit_bytes[$path]:-}"
        [ -n "$sz" ] || sz="$(_du_bytes "$path")"
        if [ "$CHECK" -eq 1 ]; then
            _would "rm -rf $path  ($(_human "$sz"), mtime $(date -d "@$mtime" -u +%Y-%m-%d 2>/dev/null || echo "$mtime"))"
        else
            _did "rm -rf $path  ($(_human "$sz"))"
            rm -rf "$path"
        fi
        gone["$path"]=1
        unmeasured=1
        estimate=$((estimate - sz))
        if [ "$estimate" -le "$budget" ]; then
            _remeasure_kept
        fi
    done <<< "$sorted"
    # The list ran out while the estimate still read over budget: the report
    # and the warning below still take a measured remainder.
    if [ "$unmeasured" -eq 1 ]; then
        _remeasure_kept
    fi

    local freed=$((total - remaining))
    [ "$freed" -ge 0 ] || freed=0
    if [ "$CHECK" -eq 1 ]; then
        _say "  $area: $(_human "$freed") would be freed, $(_human "$remaining") would remain"
    else
        _say "  $area: $(_human "$freed") freed, $(_human "$remaining") remains"
    fi
    if [ "$remaining" -gt "$budget" ]; then
        _warn "runner-sweep: $area is still over budget after eviction: $(_human "$remaining") measured against $(_human "$budget")."
        _warn "  Either the budget is too small for this runner's labels, or something"
        _warn "  outside the eviction units is holding the space (a file hard-linked"
        _warn "  from a pinned entry is not freed by evicting another). Raise the"
        _warn "  budget deliberately rather than letting the disk decide."
    fi
}

# issue 1353 — what sits under the checkout (and the build root, when it was
# relocated) in NO area above. Every area is a list somebody wrote, and a list
# goes stale toward OK: a cache added by a later phase is neither evicted nor
# reported, and the sweep still prints "done". On newslab-133 on 2026-10-23 that
# was 250+ GiB of a 406 GiB workspace — `build/sizes-probe` 89, `build/zephyr-
# workspace-builds` 66, `examples/**` leaf builds 93, `build/metadata-probe` 13
# — while 118's free space fell from 654 GiB to 154 GiB over five days of
# sweeps that each said they had cleared the machine, and then ran out.
#
# Reported, never evicted: a directory nobody budgeted has nobody who knows
# whether it is safe to drop. One `du` walk per root. The frontier is the
# shallowest directory that holds no area: a top-level entry if it holds none,
# else its children, recursively (so `packages/` is split around
# `packages/cli/target`, and a leaf around its `build/`).
_report_unbudgeted() {
    local -a roots=("$repo_root")
    case "$build_root/" in "$repo_root"/*) ;; *) roots+=("$build_root") ;; esac

    # in = inside an area; over = holds one; out = neither.
    _attribution() {
        local p="$1" a
        for a in "${attributed_paths[@]}"; do
            case "$p/" in "$a"/*) printf 'in'; return 0 ;; esac
        done
        for a in "${attributed_paths[@]}"; do
            case "$a/" in "$p"/*) printf 'over'; return 0 ;; esac
        done
        printf 'out'
    }

    # The frontier, found WITHOUT a walk: a depth-1 entry is always looked
    # at, a deeper one only when its parent HOLDS an area. Depth 6 because an
    # area unit can sit that deep: a leaf build is
    # `examples/<plat>/<lang>/<leaf>/build` (issue 2191), and what sits beside
    # it (`generated/`) must still be counted. Then ONE `du` over the frontier
    # only (each inode once across it, as one walk counted it).
    #
    # phase-591 W4: this was one `du -d6` over each whole ROOT, so every byte
    # an area had just scanned was walked a second time. On 241's volume that
    # was 9 of the tier-1 sweep's 20 minutes (run 45767321390: fixtures 280
    # GiB, unbudgeted 61 GiB), on a disk where a metadata walk is cold.
    local -a out=()
    local root dev
    _frontier() {
        local p="$1" depth="$2" c
        for c in "$p"/* "$p"/.[!.]* "$p"/..?*; do
            [ -e "$c" ] || [ -L "$c" ] || continue
            # du's `-x`: an entry on another filesystem is not this volume's.
            if [ ! -L "$c" ] && [ "$(stat -c %d -- "$c" 2>/dev/null)" != "$dev" ]; then
                continue
            fi
            case "$(_attribution "$c")" in
                out)  out+=("$c") ;;
                over) if [ -d "$c" ] && [ ! -L "$c" ] && [ "$depth" -lt 6 ]; then
                          _frontier "$c" $((depth + 1))
                      fi ;;
            esac
        done
    }
    for root in "${roots[@]}"; do
        [ -d "$root" ] || continue
        dev="$(stat -c %d -- "$root" 2>/dev/null)"
        _frontier "$root" 1
    done
    local sz path total=0 found=""
    if [ "${#out[@]}" -gt 0 ]; then
        while IFS=$'\t' read -r sz path; do
            [ -n "${path:-}" ] || continue
            found+="$sz"$'\t'"$path"$'\n'
            total=$((total + sz))
        done <<< "$(du -sx -B1 -- "${out[@]}" 2>/dev/null || true)"
    fi

    _hwm_put unbudgeted "$total"
    local gib=$((1024 * 1024 * 1024))
    _say "  unbudgeted: $(_human "$total") in no area above — neither budgeted nor evicted"
    local shown=0 show=$(( ${NROS_SWEEP_UNBUDGETED_SHOW_MIB:-1024} * 1024 * 1024 ))
    while IFS=$'\t' read -r sz path; do
        [ -n "${path:-}" ] || continue
        [ "$sz" -ge "$show" ] || break
        _say "      $(_human "$sz")  $path"
        shown=$((shown + 1))
        [ "$shown" -lt 10 ] || break
    done <<< "$(printf '%s' "$found" | sort -rn)"
    local warn=$(( ${NROS_SWEEP_UNBUDGETED_WARN_GIB:-40} * gib ))
    if [ "$total" -gt "$warn" ]; then
        _warn "runner-sweep: $(_human "$total") is outside every area (warn at $(_human "$warn"))."
        _warn "  Nothing reclaims it, so the volume drains by that much per growth step."
        _warn "  Give the largest entry an area, or delete it deliberately (issue 1353)."
    fi
}

# The `cargo-sweep` binary: PATH first, else the store at the PINNED path the
# way every store consumer builds it (issue 1546) — never by listing the store.
# Prints nothing when there is none.
_find_cargo_sweep() {
    local pin store
    if command -v cargo-sweep 2>/dev/null; then
        return 0
    fi
    if pin="$(nros_sdk_pinned_version cargo-sweep "$repo_root/nros-sdk-index.toml" 2>/dev/null)" \
        && store="$(nros_store_root 2>/dev/null)" \
        && [ -x "$store/sdk/cargo-sweep/$pin/bin/cargo-sweep" ]; then
        printf '%s\n' "$store/sdk/cargo-sweep/$pin/bin/cargo-sweep"
    fi
    return 0
}

# `nros setup --tool cargo-sweep` with the swept checkout's CLI. A failure is
# reported and the area falls back to reporting — a sweep step that fails the
# job over a missing pruner would be the between-jobs hook failing a healthy
# machine, which the ABSENT TOOL rule below exists to prevent.
_provision_cargo_sweep() {
    local cli=""
    # shellcheck source=scripts/build/cargo.sh
    . "$(dirname "${BASH_SOURCE[0]}")/../build/cargo.sh"
    cli="$(nros_cli_bin --root "$repo_root" 2>/dev/null)" || cli=""
    if [ -z "$cli" ]; then
        _warn "runner-sweep: no nros CLI for $repo_root — cannot provision cargo-sweep (just setup-cli)."
        return 0
    fi
    _say "  cargo-targets: cargo-sweep absent — $cli setup --tool cargo-sweep"
    if ! "$cli" setup --tool cargo-sweep 2>&1 | sed 's/^/      /'; then
        _warn "runner-sweep: \`nros setup --tool cargo-sweep\` failed — cargo-targets is reported, not pruned."
    fi
}

_sweep_disk() {
    if ! command -v du >/dev/null 2>&1; then
        _warn "runner-sweep: no \`du\` — disk sweep SKIPPED (nothing was measured or deleted)."
        return 0
    fi

    local gib=$((1024 * 1024 * 1024)) d

    # --- nros-sdk-zephyr ------------------------------------------------------
    #
    # The 9.2 GB measurement in the design doc (sdk/ 7.8 + downloads/ 1.4) is a
    # SINGLE SDK. The store accumulates — issue 0500's lesson one directory over
    # — so a runner that has tracked two Zephyr lines carries two, and the
    # budget is what stops the third from being a surprise.
    #
    # The version this workspace's own zephyr/SDK_VERSION demands is PINNED.
    # Evicting it would make the nros-sdk-zephyr label instantly false, which is
    # the exact state runner-doctor exists to catch — a sweep that creates work
    # for the doctor is a sweep that has misunderstood its job.
    local zsdk="$repo_root/scripts/zephyr/sdk"
    local zdl="$repo_root/scripts/zephyr/downloads"
    if [ -d "$zsdk" ] || [ -d "$zdl" ]; then
        # issue 1736: the ONE resolver, not a fourth spelling of its ladder.
        local ws
        ws="$(bash "$repo_root/scripts/lib/zephyr-workspace.sh" --root "$repo_root" --absolute resolve-or-default)" || ws=""
        local want="" pin=""
        [ -f "$ws/zephyr/SDK_VERSION" ] && want="$(cat "$ws/zephyr/SDK_VERSION" 2>/dev/null)"
        [ -n "$want" ] && pin="$zsdk/zephyr-sdk-$want"
        [ -n "$pin" ] && _say "  zephyr-sdk: pinned by $ws/zephyr/SDK_VERSION -> $pin"
        _evict zephyr-sdk \
            $(( ${NROS_SWEEP_BUDGET_ZEPHYR_GIB:-14} * gib )) \
            "$pin" \
            "$zsdk" "$zdl"
    fi

    # --- fixture / build caches ----------------------------------------------
    #
    # One eviction unit per COORDINATE (RFC-0070 R2 is `<root>/<kind>/<coord>`),
    # so a budget overrun drops the coldest platform×lang×rmw cells and leaves
    # the warm ones. Nothing here is pinned: every one of these is rebuildable
    # by definition, which is what makes them the right thing to evict first.
    #
    # Evicting a fixture makes the next job's staleness probe rebuild it. That
    # is correct and it is also why the budget should be generous: the whole
    # reason for a persistent runner is not paying that cost.
    local -a cache_dirs=()
    local kind
    for kind in cargo-fixtures cmake-fixtures west-fixtures \
                corrosion-cargo example-build example-lint \
                zephyr-fixture-build compile-check-fixtures; do
        [ -d "$build_root/$kind" ] && cache_dirs+=("$build_root/$kind")
    done
    # issue 3081 — the metadata probe's harness builds,
    # `metadata-probe/<component>` (`nros dev metadata`): 17 GiB on newslab-118,
    # in no area. A component's dir is the unit; the next probe rebuilds it.
    for d in "$build_root/metadata-probe" "$repo_root/build/metadata-probe"; do
        [ -d "$d" ] || continue
        case " ${cache_dirs[*]} " in *" $d "*) continue ;; esac
        cache_dirs+=("$d")
    done
    # issue 1353 — two caches one level deeper, outside this list until
    # 2026-10-23, when they were the two largest consumers on newslab-133's
    # runner volume (89 GiB and 66 GiB of 406 GiB) and the sweep reported
    # neither. Their children are not units: `sizes-probe/<rustc-slug>/<key>`
    # and `zephyr-workspace-builds/<line>/build-*` are, so the slug and the line
    # are candidate DIRS. A retired toolchain's slug (an 11 GiB 1.96-nightly
    # tree beside the live one) then evicts first by age, with no list of
    # toolchains to keep current. `sizes-probe` sits under the CHECKOUT's
    # `build/`, not `nros_build_root` (nros-sizes-build `probe_target_dir`), and
    # a west build root an operator relocated is honoured as given.
    # issue 2840 (c2) — the shared class build dirs,
    # `fixture-classes/<class-root>/<key>/`: one cargo build dir per
    # configuration class, shared across leaves. 60 GiB on newslab-118 two
    # runs after it landed, in no area, so reported every sweep and never
    # evicted. A key is the unit (the next build re-creates it), its parent
    # the candidate dir, as `sizes-probe/<slug>/<key>` is.
    local sub
    for sub in "$build_root/sizes-probe"/*/ "$repo_root/build/sizes-probe"/*/ \
               "$build_root/zephyr-workspace-builds"/*/ \
               "$build_root/fixture-classes"/*/; do
        [ -d "$sub" ] || continue
        sub="${sub%/}"
        case " ${cache_dirs[*]} " in *" $sub "*) continue ;; esac
        cache_dirs+=("$sub")
    done
    if [ -n "${NROS_ZEPHYR_BUILD_ROOT:-}" ] && [ -d "$NROS_ZEPHYR_BUILD_ROOT" ]; then
        cache_dirs+=("${NROS_ZEPHYR_BUILD_ROOT%/}")
    fi
    # issue 2191 — the leaf builds under `examples/`: 94.8 GiB on newslab-118
    # after one tier-2 run, in no area, so reported every sweep and reclaimed by
    # none. They are fixture output (rebuildable, re-staled by the probe), so
    # they join this area rather than getting a budget of their own. A unit is
    # one leaf's `build*`/`target*` dir: the git-IGNORED dirs under examples/,
    # which git lists without walking into anything tracked or into a nested
    # repo (issue 1565). `generated/`, `.cargo/` and the rest stay reported:
    # `generated/` is a `nros configure` product a build does not recreate.
    local -a example_units=()
    if [ -e "$repo_root/.git" ] && [ -d "$repo_root/examples" ]; then
        local ign
        while IFS= read -r ign; do
            ign="${ign%/}"
            case "${ign##*/}" in
                build|build-*|target|target-*) example_units+=("$repo_root/$ign") ;;
            esac
        done < <(git -C "$repo_root" ls-files --others --ignored --exclude-standard \
                     --directory -- examples 2>/dev/null || true)
    fi
    # issue 2191 — the default is one tier-2 working set: 178.1 GiB of fixture
    # caches plus 94.8 GiB of leaf builds after run 41205983383, rounded up. At
    # 60 GiB every sweep evicted ~2/3 of the warm set, so every run rebuilt it.
    # Capped at 40% of the volume, so a small disk keeps room for sccache, the
    # host targets and one run's growth rather than handing it all to this area.
    local fixtures_gib="${NROS_SWEEP_BUDGET_FIXTURES_GIB:-}"
    if [ -z "$fixtures_gib" ]; then
        fixtures_gib=280
        local vol_bytes cap_gib
        vol_bytes="$(df -P -B1 "$build_root" 2>/dev/null | awk 'NR==2 {print $2}' || true)"
        case "${vol_bytes:-}" in
            ''|*[!0-9]*) ;;
            *)
                cap_gib=$(( vol_bytes * 2 / 5 / gib ))
                if [ "$cap_gib" -lt "$fixtures_gib" ]; then
                    _say "  fixtures: default budget capped at ${cap_gib} GiB (40% of the volume holding $build_root)"
                    fixtures_gib="$cap_gib"
                fi
                ;;
        esac
    fi
    # issue 3081 — a budget says how big the area may grow, not that the volume
    # has room for it. On newslab-118 the build root shares `/` with the rest
    # of the host: the area sat at 276.8 of 280 GiB, so nothing was evicted,
    # while the volume was down to 910 MiB free and the next job failed writing
    # its own event file. The 40% cap above cannot see that (40% of a 3.6 TB
    # volume is 1.4 TB). So the area is also evicted until the volume has
    # NROS_SWEEP_FIXTURES_FREE_RESERVE_GIB free: the build's own 60 GiB floor
    # (#5201) plus one run's growth.
    evict_free_reserve=$(( ${NROS_SWEEP_FIXTURES_FREE_RESERVE_GIB:-120} * gib ))
    if [ "${#cache_dirs[@]}" -gt 0 ] || [ "${#example_units[@]}" -gt 0 ]; then
        _evict fixtures \
            $(( fixtures_gib * gib )) \
            "" \
            ${cache_dirs[@]+"${cache_dirs[@]}"} \
            -- ${example_units[@]+"${example_units[@]}"}
    else
        _say "  fixtures: no build caches under $build_root"
    fi
    evict_free_reserve=0

    # --- the runner's own work dir -------------------------------------------
    #
    # `_actions` (downloaded action code) and `_temp` (per-job scratch) are pure
    # cache and grow forever. The job CHECKOUT is deliberately NOT an eviction
    # unit: on an ephemeral runner it is recreated anyway, and deleting it
    # mid-sweep costs a full clone for no budget gain that dropping `_actions`
    # would not also give.
    local -a work_dirs=()
    [ -d "$work_dir/_actions" ] && work_dirs+=("$work_dir/_actions")
    [ -d "$work_dir/_temp" ]    && work_dirs+=("$work_dir/_temp")
    if [ "${#work_dirs[@]}" -gt 0 ]; then
        _evict runner-work \
            $(( ${NROS_SWEEP_BUDGET_WORK_GIB:-40} * gib )) \
            "" \
            "${work_dirs[@]}"
    else
        _say "  runner-work: no _actions/_temp under $work_dir"
    fi

    # --- the HOST cargo target dirs ------------------------------------------
    #
    # issue 1094 — these were outside every budget, and on the box this was
    # written for they were the two LARGEST consumers on the disk: 156 GiB in
    # `target/` and 30 GiB in `packages/cli/target/`, against a 60 GiB budget
    # for all the fixture trees put together.
    #
    # They are not evicted the way an area of fixture coordinates is, and the
    # reason is the same one `_evict`'s own comment gives for never deleting a
    # candidate root: a cargo target dir is ONE cache with internal structure,
    # so dropping it is a full rebuild when pruning the stale units would have
    # done. `cargo-sweep` prunes at that granularity; nothing here does.
    #
    # Measured on 2026-09-05 with `--time 21`: 31.53 GiB from `target/` and
    # 9.80 GiB from `packages/cli/target/`, with the current artifacts and the
    # in-tree `nros` binary left in place.
    #
    # ABSENT TOOL IS NOT A FAILURE. A runner without `cargo-sweep` still sweeps
    # everything else and says what it could not do — the alternative is a
    # between-jobs hook that exits non-zero on a machine that is otherwise fine.
    local -a cargo_roots=()
    [ -f "$repo_root/Cargo.toml" ] && cargo_roots+=("$repo_root")
    [ -f "$repo_root/packages/cli/Cargo.toml" ] && cargo_roots+=("$repo_root/packages/cli")
    local sweep_days="${NROS_SWEEP_CARGO_DAYS:-21}"
    for root in "${cargo_roots[@]}"; do attributed_paths+=("$root/target"); done
    # issue 2191 — `nros setup --tool cargo-sweep` installs it into the store,
    # and this runs as its own workflow step with no `activate.sh`, so the
    # store's bin dir is not on PATH here. Build the PINNED path the way every
    # store consumer does (issue 1546): never list the store for a version.
    local cargo_sweep=""
    cargo_sweep="$(_find_cargo_sweep)"
    # issue 2191 — and NOTHING INSTALLED IT. The CI jobs run `just setup
    # <scope>`, whose common prelude provisions the CLI, the resolver,
    # corrosion and clang-format but not `workspace cargo-tools`, so on the
    # runner this area was reported every run and pruned on none. The
    # workflow's sweep step passes --provision; once installed the tool sits
    # in the store at its pin and this is a lookup, not a build.
    if [ -z "$cargo_sweep" ] && [ "${#cargo_roots[@]}" -gt 0 ] && [ "$PROVISION" -eq 1 ]; then
        if [ "$CHECK" -eq 1 ]; then
            _would "nros setup --tool cargo-sweep"
        else
            _provision_cargo_sweep
            cargo_sweep="$(_find_cargo_sweep)"
        fi
    fi
    if [ "${#cargo_roots[@]}" -eq 0 ]; then
        _say "  cargo-targets: no cargo manifest at the checkout root"
    elif [ -z "$cargo_sweep" ]; then
        local total=0 root sz
        for root in "${cargo_roots[@]}"; do
            [ -d "$root/target" ] || continue
            sz="$(_du_bytes "$root/target")"
            total=$((total + sz))
        done
        _hwm_put cargo-targets "$total"
        _say "  cargo-targets: $(_human "$total") in host target dir(s), NOT pruned —"
        _say "      \`cargo-sweep\` is not installed. \`nros setup --tool cargo-sweep\`, then"
        _say "      this area prunes artifacts older than ${sweep_days}d instead of reporting them."
    else
        local total=0 root sz
        for root in "${cargo_roots[@]}"; do
            [ -d "$root/target" ] || continue
            sz="$(_du_bytes "$root/target")"
            total=$((total + sz))
        done
        _hwm_put cargo-targets "$total"
        _say "  cargo-targets: $(_human "$total") in host target dir(s), pruning artifacts older than ${sweep_days}d"
        for root in "${cargo_roots[@]}"; do
            [ -d "$root/target" ] || continue
            local out=""
            if [ "$CHECK" -eq 1 ]; then
                out="$("$cargo_sweep" sweep --dry-run --time "$sweep_days" "$root" 2>&1 || true)"
                # `Would clean: nothing from "…"` is cargo-sweep's NO-OP
                # answer, not a finding. Matching on "Would clean" alone marks
                # the sweep dirty on a tree with nothing to do, which under
                # `--check` is an exit 1 — a between-jobs hook failing a healthy
                # machine.
                case "$out" in
                    *"Would clean: nothing"*) _say "      $root: nothing older than ${sweep_days}d" ;;
                    *"Would clean"*) dirty=1; _would "cargo-sweep --time $sweep_days $root: ${out##*Would clean: }" ;;
                    *) _say "      $root: nothing older than ${sweep_days}d" ;;
                esac
            else
                out="$("$cargo_sweep" sweep --time "$sweep_days" "$root" 2>&1 || true)"
                case "$out" in
                    *"Cleaned nothing"*) _say "      $root: nothing older than ${sweep_days}d" ;;
                    *"Cleaned"*) dirty=1; _did "cargo-sweep --time $sweep_days $root: ${out##*Cleaned }" ;;
                    *) _say "      $root: nothing older than ${sweep_days}d" ;;
                esac
            fi
        done

        # A SIZE cap per root, after the age prune. Age alone never fires on a
        # runner that builds every day: on runner 133 (2026-11-07)
        # `packages/cli/target` held 15.5 GiB, all of it written by ONE job —
        # 71 debug test binaries of ~200 MB from `check cli-tests` — so
        # "older than 21d" found nothing and the 15.5 GiB sat on a shared
        # volume until the next job rewrote it. `--maxsize` removes the OLDEST
        # artifacts first, so the cap keeps the most recent build warm; what it
        # can drop is a cache, rebuilt (from sccache where it hits) next job.
        # The in-tree `nros` is rebuilt whenever its sources move (the CLI
        # source stamp), which a new job's commit does anyway.
        local cap_gib="${NROS_SWEEP_BUDGET_CARGO_TARGET_GIB:-8}"
        case "$cap_gib" in
            ''|*[!0-9]*) _warn "runner-sweep: NROS_SWEEP_BUDGET_CARGO_TARGET_GIB='$cap_gib' is not a whole number of GiB — no size cap"; cap_gib="" ;;
        esac
        if [ -n "$cap_gib" ]; then
            for root in "${cargo_roots[@]}"; do
                [ -d "$root/target" ] || continue
                sz="$(_du_bytes "$root/target")"
                [ "$sz" -gt $(( cap_gib * gib )) ] || continue
                # cargo-sweep reads a bare number as MB; GiB -> MiB keeps the
                # cap at or under what was asked.
                if [ "$CHECK" -eq 1 ]; then
                    dirty=1
                    _would "cargo-sweep --maxsize $((cap_gib * 1024)) $root ($(_human "$sz") > ${cap_gib} GiB)"
                else
                    "$cargo_sweep" sweep --maxsize "$((cap_gib * 1024))" "$root" >/dev/null 2>&1 || true
                    dirty=1
                    _did "cargo-sweep --maxsize ${cap_gib} GiB $root: $(_human "$sz") -> $(_human "$(_du_bytes "$root/target")")"
                fi
            done
        fi
    fi

    # --- sccache: reported, never evicted ------------------------------------
    #
    # sccache enforces its own cap (SCCACHE_CACHE_SIZE) and manages its own LRU.
    # A second evictor over the same directory would fight it and would corrupt
    # the index it keeps. Reported because it is real disk an operator will
    # otherwise fail to account for.
    local sc="${SCCACHE_DIR:-$HOME/.cache/sccache}"
    if [ -d "$sc" ]; then
        local scb
        scb="$(_du_bytes "$sc")"
        _hwm_put sccache "$scb"
        _say "  sccache: $(_human "$scb") at $sc — self-capped (SCCACHE_CACHE_SIZE), not evicted here"
    fi

    _report_unbudgeted

    # --- the filesystem itself -----------------------------------------------
    #
    # Budgets are per-area; the disk is shared with everything else on the
    # machine, including the unrelated research work these boxes carry. Report
    # the real number last, because it is the one that actually fails builds.
    local avail
    avail="$(df -P -BG "$repo_root" 2>/dev/null | awk 'NR==2 {print $4}' || true)"
    if [ -n "$avail" ]; then
        _say "  filesystem: $avail free on the checkout's volume"
    fi
    return 0
}

# =============================================================================

_say "runner-sweep: checkout   $repo_root"
_say "runner-sweep: build root $build_root"
_say "runner-sweep: work dir   $work_dir"
if [ "$CHECK" -eq 1 ]; then
    _say "runner-sweep: --check — nothing will be killed or deleted."
fi

if [ "$DO_PROC" -eq 1 ]; then
    _say ""
    _say "== processes =="
    _sweep_processes
fi

if [ "$DO_DISK" -eq 1 ]; then
    _say ""
    _say "== disk =="
    _sweep_disk
fi

_say ""
if [ "$CHECK" -eq 1 ] && [ "$dirty" -eq 1 ]; then
    _say "runner-sweep: --check — there IS work to do (see the [would] lines)."
    exit 1
fi
if [ "$dirty" -eq 1 ]; then
    _say "runner-sweep: done — the machine had leftovers and they were cleared."
else
    _say "runner-sweep: done — nothing to sweep."
fi
exit 0
