#!/usr/bin/env bash
# The race-free way to stop a runner loop: `runner-drain.sh` writes the
# loop's drain file and deletes an IDLE runner's registration on GitHub,
# never a busy one's; `runner-loop-container.sh` exits at the top of an
# iteration when the drain file exists, before it mints or registers anything.
#
# Stubs on PATH stand in for `gh` and `docker`: `gh` answers the runner list
# from STUB_ROW and records every call, so each decision is checked without a
# real engine or a real registration.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$here/scripts/lib/grep-q.sh"
. "$here/scripts/lib/deadline.sh"
t="$(mktemp -d)"
trap 'rm -rf "$t"' EXIT
fail=0
ok()  { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; fail=1; }

mkdir -p "$t/bin" "$t/state"
cat > "$t/bin/gh" <<'STUB'
#!/usr/bin/env bash
echo "gh $*" >> "$STUB_LOG"
case "$*" in
    *"-X DELETE"*) exit "${STUB_DELETE_RC:-0}" ;;
    *"actions/runners"*) [ -z "${STUB_ROW:-}" ] || echo "$STUB_ROW" ;;
    *registration-token*) echo "token-should-not-be-minted" ;;
esac
STUB
cat > "$t/bin/docker" <<'STUB'
#!/usr/bin/env bash
echo "docker $*" >> "$STUB_LOG"
exit 0
STUB
chmod +x "$t/bin/gh" "$t/bin/docker"

export PATH="$t/bin:$PATH" GH_REPO=o/r NROS_RUNNER_NAME=test-runner \
    XDG_STATE_HOME="$t/state" STUB_LOG="$t/calls" NROS_RUNNER_STORE_ROOT="$t/store"
drain="$t/state/nano-ros/runner-drain-test-runner"

echo "runner-drain-tests:"

# 1. The loop stops at the drain check, before minting or registering.
mkdir -p "$(dirname "$drain")"; : > "$drain"; : > "$t/calls"
out="$("${NROS_DEADLINE[@]}" 20 bash "$here/scripts/ci/runner-loop-container.sh" lbl 2>&1)"; rc=$?
if [ "$rc" = 0 ] && nros_grep_q 'drain requested' <<<"$out"; then ok "the loop exits 0 on a drain request"
else bad "loop: rc=$rc, output: $out"; fi
[ ! -e "$drain" ] && ok "the loop consumes the drain file" || bad "the drain file is left behind"
if nros_grep_q -E 'registration-token|runner-container|docker run|rm -fv' "$t/calls"; then
    bad "the loop minted or started something before the drain check: $(cat "$t/calls")"
else ok "nothing was minted or started"; fi

# 2. An idle runner's registration is deleted.
: > "$t/calls"; rm -f "$drain"
out="$(STUB_ROW="42 false online" bash "$here/scripts/ci/runner-drain.sh" 2>&1)"
[ -e "$drain" ] && ok "drain writes the drain file" || bad "no drain file"
nros_grep_q 'repos/o/r/actions/runners/42' "$t/calls" && nros_grep_q -- '-X DELETE' "$t/calls" \
    && ok "an idle runner is deregistered" || bad "idle runner not deleted: $(cat "$t/calls")"

# 3. A busy runner is never deleted.
: > "$t/calls"
out="$(STUB_ROW="42 true online" bash "$here/scripts/ci/runner-drain.sh" 2>&1)"
if nros_grep_q -- '-X DELETE' "$t/calls"; then bad "a busy runner was deleted"
else ok "a busy runner is left to finish its job"; fi
nros_grep_q 'stops after it' <<<"$out" && ok "and the report says the loop stops after the job" \
    || bad "busy report: $out"

# 4. A delete GitHub refuses (a job assigned meanwhile) falls back to the drain.
: > "$t/calls"
out="$(STUB_ROW="42 false online" STUB_DELETE_RC=1 bash "$here/scripts/ci/runner-drain.sh" 2>&1)"; rc=$?
[ "$rc" = 0 ] && nros_grep_q 'refused' <<<"$out" && ok "a refused delete falls back to after-the-job" \
    || bad "refused delete: rc=$rc, $out"

# 5. Not registered: the loop is between jobs; nothing to delete.
: > "$t/calls"
out="$(STUB_ROW="" bash "$here/scripts/ci/runner-drain.sh" 2>&1)"
if nros_grep_q -- '-X DELETE' "$t/calls"; then bad "deleted with no registration"
else ok "no registration, no delete"; fi

[ "$fail" = 0 ] && echo "runner-drain-tests: all passed" || { echo "runner-drain-tests: FAILED"; exit 1; }
