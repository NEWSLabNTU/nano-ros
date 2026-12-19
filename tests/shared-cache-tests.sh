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
#   * pull is bounded: recent manifests, newest first, capped, and a pull out
#     of time keeps what it fetched (PARTIAL); it never hides a failed push's
#     entries from the next push, and a pulled entry is never pushed back;
#   * pull stops and restarts the server when no compiler runs;
#   * an unreachable remote is ONE warning line and exit 0: never a failed
#     build;
#   * only runner jobs and opted-in same-path hosts push data, and only
#     they pull by default (issue 3156);
#   * eviction: a push reports hits (not pulled entries) as a `hit-`
#     manifest, a pull mirrors manifests the evictor removed, `evict` is a dry
#     run by default and refuses --apply off the evictor host, and every
#     compile gets a local cap.
set -uo pipefail
# HERMETIC: nothing the caller exported may reach the script under test. A
# host's own shared-cache settings (175 and 133 set interim
# NROS_SHARED_CACHE_TIMEOUT=1 / _PULL_TIMEOUT=1) made every push in here hit
# its deadline, 16 checks red on a correct tree. So every NROS_SHARED_CACHE_*
# and SCCACHE_* is dropped first; each check sets what it means to test.
for v in $(compgen -e); do
    case "$v" in NROS_SHARED_CACHE_*|SCCACHE_*|NROS_SCCACHE_REAL) unset "$v" ;; esac
done
# The data-pushing checks run as a pushing host; the no-data default is
# checked on its own below.
export NROS_SHARED_CACHE_PUSH=1
unset GITHUB_ACTIONS
if [ "${1:-}" = --env-after-scrub ]; then  # the hermetic check below asks this
    compgen -e | grep -E '^(NROS_SHARED_CACHE_|SCCACHE_|NROS_SCCACHE_REAL$)' || true
    exit 0
fi
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
t="$(mktemp -d)"
# #6452 -- the server TMPDIR falls back past 80 bytes, and a gate's per-test
# TMPDIR is long, so the cases that name `<cache>.server-tmp` use a short root.
sb="$(mktemp -d /tmp/nsc.XXXXXX)"
trap 'rm -rf "$t" "$sb"' EXIT
mkdir -p "$t/cfg/nano-ros" "$t/a" "$t/b" "$t/c" "$t/d" "$t/remote"
cat >"$t/sccache" <<STUB
#!/usr/bin/env bash
echo "\$*\${SCCACHE_DIR:+ dir=\$SCCACHE_DIR}\${SCCACHE_SERVER_PORT:+ port=\$SCCACHE_SERVER_PORT}" >>"$t/calls"
# A server answers --show-stats with the dir it caches in, as sccache does.
# Silent, every pull waited out its 5 x 1 s retry for an answer (~5 s each,
# ~80 s of this gate's ~115 s wall).
case "\$1" in --show-stats) printf 'Cache location                  Local disk: "%s"\n' "\$SCCACHE_DIR" ;; esac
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
touch -d '3 days ago' "$t/remote/extra"  # uploaded long ago (issue 3156)
echo stray >"$t/remote/stray"
sc "$t/a" pull
check "pull brings an entry another host's manifest names" '[ -f "$t/a/extra" ]'
# sccache evicts any old file under SCCACHE_DIR (issue 3156), so the sync's
# own state (manifests, marker, stamps) lives in a sibling dir, never inside.
check "the sync's state is beside the cache dir, nothing of it inside (issue 3156)" \
    '[ -d "$t/a.sync/manifests" ] && [ -z "$(find "$t/a" -name ".nros-shared-cache-*" -o -name "*.list" | head -1)" ]'
