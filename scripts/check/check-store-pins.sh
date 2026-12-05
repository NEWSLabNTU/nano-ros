#!/usr/bin/env bash
# check-store-pins.sh — issue 3123.
#
# A host whose SDK store holds a tool but not the version this checkout pins
# used to gate anyway. `activate.sh` correctly leaves the stale copy off PATH
# (issue 1563) and says so ONCE on stderr, which every gate runner sends to
# /dev/null; nothing later asked again. So when the sccache and xrce-agent pins
# moved on 2026-12-04, three gate hosts gated for a day with no compile cache
# and a non-pinned agent, and no gate log said so.
#
# This is the report that lands in the gate log instead. Per index row:
#
#   need = "required"  stranded  -> REFUSED: the lane's verdict would be about
#                                   a different toolchain. Exit 1.
#   need = "opt-in"    stranded  -> WARNING, named with its `nros setup` line.
#                                   The lane is still correct, only slower or
#                                   narrower, so it goes on. Exit 0.
#   everything pinned            -> one OK line.
#
# "Stranded" is `nros_sdk_pin_stranded` (scripts/lib/sdk-pin.sh), the predicate
# activate.sh and activate.fish use for their notice, so the three cannot
# disagree. A tool never provisioned at all is not stranded; a lane that needs
# it says so itself (issue 1513's preflight, or the tool's own resolver).
#
# Usage:
#   check-store-pins.sh            self-test (negative control), then this host
#   check-store-pins.sh --live     this host only (the `ci gate` preflight)
#   check-store-pins.sh --self-test
#
# Env: NROS_HOME (the store root, scripts/lib/store-root.sh), NROS_SDK_INDEX
# (default: this checkout's nros-sdk-index.toml).
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=scripts/lib/sdk-pin.sh
. "$ROOT/scripts/lib/sdk-pin.sh"
# shellcheck source=scripts/lib/store-root.sh
. "$ROOT/scripts/lib/store-root.sh"
# shellcheck source=scripts/lib/grep-q.sh
. "$ROOT/scripts/lib/grep-q.sh"

# report <sdk-store> <index> — prints the report; status 1 iff a required pin
# is stranded.
report() {
    local store="$1" index="$2" tool pin need present
    local -a refused=() warned=() tools=()
    # Issue 2424 — read the index rows first and check the reader's status: a
    # failed awk must not read as "no tool is stranded".
    mapfile -t tools < <(awk '/^\[tool\.[A-Za-z0-9_.-]+\]$/ {
                    t = $0; sub(/^\[tool\./, "", t); sub(/\]$/, "", t)
                    if (t !~ /\./) print t
                }' "$index")
    wait $! || { echo "store-pins: cannot read the tool rows of $index" >&2; return 2; }
    for tool in "${tools[@]}"; do
        [ -n "$tool" ] || continue
        present="$(nros_sdk_pin_stranded "$tool" "$store" "$index")" || continue
        pin="$(nros_sdk_pinned_version "$tool" "$index")"
        need="$(nros_sdk_tool_need "$tool" "$index" || echo opt-in)"
        local line
        line="$(printf '%-16s pin %s absent (present: %s) -> nros setup --tool %s' \
            "$tool:" "$pin" "${present% }" "$tool")"
        if [ "$need" = "required" ]; then
            refused+=("$line")
        else
            warned+=("$line")
        fi
    done
    if [ "${#warned[@]}" -gt 0 ]; then
        echo "store-pins: WARNING — ${#warned[@]} opt-in tool(s) are in the store ($store) but not at this checkout's pin, so they are OFF PATH for this run:"
        printf '    %s\n' "${warned[@]}"
        echo "    The run goes on without them (sccache absent = every compile uncached; issue 3123)."
    fi
    if [ "${#refused[@]}" -gt 0 ]; then
        echo "store-pins: REFUSED — ${#refused[@]} required tool(s) are in the store ($store) but not at this checkout's pin:"
        printf '    %s\n' "${refused[@]}"
        echo "    A verdict from this host would be about a different toolchain. Provision the pins, then re-run."
        return 1
    fi
    if [ "${#warned[@]}" -eq 0 ]; then
        echo "store-pins: OK (no store tool is stranded off its pin)."
    fi
    return 0
}

