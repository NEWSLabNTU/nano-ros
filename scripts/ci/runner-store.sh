#!/usr/bin/env bash
#
# Inspect and reset the contained runner's persistent stores.
#
# WHY THIS EXISTS. `runner-container.sh` gives the ephemeral runner four named
# volumes. Three are caches; the fourth (`nros-runner-nros`) is the SDK store
# `nros setup` writes, and persisting it is what makes a label like
# `nros-sdk-zephyr` true across containers instead of re-provisioned per job.
#
# A store that persists is a store that can rot — the same trade
# `runner-sweep.sh` records for the bare-host runner ("a self-hosted runner is
# fast because it is PERSISTENT; that is the same property that lets it rot").
# The bake alternative has no rot but goes stale silently when
# `nros-sdk-index.toml` moves. Persist plus a reset verb is the trade we took,
# and this is the second half of it. Without a way back, "persist" means
# "accumulate".
#
# THE STORES ARE BIND-BACKED ON PURPOSE. Each volume is a `local` volume with
# `o=bind` onto a real directory, so every one of them is readable, measurable
# and removable with ordinary file tools. An anonymous volume under
# `/var/lib/docker` is none of those things without docker's help, and a store
# you cannot inspect is one nobody audits.
#
# Usage:
#   scripts/ci/runner-store.sh                 # report: path, size, backing disk
#   scripts/ci/runner-store.sh --ensure        # create dirs + ACLs + volumes
#   scripts/ci/runner-store.sh --reset <name>  # wipe ONE store's contents
#   scripts/ci/runner-store.sh --reset-all     # wipe every store's contents
#   scripts/ci/runner-store.sh --reap          # delete what --drop-job put aside
#
# `--ensure` is idempotent and is what `runner-container.sh` calls before it
# starts anything, so the storage a container needs is never a manual step
# someone can forget. It does three things per store: create the directory,
# grant the container's UID access by ACL, and create the bind-backed volume.
#
# ACL RATHER THAN chmod. The container runs as `RUNNER_UID` (1001 by default),
# the directory is owned by the operator, and the two are different users. The
# alternatives are worse in both directions: `chmod 0777` opens the store to
# everyone on the box, and `chown` needs root — which this repo never takes.
# `setfacl -m u:<uid>:rwx` grants exactly one UID exactly what it needs, and the
# `-d` default entry makes files the container CREATES inherit it, without which
# the second job fails on the first job's leftovers.
#
# THE UID IS MEASURED, NOT ASSUMED. It comes from the built image when one
# exists (`id -u` inside it), because that is the number that will actually
# write; the Dockerfile's ARG default is only the fallback for a first run.
# Getting this wrong is silent until a job writes, and then it is EACCES four
# layers from the cause.
#
# `--reset` clears CONTENTS and keeps the directory, its ACLs and the volume, so
# a reset store is immediately usable. Removing the volume instead would drop
# the ACL grant that lets the container's UID write, and the next start would
# fail somewhere less obvious than here.
set -euo pipefail

# There is no `work` store any more (#5203): a job's `_work` is per container
# (`jobs/<name>`, below), and the run-matrix fixture tree lives in it, so it
# goes with the job (the user's ruling, 2026-12-05: every job starts clean).
# There is no `fixtures` store either. A host that ran an older runner still
# has `work`, `work-queue`, `fixtures` and `fixtures-queue` directories and
# volumes; removing them is the operator's call, once the new runner runs.
#
# A job's `_work` is NOT an anonymous volume, though it was in #5203's first
# version: an anonymous volume lives under the ENGINE's data root
# (/var/lib/docker, on `/`), while this store root is the disk an operator
# chose for runner data (241: /mnt/toshiba, 3.1 TB, against a `/` that fell
# to 40 GB the same day). So each runner container gets its own `_work`
# under `$ROOT/jobs/<container name>`, as the bind volume
# `nros-runner-job-<name>`: `--fresh-job` empties and recreates it before a
# start, and `--drop-job` removes it after the container exits.
STORES=(cargo rustup local cmake sccache nros src)
ROOT="${NROS_RUNNER_STORE_ROOT:-$HOME/nros-runner}"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=scripts/lib/grep-q.sh
. "$REPO_ROOT/scripts/lib/grep-q.sh"
IMAGE="${NROS_RUNNER_IMAGE:-nano-ros-runner:local}"

die() { echo "runner-store: $*" >&2; exit 1; }

