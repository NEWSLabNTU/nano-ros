#!/usr/bin/env bash
# #5202 — the shared compiler cache: this host's sccache dir, synced with the
# lab NAS over rsync+SSH. It is OFF unless the host is configured, and a sync
# failure never fails or hangs a build.
#
# DESIGN (user ruling, 2026-12-02)
#   * Every host keeps its OWN local sccache disk cache, capped by
#     `SCCACHE_CACHE_SIZE` (the justfile's 30G). sccache's backend stays its
#     local disk cache; the NAS is a second copy that rsync fills.
#   * PULL  only the entries this host is missing, before a gate or a fixture
#     build. Every push also uploads its file list as a MANIFEST,
#     `<remote>/.nros-manifests/<host>-<time>.list`; a pull fetches that small
#     directory, diffs the RECENT lists against a local listing, and sends
#     the missing names with `--files-from` (#5202: a whole-tree
#     `rsync --ignore-existing` makes both sides list every entry, and on 241 it
#     hit the wall timeout four times in a day, 15 minutes before each gate).
#     The pull is BOUNDED, because the remote only grows while the local cache
#     is capped (pull_missing): the last NROS_SHARED_CACHE_PULL_DAYS days of
#     manifests, newest first, at most NROS_SHARED_CACHE_PULL_MAX entries, in
#     chunks inside NROS_SHARED_CACHE_PULL_TIMEOUT (300 s). Running out of
#     time is a PARTIAL pull that keeps every finished chunk, never a failure
#     that keeps nothing; the next pull starts from what is still missing.
#     With no manifest on the remote yet it falls back to that whole-tree pull;
#     `shared-cache.sh seed` uploads one host's full listing once to start
#     them. sccache sizes its cache when its server STARTS, so
#     the pull stops the server first and restarts it after. It does that only
#     when no rustc/cc of this user is running; otherwise it pulls without the
#     restart, which still serves the new entries but leaves the size
#     accounting stale until the next start.
#   * PUSH  after a build, ONLY the entries written since the last push: the
#     ones newer than a marker file the last successful push left, less any
#     name a manifest already lists (a pulled entry), sent with
#     `--files-from`. A pull never moves the marker: it once did, and an entry
#     a failed push left behind was then older than the marker and never
#     sent. A push of the whole dir is a 30 GiB first push
#     that cannot finish inside the wall timeout (241's acceptance run: rc 124
#     after 901 s), and it re-lists every entry on every later push.
#   * The synced dir is DEDICATED to nano-ros (`NROS_SHARED_CACHE_DIR`,
#     default `~/.cache/sccache-nano-ros`), never the host's general sccache
#     dir, which holds every other project's objects.
#   * nano-ros gets its OWN sccache server: its own port, the dedicated dir and
#     the basedirs, set by scripts/build/shared-cache-env.sh in every compile
#     entry point, so whichever compile starts the server starts the right one
#     and no other project's compile can (241's acceptance run: a default-port
#     server auto-started by another compile during a long pull left the build
#     on the general dir). A pull that fails still leaves the server on the
#     dedicated dir: the fallback is the local dedicated cache, never another
#     dir.
#     `--ignore-existing` in both directions: an entry is content-addressed,
#     so a name that exists already holds the same bytes, and two hosts never
#     fight over one file.
#   * Never cargo `target/`. Only the sccache dir is synced (issue 0616: no
#     cargo target dir is shared, even between workspace roots on one host).
#   * Cache keys must agree across hosts. That needs the same sccache (pinned
#     in nros-sdk-index.toml), the same compilers, and the same
#     `SCCACHE_BASEDIRS`. The pull restarts the server with the configured
#     basedirs.
#
# SCOPE: RUNNERS AND SAME-PATH BUILDS (user ruling, 2026-12-02). sccache 0.17's
# basedirs rewrites only C/C++ PREPROCESSOR output. A Rust key still carries
# the absolute checkout path: the compile's cwd (the workspace root), and the
# `-C metadata` of a path dependency outside its workspace root. Measured by
# nros 175 on #5228: one commit at two paths hit 2/452 (0.44 %); at the same
# path, 346/348. So the cache pays where builds share ONE path, i.e. the
# self-hosted runners (`/home/runner/_work/<repo>/<repo>` on every host), and
# gives agent worktrees, each at its own path, their C/C++ objects only.
# Sharing Rust objects across paths needs sccache's Rust hasher taught the
# basedirs: a carried patch, filed as a follow-up.
#
# CONFIGURATION — one file per host, never in the repo, because it names a
# host's key and paths:
#   ${XDG_CONFIG_HOME:-~/.config}/nano-ros/shared-cache.env
#     NROS_SHARED_CACHE_REMOTE=nas:/volume1/homes/<user>/sccache/nano-ros
#     SCCACHE_BASEDIRS=<the directory your checkouts live under>
#     # optional: NROS_SHARED_CACHE_TIMEOUT=900  (seconds for one push)
#     # optional: NROS_SHARED_CACHE_PULL_TIMEOUT=300  (seconds for one pull)
#     # optional: NROS_SHARED_CACHE_PULL_DAYS=7  (manifests older than this are not pulled)
#     # optional: NROS_SHARED_CACHE_PULL_MAX=20000  (entries one pull fetches at most;
#     #   0 = off; unset on a host that does not push = off, see WHO SYNCS)
#     # optional: NROS_SHARED_CACHE_PULL_CHUNK=2000  (entries one rsync fetches)
#     # optional: NROS_SHARED_CACHE_DIR=<local dir>  (default ~/.cache/sccache-nano-ros)
#
# A SELF-HOSTED RUNNER gets the same variables from its container environment,
# from a 0600 file on the runner's host,
# ${XDG_CONFIG_HOME:-~/.config}/nano-ros/runner-shared-cache.env, which
# scripts/ci/runner-container.sh passes with --env-file. It has no ~/.ssh, so
# that file also carries the runner's own key and the NAS's host key, base64:
#     NROS_SHARED_CACHE_REMOTE=<user>@<nas>:/volumeN/<share>/sccache/nano-ros
#     NROS_SHARED_CACHE_DIR=/home/runner/.cache/sccache/nano-ros   (the persistent volume)
#     SCCACHE_BASEDIRS=/home/runner/_work/nano-ros/nano-ros:/home/runner/_work/nano-ros/nros-fixture-tree
#                                                                     (both build roots, #5203)
#     NROS_SHARED_CACHE_SSH_KEY=<base64 -w0 of a passphrase-less private key>
#     NROS_SHARED_CACHE_KNOWN_HOSTS=<base64 -w0 of the NAS's known_hosts line(s)>
#     # optional: NROS_SHARED_CACHE_SSH_PORT=<port>
# Every runner checks out at /home/runner/_work/<repo>/<repo>, and builds the
# fixture tree beside it at /home/runner/_work/<repo>/nros-fixture-tree, the
# same paths on every host and in every job: the one shape where Rust objects
# hit across hosts with an unpatched sccache. Since every job builds that tree
# from clean (#5203), this cache is what keeps a run-matrix job fast. SCCACHE_BASEDIRS is colon-separated (measured, 0.17.0).
# With no file, or no remote in it, every verb prints `off` and exits 0. The
# NAS module path needs its `/volumeN/<share>/` prefix: a bare `/homes/...`
# fails with rsync's misleading "module is write only".
#
# FAILURE IS A WARNING. ssh runs in BatchMode with a connect timeout, rsync has
# an I/O timeout, and the whole sync has a wall timeout. Any failure prints one
# line and exits 0, and the build then compiles from the local cache.
#
# WHO SYNCS: runner jobs (GITHUB_ACTIONS=true) and hosts that opt in with
# NROS_SHARED_CACHE_PUSH=1 because they build at a shared path push AND pull.
# Every other host does neither by default, until W6b gives Rust keys without
# the checkout path (same_path_host; issue 3156 for the pull).
#
# EVICTION (user ruling, 2026-12-05: "The cache should have auto eviction
# rules"). Locally, sccache evicts its own dir at SCCACHE_CACHE_SIZE, which
# scripts/build/shared-cache-env.sh sets for every compile
# (NROS_SHARED_CACHE_SIZE, default 30G). The NAS is pruned by
# `shared-cache.sh evict`, from ONE host on a timer: least recently used
# first, by age and a total cap (scripts/build/shared-cache-evict.py). A push
# reports the entries sccache served here as `hit-`/`xhit-` manifests, so a
# hit on any host keeps an entry on the NAS.
#
# Usage: shared-cache.sh pull | push | seed | status | zero | stop | evict [--apply|--measure]
set -uo pipefail

