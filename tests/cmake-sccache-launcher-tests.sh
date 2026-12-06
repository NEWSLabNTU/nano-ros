#!/usr/bin/env bash
# #5203 / issue 3133 -- the C/C++ compiler launcher follows the ONE resolved
# sccache (`nros_sdk_tool_bin_or_path sccache`, or the justfile's
# NROS_SCCACHE_REAL): the pinned store copy first, else a host install on
# PATH, never a store copy off the pin (one hung every compile on 241). And
# the launcher, scripts/bin/sccache-no-jobserver, runs that same binary.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$here/scripts/lib/sdk-pin.sh"
pin="$(nros_sdk_pinned_version sccache)" || { echo "FAIL: no sccache pin in nros-sdk-index.toml"; exit 1; }
t="$(mktemp -d)"
trap 'rm -rf "$t"' EXIT
fail=0
ok()  { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; fail=1; }
# A stub sccache that names itself, so a run shows WHICH copy the launcher ran.
stub() { mkdir -p "$1"; printf '#!/bin/sh\necho "ran %s $*"\n' "$1" > "$1/sccache"; chmod +x "$1/sccache"; }
# PATH holds only the stub dirs plus what the scripts themselves need.
base=""
for tool in readlink dirname awk sed grep find basename tr cat env bash sh; do
    base="$base:$(dirname "$(command -v "$tool")")"
done
base="${base#:}"
# run <script> <path-dirs|-> [NROS_SCCACHE_REAL value|unset] -- args...; prints "out|err"
run() {
    local script="$1" p="$base" real="$3"; shift 3
    [ "${1:-}" = -- ] && shift
    local dirs="${p}"
    local envs=(env -i HOME="$t/home" NROS_HOME="$t/store")
    [ "$real" = unset ] || envs+=(NROS_SCCACHE_REAL="$real")
    local out err
    out="$("${envs[@]}" PATH="$PATHDIRS$dirs" bash -c '"$@"' _ "$script" "$@" 2>"$t/err")"
    err="$(cat "$t/err")"
    printf '%s|%s' "$out" "$err"
}
launcher_sh="$here/scripts/build/cmake-sccache-launcher.sh"
wrapper="$here/scripts/bin/sccache-no-jobserver"
want_launcher="$(cd "$here/scripts/bin" && pwd -P)/sccache-no-jobserver"
pinned="$t/store/sdk/sccache/$pin/bin"
stranded="$t/store/sdk/sccache/0.8.2-nros1/bin"
host="$t/host"
stub "$pinned"; stub "$stranded"; stub "$host"

# 1. The pinned store copy is preferred, even when it is not on PATH and a
#    host install is.
PATHDIRS="$host:"
r="$(run "$launcher_sh" - unset)"
[ "$(readlink -f "${r%%|*}")" = "$want_launcher" ] && ok "the pinned store copy gets the launcher" || bad "pinned: '$r'"
r="$(run "$wrapper" - unset -- cc -c x.c)"
[[ "${r%%|*}" == "ran $pinned cc -c x.c" ]] && ok "the launcher runs the pinned copy, not the host install ahead of it" || bad "wrapper pinned: '$r'"

# 2. No pinned copy: a stranded store copy on PATH is skipped, the host
#    install after it is used.
rm -rf "$pinned"
PATHDIRS="$stranded:$host:"
r="$(run "$launcher_sh" - unset)"
[ -n "${r%%|*}" ] && [[ "${r#*|}" == *"store copy off this checkout's pin"* ]] \
    && ok "a stranded store copy is skipped (and named); the host install still gets the launcher" || bad "stranded+host: '$r'"
r="$(run "$wrapper" - unset -- cc)"
[[ "${r%%|*}" == "ran $host cc" ]] && ok "the launcher runs the host install, never the stranded copy ahead of it" || bad "wrapper stranded+host: '$r'"

# 3. Only a stranded store copy: no launcher at all.
PATHDIRS="$stranded:"
r="$(run "$launcher_sh" - unset)"
[ -z "${r%%|*}" ] && ok "only a stranded store copy: no launcher" || bad "stranded only: '$r'"
r="$(run "$wrapper" - unset -- cc)"
[ -z "${r%%|*}" ] && [[ "${r#*|}" == *"nros setup --tool sccache"* ]] \
    && ok "the launcher refuses to run the stranded copy, and names the fix" || bad "wrapper stranded only: '$r'"

# 4. No sccache anywhere: no launcher, no message.
PATHDIRS=""
r="$(run "$launcher_sh" - unset)"
[ "$r" = "|" ] && ok "no sccache: no launcher, no message" || bad "none: '$r'"

# 5. Under just: NROS_SCCACHE_REAL decides, and set-but-empty means uncached.
PATHDIRS="$host:"
r="$(run "$launcher_sh" - "")"
[ -z "${r%%|*}" ] && ok "NROS_SCCACHE_REAL set and empty: no launcher, even with sccache on PATH" || bad "empty real: '$r'"
r="$(run "$launcher_sh" - "$host/sccache")"
[ -n "${r%%|*}" ] && ok "NROS_SCCACHE_REAL set: the launcher" || bad "set real: '$r'"
PATHDIRS=""
r="$(run "$wrapper" - "$host/sccache" -- cc)"
[[ "${r%%|*}" == "ran $host cc" ]] && ok "the launcher runs NROS_SCCACHE_REAL, off PATH" || bad "wrapper real: '$r'"

[ "$fail" -eq 0 ] && echo "cmake-sccache-launcher tests: OK" || { echo "cmake-sccache-launcher tests: FAILED" >&2; exit 1; }
