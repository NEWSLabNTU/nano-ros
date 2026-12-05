#!/usr/bin/env bash
# #5203 -- `runner-store.sh --retire`: earlier runner designs' stores and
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
run() {
    STUB_STATE="$t" PATH="$t/bin:$PATH" NROS_RUNNER_STORE_ROOT="$root" \
        NROS_RUNNER_RETIRE_OK_FILE="$t/retire-ok" bash "$here/scripts/ci/runner-store.sh" --retire "$@" 2>&1
}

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

[ "$fail" -eq 0 ] && echo "runner-store retire tests: OK" || { echo "runner-store retire tests: FAILED" >&2; exit 1; }