# ANY container of the runner image, whatever it was named — the name is the
# operator's choice now (scripts/lib/runner-name.sh), never a literal.
running() { docker ps --filter "ancestor=$IMAGE" --format '{{.Names}}' 2>/dev/null | grep -q . ; }

report() {
    echo "runner-store: root=$ROOT"
    printf '  %-10s %-8s %-46s %s\n' STORE SIZE PATH VOLUME
    for s in "${STORES[@]}"; do
        local p="$ROOT/$s" size="-" vol="-"
        [ -d "$p" ] && size="$(du -sh "$p" 2>/dev/null | cut -f1)"
        docker volume inspect "nros-runner-$s" >/dev/null 2>&1 && vol="nros-runner-$s"
        printf '  %-10s %-8s %-46s %s\n' "$s" "$size" "$p" "$vol"
    done
    [ -d "$ROOT/trash" ] && printf '  %-10s %-8s %-46s %s\n' trash "$(du -sh "$ROOT/trash" 2>/dev/null | cut -f1)" "$ROOT/trash" "dropped job dirs the reaper has not deleted yet"
    [ -d "$ROOT/jobs" ] && printf '  %-10s %-8s %-46s %s\n' jobs "$(du -sh "$ROOT/jobs" 2>/dev/null | cut -f1)" "$ROOT/jobs" "nros-runner-job-<name> (one per container)"
    echo
    df -h "$ROOT" 2>/dev/null | tail -1 | sed 's/^/  backing disk: /'
}

reset_one() {
    local s="$1" p="$ROOT/$1"
    case " ${STORES[*]} " in *" $s "*) ;; *) die "unknown store '$s' (have: ${STORES[*]})" ;; esac
    [ -d "$p" ] || die "no such store directory: $p"
    # Refuse while a container holds it. A wipe under a running job is a
    # confusing failure two layers away, not a clean error here.
    running && die "a runner container ($IMAGE) is running — stop it before resetting a store"
    local before; before="$(du -sh "$p" 2>/dev/null | cut -f1)"
    find "$p" -mindepth 1 -maxdepth 1 -exec rm -rf {} + 2>/dev/null || true
    echo "runner-store: reset $s ($before -> $(du -sh "$p" 2>/dev/null | cut -f1)); dir, ACLs and volume kept"
}

# The UID that will write these stores. Measured from the image when it exists.
container_uid() {
    if [ -n "${NROS_RUNNER_UID:-}" ]; then echo "$NROS_RUNNER_UID"; return; fi
    local u
    u="$(docker run --rm --entrypoint id "$IMAGE" -u 2>/dev/null || true)"
    case "$u" in ''|*[!0-9]*) ;; *) echo "$u"; return ;; esac
    # No image yet: fall back to the Dockerfile's ARG default, read rather than
    # hardcoded a second time here.
    local df="$REPO_ROOT/ci/docker/runner/Dockerfile" d=""
    [ -f "$df" ] && d="$(sed -n 's/^ARG RUNNER_UID=\([0-9]\+\).*/\1/p' "$df" | head -1)"
    echo "${d:-1001}"
}

ensure_volume() {
    local s="$1" p="$2"
    if docker volume inspect "nros-runner-$s" >/dev/null 2>&1; then
        local dev; dev="$(docker volume inspect "nros-runner-$s" --format '{{.Options.device}}' 2>/dev/null || true)"
        [ "$dev" = "$p" ] || echo "  WARN nros-runner-$s is backed by '${dev:-<not a bind>}', not $p — remove it to re-point" >&2
    else
        docker volume create --driver local \
            --opt type=none --opt o=bind --opt device="$p" \
            "nros-runner-$s" >/dev/null
    fi
}

# grant <dir>: the container uid and the operator reach it, and everything
# created under it, by ACL (the same three entries `ensure` sets on a store).
grant() {
    local p="$1" uid="$2"
    setfacl -m "u:$uid:rwx" "$p"
    setfacl -d -m "u:$uid:rwx" "$p"
    setfacl -d -m "u:$(id -u):rwx" "$p"
}

job_vol() { printf 'nros-runner-job-%s\n' "$1"; }

