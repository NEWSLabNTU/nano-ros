#!/usr/bin/env bash
# #5202 — the shared compiler cache's negative controls, with no NAS: a local
# directory stands in for the remote and a stub stands in for sccache.
#   * unconfigured is `off` and exits 0;
#   * push then pull moves entries both ways, and never overwrites an existing
#     entry (`--ignore-existing`);
#   * push sends only entries written since the last successful sync, and a
#     failed push leaves its entries "new" for the next one;
#   * pull fetches only what a manifest names and the host lacks, falls back
#     to the whole tree when the remote has no manifest, and `seed` starts one;
#   * pull stops and restarts the server when no compiler runs;
#   * an unreachable remote is ONE warning line and exit 0: never a failed
#     build.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
mkdir -p "$t/cfg/nano-ros" "$t/a" "$t/b" "$t/c" "$t/d" "$t/remote"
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
sc "$t/a" pull
check "a push uploads a manifest of what it sent" 'compgen -G "$t/remote/.nros-manifests/*.list" >/dev/null && has "$(ls "$t"/remote/.nros-manifests/*.list | head -1)" "0/1/entry"'
# Another host's push: an entry plus its manifest.
echo extra >"$t/remote/extra"; printf 'extra\n' >"$t/remote/.nros-manifests/other-host.list"
echo stray >"$t/remote/stray"
sc "$t/a" pull
check "pull brings an entry another host's manifest names" '[ -f "$t/a/extra" ]'
check "pull fetches only manifest-listed entries, not the whole tree (#5202)" '[ ! -e "$t/a/stray" ]'
check "the manifests are never mixed into the cache's entries" '[ ! -e "$t/a/.nros-manifests" ]'
printf 'gone\n' >"$t/remote/.nros-manifests/gone.list"
sc "$t/a" pull; rc=$?
check "a listed name the remote lacks is skipped, not a failed pull" '[ $rc -eq 0 ] && ! has "$t/err" FAILED'
# A remote with no manifests yet: the whole-tree pull, then `seed` starts them.
mkdir -p "$t/legacy/9"; echo old >"$t/legacy/9/e"
echo "NROS_SHARED_CACHE_REMOTE=$t/legacy" >"$t/cfg/nano-ros/shared-cache.env"
sc "$t/c" pull
check "with no manifests, pull falls back to the whole tree" '[ -f "$t/c/9/e" ] && has "$t/err" "no manifests"'
sc "$t/c" seed
check "seed uploads a manifest of every local entry" 'has "$(ls "$t"/legacy/.nros-manifests/seed-*.list | head -1)" "9/e"'
sc "$t/d" pull
check "after seed, a new host pulls through the manifest" '[ -f "$t/d/9/e" ] && ! has "$t/err" "no manifests"'
echo "NROS_SHARED_CACHE_REMOTE=$t/remote" >"$t/cfg/nano-ros/shared-cache.env"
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
# A runner's key comes in its environment (#5202): written to a 0600 file
# for the run, used with the NAS's known host key only, and never taken on
# trust without one. A stub `ssh` records what it was handed.
mkdir -p "$t/sshstub"
cat >"$t/sshstub/ssh" <<STUB
#!/usr/bin/env bash
printf '%s\n' "\$*" >"$t/ssh-args"
for a in "\$@"; do
    case "\$prev" in -i) stat -c '%a' "\$a" >"$t/ssh-keymode"; cat "\$a" >"$t/ssh-key"; printf '%s' "\$a" >"$t/ssh-keypath" ;; esac
    prev="\$a"
done
exit 255
STUB
chmod +x "$t/sshstub/ssh"
scr() {  # runner-style: config from the environment, no config file
    env -u SCCACHE_DIR PATH="$t/sshstub:$t/idle:$PATH" XDG_CONFIG_HOME="$t/nocfg" \
        NROS_SHARED_CACHE_REMOTE="runner@nas.invalid:/x" NROS_SHARED_CACHE_DIR="$t/r" \
        NROS_SHARED_CACHE_PORT=4321 NROS_SCCACHE_REAL="$t/sccache" NROS_SHARED_CACHE_TIMEOUT=20 \
        "$@" bash "$here/scripts/build/shared-cache.sh" push 2>"$t/err"
}
mkdir -p "$t/r/5"; echo e >"$t/r/5/e"
key_b64="$(printf 'PRIVATE KEY BYTES\n' | base64 -w0)"
kh_b64="$(printf 'nas.invalid ssh-ed25519 AAAA\n' | base64 -w0)"
rm -f "$t/ssh-args"; scr NROS_SHARED_CACHE_SSH_KEY="$key_b64"
check "a runner key without the NAS's host key is off, never trust-on-first-use" 'has "$t/err" "never taken on trust" && [ ! -e "$t/ssh-args" ]'
scr NROS_SHARED_CACHE_SSH_KEY="not base64!" NROS_SHARED_CACHE_KNOWN_HOSTS="$kh_b64"
check "a key that is not base64 is off, with one line" 'has "$t/err" "not base64"'
rm -f "$t/ssh-args"; scr NROS_SHARED_CACHE_SSH_KEY="$key_b64" NROS_SHARED_CACHE_KNOWN_HOSTS="$kh_b64"; rc=$?
check "a runner's key is used, with strict host-key checking" '[ $rc -eq 0 ] && has "$t/ssh-args" "-o IdentitiesOnly=yes" && has "$t/ssh-args" "StrictHostKeyChecking=yes"'
check "the key reaches ssh as a 0600 file with its bytes" '[ "$(cat "$t/ssh-keymode")" = 600 ] && has "$t/ssh-key" "PRIVATE KEY BYTES"'
check "the key file is removed after the run" '[ -s "$t/ssh-keypath" ] && [ ! -e "$(cat "$t/ssh-keypath")" ]'

[ "$fail" -eq 0 ] && echo "shared-cache tests: OK" || { echo "shared-cache tests: FAILED" >&2; exit 1; }
