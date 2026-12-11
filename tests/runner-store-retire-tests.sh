#!/usr/bin/env bash
# #5203 -- `runner-store.sh --retire` (and #6193's `--drop-job` / `--reap`): earlier runner designs' stores and
# orphaned job dirs are removed automatically once nothing mounts them, and
# only after the user's one-time OK for the earlier designs' data.
#
# A stub `docker` on PATH stands in for the engine: volumes, their bind
# devices, the containers that mount them and container names are files
# under the sandbox, so every decision is checked without touching a real
# engine.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
t="$(mktemp -d)"
trap 'rm -rf "$t"' EXIT
fail=0
ok()  { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; fail=1; }

mkdir -p "$t/bin" "$t/vols" "$t/users" "$t/containers"
cat > "$t/bin/docker" <<'STUB'
#!/usr/bin/env bash
S="$STUB_STATE"
case "$1 $2" in
    "volume inspect")
        [ -f "$S/vols/$3" ] || exit 1
        case "$*" in *Options.device*) cat "$S/vols/$3" ;; esac ;;
    "volume rm")
        for a in "${@:3}"; do [ "$a" = -f ] || rm -f "$S/vols/$a"; done ;;
    "volume create") exit 0 ;;
    "run --rm")
        # A throwaway container as the container uid: the stub plays that uid
        # by restoring write permission, then deletes the mounted dir's
        # contents. STUB_RUN=fail plays a container that removes nothing.
        [ "${STUB_RUN:-}" = fail ] && exit 0
        for a in "$@"; do case "$a" in *:/w) d="${a%:/w}"; find "$d" -mindepth 1 -delete ;; esac; done ;;
    "ps -a"|"ps --filter")
        f=""; for a in "$@"; do case "$a" in volume=*|name=*) f="$a" ;; esac; done
        case "$f" in
            volume=*) [ ! -f "$S/users/${f#volume=}" ] || cat "$S/users/${f#volume=}" ;;
            name=*) n="${f#name=^}"; n="${n%\$}"
                    # `ps` without -a is the running check: nothing runs here.
                    [ "$2" = -a ] && [ -f "$S/containers/$n" ] && echo "$n" ;;
        esac ;;
esac
exit 0
STUB
chmod +x "$t/bin/docker"
# The host cannot delete a tree marked LOCKED (a container-written 0755 tree
# narrows the ACL mask; a read-only directory would not stop root, which is
# what CI runs as). Everything else goes to the real rm.
cat > "$t/bin/rm" <<'STUB'
#!/usr/bin/env bash
for a in "$@"; do
    case "$a" in -*) continue ;; esac
    if [ -e "$a" ] && [ -n "$(find "$a" -name LOCKED -print -quit 2>/dev/null)" ]; then
        echo "rm: cannot remove '$a': Permission denied" >&2; exit 1
    fi
done
exec /bin/rm "$@"
STUB
# #6268 -- the reaper stamps each log line with `date -u +%FT%TZ` AFTER the
# delete. STUB_REAP_DELAY holds that call, so a test can widen the window in
# which the trash is already empty but the entry's line is not yet written
# (the window a loaded host hit).
real_date="$(command -v date)"
cat > "$t/bin/date" <<STUB
#!/usr/bin/env bash
if [ -n "\${STUB_REAP_DELAY:-}" ] && [ "\$*" = "-u +%FT%TZ" ]; then sleep "\$STUB_REAP_DELAY"; fi
exec "$real_date" "\$@"
STUB
chmod +x "$t/bin/date"
chmod +x "$t/bin/rm"

