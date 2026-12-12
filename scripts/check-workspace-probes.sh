#!/usr/bin/env bash
# check-workspace-probes.sh — every tracked workspace's metadata probes pass
# under `NROS_PROBE_FAILURE=refuse` (issue 2608's reach gap).
#
# Since phase-559 W11 a C/C++ metadata probe that fails is a failure, and every
# unattended lane runs with `refuse`, so a component the HOST probe cannot
# compile stops the fixture build that syncs its workspace. W11's measurement
# before merge configured the 18 `examples/workspaces/*` and nothing else, and
# a component under `packages/testing/nros-tests/bins/` (a Zephyr witness that
# included <zephyr/devicetree.h>) took every Zephyr fixture build on main down.
# This runs the same configure over EVERY tracked workspace root that holds a
# C or C++ package, so the next such component is red before it merges.
#
# A root is a directory with a tracked `.colcon_workspace` marker; one with no
# tracked CMakeLists.txt has no C/C++ probe and is not visited. Each root runs
# `nros configure` under `refuse`, and its output goes to a log under the scratch
# dir; a refused root prints the tail of its log.
#
# Usage:
#   check-workspace-probes.sh             every root
#   check-workspace-probes.sh <root>...   only these (for a repro)
#   check-workspace-probes.sh --selftest  the negative control alone, which is
#                                          this script's only `git init`
#                                          (`check-hook-repo-side-effects`
#                                          probes it this way)
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/lib/wait-any.sh
source "$repo_root/scripts/lib/wait-any.sh"
cd "$repo_root"

# shellcheck source=scripts/build/cargo.sh
source scripts/build/cargo.sh
# shellcheck source=scripts/lib/grep-q.sh
source scripts/lib/grep-q.sh
# This checkout's CLI, never one from PATH (issue 1850).
if ! cli="$(nros_cli_bin --checkout-only)"; then
    # shellcheck source=scripts/build/check-skip.sh
    source scripts/build/check-skip.sh
    nros_check_skip workspace-probes "no in-tree CLI -- run \`just setup-cli\`"
    exit 0
fi