verb="${1:-status}"
conf="${XDG_CONFIG_HOME:-$HOME/.config}/nano-ros/shared-cache.env"
# The config, and nano-ros's own server: SCCACHE_SERVER_PORT, SCCACHE_DIR and
# SCCACHE_BASEDIRS, exactly as every compile entry point sets them.
# shellcheck source=scripts/build/shared-cache-env.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)/shared-cache-env.sh"
nros_shared_cache_env
remote="${NROS_SHARED_CACHE_REMOTE:-}"
wall="${NROS_SHARED_CACHE_TIMEOUT:-900}"
pull_wall="${NROS_SHARED_CACHE_PULL_TIMEOUT:-300}"
# #5203, after issue 3133 — the justfile's one answer (set and empty means
# uncached); outside just the same helper, never a bare PATH lookup that could
# pick a stranded store copy off the pin.
sccache="${NROS_SCCACHE_REAL-$(. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)/../lib/sdk-pin.sh" && nros_sdk_tool_bin_or_path sccache 2>/dev/null)}"

say() { echo "shared-cache: $*" >&2; }

# same_path_host: does this host build at a path other hosts share? A runner
# job does (GITHUB_ACTIONS=true: every runner checks out at
# /home/runner/_work/<repo>/<repo>); any other host only if its config opts in
# (NROS_SHARED_CACHE_PUSH=1); NROS_SHARED_CACHE_PUSH=0 turns a runner off. A
# Rust key carries the checkout path until W6b, so this one answer decides
# both directions: whether what the host compiles is worth uploading, and
# whether what the others upload is worth pulling.
same_path_host() {
    case "${NROS_SHARED_CACHE_PUSH:-}" in
        1) return 0 ;;
        0) return 1 ;;
        *) [ "${GITHUB_ACTIONS:-}" = true ] ;;
    esac
}

