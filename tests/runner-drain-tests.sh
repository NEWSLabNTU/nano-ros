#!/usr/bin/env bash
# The race-free way to stop a runner loop: `runner-drain.sh` writes the
# loop's drain file and deletes an IDLE runner's registration on GitHub,
# never a busy one's; `runner-loop-container.sh` exits at the top of an
# iteration when the drain file exists, before it mints or registers anything.
#
# Stubs on PATH stand in for `gh` and `docker`: `gh` answers the runner list
# from STUB_ROW (STUB_ROW_AFTER once a delete was tried) and records every
# call, so each decision is checked without a real engine or a real
# registration. A stand-in loop (a sleeping script with the loop's name and
# environment) is what the drain finds running.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$here/scripts/lib/grep-q.sh"
. "$here/scripts/lib/deadline.sh"
t="$(mktemp -d)"
loop_pid=""
cleanup() {
    # The stand-in loop and its own `sleep` child, by exact pid.
    if [ -n "$loop_pid" ]; then
        kill $(pgrep -P "$loop_pid") "$loop_pid" 2>/dev/null
    fi
    rm -rf "$t"
}
trap cleanup EXIT
fail=0
ok()  { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; fail=1; }

mkdir -p "$t/bin" "$t/state" "$t/fake" "$t/loopstate"
cat > "$t/bin/gh" <<'STUB'
#!/usr/bin/env bash
echo "gh $*" >> "$STUB_LOG"
case "$*" in
    *"-X DELETE"*)
        : > "$STUB_LOG.deleted"
        [ -z "${STUB_DELETE_ERR:-}" ] || echo "$STUB_DELETE_ERR" >&2
        exit "${STUB_DELETE_RC:-0}" ;;
    *"actions/runners"*)
        [ -z "${STUB_LIST_ERR:-}" ] || { echo "$STUB_LIST_ERR" >&2; exit 1; }
        if [ -e "$STUB_LOG.deleted" ] && [ -n "${STUB_ROW_AFTER+x}" ]; then
            [ -z "$STUB_ROW_AFTER" ] || echo "$STUB_ROW_AFTER"
        else
            [ -z "${STUB_ROW:-}" ] || echo "$STUB_ROW"
        fi ;;
    *registration-token*) echo "token-should-not-be-minted" ;;
esac
STUB
cat > "$t/bin/docker" <<'STUB'
#!/usr/bin/env bash
echo "docker $*" >> "$STUB_LOG"
exit 0
STUB
# The stand-in loop: only its name and environment matter to the drain.
printf '#!/usr/bin/env bash\nsleep 300\n' > "$t/fake/runner-loop-container.sh"
chmod +x "$t/bin/gh" "$t/bin/docker"

export PATH="$t/bin:$PATH" GH_REPO=o/r NROS_RUNNER_NAME=test-runner \
    XDG_STATE_HOME="$t/state" STUB_LOG="$t/calls" NROS_RUNNER_STORE_ROOT="$t/store"
drain="$t/state/nano-ros/runner-drain-test-runner"
# The stand-in loop runs with a DIFFERENT state dir from this shell, as a
# systemd unit may: the drain must write where the LOOP looks.
loop_drain="$t/loopstate/nano-ros/runner-drain-test-runner"
start_loop() {
    XDG_STATE_HOME="$t/loopstate" bash "$t/fake/runner-loop-container.sh" </dev/null >/dev/null 2>&1 &
    loop_pid=$!
    local i; for i in $(seq 50); do [ -r "/proc/$loop_pid/environ" ] && break; sleep 0.1; done
}
reset() { : > "$t/calls"; rm -f "$t/calls.deleted" "$drain" "$loop_drain"; }
drain_run() { bash "$here/scripts/ci/runner-drain.sh" "$@" 2>&1; }

echo "runner-drain-tests:"

# 1. The loop stops at the drain check, before minting or registering, and a
#    drain file that predates it is named as one.
reset; mkdir -p "$(dirname "$drain")"; : > "$drain"
out="$("${NROS_DEADLINE[@]}" 20 bash "$here/scripts/ci/runner-loop-container.sh" lbl 2>&1)"; rc=$?
if [ "$rc" = 0 ] && nros_grep_q 'drain requested' <<<"$out"; then ok "the loop exits 0 on a drain request"
else bad "loop: rc=$rc, output: $out"; fi
nros_grep_q 'from before this loop started' <<<"$out" \
    && ok "a drain file older than the loop is named as such" || bad "no leftover warning: $out"
[ ! -e "$drain" ] && ok "the loop consumes the drain file" || bad "the drain file is left behind"
if nros_grep_q -E 'registration-token|runner-container|docker run|rm -fv' "$t/calls"; then
    bad "the loop minted or started something before the drain check: $(cat "$t/calls")"