# remove_tree <dir>: remove a directory a runner container wrote into.
# The host's `rm -rf` is not enough. A job's checkout creates directories owned
# by the container uid with mode 0755, and that mode narrows the ACL mask to
# r-x, so the operator's ACL entry (granted rwx by `grant`) becomes effective
# r-x and the operator cannot unlink anything inside them. On 2026-12-07 that
# failed `--fresh-job` after the first real job, so the queue runner's next
# three containers exited 1 and its loop stopped. What the host cannot remove
# is removed inside a throwaway container AS the container uid: owner bits
# apply to it, not the mask. No network, no capabilities, only that one
# directory mounted. Returns non-zero, naming the path, if anything is left
# (#5677).
remove_tree() {
    local p="$1" uid
    [ -e "$p" ] || return 0
    rm -rf "$p" 2>/dev/null && return 0
    uid="$(container_uid)"
    docker run --rm --network none --cap-drop ALL --user "$uid" -v "$p:/w" \
        --entrypoint /bin/sh "$IMAGE" -c 'find /w -mindepth 1 -delete' >/dev/null 2>&1 || true
    rm -rf "$p" 2>/dev/null || true
    [ ! -e "$p" ] || { echo "runner-store: could not remove all of $p (neither as $(id -un) nor as uid $uid)" >&2; return 1; }
}

# --drop-job <name>: remove a container's `_work` volume and its directory.
# Idempotent; refuses while a container of that name is running, since that is
# a live job's checkout.
#
# #6193 -- the drop is on the path between "job finished" and "next runner
# registered", and on a slow disk an `rm -rf` of a job tree sat in disk wait
# for minutes while the merge queue's only runner was unregistered. So the dir
# is RENAMED aside into `$ROOT/trash/` (same filesystem: instant) and deleted
# by a detached, low-priority reaper. `NROS_RUNNER_REAP=sync` deletes in the
# foreground instead (the tests, and an operator who wants the status).
TRASH="$ROOT/trash"
REAP_LOG="${NROS_RUNNER_REAP_LOG:-${XDG_STATE_HOME:-$HOME/.local/state}/nano-ros/runner-reap.tsv}"