if [ -z "$remote" ]; then
    say "off (no NROS_SHARED_CACHE_REMOTE in $conf)"
    exit 0
fi
if [ -z "$sccache" ] && [ "$verb" != evict ]; then
    say "off (no sccache on PATH; builds are uncached)"
    exit 0
fi
if ! command -v rsync >/dev/null 2>&1; then
    say "skipped: rsync is not installed"
    exit 0
fi

# The dedicated nano-ros cache dir (nros_shared_cache_env set SCCACHE_DIR).
local_dir="$SCCACHE_DIR"
mkdir -p "$local_dir"
remote="${remote%/}/"
# The sync's own state lives BESIDE the cache dir, never in it (issue 3156).
# sccache's LRU walks every file under SCCACHE_DIR and evicts the oldest at
# its cap: measured on 0.17.0, three manifests a day old inside the dir were
# all evicted by one compile, which is why 175's manifest dir was empty after
# every pull. The marker, the stamps and this host's local-* records would go
# the same way, and with them the push's progress.
state_dir="${local_dir%/}.sync"
mkdir -p "$state_dir"
# Entries newer than this were written since the last successful sync.
marker="$state_dir/synced"
# The manifests: under the remote, and their local copies.
manifests_remote="${remote}.nros-manifests/"
manifests_local="$state_dir/manifests"
# A host that synced before the move keeps its marker (once); the old
# manifest copy is simply pulled again.
if [ ! -e "$marker" ] && [ -e "$local_dir/.nros-shared-cache-synced" ]; then
    mv -f "$local_dir/.nros-shared-cache-synced" "$marker" 2>/dev/null || true
fi

ssh_cmd="ssh -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=4"
# A runner container has no ~/.ssh: its key and the NAS's host key come in
# its environment, base64, from the host's runner-shared-cache.env
# (scripts/ci/runner-container.sh). They are written to 0600 files for this
# run and removed after it. A host with its own ~/.ssh sets neither.
sc_ssh_dir=""
if [ -n "${NROS_SHARED_CACHE_SSH_KEY:-}" ]; then
    sc_ssh_dir="$(mktemp -d)" || { say "off (cannot write the runner's key)"; exit 0; }
    trap 'rm -rf "$sc_ssh_dir"' EXIT
    ( umask 077
      printf '%s' "$NROS_SHARED_CACHE_SSH_KEY" | base64 -d >"$sc_ssh_dir/key" 2>/dev/null \
          && printf '%s' "${NROS_SHARED_CACHE_KNOWN_HOSTS:-}" | base64 -d >"$sc_ssh_dir/known_hosts" 2>/dev/null ) \
        || { say "off (NROS_SHARED_CACHE_SSH_KEY or _KNOWN_HOSTS is not base64)"; exit 0; }
    if [ ! -s "$sc_ssh_dir/known_hosts" ]; then
        say "off (NROS_SHARED_CACHE_SSH_KEY is set without NROS_SHARED_CACHE_KNOWN_HOSTS: the NAS's host key is never taken on trust)"
        exit 0
    fi
    ssh_cmd="$ssh_cmd -i $sc_ssh_dir/key -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=$sc_ssh_dir/known_hosts"