# sccache's LRU is by mtime: a pulled entry carrying the NAS's upload time
# would be evicted first at the cap (issue 3156). It lands with the pull time.
check "a pulled entry lands with the pull's time, not the remote's (sccache LRU, issue 3156)" '[ $(( $(date +%s) - $(stat -c %Y "$t/a/extra") )) -lt 600 ]'
check "pull fetches only manifest-listed entries, not the whole tree (#5202)" '[ ! -e "$t/a/stray" ]'
check "the manifests are never mixed into the cache's entries" '[ ! -e "$t/a/.nros-manifests" ]'
printf 'gone\n' >"$t/remote/.nros-manifests/gone.list"
sc "$t/a" pull; rc=$?
check "a listed name the remote lacks is skipped, not a failed pull" '[ $rc -eq 0 ] && ! has "$t/err" FAILED'
# A remote with no manifests yet: the whole-tree pull, then `seed` starts them.
mkdir -p "$t/legacy/9"; echo old >"$t/legacy/9/e"; touch -d '3 days ago' "$t/legacy/9/e"
echo "NROS_SHARED_CACHE_REMOTE=$t/legacy" >"$t/cfg/nano-ros/shared-cache.env"
sc "$t/c" pull
check "with no manifests, pull falls back to the whole tree" '[ -f "$t/c/9/e" ] && has "$t/err" "no manifests"'
check "the whole-tree pull also gives entries the pull's time" '[ $(( $(date +%s) - $(stat -c %Y "$t/c/9/e") )) -lt 600 ]'
sc "$t/c" seed
check "seed uploads a manifest of every local entry" 'has "$(ls "$t"/legacy/.nros-manifests/seed-*.list | head -1)" "9/e"'
sc "$t/d" pull
check "after seed, a new host pulls through the manifest" '[ -f "$t/d/9/e" ] && ! has "$t/err" "no manifests"'
echo "NROS_SHARED_CACHE_REMOTE=$t/remote" >"$t/cfg/nano-ros/shared-cache.env"
check "pull stops then restarts nano-ros's own server (its port, the dedicated dir) when idle" 'has "$t/calls" "--stop-server dir=$t/a port=4321" && has "$t/calls" "--start-server dir=$t/a port=4321"'
check "pull confirms the server caches in the dedicated dir" 'has "$t/err" "caches in $t/d"'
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
# The same class as #6383's case below: what is guarded is "bounded by its own
# 30 s timeout, never a hang", and `timeout --kill-after=30` makes the honest
# worst case 60 s before any load. 40 s could go red with the mechanism working.
check "and is bounded by its timeout (${dt}s < 120s; a hang has no bound)" '[ $dt -lt 120 ]'
: >"$t/calls"; sc "$t/a" pull
check "a FAILED pull still starts the server on the dedicated dir (241's acceptance run)" 'has "$t/err" FAILED && has "$t/calls" "--start-server dir=$t/a port=4321"'
echo "NROS_SHARED_CACHE_REMOTE=$t/remote2" >"$t/cfg/nano-ros/shared-cache.env"
# A pull that succeeds in between must not hide them: the pull used to move
# the push marker past every entry older than itself.
sc "$t/a" pull
sc "$t/a" push
check "a failed push's entries go up with the next push, even after a good pull" '[ -f "$t/remote2/2/later" ]'

