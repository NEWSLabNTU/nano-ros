#!/usr/bin/env bash
# #5202 — the shared compiler cache's negative controls, with no NAS: a local
# directory stands in for the remote and a stub stands in for sccache.
#   * unconfigured is `off` and exits 0;
#   * push then pull moves entries both ways, and never overwrites an existing
#     entry (`--ignore-existing`);
#   * push sends only entries written since the last successful sync, and a
#     failed push leaves its entries "new" for the next one;
#   * pull stops and restarts the server when no compiler runs;
#   * an unreachable remote is ONE warning line and exit 0: never a failed
#     build.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
mkdir -p "$t/cfg/nano-ros" "$t/a" "$t/b" "$t/remote"
cat >"$t/sccache" <<STUB
#!/usr/bin/env bash
echo "\$*\${SCCACHE_DIR:+ dir=\$SCCACHE_DIR}\${SCCACHE_SERVER_PORT:+ port=\$SCCACHE_SERVER_PORT}" >>"$t/calls"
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
    env -u SCCACHE_DIR PATH="$t/${3:-idle}:$PATH" XDG_CONFIG_HOME="$t/cfg" \
        NROS_SHARED_CACHE_DIR="$1" NROS_SHARED_CACHE_PORT=4321 NROS_SCCACHE_REAL="$t/sccache" \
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
check "pull stops then restarts nano-ros's own server (its port, the dedicated dir) when idle" 'has "$t/calls" "--stop-server dir=$t/a port=4321" && has "$t/calls" "--start-server dir=$t/a port=4321"'
: >"$t/calls"; sc "$t/a" pull busy
check "pull leaves the server alone while a compiler runs" '! has "$t/calls" -server'

# Only what is new since the last sync goes up. `a` has pulled, so it has a
# marker; an entry older than it stays home, a newer one is sent.
mkdir -p "$t/remote2"
echo "NROS_SHARED_CACHE_REMOTE=$t/remote2" >"$t/cfg/nano-ros/shared-cache.env"
mkdir -p "$t/a/2"; echo old >"$t/a/2/old"; touch -d '2000-01-01' "$t/a/2/old"
echo new >"$t/a/2/new"
sc "$t/a" push
check "push sends an entry written since the last sync" '[ -f "$t/remote2/2/new" ]'
check "push skips an entry older than the last sync" '[ ! -e "$t/remote2/2/old" ]'
check "push never sends its own marker" '[ ! -e "$t/remote2/.nros-shared-cache-synced" ]'
sc "$t/a" push
check "a second push has nothing new" 'has "$t/err" "nothing new"'
echo later >"$t/a/2/later"

echo "NROS_SHARED_CACHE_REMOTE=nobody@unreachable.invalid:/x" >"$t/cfg/nano-ros/shared-cache.env"
echo "NROS_SHARED_CACHE_TIMEOUT=30" >>"$t/cfg/nano-ros/shared-cache.env"
s0=$(date +%s); sc "$t/a" push; rc=$?; dt=$(( $(date +%s) - s0 ))
check "an unreachable remote warns and exits 0" '[ $rc -eq 0 ] && has "$t/err" FAILED'
check "and is bounded (${dt}s <= 40s)" '[ $dt -le 40 ]'
: >"$t/calls"; sc "$t/a" pull
check "a FAILED pull still starts the server on the dedicated dir (241's acceptance run)" 'has "$t/err" FAILED && has "$t/calls" "--start-server dir=$t/a port=4321"'
echo "NROS_SHARED_CACHE_REMOTE=$t/remote2" >"$t/cfg/nano-ros/shared-cache.env"
sc "$t/a" push
check "a failed push's entries go up with the next push" '[ -f "$t/remote2/2/later" ]'
# #5203: a runner's key that cannot be read is a warning and exit 0, never a
# failed build, and nothing is synced without it.
mkdir -p "$t/remote3"; echo key-test >"$t/a/2/keyed"
echo "NROS_SHARED_CACHE_REMOTE=$t/remote3" >"$t/cfg/nano-ros/shared-cache.env"
NROS_SHARED_CACHE_KEY="$t/no-such-key" sc "$t/a" push; rc=$?
check "an unreadable runner key warns and exits 0" '[ $rc -eq 0 ] && has "$t/err" "cannot read the cache key"'
check "and syncs nothing" '[ -z "$(ls -A "$t/remote3")" ]'
# #5203: a pull-only host never pushes, and says so.
mkdir -p "$t/remote4"; echo "NROS_SHARED_CACHE_REMOTE=$t/remote4" >"$t/cfg/nano-ros/shared-cache.env"
echo po >"$t/a/2/pullonly"
NROS_SHARED_CACHE_PULL_ONLY=1 sc "$t/a" push; rc=$?
check "a pull-only host never pushes, and exits 0" '[ $rc -eq 0 ] && has "$t/err" "pull-only" && [ -z "$(ls -A "$t/remote4")" ]'
[ "$fail" -eq 0 ] && echo "shared-cache tests: OK" || { echo "shared-cache tests: FAILED" >&2; exit 1; }