drop_job() {
    local name="$1" p="$ROOT/jobs/$1"
    case "$name" in ''|*/*|.*) die "bad container name '$name'" ;; esac
    local live
    live="$(docker ps --filter "name=^${name}\$" --format '{{.Names}}' 2>/dev/null || true)"
    case $'\n'"$live"$'\n' in
        *$'\n'"$name"$'\n'*) die "container $name is running; its _work is a live job's checkout" ;;
    esac
    docker volume rm -f "$(job_vol "$name")" >/dev/null 2>&1 || true
    [ -e "$p" ] || return 0
    mkdir -p "$TRASH"
    local aside; aside="$TRASH/$name.$(date -u +%Y%m%dT%H%M%SZ).$$"
    # A rename that fails (it should not: same root) falls back to deleting in
    # place, which is slow but never leaves the job dir behind.
    mv -T "$p" "$aside" 2>/dev/null || { remove_tree "$p"; return; }
    start_reaper
}

# Delete the trash: detached from the caller, so the loop does not wait on it
# and a loop restart does not kill it. Leftovers of a killed reaper stay in
# the trash; the next drop's reaper, or `--retire`'s, takes them.
start_reaper() {
    if [ "${NROS_RUNNER_REAP:-}" = sync ]; then
        reap
    else
        setsid nohup "${BASH_SOURCE[0]}" --reap >/dev/null 2>&1 < /dev/null &
    fi
}

# --reap: delete everything in the trash, one entry at a time, at the lowest
# CPU and I/O priority. One reaper per store root (a lock); a reaper that
# finds the lock held exits, since the holder loops until the trash is empty.
# Logs each entry's size and delete time (#6193: how big a job's `_work` gets).
reap() {
    [ -d "$TRASH" ] || return 0
    local rc=0 d bytes t0 res left=" " more
    while :; do
        exec 9>"$TRASH/.reap.lock"
        flock -n 9 || return 0
        command -v ionice >/dev/null 2>&1 && { ionice -c 3 -p $$ >/dev/null 2>&1 || true; }
        renice -n 19 -p $$ >/dev/null 2>&1 || true
        mkdir -p "$(dirname "$REAP_LOG")" 2>/dev/null || true
        [ -s "$REAP_LOG" ] || printf 'time\tentry\tbytes\tseconds\tresult\n' > "$REAP_LOG" 2>/dev/null || true
        for d in "$TRASH"/*/; do
            [ -d "$d" ] || continue
            d="${d%/}"
            # A dir that could not be removed is reported once (remove_tree
            # names it) and not retried in this run.
            case "$left" in *" $d "*) continue ;; esac
            bytes="$(du -sb "$d" 2>/dev/null | cut -f1)" || bytes=""
            t0="$(date +%s)"
            if remove_tree "$d"; then res=removed; else res=left; rc=1; left+="$d "; fi
            printf '%s\t%s\t%s\t%s\t%s\n' "$(date -u +%FT%TZ)" "$(basename "$d")" \
                "${bytes:-?}" "$(( $(date +%s) - t0 ))" "$res" >> "$REAP_LOG" 2>/dev/null || true
        done
        # Release, then look once more: an entry a drop added while this held
        # the lock found it held and left it to this reaper.
        exec 9>&-
        more=0
        for d in "$TRASH"/*/; do
            [ -d "$d" ] || continue
            case "$left" in *" ${d%/} "*) ;; *) more=1 ;; esac
        done
        [ "$more" -eq 1 ] || break
    done
    return "$rc"
}

# --retire [--check]: remove what earlier runner designs left on this host, so
# no human step keeps the disk bounded (the user's ruling, 2026-12-05: "the
# runner clean up process should be automated. Otherwise, the leftover files
# will grow over time"). Run by runner-loop-container.sh before every job.
#
#   * RETIRED stores: `work` / `work-queue` (the shared `_work`, before
#     per-container `_work`) and `fixtures` / `fixtures-queue` (the warm
#     fixture tree, retired when every job started clean). Each is removed,
#     volume and directory, once NO container (running or stopped) mounts it;
#     a volume backed by anything but this root's own directory is reported
#     and left alone, since it is not ours to judge.
#   * ORPHANED job dirs: `jobs/<name>` with no container of that name, left by
#     a loop that was killed or renamed. A live container's is never touched.
#
# Deleting an earlier design's data needs the user's OK ONCE per host, before
# the first run (the same ruling). That OK is recorded as the file
# `${XDG_CONFIG_HOME:-~/.config}/nano-ros/runner-retire-ok`; without it this
# prints what it would remove, with sizes, and removes nothing. Orphaned job
# dirs need no OK: they are this design's own per-job output.
RETIRED=(work work-queue fixtures fixtures-queue)
RETIRE_OK="${NROS_RUNNER_RETIRE_OK_FILE:-${XDG_CONFIG_HOME:-$HOME/.config}/nano-ros/runner-retire-ok}"

retire() {
    local check="${1:-}" s v p dev users size apply=1
    [ "$check" = --check ] && apply=0
    if [ "$apply" -eq 1 ] && [ ! -f "$RETIRE_OK" ]; then
        apply=0
        echo "runner-store: retired stores are listed, not removed: no $RETIRE_OK (the user's one-time OK)"
    fi
    for s in "${RETIRED[@]}"; do
        v="nros-runner-$s" p="$ROOT/$s" dev=""
        if docker volume inspect "$v" >/dev/null 2>&1; then
            dev="$(docker volume inspect "$v" --format '{{.Options.device}}' 2>/dev/null || true)"
            if [ "$dev" != "$p" ]; then
                echo "runner-store: $v is backed by '${dev:-<not a bind>}', not $p: left alone"
                continue
            fi
            users="$(docker ps -a --filter "volume=$v" --format '{{.Names}}' 2>/dev/null | tr '\n' ' ')"
            if [ -n "${users// /}" ]; then
                echo "runner-store: $v is still mounted by: $users- kept until that container is gone"
                continue
            fi
        elif [ ! -d "$p" ]; then
            continue
        fi
        # #5676: `du` exits non-zero when it cannot read part of a tree
        # the container wrote, and an `|| echo 0` after the pipeline then
        # appended a second value. The size is a lower bound in that case.
        size=0
        if [ -d "$p" ]; then
            local out="" whole=1
            out="$(du -sh "$p" 2>/dev/null)" || whole=0
            size="${out%%$'\t'*}"
            [ "$whole" -eq 1 ] || size="at least ${size:-0}"
        fi
        if [ "$apply" -eq 1 ]; then
            docker volume rm "$v" >/dev/null 2>&1 || true
            if remove_tree "$p"; then
                echo "runner-store: retired $s ($size): volume $v and $p removed"
            fi
        else
            echo "runner-store: would retire $s ($size): volume $v and $p"
        fi
    done
    local d name names
    for d in "$ROOT"/jobs/*/; do
        [ -d "$d" ] || continue
        name="$(basename "$d")"
        names="$(docker ps -a --filter "name=^${name}\$" --format '{{.Names}}' 2>/dev/null)" || names=""
        # A grep that fails to run stops the script (nros_grep_q), never
        # reads as "no such container" and drops a live job's dir.
        if nros_grep_q -x "$name" <<<"$names"; then continue; fi
        if [ "$check" = --check ]; then
            echo "runner-store: would drop the orphaned job dir $d"
        else
            drop_job "$name"
            echo "runner-store: dropped the orphaned job dir $d (no container named $name)"
        fi
    done
    # #6193 -- what a killed reaper left in the trash: reaped in the
    # background like any drop, never waited on here.
    if [ "$check" != --check ] && [ -n "$(find "$TRASH" -mindepth 1 -maxdepth 1 -type d -print -quit 2>/dev/null)" ]; then
        start_reaper
    fi
}