# The pull is bounded: recent manifests only, newest first, capped, chunked
# under one deadline (2026-12-05: "pull 174511 missing entries ... FAILED
# (rc 124 after 301 s)" on every gate, i.e. five minutes for nothing).
mkdir -p "$t/remote3/.nros-manifests" "$t/remote3/n" "$t/e" "$t/f" "$t/g"
for x in old1 new1 new2 new3; do echo "$x" >"$t/remote3/n/$x"; done
printf 'n/old1\n' >"$t/remote3/.nros-manifests/old.list"
touch -d '30 days ago' "$t/remote3/.nros-manifests/old.list"
printf 'n/new1\n' >"$t/remote3/.nros-manifests/mid.list"
touch -d '2 hours ago' "$t/remote3/.nros-manifests/mid.list"
printf 'n/new2\nn/new3\n' >"$t/remote3/.nros-manifests/latest.list"
echo "NROS_SHARED_CACHE_REMOTE=$t/remote3" >"$t/cfg/nano-ros/shared-cache.env"
sc "$t/e" pull
check "a manifest older than the window is not pulled" '[ ! -e "$t/e/n/old1" ] && [ -f "$t/e/n/new1" ] && [ -f "$t/e/n/new2" ]'
echo "NROS_SHARED_CACHE_PULL_MAX=2" >>"$t/cfg/nano-ros/shared-cache.env"
sc "$t/f" pull
check "the cap takes the newest manifest's entries first" '[ -f "$t/f/n/new2" ] && [ -f "$t/f/n/new3" ] && [ ! -e "$t/f/n/new1" ] && has "$t/err" "fetching the newest 2"'
check "a capped pull is not a failure" '! has "$t/err" FAILED'
sc "$t/f" push
check "a pulled entry is not pushed back" 'has "$t/err" "nothing new"'
# A chunk that runs out of the budget keeps every chunk before it and reads
# PARTIAL. Two runs, because they prove two things and only one is about time:
#
#  1. The COUNT (#6467's class, seen on a 4-core host at load 5). The first
#     chunk is real; the second ends as a chunk cut by its deadline does,
#     `timeout`'s 124. The budget is 600 s so nothing here waits on the clock:
#     with the old 18 s budget, setup past 3 s left under 15 s before chunk 1,
#     and the pull read "PARTIAL: 0 of 3" with nothing fetched, a correct
#     answer to a slow host and a red for this case.
mkdir -p "$t/cut"
cat >"$t/cut/rsync" <<STUB
#!/usr/bin/env bash
case "\$*" in *files-from*)
    if [ -e "$t/cut/once" ]; then exit 124; fi
    : >"$t/cut/once" ;;
esac
exec $(command -v rsync) "\$@"
STUB
chmod +x "$t/cut/rsync"
printf 'NROS_SHARED_CACHE_REMOTE=%s\nNROS_SHARED_CACHE_PULL_CHUNK=1\nNROS_SHARED_CACHE_PULL_TIMEOUT=600\n' "$t/remote3" \
    >"$t/cfg/nano-ros/shared-cache.env"
env -u SCCACHE_DIR PATH="$t/cut:$t/idle:$PATH" XDG_CONFIG_HOME="$t/cfg" \
    NROS_SHARED_CACHE_DIR="$t/g" NROS_SHARED_CACHE_PORT=4321 NROS_SCCACHE_REAL="$t/sccache" \
    bash "$here/scripts/build/shared-cache.sh" pull 2>"$t/err"
check "a pull out of time keeps its finished chunks and reads PARTIAL, not FAILED" 'has "$t/err" "pull PARTIAL: 1 of 3" && [ "$(find "$t/g/n" -type f | wc -l)" -eq 1 ]'
#  2. The TIMEOUT: the pull's own deadline cuts a chunk that really hangs.
#     Every chunk hangs, so this asserts only what the clock can prove.
mkdir -p "$t/slow"
cat >"$t/slow/rsync" <<STUB
#!/usr/bin/env bash
case "\$*" in *files-from*) exec sleep 600 ;; esac
exec $(command -v rsync) "\$@"
STUB
chmod +x "$t/slow/rsync"
printf 'NROS_SHARED_CACHE_REMOTE=%s\nNROS_SHARED_CACHE_PULL_CHUNK=1\nNROS_SHARED_CACHE_PULL_TIMEOUT=18\n' "$t/remote3" \
    >"$t/cfg/nano-ros/shared-cache.env"
s0=$(date +%s)
env -u SCCACHE_DIR PATH="$t/slow:$t/idle:$PATH" XDG_CONFIG_HOME="$t/cfg" \
    NROS_SHARED_CACHE_DIR="$t/g2" NROS_SHARED_CACHE_PORT=4321 NROS_SCCACHE_REAL="$t/sccache" \
    bash "$here/scripts/build/shared-cache.sh" pull 2>"$t/err"