fi
[ -n "${NROS_SHARED_CACHE_SSH_PORT:-}" ] && ssh_cmd="$ssh_cmd -p $NROS_SHARED_CACHE_SSH_PORT"
rsync_args=(-a --ignore-existing --timeout=60 -e "$ssh_cmd")

busy() {  # any compiler of this user running right now?
    pgrep -u "$(id -u)" -x 'rustc|cc1|cc1plus|clang|clang\+\+' >/dev/null 2>&1
}

sync_dir() {  # <label> <rsync args...>; returns rsync's status, never exits
    local label="$1" t0 rc=0 err
    shift
    err="$(mktemp)"
    t0=$(date +%s)
    timeout --kill-after=30 "${sync_wall:-$wall}" rsync "${rsync_args[@]}" "$@" 2>"$err" || rc=$?
    if [ "$rc" -ne 0 ]; then
        say "$label FAILED (rc $rc after $(( $(date +%s) - t0 )) s; the local cache is used): $(tail -n 1 "$err")"
    else
        say "$label done in $(( $(date +%s) - t0 )) s"
    fi
    rm -f "$err"
    return "$rc"
}

# A stamp taken BEFORE a push starts becomes the marker only if the push
# succeeds, so an entry written during a push, or a failed push's entries,
# are still "new" next time. Only a push moves the marker.
new_stamp() { mktemp "$state_dir/stamp.XXXXXX"; }
keep_stamp() { mv -f "$1" "$marker" 2>/dev/null || rm -f "$1"; }

# Every entry here, one relative path a line, sorted; the sync's own files
# excluded.
list_local() {
    find "$local_dir" -type f ! -path "$manifests_local/*" ! -name '.nros-shared-cache-*' \
        -printf '%P\n' | LC_ALL=C sort -u
}

# upload_manifest <list> <kind>: the list as one new file in the remote's
# manifest dir. `-R` from a staging dir creates the dir on the remote, which a
# bare `rsync <file> <remote>/dir/` does not.
upload_manifest() {
    local list="$1" kind="$2" stage name rc=0
    stage="$(mktemp -d)"
    # The sequence number: a chunked push uploads several in one second.
    manifest_seq=$(( ${manifest_seq:-0} + 1 ))
    name="${kind}$(hostname -s 2>/dev/null || echo host)-$(date -u +%Y%m%dT%H%M%SZ)-$$-$manifest_seq.list"
    mkdir -p "$stage/.nros-manifests"
    cp "$list" "$stage/.nros-manifests/$name"
    sync_dir "manifest $name -> $remote" -R "$stage/./.nros-manifests/$name" "$remote" || rc=$?
    rm -rf "$stage"
    return "$rc"
}