root="$t/root"
reset() {
    rm -rf "$root" "$t/vols" "$t/users" "$t/containers"
    mkdir -p "$t/vols" "$t/users" "$t/containers"
    for s in work work-queue fixtures-queue; do mkdir -p "$root/$s/x"; echo data > "$root/$s/x/f"; done
    mkdir -p "$root/fixtures/x" "$root/jobs/live/_temp" "$root/jobs/gone/_temp"
    echo "$root/work" > "$t/vols/nros-runner-work"
    echo "$root/work-queue" > "$t/vols/nros-runner-work-queue"
    echo /elsewhere/fixtures > "$t/vols/nros-runner-fixtures"      # not ours
    echo old-queue-runner > "$t/users/nros-runner-work-queue"       # still mounted
    : > "$t/containers/live"
}
store() {
    STUB_STATE="$t" PATH="$t/bin:$PATH" NROS_RUNNER_STORE_ROOT="$root" NROS_RUNNER_UID=4242 \
        NROS_RUNNER_RETIRE_OK_FILE="$t/retire-ok" NROS_RUNNER_REAP_LOG="$t/reap.tsv" \
        bash "$here/scripts/ci/runner-store.sh" "$@" 2>&1
}
# The retire cases reap in the foreground, so what they assert is settled.
run() { NROS_RUNNER_REAP=sync store --retire "$@"; }

# 1. Without the user's OK: listed, nothing of an earlier design removed.
reset; rm -f "$t/retire-ok"
out="$(run)"
if [ -d "$root/work/x" ] && [ -f "$t/vols/nros-runner-work" ] \
   && [[ "$out" == *"would retire work "* ]] && [[ "$out" == *"one-time OK"* ]]; then
    ok "without the one-time OK an unused earlier store is listed, not removed"
else
    bad "no-OK run removed or did not list: $out"
fi
[ ! -d "$root/jobs/gone" ] && [ -d "$root/jobs/live" ] \
    && ok "an orphaned job dir is dropped without the OK (this design's own output); a live one is kept" \
    || bad "job dirs: gone=$( [ -d "$root/jobs/gone" ] && echo kept || echo dropped ) live=$( [ -d "$root/jobs/live" ] && echo kept || echo dropped )"

# 2. With the OK: unused and ours goes; in use, or not ours, stays.
reset; : > "$t/retire-ok"
out="$(run)"
[ ! -e "$root/work" ] && [ ! -f "$t/vols/nros-runner-work" ] \
    && ok "an unused earlier store is removed, volume and directory" || bad "work not retired: $out"
[ -d "$root/work-queue/x" ] && [ -f "$t/vols/nros-runner-work-queue" ] && [[ "$out" == *"still mounted by: old-queue-runner"* ]] \
    && ok "a store a container still mounts is kept, and says by whom" || bad "work-queue: $out"
[ -d "$root/fixtures/x" ] && [ -f "$t/vols/nros-runner-fixtures" ] && [[ "$out" == *"/elsewhere/fixtures"*"left alone"* ]] \
    && ok "a volume backed by another directory is left alone" || bad "fixtures: $out"
[ ! -e "$root/fixtures-queue" ] \
    && ok "an earlier store's directory with no volume is removed" || bad "fixtures-queue dir kept: $out"

# 3. --check removes nothing, even with the OK.
reset; : > "$t/retire-ok"
out="$(run --check)"
[ -d "$root/work/x" ] && [ -d "$root/jobs/gone" ] && [[ "$out" == *"would retire work "* ]] \
    && [[ "$out" == *"would drop the orphaned job dir"* ]] \
    && ok "--check lists and removes nothing" || bad "--check removed something: $out"

# 4. A second run has nothing left to do.
reset; : > "$t/retire-ok"
run >/dev/null; out="$(run)"
[[ "$out" != *"retired work "* ]] && [[ "$out" != *"orphaned"* ]] \
    && ok "a second run finds nothing more to remove" || bad "second run: $out"

# 5. A job dir the host user cannot empty (a container-written 0755 tree
#    narrows the ACL mask; here a read-only directory plays it) is removed
#    as the container uid instead.
plant_locked() { mkdir -p "$1/repo/sub"; echo x > "$1/repo/sub/f"; : > "$1/repo/sub/LOCKED"; }
reset; plant_locked "$root/jobs/gone"
out="$(run)"
[ ! -e "$root/jobs/gone" ] && [[ "$out" == *"dropped the orphaned job dir"* ]] \
    && ok "a job dir the host cannot empty is removed as the container uid" || bad "locked job dir: $out"