# The negative control: a fake store and a fake index, one row per outcome.
self_test() {
    local tmp
    tmp="$(mktemp -d)" || return 1
    # shellcheck disable=SC2064
    trap "rm -rf '$tmp'" RETURN
    local store="$tmp/sdk" index="$tmp/index.toml" out rc fail=0
    mkdir -p "$store/req-ok/1.0" "$store/req-old/1.0" "$store/opt-old/2.0" \
             "$store/opt-ok/3.0" "$store/cmake-pkg/4.0/lib"
    # never-provisioned has no store dir at all; cmake-pkg has no bin/ (it is
    # present at its pin, so it is never reported — the corrosion shape).
    cat >"$index" <<'TOML'
[tool.req-ok]
version = "1.0"
need = "required"

[tool.req-old]
version = "1.1"
need = "required"
smoke = [
    { run = "bin/x --version", expect = "1.1" },
]

[tool.req-old.source]
version = "9.9"

[tool.opt-old]
version = "2.1"
need = "opt-in"

[tool.opt-ok]
version = "3.0"
need = "opt-in"

[tool.never-provisioned]
version = "5.0"
need = "required"

[tool.cmake-pkg]
version = "4.0"
need = "required"
TOML
    check() { # <name> <want-rc> <grep-must> <grep-must-not>
        if [ "$rc" != "$2" ]; then
            echo "  FAIL $1: exit $rc, want $2" >&2; fail=1
        fi
        if [ -n "$3" ] && ! nros_grep_q -E -- "$3" <<<"$out"; then
            echo "  FAIL $1: output lacks /$3/" >&2; fail=1
        fi
        if [ -n "$4" ] && nros_grep_q -E -- "$4" <<<"$out"; then
            echo "  FAIL $1: output has /$4/" >&2; fail=1
        fi
    }
    # 1. a required pin stranded: refused, named, with what is there instead.
    rc=0; out="$(report "$store" "$index")" || rc=$?
    check "required stranded" 1 'REFUSED.*1 required' ''
    check "names it" 1 'req-old: +pin 1.1 absent \(present: 1\.0\) -> nros setup --tool req-old' ''
    check "opt-in warned" 1 'WARNING.*1 opt-in' ''
    check "opt-in named" 1 'opt-old: +pin 2.1 absent \(present: 2\.0\)' ''
    check "pinned rows silent" 1 '' 'req-ok|opt-ok|cmake-pkg|never-provisioned'
    check "section bound" 1 '' '9\.9'
    # 2. the required pin provisioned: the opt-in one still warns, exit 0.
    mkdir -p "$store/req-old/1.1"
    rc=0; out="$(report "$store" "$index")" || rc=$?
    check "opt-in only" 0 'opt-old: +pin 2.1 absent' 'REFUSED'
    # 3. everything provisioned: one OK line.
    mkdir -p "$store/opt-old/2.1"
    rc=0; out="$(report "$store" "$index")" || rc=$?
    check "all pinned" 0 '^store-pins: OK' 'WARNING|REFUSED'
    # 4. the predicate itself, as activate.sh asks it.
    rm -rf "$store/opt-old/2.1"
    rc=0; out="$(nros_sdk_pin_stranded opt-old "$store" "$index")" || rc=$?
    check "predicate stranded" 0 '^2\.0 ?$' ''
    rc=0; out="$(nros_sdk_pin_stranded opt-ok "$store" "$index")" || rc=$?
    check "predicate pinned" 1 '' '.'
    rc=0; out="$(nros_sdk_pin_stranded never-provisioned "$store" "$index")" || rc=$?
    check "predicate unprovisioned" 1 '' '.'
    if [ "$fail" -ne 0 ]; then
        echo "check-store-pins: SELF-TEST FAILED (above)" >&2
        return 1
    fi
    echo "check-store-pins: self-test OK (a stranded required pin refuses, an opt-in one warns, a pinned store is silent)"
}

live() {
    nros_store_retired || return 1
    report "$(nros_store_root)/sdk" "${NROS_SDK_INDEX:-$ROOT/nros-sdk-index.toml}"
}

case "${1:-}" in
    --self-test) self_test ;;
    --live) live ;;
    "") self_test || exit 1; live ;;
    *) echo "usage: $0 [--live|--self-test]" >&2; exit 2 ;;
esac