dt=$(( $(date +%s) - s0 ))
# Issue #6383 -- what this guards is "the pull's own timeout cut the hung chunk
# off", not "the host was fast". A 25 s wall budget over the 18 s timeout left
# 7 s of slack, which a host at load 30 ate (26 s, red twice, green solo). The
# hung chunk now hangs 600 s, so the two outcomes are 580 s apart: a pull that
# honours its timeout ends far below 120 s on any host, one that waits out the
# chunk cannot. And the verdict names the timeout it was cut off by.
check "cut off by its own 18 s budget (the PARTIAL line names it)" 'has "$t/err" "in the 18 s budget"'
check "and long before the hung chunk would end (${dt}s < 120s, the chunk hangs 600s)" '[ $dt -lt 120 ]'
# The push is chunked the same way, each chunk with its own manifest, so a
# push cut short keeps what it sent and the next one sends only the rest.
mkdir -p "$t/remote4" "$t/h/p" "$t/stop"
for x in 1 2 3; do echo "$x" >"$t/h/p/$x"; done
cat >"$t/stop/rsync" <<STUB
#!/usr/bin/env bash
case "\$*" in *files-from*chunk.aaab*) exit 12 ;; esac
exec $(command -v rsync) "\$@"
STUB
chmod +x "$t/stop/rsync"
printf 'NROS_SHARED_CACHE_REMOTE=%s\nNROS_SHARED_CACHE_PUSH_CHUNK=1\n' "$t/remote4" >"$t/cfg/nano-ros/shared-cache.env"
env -u SCCACHE_DIR PATH="$t/stop:$t/idle:$PATH" XDG_CONFIG_HOME="$t/cfg" \
    NROS_SHARED_CACHE_DIR="$t/h" NROS_SHARED_CACHE_PORT=4321 NROS_SCCACHE_REAL="$t/sccache" \
    bash "$here/scripts/build/shared-cache.sh" push 2>"$t/err"
check "a push cut short keeps its finished chunk and its manifest" 'has "$t/err" "push PARTIAL: 1 of 3" && [ "$(find "$t/remote4/p" -type f | wc -l)" -eq 1 ] && [ "$(ls "$t"/remote4/.nros-manifests/*.list | wc -l)" -eq 1 ]'
sc "$t/h" push
check "the next push sends only the rest, one manifest a chunk" 'has "$t/err" "push chunk 2/2" && ! has "$t/err" "chunk 3/" && [ "$(find "$t/remote4/p" -type f | wc -l)" -eq 3 ] && [ "$(ls "$t"/remote4/.nros-manifests/*.list | wc -l)" -eq 3 ]'
echo "NROS_SHARED_CACHE_REMOTE=$t/remote2" >"$t/cfg/nano-ros/shared-cache.env"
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