reset; plant_locked "$root/jobs/gone"
out="$(STUB_RUN=fail run)"
left="$(find "$root/trash" -mindepth 1 -maxdepth 1 -name 'gone.*' -print -quit 2>/dev/null)"
[ -n "$left" ] && [[ "$out" == *"could not remove all of $left"* ]] && grep -q $'\tleft$' "$t/reap.tsv" \
    && ok "a dir neither can remove is reported by path and logged, not passed off as removed" || bad "unremovable job dir: $out"

# 6. Retiring an earlier store the host cannot empty goes the same way, and a
#    size that `du` could not read whole is labelled, on one line.
reset; : > "$t/retire-ok"; plant_locked "$root/work/x"
out="$(run)"
[ ! -e "$root/work" ] && [[ "$out" == *"retired work ("*"removed"* ]] \
    && ok "an earlier store the host cannot empty is retired as the container uid" || bad "locked store: $out"

# 7. #6193 -- a drop returns without waiting for the delete: the job dir is
#    gone from jobs/ at once, a background reaper empties the trash, and its
#    log names the entry's size.
#
# #6268 -- wait for the ENTRY's line, not for a non-empty log: the reaper
# writes the header first and the entry's line only after the delete, so a
# loaded host could see an empty trash and a header-only log in between.
reaped() {
    [ -z "$(find "$root/trash" -mindepth 1 -maxdepth 1 -type d -print -quit 2>/dev/null)" ] \
        && grep -qE $'^[^\t]+\tdone\.[^\t]+\t[0-9]+\t[0-9]+\tremoved$' "$t/reap.tsv" 2>/dev/null
}
drop_and_wait() {
    reset; rm -f "$t/reap.tsv"
    mkdir -p "$root/jobs/done/repo"; head -c 4096 /dev/zero > "$root/jobs/done/repo/f"
    store --drop-job done >/dev/null
    [ ! -e "$root/jobs/done" ] || return 2
    for _ in $(seq 200); do reaped && break; sleep 0.1; done
    # Judged apart from the wait, so a wait that stops early fails here.
    [ -z "$(find "$root/trash" -mindepth 1 -maxdepth 1 -type d -print -quit 2>/dev/null)" ] \
        && grep -qE $'^[^\t]+\tdone\.[^\t]+\t[0-9]+\t[0-9]+\tremoved$' "$t/reap.tsv"
}
drop_and_wait; rc=$?
case "$rc" in
    0) ok "a drop moves the job dir aside at once; the background reaper empties the trash and logs the entry's size" ;;
    2) bad "jobs/done still there after the drop" ;;
    *) bad "trash: $(ls -A "$root/trash" 2>&1); log: $(cat "$t/reap.tsv" 2>&1)" ;;
esac

# 7b. #6268 -- the same with the reaper held between the delete and its log
#     line: the wait must see the entry, not stop at the header.
STUB_REAP_DELAY=1.5 drop_and_wait; rc=$?
[ "$rc" -eq 0 ] && ok "a reaper slow to log its entry is waited for, not read at the header" \
    || bad "delayed reaper (rc $rc): trash: $(ls -A "$root/trash" 2>&1); log: $(cat "$t/reap.tsv" 2>&1)"

# 8. A reaper killed partway left an entry in the trash: --retire reaps it.
reset; rm -f "$t/reap.tsv"
mkdir -p "$root/trash/old.20261210T000000Z.1/x"
run >/dev/null
[ ! -e "$root/trash/old.20261210T000000Z.1" ] && ok "--retire reaps what a killed reaper left" || bad "trash leftover kept"

[ "$fail" -eq 0 ] && echo "runner-store retire tests: OK" || { echo "runner-store retire tests: FAILED" >&2; exit 1; }
