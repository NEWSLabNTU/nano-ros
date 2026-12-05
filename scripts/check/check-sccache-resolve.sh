#!/usr/bin/env bash
# check-sccache-resolve.sh — issue 3133.
#
# A full `just ci gate` ran to the end with no sccache: the justfile asked
# `command -v sccache`, and only activate.sh puts the store's pinned copy on
# PATH, so a shell that never sourced it compiled everything uncached and
# nothing said so. The answer is now `nros_sdk_tool_bin_or_path`
# (scripts/lib/sdk-pin.sh), read by RUSTC_WRAPPER and the C/C++ launchers
# alike. This is its negative control, over a fake store, index and PATH:
#
#   pinned store copy, nothing on PATH        -> the store copy (the 3133 shape)
#   pinned store copy AND a host install      -> the store copy
#   no store copy, a host install on PATH     -> the host install (ci-base)
#   a stranded store copy on PATH, no pin     -> nothing, named on stderr
#   stranded copy ahead of a host install     -> the host install
#   nothing anywhere                          -> nothing, status 1
#
# then the same first shape end to end: `just --evaluate NROS_SCCACHE_REAL`
# with a PATH holding no sccache must name the pinned store copy.
#
# Usage: check-sccache-resolve.sh   (self-test; buildless, about a second)
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
# shellcheck source=scripts/lib/sdk-pin.sh
. "$ROOT/scripts/lib/sdk-pin.sh"

# The whole check IS its negative control: there is no live half to run
# without it, so `self_test` runs on every invocation.
self_test() {
    local fail
    t="$(mktemp -d "${TMPDIR:-/tmp}/check-sccache-resolve.XXXXXX")"
    trap 'rm -rf "$t"' EXIT
    fail=0

    stub() {  # stub <path>: an executable that is not a real sccache
        mkdir -p "$(dirname "$1")"
        printf '#!/bin/sh\nexit 0\n' >"$1"
        chmod +x "$1"
    }

    printf '[tool.sccache]\nversion = "9.9.9-nros1"\nneed = "opt-in"\n' >"$t/index.toml"
    pinned="$t/home/sdk/sccache/9.9.9-nros1/bin/sccache"
    stranded="$t/home/sdk/sccache/0.8.2-nros1/bin/sccache"
    host="$t/usr/bin/sccache"
    stub "$stranded"
    stub "$host"
    # The helper's own tools, and nothing else: a PATH dir with no sccache in it,
    # so a host's real sccache in /usr/bin cannot answer for a case.
    mkdir -p "$t/tools"
    for tool in awk readlink dirname; do
        ln -s "$(command -v "$tool")" "$t/tools/$tool"
    done

    expect() {  # expect <want-output> <what> <PATH> <pinned-present:0|1>
        local out rc=0 err
        if [ "$4" = 1 ]; then stub "$pinned"; else rm -f "$pinned"; fi
        out="$(NROS_HOME="$t/home" PATH="$3" nros_sdk_tool_bin_or_path sccache sccache "$t/index.toml" 2>"$t/err")" || rc=$?
        err="$(cat "$t/err")"
        if [ "$out" = "$1" ] && { [ -n "$1" ] || [ "$rc" -ne 0 ]; }; then
            echo "  ok: $2"
        else
            echo "  FAIL: $2 -> got '${out}' rc=$rc, want '$1'" >&2
            fail=1
        fi
        case "$2" in
            *stranded*)
                case "$err" in
                    *"nros setup --tool sccache"*) echo "  ok: $2 (the skipped copy is named)" ;;
                    *) echo "  FAIL: $2 -> the skipped stranded copy was not named on stderr" >&2; fail=1 ;;
                esac ;;
        esac
    }

    expect "$pinned" "pinned store copy, nothing on PATH" "$t/tools" 1
    expect "$pinned" "pinned store copy wins over a host install" "$t/tools:$t/usr/bin" 1
    expect "$host" "no store copy: the host install on PATH" "$t/tools:$t/usr/bin" 0
    expect "" "a stranded store copy on PATH is never used" "$t/tools:$(dirname "$stranded")" 0
    expect "$host" "a stranded copy ahead of a host install: the host install" "$t/tools:$(dirname "$stranded"):$t/usr/bin" 0
    expect "" "nothing anywhere" "$t/tools" 0

    # End to end: the justfile's own variable, from a shell that never sourced
    # activate.sh (PATH holds no sccache), against the REAL index's pin.
    pin="$(nros_sdk_pinned_version sccache)" || { echo "  FAIL: no [tool.sccache] pin in the index" >&2; exit 1; }
    stub "$t/e2e/sdk/sccache/$pin/bin/sccache"
    just_bin="$(command -v just)" || { echo "  FAIL: just not on PATH" >&2; exit 1; }
    got="$(cd "$ROOT" && NROS_HOME="$t/e2e" PATH="$(dirname "$just_bin"):$t/tools:/bin:/usr/bin" \
        "$just_bin" --evaluate NROS_SCCACHE_REAL 2>/dev/null)" || true
    if [ "$got" = "$t/e2e/sdk/sccache/$pin/bin/sccache" ]; then
        echo "  ok: justfile NROS_SCCACHE_REAL names the pinned store copy without activate.sh"
    else
        echo "  FAIL: justfile NROS_SCCACHE_REAL = '$got', want the pinned store copy" >&2
        fail=1
    fi

    [ "$fail" -eq 0 ] && echo "sccache-resolve: self-test OK"
    return "$fail"
}

self_test
exit $?
