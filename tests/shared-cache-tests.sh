#!/usr/bin/env bash
# #5202 — the shared compiler cache's negative controls, with no NAS: a local
# directory stands in for the remote and a stub stands in for sccache.
#   * unconfigured is `off` and exits 0;
#   * push then pull moves entries both ways, and never overwrites an existing
#     entry (`--ignore-existing`);
#   * pull stops and restarts the server when no compiler runs;
#   * an unreachable remote is ONE warning line and exit 0: never a failed
#     build.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
mkdir -p "$t/cfg/nano-ros" "$t/a" "$t/b" "$t/remote"
cat >"$t/sccache" <<STUB
#!/usr/bin/env bash
echo "\$*" >>"$t/calls"
STUB
chmod +x "$t/sccache"
# Every agent session on a host shares one uid, so a real `pgrep` sees their
# compilers. A stub on PATH answers "idle" or "busy" for the restart checks.
mkdir -p "$t/idle" "$t/busy"
printf '#!/bin/sh\nexit 1\n' >"$t/idle/pgrep"; printf '#!/bin/sh\nexit 0\n' >"$t/busy/pgrep"
chmod +x "$t/idle/pgrep" "$t/busy/pgrep"
fail=0
# File contents read with `$(<f)` and matched with `[[ ]]`: no grep, so a tool
# that failed to start can never read as "not found" (issue 0726).
has() { [[ $'\n'"$(<"$1")"$'\n' == *"$2"* ]]; }
check() { if eval "$2"; then echo "  ok   $1"; else echo "  FAIL $1"; fail=1; fi; }
sc() {  # <cache dir> <verb> [idle|busy]
    PATH="$t/${3:-idle}:$PATH" XDG_CONFIG_HOME="$t/cfg" SCCACHE_DIR="$1" \
        NROS_SCCACHE_REAL="$t/sccache" \
        bash "$here/scripts/build/shared-cache.sh" "$2" 2>"$t/err"
}

sc "$t/a" push; rc=$?
check "unconfigured is off and exits 0" '[ $rc -eq 0 ] && has "$t/err" off'

echo "NROS_SHARED_CACHE_REMOTE=$t/remote" >"$t/cfg/nano-ros/shared-cache.env"
mkdir -p "$t/a/0/1"; echo host-a >"$t/a/0/1/entry"; echo kept >"$t/b/keep"
sc "$t/a" push
check "push copies host A's entries to the remote" '[ "$(cat "$t/remote/0/1/entry")" = host-a ]'
echo different >"$t/b/keep.new"; mkdir -p "$t/b/0/1"; echo host-b >"$t/b/0/1/entry"
: >"$t/calls"
sc "$t/b" pull
check "pull never overwrites an entry the host has" '[ "$(cat "$t/b/0/1/entry")" = host-b ]'
check "pull keeps the host's own entries" '[ -f "$t/b/keep" ]'
sc "$t/a" pull; echo extra >"$t/remote/extra"; sc "$t/a" pull
check "pull brings new remote entries" '[ -f "$t/a/extra" ]'
check "pull stops then restarts the server when idle" 'has "$t/calls" $'"'"'\n--stop-server\n'"'"' && has "$t/calls" $'"'"'\n--start-server\n'"'"''
: >"$t/calls"; sc "$t/a" pull busy
check "pull leaves the server alone while a compiler runs" '! has "$t/calls" -server'

echo "NROS_SHARED_CACHE_REMOTE=nobody@unreachable.invalid:/x" >"$t/cfg/nano-ros/shared-cache.env"
echo "NROS_SHARED_CACHE_TIMEOUT=30" >>"$t/cfg/nano-ros/shared-cache.env"
s0=$(date +%s); sc "$t/a" push; rc=$?; dt=$(( $(date +%s) - s0 ))
check "an unreachable remote warns and exits 0" '[ $rc -eq 0 ] && has "$t/err" FAILED'
check "and is bounded (${dt}s <= 40s)" '[ $dt -le 40 ]'
[ "$fail" -eq 0 ] && echo "shared-cache tests: OK" || { echo "shared-cache tests: FAILED" >&2; exit 1; }