# --fresh-job <name>: an EMPTY `_work` for the container about to start, on the
# store root, as a bind volume.
fresh_job() {
    local name="$1" uid
    drop_job "$name"
    command -v setfacl >/dev/null 2>&1 || die "setfacl not found (install acl)"
    uid="$(container_uid)"
    mkdir -p "$ROOT/jobs/$name"
    grant "$ROOT/jobs/$name" "$uid"
    docker volume create --driver local \
        --opt type=none --opt o=bind --opt device="$ROOT/jobs/$name" \
        "$(job_vol "$name")" >/dev/null
    echo "runner-store: fresh _work for $name at $ROOT/jobs/$name"
}


ensure() {
    local uid; uid="$(container_uid)"
    command -v setfacl >/dev/null 2>&1 || die "setfacl not found — install acl, or the container's UID cannot be granted access without chmod 0777"
    echo "runner-store: ensuring stores under $ROOT for container uid $uid"
    for s in "${STORES[@]}"; do
        local p="$ROOT/$s"
        # Only a directory's OWNER may set its ACL. Three owners are possible:
        #   - ours: set the ACL below, as always;
        #   - the CONTAINER's uid: Docker copies an image directory into an
        #     EMPTY named volume on its first mount and gives the target the
        #     image directory's owner. The container then reaches it by
        #     ownership, no ACL needed, so it is left alone. Host 241,
        #     2026-11-14: `work-queue` became uid 1001's on the queue
        #     runner's first job, filled with 37 GB of job trees, and every
        #     later start died here on "setfacl: Operation not permitted",
        #     three times, after which the loop stopped and the runner
        #     deregistered for 15 hours;
        #   - anyone else: an empty dir holds nothing and is recreated as
        #     ours; a non-empty one is somebody's data, so this stops and
        #     names it.
        if [ -d "$p" ] && [ "$(stat -c %u "$p")" != "$(id -u)" ]; then
            local owner; owner="$(stat -c %u "$p")"
            if [ "$owner" = "$uid" ]; then
                echo "  $s: owned by the container uid $uid already; it needs no ACL"
                ensure_volume "$s" "$p"
                continue
            elif rmdir "$p" 2>/dev/null; then
                echo "  $s: recreated (was an empty dir owned by uid $owner, whose ACL only that uid could set)"
            else
                die "$p is owned by uid $owner, which is neither $(id -u) nor the container uid $uid, and is not empty, so its ACL cannot be set here. Move its contents out as uid $owner, remove the dir, and re-run --ensure"
            fi
        fi
        mkdir -p "$p"
        # Access entry for the running container, plus DEFAULT entries so what
        # it creates stays reachable to both it and the operator.
        grant "$p" "$uid"
        ensure_volume "$s" "$p"
        printf '  %-10s %s\n' "$s" "$p"
    done
    mkdir -p "$ROOT/jobs"
    echo "runner-store: ready"
}

case "${1:-}" in
    ""|--report) report ;;
    --ensure)    ensure ;;
    --fresh-job) fresh_job "${2:?--fresh-job needs the container name}" ;;
    --drop-job)  drop_job "${2:?--drop-job needs the container name}" ;;
    --reap)      reap ;;
    --retire)    retire "${2:-}" ;;
    --reset)     reset_one "${2:?--reset needs a store name (${STORES[*]})}" ;;
    --reset-all) running && die "a runner container ($IMAGE) is running — stop it first"
                 for s in "${STORES[@]}"; do reset_one "$s"; done ;;
    *)           die "unknown argument '$1' (--report | --ensure | --fresh-job <name> | --drop-job <name> | --reap | --retire [--check] | --reset <name> | --reset-all)" ;;
esac