# Eviction (user ruling 2026-12-05). A hit (sccache refreshed an entry's
# mtime) goes up as a `hit-` manifest; an entry this host pulled does not.
mkdir -p "$t/remote5/.nros-manifests" "$t/k" "$t/m"
printf 'NROS_SHARED_CACHE_REMOTE=%s\n' "$t/remote5" >"$t/cfg/nano-ros/shared-cache.env"
mkdir -p "$t/k/q"; echo hot >"$t/k/q/hot"
sc "$t/k" push                                   # sends q/hot, manifest up, marker moves
mkdir -p "$t/remote5/z"; echo far >"$t/remote5/z/far"; printf 'z/far\n' >"$t/remote5/.nros-manifests/far-host.list"
sleep 1; sc "$t/k" pull                          # brings z/far with the remote's mtime
touch "$t/k/q/hot" "$t/k/z/far"                  # a hit on each, as sccache would
sc "$t/k" push
hitm="$(ls "$t"/remote5/.nros-manifests/hit-*.list 2>/dev/null | head -1)"
check "a push reports the entries sccache served as a hit manifest" '[ -n "$hitm" ] && has "$hitm" "q/hot"'
check "an entry this host pulled is not reported as a hit" '[ -n "$hitm" ] && ! has "$hitm" "z/far"'
xhitm="$(ls "$t"/remote5/.nros-manifests/xhit-*.list 2>/dev/null | head -1)"
check "a pulled entry hit since its pull is a CROSS-HOST hit (xhit-)" '[ -n "$xhitm" ] && has "$xhitm" "z/far"'
check "a push that sent everything clears this host's own records" '! compgen -G "$t/k.sync/manifests/local-*.list" >/dev/null'
# Not a runner job and not opted in: no data goes up, but the hit manifests
# still do.
mkdir -p "$t/remote6" "$t/w/u"; echo mine >"$t/w/u/mine"
printf 'NROS_SHARED_CACHE_REMOTE=%s\n' "$t/remote6" >"$t/cfg/nano-ros/shared-cache.env"
NROS_SHARED_CACHE_PUSH= sc "$t/w" push
check "an agent host sends no data by default" '[ ! -e "$t/remote6/u/mine" ] && has "$t/err" "no data from a worktree-path host"'
mkdir -p "$t/w2/u"; echo ours >"$t/w2/u/ours"
NROS_SHARED_CACHE_PUSH= GITHUB_ACTIONS=true sc "$t/w2" push
check "a runner job pushes" '[ -f "$t/remote6/u/ours" ]'
NROS_SHARED_CACHE_PUSH=0 GITHUB_ACTIONS=true sc "$t/w2" push
check "NROS_SHARED_CACHE_PUSH=0 turns a runner off" 'has "$t/err" "no data from a worktree-path host"'
printf 'NROS_SHARED_CACHE_REMOTE=%s\n' "$t/remote5" >"$t/cfg/nano-ros/shared-cache.env"
# The evictor removes a manifest; the next pull's copy loses it too, or a
# push would keep leaving that manifest's entries out.
echo keep >"$t/k.sync/manifests/local-progress-x.list"
rm -f "$t/remote5/.nros-manifests/far-host.list"
sc "$t/k" pull
check "pull mirrors a manifest the evictor removed" '[ ! -e "$t/k.sync/manifests/far-host.list" ]'
check "and keeps this host's own records" '[ -f "$t/k.sync/manifests/local-progress-x.list" ]'
# The evict verb: no sccache needed, a dry run by default, and the rule's own
# negative controls in its self-test.
env -u SCCACHE_DIR PATH="$t/idle:$PATH" XDG_CONFIG_HOME="$t/cfg" NROS_SHARED_CACHE_DIR="$t/m" \
    NROS_SCCACHE_REAL="$t/nonexistent" bash "$here/scripts/build/shared-cache.sh" evict >"$t/out" 2>"$t/err"; rc=$?
check "evict is a dry run by default and needs no sccache" '[ $rc -eq 0 ] && has "$t/out" "entries" && [ -f "$t/remote5/q/hot" ]'
env -u SCCACHE_DIR PATH="$t/idle:$PATH" XDG_CONFIG_HOME="$t/cfg" NROS_SHARED_CACHE_DIR="$t/m" \
    NROS_SCCACHE_REAL="$t/sccache" bash "$here/scripts/build/shared-cache.sh" evict --apply >"$t/out" 2>"$t/err"; rc=$?
check "evict --apply off the evictor host deletes nothing" '[ -f "$t/remote5/q/hot" ]'
python3 "$here/scripts/build/shared-cache-evict.py" --self-test >"$t/out" 2>&1; rc=$?
check "the eviction rule's self-test (age, cap, lease, exact delete set)" '[ $rc -eq 0 ]'
# The local cap: every nano-ros compile gets one from the environment.
cap="$(env -u SCCACHE_CACHE_SIZE XDG_CONFIG_HOME="$t/cfg" sh -c ". '$here/scripts/build/shared-cache-env.sh'; nros_shared_cache_env; echo \$SCCACHE_CACHE_SIZE")"
check "the shared cache sets a local cap by default (30G)" '[ "$cap" = 30G ]'
cap="$(SCCACHE_CACHE_SIZE=5G XDG_CONFIG_HOME="$t/cfg" sh -c ". '$here/scripts/build/shared-cache-env.sh'; nros_shared_cache_env; echo \$SCCACHE_CACHE_SIZE")"
check "an explicit SCCACHE_CACHE_SIZE wins" '[ "$cap" = 5G ]'