# pull_missing: fetch what the recent manifests name and this host lacks,
# newest first, capped, in chunks, inside the pull's one deadline.
#
# The want-set used to be the union of EVERY manifest ever uploaded, against a
# local cache sccache caps at SCCACHE_CACHE_SIZE: the remote only grows, the
# local cache evicts, so "missing" grew without bound and one rsync of all of
# it could never finish. On 2026-12-05 every pull was "pull 174511 missing
# entries ... FAILED (rc 124 after 301 s)": five minutes lost per gate and
# nothing kept to show for it. Now:
#   * only manifests uploaded in the last NROS_SHARED_CACHE_PULL_DAYS days
#     (default 7) count: an old entry was compiled from an old tree and is
#     the least likely to hit;
#   * newest manifest first, and at most NROS_SHARED_CACHE_PULL_MAX entries
#     (default 20000) a pull: what the host is about to build looks most like
#     what was pushed last;
#   * chunks of NROS_SHARED_CACHE_PULL_CHUNK names (default 2000), each its
#     own rsync with the time left before the deadline. A chunk that runs out
#     of time ends the pull as PARTIAL, not FAILED: every chunk before it is
#     on disk, and the next pull starts from what is still missing.
# A pulled ENTRY lands with the time it lands, never the NAS's (`--no-times`,
# issue 3156). sccache's disk cache is an LRU ordered by mtime, and it trims to
# SCCACHE_CACHE_SIZE on the next write: with `-a`'s preserved upload time a
# pulled entry was older than everything the host had built, so a host at its
# cap evicted exactly what it had just pulled, first, and the next pull asked
# for the same newest entries again. Measured on 0.17.0: 20 local + 20
# "pulled" 1 MiB files three days older, cap 30M, one compile: 11 pulled
# evicted, 0 local. Manifests keep their upload time; the pull orders by it.
pull_missing() {
    local days="${NROS_SHARED_CACHE_PULL_DAYS:-7}" max="${NROS_SHARED_CACHE_PULL_MAX:-20000}"
    local size="${NROS_SHARED_CACHE_PULL_CHUNK:-2000}" work have total n c rc left done_n=0 nchunks i=0
    work="$(mktemp -d)"
    # Newest first, by the upload time rsync -a carried over from the remote.
    # Not this host's own records (local-*): what it pushed or pulled is here.
    find "$manifests_local" -maxdepth 1 -name '*.list' ! -name 'local-*' -mtime -"$days" -printf '%T@ %p\n' \
        | sort -rn | cut -d' ' -f2- >"$work/recent"
    if [ ! -s "$work/recent" ]; then
        say "pull: no manifest from the last $days day(s); nothing to fetch"
        rm -rf "$work"; return 0
    fi
    list_local >"$work/have"
    # Each name once, in manifest order (newest first); count past the cap.
    total=$(awk -v max="$max" -v out="$work/missing" -v recent="$work/recent" '
        { have[$0] = 1 }
        END {
            while ((getline f < recent) > 0)
                while ((getline e < f) > 0)
                    if (e != "" && !(e in have) && !(e in seen)) {
                        seen[e] = 1
                        if (n < max) print e > out
                        n++
                    }
            print n + 0
        }' "$work/have")
    n=0; [ -f "$work/missing" ] && n=$(wc -l <"$work/missing")
    if [ "$n" -eq 0 ]; then
        say "pull: nothing missing ($(wc -l <"$work/recent") manifest(s) from the last $days day(s))"
        rm -rf "$work"; return 0
    fi
    [ "$total" -gt "$n" ] && say "pull: $total entries missing in the last $days day(s); fetching the newest $n (NROS_SHARED_CACHE_PULL_MAX)"
    split -l "$size" -a 4 "$work/missing" "$work/chunk."
    nchunks=$(compgen -G "$work/chunk.*" | wc -l)
    for c in "$work"/chunk.*; do
        i=$((i + 1))
        left=$(( deadline - $(date +%s) ))
        if [ "$left" -lt 15 ]; then
            say "pull PARTIAL: $done_n of $n entries in the ${pull_wall} s budget; the next pull fetches the rest"
            rm -rf "$work"; return 0
        fi
        rc=0
        sync_wall="$left" sync_dir "pull chunk $i/$nchunks ($(wc -l <"$c") entries) $remote -> $local_dir" \
            --no-times --ignore-missing-args --files-from="$c" "$remote" "$local_dir/" || rc=$?
        if [ "$rc" -eq 124 ] || [ "$rc" -eq 137 ]; then
            say "pull PARTIAL: $done_n of $n entries in the ${pull_wall} s budget; the next pull fetches the rest"
            rm -rf "$work"; return 0
        elif [ "$rc" -ne 0 ]; then
            rm -rf "$work"; return "$rc"
        fi
        # What came in this way keeps its REMOTE mtime, which may be newer than
        # the push marker; the next push must not report it as a hit.
        cp "$c" "$manifests_local/local-pulled-$(date -u +%Y%m%dT%H%M%SZ)-$$-$i.list" 2>/dev/null || true
        done_n=$(( done_n + $(wc -l <"$c") ))
    done
    say "pull: fetched $n entries"
    rm -rf "$work"
}

# push_chunks <list> <n>: send the list in chunks of NROS_SHARED_CACHE_PUSH_CHUNK
# names (default 5000) inside one NROS_SHARED_CACHE_TIMEOUT deadline, each
# chunk followed by its own manifest. A chunk whose manifest is up is also
# recorded here (`local-*.list` beside the pulled manifests), so the next push
# leaves it out even though the marker did not move: a push that runs out of
# time keeps its progress instead of sending everything again, which, like
# the pull, was a retry that only grew. Returns 0 only when every chunk went.
push_chunks() {
    local list="$1" n="$2" size="${NROS_SHARED_CACHE_PUSH_CHUNK:-5000}" work c i=0 nchunks left
    local done_n=0 deadline=$(( $(date +%s) + wall ))
    work="$(mktemp -d)"
    split -l "$size" -a 4 "$list" "$work/chunk."
    nchunks=$(compgen -G "$work/chunk.*" | wc -l)
    for c in "$work"/chunk.*; do
        i=$((i + 1))
        left=$(( deadline - $(date +%s) ))
        if [ "$left" -lt 15 ]; then
            say "push PARTIAL: $done_n of $n new entries in the ${wall} s budget; the next push sends the rest"
            rm -rf "$work"; return 1
        fi
        if ! sync_wall="$left" sync_dir "push chunk $i/$nchunks ($(wc -l <"$c") entries) $local_dir -> $remote" \
                --files-from="$c" "$local_dir/" "$remote"; then
            [ "$done_n" -gt 0 ] && say "push PARTIAL: $done_n of $n new entries; the next push sends the rest"
            rm -rf "$work"; return 1
        fi
        left=$(( deadline - $(date +%s) )); [ "$left" -lt 15 ] && left=15
        sync_wall="$left" upload_manifest "$c" "" || { rm -rf "$work"; return 1; }
        cp "$c" "$manifests_local/local-$(basename "$c")-$(date -u +%Y%m%dT%H%M%SZ)-$$.list" 2>/dev/null || true
        done_n=$(( done_n + $(wc -l <"$c") ))
    done
    rm -rf "$work"
}

# After a push that sent everything, the marker covers what the local-*
# records were for (a partial push's progress, what a pull brought in), and
# keeping them would hide an entry the NAS has since evicted from every push.
clear_local_records() { rm -f "$manifests_local"/local-*.list; }

# known_remote <out>: every name a manifest here says the remote holds.
known_remote() {
    if compgen -G "$manifests_local/*.list" >/dev/null; then
        cat "$manifests_local"/*.list | LC_ALL=C sort -u >"$1"
    else
        : >"$1"
    fi
}

case "$verb" in
    pull)
        # WHO PULLS (issue 3156, measured on 175 on 2026-12-09). Only same-path
        # hosts push, so every entry on the remote was compiled at the
        # runners' path, and a Rust key from there hits nothing at a worktree
        # path (W6: 2/452 across two paths). Pulling 20000 of them (~15 GiB)
        # into a 30G LRU, fresh since --no-times, evicted the host's OWN
        # working set: three gates in a row found the same 1,162,457 entries
        # missing, each after fetching 14-20k, and an A/B of one gate each
        # read 36.07 % hits pulling against 35.35 % not: ~400 Rust hits for
        # up to 300 s and ~15 GiB of churn. So a host that does not push
        # does not pull either, unless it names a NROS_SHARED_CACHE_PULL_MAX
        # (C/C++ objects, whose keys basedirs does strip, are the one thing it
        # could still gain). NROS_SHARED_CACHE_PULL_MAX=0 turns any host off.
        if [ "${NROS_SHARED_CACHE_PULL_MAX:-}" = 0 ]; then
            say "pull: off (NROS_SHARED_CACHE_PULL_MAX=0)"
            exit 0
        fi
        if ! same_path_host && [ -z "${NROS_SHARED_CACHE_PULL_MAX:-}" ]; then
            say "pull: off on a worktree-path host (the remote holds runner-path entries, which hit nowhere else until W6b; NROS_SHARED_CACHE_PULL_MAX=<n> pulls anyway)"
            exit 0
        fi
        restart=0
        if busy; then
            say "a compiler is running: pulling without restarting the sccache server"
        else
            "$sccache" --stop-server >/dev/null 2>&1 || true
            restart=1
        fi
        # The pull never advances the push marker: an entry a failed push
        # left behind is older than any later pull, so a pull that moved the
        # marker made it "old" and no push ever sent it. A pulled entry is
        # kept out of the next push by the manifests instead (see push).
        deadline=$(( $(date +%s) + pull_wall ))
        sync_wall="$pull_wall"
        mkdir -p "$manifests_local"
        # The manifests first: small, and only the ones this host lacks.
        mrc=0
        # Mirrored WITH deletion: the NAS evictor (shared-cache-evict.py)
        # removes a manifest together with the entries only it named, and a
        # push leaves out every name a manifest here lists, so a stale copy
        # would keep an evicted entry from ever being pushed again. This
        # host's own records (local-*) are protected.
        sync_dir "pull manifests $manifests_remote -> $manifests_local" \
            --delete --filter='P local-*' "$manifests_remote" "$manifests_local/" || mrc=$?
        if [ "$mrc" -eq 0 ] && compgen -G "$manifests_local/*.list" >/dev/null; then
            pull_missing
        elif [ "$mrc" -eq 0 ] || [ "$mrc" -eq 23 ]; then
            # No manifest on the remote yet (rsync's 23: the dir is absent).
            say "pull: no manifests on $remote yet; pulling the whole tree (seed them once: shared-cache.sh seed)"
            sync_dir "pull $remote -> $local_dir" --no-times --exclude=/.nros-manifests/ "$remote" "$local_dir/"
        fi
        unset sync_wall
        # Whether or not the pull succeeded: the fallback is the local
        # DEDICATED cache, never another dir. The server is nano-ros's own
        # (its port, dir and basedirs come from nros_shared_cache_env, as for
        # every compile), so a start that finds it already running ("Address
        # in use") means a nano-ros compile started it with the same
        # environment, which is fine.
        if [ "$restart" = 1 ]; then
            # #6452 -- a stable TMPDIR: the server keeps the one it starts with.
            TMPDIR="$(nros_sccache_server_tmpdir || echo "${TMPDIR:-/tmp}")" \
                "$sccache" --start-server >/dev/null 2>&1 || true
        fi
        # A server just started may not answer yet: that read "nothing" on 241.
        loc=""
        for _ in 1 2 3 4 5; do
            loc="$("$sccache" --show-stats 2>/dev/null | sed -n 's/^Cache location *Local disk: *"\{0,1\}\([^"]*\)"\{0,1\}$/\1/p')" || loc=""
            [ -n "$loc" ] && break
            sleep 1
        done
        if [ "${loc%/}" = "$local_dir" ]; then
            say "server on port $SCCACHE_SERVER_PORT caches in $local_dir"
        else
            say "WARNING: the server on port $SCCACHE_SERVER_PORT reports '${loc:-nothing}', not $local_dir"
        fi
        ;;
    push)
        stamp="$(new_stamp)" || { say "push skipped: cannot write a stamp in $local_dir"; exit 0; }
        mkdir -p "$manifests_local"
        list="$(mktemp)"
        newer=()
        [ -e "$marker" ] && newer=(-newer "$marker")
        if ! find "$local_dir" -type f "${newer[@]}" ! -path "$manifests_local/*" \
                ! -name '.nros-shared-cache-*' -printf '%P\n' >"$list"; then
            say "push skipped: could not list $local_dir"
            rm -f "$stamp" "$list"; exit 0
        fi
        # A pulled entry lands with the time it was pulled (`--no-times`),
        # so it is newer than this host's marker; a manifest already names
        # it, so it is not sent back (the pull no longer advances the marker).
        #
        # The rest of what a manifest names are HITS: sccache refreshed their
        # mtime when it served them. Their names go up as manifests (no data),
        # the only way the NAS learns an entry is still used, since its own
        # mtime is the first upload's (scripts/build/shared-cache-evict.py):
        #   xhit-  an entry this host PULLED and then hit: newer than the
        #          local-pulled record that brought it in. The cross-host hit,
        #          and the number the shared cache exists for.
        #   hit-   any other entry a manifest names and this host hit.
        # A pulled entry never hit since, and anything a cut-short push sent
        # (the marker has not moved), is neither.
        known="$(mktemp)"; known_remote "$known"
        hits="$(mktemp)"; xhits="$(mktemp)"
        if [ -s "$known" ]; then
            LC_ALL=C sort -u "$list" >"$list.sorted"
            LC_ALL=C comm -12 "$list.sorted" "$known" >"$hits"
            if compgen -G "$manifests_local/local-*.list" >/dev/null; then
                : >"$hits.pulled"
                for r in "$manifests_local"/local-pulled-*.list; do
                    [ -f "$r" ] || continue
                    while IFS= read -r e; do
                        [ "$local_dir/$e" -nt "$r" ] && printf '%s\n' "$e" >>"$xhits"
                    done <"$r"
                    cat "$r" >>"$hits.pulled"
                done
                LC_ALL=C sort -u -o "$xhits" "$xhits"
                LC_ALL=C comm -12 "$hits" "$xhits" >"$xhits.new" && mv -f "$xhits.new" "$xhits"
                cat "$manifests_local"/local-*.list | LC_ALL=C sort -u \
                    | LC_ALL=C comm -23 "$hits" - >"$hits.new" && mv -f "$hits.new" "$hits"
            fi
            LC_ALL=C comm -23 "$list.sorted" "$known" >"$list"
        fi
        rm -f "$known" "$list.sorted" "$hits.new" "$xhits.new" "$hits.pulled"
        if [ -s "$xhits" ]; then
            upload_manifest "$xhits" "xhit-" && say "push: $(wc -l <"$xhits") cross-host hit(s) reported" \
                || say "push: the cross-host hit manifest did not go up; the NAS sees those entries as older"
        fi
        # WHO PUSHES (phase-596 W6, 2026-12-05). A Rust key carries the
        # checkout path until W6b, so an entry compiled in an agent worktree
        # is one nobody else can hit: measured, the two agent hosts that
        # pushed sent ~250 GiB a day, the runners 26.5 GiB in all. Data goes
        # up only from a runner job (GITHUB_ACTIONS=true) or a host whose
        # config opts in because it builds at a shared path
        # (NROS_SHARED_CACHE_PUSH=1), the same_path_host test the pull uses;
        # every other host sends no data, and still reports its hits above
        # (a cross-host one only if NROS_SHARED_CACHE_PULL_MAX made it pull).
        # NROS_SHARED_CACHE_PUSH=0 turns a runner off.
        if ! same_path_host; then
            say "push: no data from a worktree-path host (entries from a worktree path hit nowhere else until W6b; NROS_SHARED_CACHE_PUSH=1 opts a same-path host in)"
            keep_stamp "$stamp"; clear_local_records
            rm -f "$hits" "$xhits" "$list"
            exit 0
        fi
        if [ -s "$hits" ]; then
            upload_manifest "$hits" "hit-" || say "push: the hit manifest ($(wc -l <"$hits") names) did not go up; the NAS sees them as older"
        fi
        rm -f "$hits" "$xhits"
        n=$(wc -l <"$list")
        if [ "$n" -eq 0 ]; then
            say "push: nothing new since the last sync"
            keep_stamp "$stamp"; clear_local_records
        elif push_chunks "$list" "$n"; then
            keep_stamp "$stamp"; clear_local_records
        else
            rm -f "$stamp"
        fi
        rm -f "$list"
        ;;
    seed)
        # Once per remote: a manifest naming every entry this host has. Run it
        # on a host that pushed (or pulled) the remote's existing entries, so
        # pulls stop listing the whole tree. A name the remote lacks is skipped
        # by every pull (`--ignore-missing-args`), so a wider list is harmless.
        list="$(mktemp)"
        list_local >"$list"
        n=$(wc -l <"$list")
        if upload_manifest "$list" "seed-"; then
            say "seed: a manifest of $n entries is on $remote"
        fi
        rm -f "$list"
        ;;
    evict)
        # NAS eviction (#5202, user ruling 2026-12-05): dry run by default;
        # `--apply` only on the host whose config sets NROS_SHARED_CACHE_EVICTOR=1.
        # Rule and safety: scripts/build/shared-cache-evict.py.
        shift
        NROS_SHARED_CACHE_RSH="$ssh_cmd" NROS_SHARED_CACHE_REMOTE="$remote" \
            python3 "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)/shared-cache-evict.py" "$@"
        exit $?
        ;;
    status)
        say "on: $local_dir <-> $remote (port $SCCACHE_SERVER_PORT, basedirs: ${SCCACHE_BASEDIRS:-unset})"
        # #6452 -- a server whose TMPDIR is gone fails every compile with "Failed
        # to create temp dir", which names neither. Say it here, and refuse.
        if gone="$(nros_sccache_server_tmpdir_gone "$SCCACHE_SERVER_PORT")"; then
            say "ERROR: the sccache server on port $SCCACHE_SERVER_PORT was started with TMPDIR=$gone, which no longer exists, so every compile through it fails (\"Failed to create temp dir\"). Restart it with no build running: scripts/build/shared-cache.sh stop (the next compile starts a new one with a stable TMPDIR)."
            exit 1
        fi
        stats="$("$sccache" --show-stats 2>/dev/null)" || stats=""
        printf '%s\n' "$stats" | grep -E 'Cache hits|Cache misses|Cache location|Cache size|Base directories' || true
        say "scope: Rust objects hit only at the same checkout path (here: $(git rev-parse --show-toplevel 2>/dev/null || pwd)); C/C++ objects hit across paths"
        loc="$(printf '%s\n' "$stats" | sed -n 's/^Cache location *Local disk: *"\{0,1\}\([^"]*\)"\{0,1\}$/\1/p')"
        if [ -n "$loc" ] && [ "${loc%/}" != "$local_dir" ]; then
            say "WARNING: the server on port $SCCACHE_SERVER_PORT caches in $loc, not $local_dir; stop it (\`SCCACHE_SERVER_PORT=$SCCACHE_SERVER_PORT sccache --stop-server\`) with no build running"
        fi
        ;;
    zero|stop)
        # nano-ros's own server, by its port: a bare `sccache --zero-stats`
        # or `--stop-server` reaches the DEFAULT port, i.e. another server.
        if [ "$verb" = zero ]; then "$sccache" --zero-stats >/dev/null 2>&1; else "$sccache" --stop-server >/dev/null 2>&1; fi \
            || say "$verb: no server on port $SCCACHE_SERVER_PORT"
        ;;
    *)
        echo "usage: shared-cache.sh pull | push | seed | status | zero | stop | evict [--apply|--measure]" >&2
        exit 2
        ;;
esac
exit 0
