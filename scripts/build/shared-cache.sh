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
#     directory, diffs the union of its lists against a local listing, and
#     sends the missing names with `--files-from` (#5202: a whole-tree
#     `rsync --ignore-existing` makes both sides list every entry, and on 241 it
#     hit the wall timeout four times in a day, 15 minutes before each gate).
#     With no manifest on the remote yet it falls back to that whole-tree pull;
#     `shared-cache.sh seed` uploads one host's full listing once to start
#     them. A pull's wall time is NROS_SHARED_CACHE_PULL_TIMEOUT (300 s): what
#     it does not finish is fetched by the next one, since nothing it already
#     has is sent again. sccache sizes its cache when its server STARTS, so
#     the pull stops the server first and restarts it after. It does that only
#     when no rustc/cc of this user is running; otherwise it pulls without the
#     restart, which still serves the new entries but leaves the size
#     accounting stale until the next start.
#   * PUSH  after a build, ONLY the entries written since the last sync: the
#     ones newer than a marker file the last successful pull or push left,
#     sent with `--files-from`. A push of the whole dir is a 30 GiB first push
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
# Usage: shared-cache.sh pull | push | seed | status | zero | stop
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

if [ -z "$remote" ]; then
    say "off (no NROS_SHARED_CACHE_REMOTE in $conf)"
    exit 0
fi
if [ -z "$sccache" ]; then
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
# Entries newer than this were written since the last successful sync. The
# sync's own files share the prefix and are never sent.
marker="$local_dir/.nros-shared-cache-synced"
# The manifests: under the remote, and their local copies. The local copy
# shares the sync's file prefix, so no push or listing ever sends it.
manifests_remote="${remote}.nros-manifests/"
manifests_local="$local_dir/.nros-shared-cache-manifests"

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

# A stamp taken BEFORE a sync starts becomes the marker only if the sync
# succeeds, so an entry written during a sync, or a failed sync's entries,
# are still "new" next time.
new_stamp() { mktemp "$local_dir/.nros-shared-cache-stamp.XXXXXX"; }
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
    name="${kind}$(hostname -s 2>/dev/null || echo host)-$(date -u +%Y%m%dT%H%M%SZ)-$$.list"
    mkdir -p "$stage/.nros-manifests"
    cp "$list" "$stage/.nros-manifests/$name"
    sync_dir "manifest $name -> $remote" -R "$stage/./.nros-manifests/$name" "$remote" || rc=$?
    rm -rf "$stage"
    return "$rc"
}

case "$verb" in
    pull)
        restart=0
        if busy; then
            say "a compiler is running: pulling without restarting the sccache server"
        else
            "$sccache" --stop-server >/dev/null 2>&1 || true
            restart=1
        fi
        stamp="$(new_stamp)" || stamp=""
        ok=0
        sync_wall="$pull_wall"
        mkdir -p "$manifests_local"
        # The manifests first: small, and only the ones this host lacks.
        mrc=0
        sync_dir "pull manifests $manifests_remote -> $manifests_local" \
            "$manifests_remote" "$manifests_local/" || mrc=$?
        if [ "$mrc" -eq 0 ] && compgen -G "$manifests_local/*.list" >/dev/null; then
            want="$(mktemp)"; have="$(mktemp)"; missing="$(mktemp)"
            cat "$manifests_local"/*.list | LC_ALL=C sort -u >"$want"
            list_local >"$have"
            LC_ALL=C comm -13 "$have" "$want" >"$missing"
            n=$(wc -l <"$missing")
            if [ "$n" -eq 0 ]; then
                say "pull: nothing missing ($(wc -l <"$want") entries in $(ls "$manifests_local"/*.list | wc -l) manifest(s))"
                ok=1
            elif sync_dir "pull $n missing entries $remote -> $local_dir" \
                    --ignore-missing-args --files-from="$missing" "$remote" "$local_dir/"; then
                ok=1
            fi
            rm -f "$want" "$have" "$missing"
        elif [ "$mrc" -eq 0 ] || [ "$mrc" -eq 23 ]; then
            # No manifest on the remote yet (rsync's 23: the dir is absent).
            say "pull: no manifests on $remote yet; pulling the whole tree (seed them once: shared-cache.sh seed)"
            sync_dir "pull $remote -> $local_dir" --exclude=/.nros-manifests/ "$remote" "$local_dir/" && ok=1
        fi
        unset sync_wall
        if [ "$ok" = 1 ]; then
            [ -n "$stamp" ] && keep_stamp "$stamp"
        else
            rm -f "$stamp"
        fi
        # Whether or not the pull succeeded: the fallback is the local
        # DEDICATED cache, never another dir. The server is nano-ros's own
        # (its port, dir and basedirs come from nros_shared_cache_env, as for
        # every compile), so a start that finds it already running ("Address
        # in use") means a nano-ros compile started it with the same
        # environment, which is fine.
        if [ "$restart" = 1 ]; then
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
        list="$(mktemp)"
        newer=()
        [ -e "$marker" ] && newer=(-newer "$marker")
        if ! find "$local_dir" -type f "${newer[@]}" ! -path "$manifests_local/*" \
                ! -name '.nros-shared-cache-*' -printf '%P\n' >"$list"; then
            say "push skipped: could not list $local_dir"
            rm -f "$stamp" "$list"; exit 0
        fi
        n=$(wc -l <"$list")
        if [ "$n" -eq 0 ]; then
            say "push: nothing new since the last sync"
            keep_stamp "$stamp"
        elif sync_dir "push $n new entries $local_dir -> $remote" --files-from="$list" "$local_dir/" "$remote" \
                && upload_manifest "$list" ""; then
            keep_stamp "$stamp"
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
    status)
        say "on: $local_dir <-> $remote (port $SCCACHE_SERVER_PORT, basedirs: ${SCCACHE_BASEDIRS:-unset})"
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
        echo "usage: shared-cache.sh pull | push | seed | status | zero | stop" >&2
        exit 2
        ;;
esac
exit 0