# Who pulls (issue 3156): the same answer. A host that does not push does not
# pull, unless it names a cap; a runner job pulls; a cap of 0 is off anywhere.
mkdir -p "$t/remote7/.nros-manifests" "$t/remote7/p"; echo p >"$t/remote7/p/e"
printf 'p/e\n' >"$t/remote7/.nros-manifests/runner.list"
printf 'NROS_SHARED_CACHE_REMOTE=%s\n' "$t/remote7" >"$t/cfg/nano-ros/shared-cache.env"
: >"$t/calls"; NROS_SHARED_CACHE_PUSH= sc "$t/p1" pull
check "an agent host does not pull by default" '[ ! -e "$t/p1/p/e" ] && has "$t/err" "pull: off on a worktree-path host"'
check "...and leaves the sccache server alone" '! has "$t/calls" "stop-server"'
NROS_SHARED_CACHE_PUSH= NROS_SHARED_CACHE_PULL_MAX=5 sc "$t/p2" pull
check "an agent host that names a cap pulls" '[ -f "$t/p2/p/e" ]'
NROS_SHARED_CACHE_PUSH= GITHUB_ACTIONS=true sc "$t/p3" pull
check "a runner job pulls" '[ -f "$t/p3/p/e" ]'
NROS_SHARED_CACHE_PULL_MAX=0 sc "$t/p4" pull
check "NROS_SHARED_CACHE_PULL_MAX=0 turns a pushing host's pull off" '[ ! -e "$t/p4/p/e" ] && has "$t/err" "pull: off (NROS_SHARED_CACHE_PULL_MAX=0)"'

# A host that synced before the move keeps its marker (issue 3156).
mkdir -p "$t/mig"; : >"$t/mig/.nros-shared-cache-synced"
sc "$t/mig" pull
check "an old in-cache marker moves beside the cache, once" '[ -e "$t/mig.sync/synced" ] && [ ! -e "$t/mig/.nros-shared-cache-synced" ]'
# The local cap outside `just`: a server the pull restarts caps at 30G, not
# sccache's own 10G default (issue 3156); an explicit value wins.
cap="$(env -u SCCACHE_CACHE_SIZE XDG_CONFIG_HOME="$t/cfg" bash -c '. "$1/scripts/build/shared-cache-env.sh"; nros_shared_cache_env; echo "$SCCACHE_CACHE_SIZE"' _ "$here")"
check "the shared cache sets a local cap by default (30G)" '[ "$cap" = 30G ]'
cap="$(env SCCACHE_CACHE_SIZE=99G XDG_CONFIG_HOME="$t/cfg" bash -c '. "$1/scripts/build/shared-cache-env.sh"; nros_shared_cache_env; echo "$SCCACHE_CACHE_SIZE"' _ "$here")"
check "an explicit SCCACHE_CACHE_SIZE wins" '[ "$cap" = 99G ]'

# #6452 -- a server started with a TMPDIR that is now gone is found and named.
# Stand-ins: a process whose environment says "sccache server on <port>", with
# TMPDIR gone, and one on another port. (The detector reads the environment,
# which is how sccache marks its server: SCCACHE_START_SERVER=1.)
dead_tmp="$t/gate-tmp-gone"; live_tmp="$t/gate-tmp-live"; mkdir -p "$live_tmp"
env SCCACHE_START_SERVER=1 SCCACHE_SERVER_PORT=59901 TMPDIR="$dead_tmp" sleep 30 & s_dead=$!
env SCCACHE_START_SERVER=1 SCCACHE_SERVER_PORT=59902 TMPDIR="$live_tmp" sleep 30 & s_live=$!
# Wait for each stand-in's exec (its environ is the shell's until then).
for _ in $(seq 50); do
    [ "$(cat /proc/$s_dead/comm /proc/$s_live/comm 2>/dev/null)" = $'sleep\nsleep' ] && break
    sleep 0.1