else ok "nothing was minted or started"; fi

# 2. No loop running: nothing to drain, no file written, a leftover named.
reset; mkdir -p "$(dirname "$drain")"; : > "$drain"
out="$(STUB_ROW="42 false online" drain_run)"; rc=$?
[ "$rc" = 0 ] && nros_grep_q 'nothing to drain' <<<"$out" && nros_grep_q 'leftover drain file' <<<"$out" \
    && ok "with no loop running, it writes nothing and names the leftover file" \
    || bad "no loop: rc=$rc, $out"
nros_grep_q -- '-X DELETE' "$t/calls" && bad "deleted a registration with no loop to stop" \
    || ok "and deletes nothing"

start_loop

# 3. The drain file goes where the LOOP looks, and an idle runner is deregistered.
reset
out="$(STUB_ROW="42 false online" drain_run)"
[ -e "$loop_drain" ] && ok "the drain file is written in the loop's own state dir" \
    || bad "no drain file at the loop's path: $out"
[ ! -e "$drain" ] && ok "and not in this shell's" || bad "a drain file in the shell's state dir"
nros_grep_q 'repos/o/r/actions/runners/42' "$t/calls" && nros_grep_q -- '-X DELETE' "$t/calls" \
    && ok "an idle runner is deregistered" || bad "idle runner not deleted: $(cat "$t/calls")"

# 4. A busy runner is never deleted.
reset
out="$(STUB_ROW="42 true online" drain_run)"
nros_grep_q -- '-X DELETE' "$t/calls" && bad "a busy runner was deleted" \
    || ok "a busy runner is left to finish its job"
nros_grep_q 'stops after it' <<<"$out" && ok "and the report says the loop stops after the job" \
    || bad "busy report: $out"

# 5. A delete refused because a job was assigned meanwhile falls back to the drain.
reset
out="$(STUB_ROW="42 false online" STUB_ROW_AFTER="42 true online" STUB_DELETE_RC=1 drain_run)"; rc=$?
[ "$rc" = 0 ] && nros_grep_q 'job was assigned meanwhile' <<<"$out" \
    && ok "a delete refused for a new job falls back to after-the-job" || bad "refused delete: rc=$rc, $out"

# 6. A delete that fails while the runner stays idle is an error at once,
#    with gh's reason: waiting would sit out the cap.
reset
out="$(STUB_ROW="42 false online" STUB_ROW_AFTER="42 false online" STUB_DELETE_RC=1 \
       STUB_DELETE_ERR="HTTP 403: Resource not accessible by integration" "${NROS_DEADLINE[@]}" 30 \
       bash "$here/scripts/ci/runner-drain.sh" --wait 2>&1)"; rc=$?
[ "$rc" = 1 ] && nros_grep_q 'HTTP 403' <<<"$out" && nros_grep_q 'still idle' <<<"$out" \
    && ok "a failed delete of an idle runner exits 1 at once with gh's reason" \
    || bad "failed delete: rc=$rc, $out"

# 6b. A delete that reports an error but took effect (gone on re-read, as after
#     a 502) carries on: the registration is gone, which is what was wanted.
reset
out="$(STUB_ROW="42 false online" STUB_ROW_AFTER="" STUB_DELETE_RC=1 \
       STUB_DELETE_ERR="HTTP 502: Bad Gateway" drain_run)"; rc=$?
[ "$rc" = 0 ] && nros_grep_q 'registration is gone' <<<"$out" \
    && ok "a delete that errs but took effect carries on" || bad "gone after error: rc=$rc, $out"

# 7. A runner list that cannot be read is an error, not "not registered".
reset
out="$(STUB_LIST_ERR="HTTP 401: Bad credentials" drain_run)"; rc=$?
[ "$rc" = 1 ] && nros_grep_q 'cannot read the runner list' <<<"$out" && nros_grep_q 'HTTP 401' <<<"$out" \
    && ok "an unreadable runner list is reported with gh's reason" || bad "list error: rc=$rc, $out"
nros_grep_q 'not registered' <<<"$out" && bad "an API failure read as 'not registered'" \
    || ok "and is never read as 'not registered'"

# 8. Not registered: the loop is between jobs; nothing to delete.
reset
out="$(STUB_ROW="" drain_run)"
nros_grep_q -- '-X DELETE' "$t/calls" && bad "deleted with no registration" \
    || ok "no registration, no delete"

[ "$fail" = 0 ] && echo "runner-drain-tests: all passed" || { echo "runner-drain-tests: FAILED"; exit 1; }