# The roots to visit in the repository at "$1": every tracked
# `.colcon_workspace` marker's directory that holds a tracked CMakeLists.txt,
# vendored trees excluded. One per line.
list_roots() {
    local repo="$1" marker root cmake
    local -a markers
    mapfile -t markers < <(git -C "$repo" ls-files -- '*.colcon_workspace')
    wait $! || { echo "check-workspace-probes: listing the workspace markers failed" >&2; return 1; }
    for marker in "${markers[@]}"; do
        root="${marker%/.colcon_workspace}"
        case "$root" in third-party/* | packages/cli/third-party/*) continue ;; esac
        # A pathspec `*` matches across `/`, so this finds a nested one too.
        cmake="$(git -C "$repo" ls-files -- "$root/*CMakeLists.txt")" || return 1
        [ -n "$cmake" ] && printf '%s\n' "$root"
    done
    return 0
}

# Negative control, on every run: a repository with a C root, a Rust-only
# root and a vendored C root must yield exactly the C root.
selftest() {
    local t got
    t="$(mktemp -d)"
    (
        set -e
        cd "$t"
        git init -q .
        mkdir -p ws_c/src/p ws_rust/src/r third-party/v/src/p
        for d in ws_c ws_rust third-party/v; do : > "$d/.colcon_workspace"; done
        : > ws_c/src/p/CMakeLists.txt
        : > ws_rust/src/r/Cargo.toml
        : > third-party/v/src/p/CMakeLists.txt
        git add ws_c ws_rust third-party
    ) >/dev/null 2>&1 || { rm -rf "$t"; echo "check-workspace-probes: selftest setup failed" >&2; return 1; }
    got="$(list_roots "$t")" || { rm -rf "$t"; return 1; }
    rm -rf "$t"
    if [ "$got" != "ws_c" ]; then
        echo "check-workspace-probes: selftest FAILED: roots were [${got//$'\n'/ }], want [ws_c]" >&2
        return 1
    fi
    return 0
}

# The selftest builds a repository of its own; clear an inherited git
# environment first (a hook's GIT_DIR would point it at this one).
# shellcheck source=scripts/lib/git-hook-env.sh
source scripts/lib/git-hook-env.sh
nros_clear_inherited_git_env
selftest || exit 1
if [ "${1:-}" = "--selftest" ]; then
    echo "check-workspace-probes: selftest OK"
    exit 0
fi

if [ "$#" -gt 0 ]; then
    roots=("$@")
else
    mapfile -t roots < <(list_roots "$repo_root")
    wait $! || { echo "check-workspace-probes: could not list the workspace roots" >&2; exit 1; }
fi

logs="${NROS_GATE_SCRATCH:-$repo_root/tmp}/workspace-probes"
mkdir -p "$logs"
rm -f "$logs"/*.verdict
# Roots configure independently, so they run side by side: 53 roots took
# 1,687 s one after another on a warm host. How many is the recipe's declared
# weight, `[group('cpu:<n>')]` (issue 2683): the harness reserves exactly that
# many slots, so the number is read from there, never restated.
# NROS_WORKSPACE_PROBE_JOBS overrides it for a run by hand.
if [ -n "${NROS_WORKSPACE_PROBE_JOBS:-}" ]; then
    jobs="$NROS_WORKSPACE_PROBE_JOBS"
elif ! jobs="$(python3 scripts/check/check-gate-lists.py --weight workspace-probes)"; then
    echo "check-workspace-probes: cannot read the recipe's declared weight" >&2
    exit 1
fi
start=$SECONDS

# Issue 3087 -- `nros configure` exits non-zero when it leaves an image
# unconfigured, so a root is configured the way its users reach it, and a root
# that exists to be refused says so here.
#
# An out-of-tree board's example (`<dir>/boards/<pkg>/examples/<ex>`, the
# package holding `nros-board.toml`) finds its board only through
# NROS_EXTRA_BOARD_PATH, as `check-out-of-tree-board-images.sh` and a user do.
# Without it every image is refused ("matches no board"), and before issue 3087
# that refusal exited 0, so these roots' images were never planned at all.
# An in-tree board (`packages/boards/`) is in the catalog already; naming its
# directory again makes every one of its boards ambiguous.
extra_board_path() { # <root> -> the boards/ directory, or nothing
    local root="$1" pkg
    case "$root" in
        packages/boards/*) return 0 ;;
        */boards/*/examples/*) ;;
        *) return 0 ;;
    esac
    pkg="${root%/examples/*}"
    if [ -f "$repo_root/$pkg/nros-board.toml" ]; then
        printf '%s\n' "$repo_root/${pkg%/*}"
    fi
    return 0
}
# A root whose bringup is REFUSED by design, and the row that records that
# refusal. Its probes still run (C1, before any image is planned), so the root
# passes when the configure stops on an unconfigured image, and fails when it
# configures (this entry is then stale) or stops anywhere else.
declare -A EXPECTED_REFUSAL=(
    [packages/testing/nros-tests/fixtures/owned-entry-foreign-launch/ws]="the owned_entry_foreign_launch_refused row: an owned-entry bringup whose launch starts a node from another package"
)
probe_root() {
    local root="$1" log t0=$SECONDS boards rc=0 refused=0
    local -a env_=(NROS_PROBE_FAILURE=refuse)
    log="$logs/$(printf '%s' "$root" | tr '/' '_').log"
    boards="$(extra_board_path "$root")"
    [ -z "$boards" ] || env_+=(NROS_EXTRA_BOARD_PATH="$boards")
    (cd "$root" && env "${env_[@]}" "$cli" configure) > "$log" 2>&1 || rc=$?
    if [ -n "${EXPECTED_REFUSAL[$root]+set}" ]; then
        nros_grep_q -F 'image(s) not configured' "$log" || refused=$?
        if [ "$rc" -ne 0 ] && [ "$refused" -eq 0 ]; then
            echo "ok $(( SECONDS - t0 )) $root" > "$log.verdict"
            return
        fi
        echo "expected a refused image (${EXPECTED_REFUSAL[$root]}), got rc=$rc" >> "$log"
        rc=1
    fi
    if [ "$rc" -eq 0 ]; then
        echo "ok $(( SECONDS - t0 )) $root" > "$log.verdict"
    else
        echo "FAILED $(( SECONDS - t0 )) $root" > "$log.verdict"
    fi
}

# A slot frees when one of these probes finishes (`nros_wait_any` over their
# pids, #6542), never on a bare `wait -n`, which also returns for a child
# nothing here started. Each probe reports through its `.verdict` file.
pids=()
for root in "${roots[@]}"; do
    probe_root "$root" &
    pids+=("$!")
    if [ "${#pids[@]}" -ge "$jobs" ] && nros_wait_any "${pids[@]}"; then
        for k in "${!pids[@]}"; do
            [ "${pids[$k]}" = "$NROS_WAIT_PID" ] && unset 'pids[k]'
        done
        pids=("${pids[@]}")
    fi
done
wait || true

failed=()
for root in "${roots[@]}"; do
    log="$logs/$(printf '%s' "$root" | tr '/' '_').log"
    if ! read -r verdict secs _ < "$log.verdict" 2>/dev/null; then
        verdict=FAILED secs=?
        echo "(no verdict recorded)" >> "$log"
    fi
    if [ "$verdict" = ok ]; then
        echo "  ok     ${secs}s  $root"
    else
        echo "  FAILED ${secs}s  $root" >&2
        tail -15 "$log" | sed 's/^/           /' >&2
        failed+=("$root")
    fi
done

echo ""
if [ "${#failed[@]}" -eq 0 ]; then
    echo "check-workspace-probes: ${#roots[@]} workspace(s) configure under refuse ($(( SECONDS - start ))s)"
    exit 0
fi
echo "check-workspace-probes: ${#failed[@]} of ${#roots[@]} workspace(s) refused a failed metadata probe:" >&2
printf '  %s\n' "${failed[@]}" >&2
echo "" >&2
echo "  The host probe compiles each C/C++ component to read what it declares." >&2
echo "  A component that only builds for its board (RTOS headers, devicetree," >&2
echo "  board registers) keeps that code in a source its CMakeLists.txt adds only" >&2
echo "  for that board, and gives the probe a host one. Logs: $logs" >&2
exit 1