done
gone="$(bash -c '. "$1/scripts/build/shared-cache-env.sh"; nros_sccache_server_tmpdir_gone 59901' _ "$here")"
check "a server whose TMPDIR is gone is found, and its TMPDIR named" '[ "$gone" = "$dead_tmp" ]'
check "a server whose TMPDIR exists is not reported" \
    '! bash -c ". \"\$1/scripts/build/shared-cache-env.sh\"; nros_sccache_server_tmpdir_gone 59902" _ "$here" >/dev/null'
check "no server on a port is not reported" \
    '! bash -c ". \"\$1/scripts/build/shared-cache-env.sh\"; nros_sccache_server_tmpdir_gone 59903" _ "$here" >/dev/null'
kill "$s_dead" "$s_live" 2>/dev/null; wait "$s_dead" "$s_live" 2>/dev/null
stable="$(SCCACHE_DIR="$sb/sc" bash -c '. "$1/scripts/build/shared-cache-env.sh"; nros_sccache_server_tmpdir' _ "$here")"
check "the server TMPDIR sits beside the cache dir and exists" '[ "$stable" = "$sb/sc.server-tmp" ] && [ -d "$stable" ]'

# #6452 -- the server TMPDIR stays short enough for sccache's startup socket
# (`$TMPDIR/sccacheXXXXXX/sock` in a 107-byte sun_path): a cache path whose
# `.server-tmp` would pass 80 bytes falls back to a short per-user dir.
long_cache="$t/$(printf 'c%.0s' $(seq 90))/sccache"
short="$(env -u XDG_RUNTIME_DIR SCCACHE_DIR="$long_cache" bash -c '. "$1/scripts/build/shared-cache-env.sh"; nros_sccache_server_tmpdir' _ "$here")"
check "a long cache path gives a short server TMPDIR (/tmp/nros-sccache-<uid>)" \
    '[ "${#short}" -le 80 ] && case "$short" in /tmp/nros-sccache-[0-9]*) [ -d "$short" ] ;; *) false ;; esac'
rt="$sb/rt"; mkdir -p "$rt"
short="$(env XDG_RUNTIME_DIR="$rt" SCCACHE_DIR="$long_cache" bash -c '. "$1/scripts/build/shared-cache-env.sh"; nros_sccache_server_tmpdir' _ "$here")"
check "with a short XDG_RUNTIME_DIR the fallback lives there" '[ "$short" = "$rt/nros-sccache" ]'

# #6452 -- the C/C++ compiler launcher (CMake's and west's
# CMAKE_<LANG>_COMPILER_LAUNCHER) hands sccache the stable TMPDIR too, shared
# cache on or off: off is sccache's default port 4226, the box-wide server.
# The stand-in sccache prints the TMPDIR it was started with.
printf '#!/bin/sh\nprintf "%%s\\n" "$TMPDIR"\n' >"$t/fake-sccache"; chmod +x "$t/fake-sccache"
seen="$(env -u SCCACHE_DIR -u NROS_SHARED_CACHE_REMOTE NROS_SCCACHE_REAL="$t/fake-sccache" \
    XDG_CONFIG_HOME="$t/no-cfg" XDG_CACHE_HOME="$sb/xc" TMPDIR="$t/gate-tmp-gone" \
    sh "$here/scripts/bin/sccache-no-jobserver" cc -c x.c)"
check "the C/C++ launcher starts sccache with the stable TMPDIR, not the gate's" \
    '[ "$seen" = "$sb/xc/sccache.server-tmp" ] && [ -d "$seen" ]'

# An inherited setting cannot reach the script under test (see the top).
leak="$(env NROS_SHARED_CACHE_TIMEOUT=1 NROS_SHARED_CACHE_PULL_TIMEOUT=1 SCCACHE_DIR=/x \
    NROS_SHARED_CACHE_REMOTE=/elsewhere bash "${BASH_SOURCE[0]}" --env-after-scrub)"
check "the caller's shared-cache settings never reach a check (hermetic)" '[ "$leak" = NROS_SHARED_CACHE_PUSH ]'

[ "$fail" -eq 0 ] && echo "shared-cache tests: OK" || { echo "shared-cache tests: FAILED" >&2; exit 1; }
