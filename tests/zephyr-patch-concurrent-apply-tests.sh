#!/usr/bin/env bash
#
# GitHub #6881 -- N configures applying a NEW patch set to one workspace at
# once. Each used to read-modify-write unlocked: one read a file another was
# rewriting, found its anchor missing, and failed.
#
# A scratch "patch script" here does what the real ones do (source the
# library, check for its marker, read the file, find an anchor, write it back
# with an edit) with a pause between read and write, so the window is wide.
#   * N copies at once, locked as the real per-line sets are: every one exits
#     0 and the file carries the edit exactly once;
#   * the same with the lock bypassed AND plain (non-atomic) writes, which is
#     how it was: at least one fails, so the test can see the race;
#   * the Python body writes atomically: a write that fails partway leaves the
#     original file whole, and a file's mode survives a rewrite.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/lib/grep-q.sh
source "$root/scripts/lib/grep-q.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
failed=0
ok() { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; failed=1; }
N=8

cat >"$tmp/patch.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
ws="$1" root="$2"
source "$root/scripts/lib/zephyr-patchset.sh"
# The negative control swaps the atomic prelude for an empty one.
[ -n "${NROS_PATCH_ATOMIC_PY_OVERRIDE:-}" ] && export NROS_PATCH_ATOMIC_PY="$NROS_PATCH_ATOMIC_PY_OVERRIDE"
nros_zephyr_ws_lock "$ws" || exit 1
f="$ws/zephyr/kernel/thread.c"
if nros_grep_q 'PATCHED' "$f"; then exit 0; fi
python3 - "$f" <<'PY'
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())  # GitHub #6881: atomic writes
import pathlib, sys, time
p = pathlib.Path(sys.argv[1])
t = p.read_text()
anchor = "z_check_stack_sentinel();\n"
assert t.count(anchor) == 1, "z_check_stack_sentinel's fault is not where expected"
new = t.replace(anchor, "/* PATCHED */\n" + anchor)
# Written in two pieces with a pause between, as a large file is: a reader
# that opens it in between sees half a file unless the write is atomic.
with open(p, "w") as fh:
    fh.write(new[: len(new) // 2])
    fh.flush()
    time.sleep(0.3)
    fh.write(new[len(new) // 2 :])
PY
EOF

fresh() { # <ws>
    rm -rf "$1"
    mkdir -p "$1/zephyr/kernel"
    printf 'void f(void)\n{\n\tz_check_stack_sentinel();\n}\n' >"$1/zephyr/kernel/thread.c"
}

run_n() { # <ws> [env...] -> ok_count
    local ws="$1" i pids=() okc=0
    shift
    for i in $(seq 1 "$N"); do
        env "$@" bash "$tmp/patch.sh" "$ws" "$root" >"$tmp/run.$i.log" 2>&1 &
        pids+=("$!")
    done
    for i in "${!pids[@]}"; do
        if wait "${pids[$i]}"; then okc=$((okc + 1)); fi
    done
    echo "$okc"
}

echo "zephyr-patch-concurrent-apply tests:"
ws="$tmp/ws-locked"
fresh "$ws"
okc="$(run_n "$ws")"
edits="$(grep -c PATCHED "$ws/zephyr/kernel/thread.c" || true)"
if [ "$okc" -eq "$N" ] && [ "$edits" -eq 1 ]; then
    ok "$N concurrent applies, locked: all exit 0 and the edit lands once"
else
    bad "$N concurrent applies, locked: $okc of $N exited 0, the edit landed $edits time(s)"
    tail -n 3 "$tmp"/run.*.log | sed 's/^/       /'
fi

ws="$tmp/ws-unlocked"
fresh "$ws"
: >"$tmp/no-atomic.py"
okc="$(run_n "$ws" NROS_ZEPHYR_WS_LOCKED="$(realpath -m "$ws")" NROS_PATCH_ATOMIC_PY_OVERRIDE="$tmp/no-atomic.py")"
edits="$(grep -c PATCHED "$ws/zephyr/kernel/thread.c" || true)"
if [ "$okc" -lt "$N" ] || [ "$edits" -ne 1 ]; then
    ok "negative control: unlocked, the race shows ($okc of $N exited 0, the edit landed $edits time(s))"
else
    bad "negative control: unlocked, $N applies all passed with one edit, so this test cannot see the race"
fi

# Atomic writes: a write that fails partway leaves the original whole; the
# mode survives a rewrite.
f="$tmp/atomic.txt"
printf 'original\n' >"$f"
chmod 0750 "$f"
rc=0
NROS_PATCH_ATOMIC_PY="$root/scripts/lib/zephyr_patch_atomic.py" python3 - "$f" <<'PY' 2>/dev/null || rc=$?
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())
import sys
with open(sys.argv[1], "w") as fh:
    fh.write("half")
    raise RuntimeError("fails mid-write")
PY
if [ "$rc" -ne 0 ] && [ "$(cat "$f")" = original ] && [ -z "$(ls "$tmp" | grep 'nros-tmp' || true)" ]; then
    ok "a write that fails partway leaves the original whole, and no temp file"
else bad "a failed write (rc $rc): '$(cat "$f")', $(ls "$tmp")"; fi
NROS_PATCH_ATOMIC_PY="$root/scripts/lib/zephyr_patch_atomic.py" python3 - "$f" <<'PY'
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())
import pathlib, sys
pathlib.Path(sys.argv[1]).write_text("rewritten\n")
open(sys.argv[1] + ".2", "w").write("new\n")
PY
if [ "$(cat "$f")" = rewritten ] && [ "$(stat -c %a "$f")" = 750 ] && [ "$(cat "$f.2")" = new ]; then
    ok "write_text and open(\"w\") write the whole file, keeping its mode"
else bad "atomic rewrite: '$(cat "$f")' mode $(stat -c %a "$f")"; fi

# Every Python body of a patch script runs the atomic prelude, and every
# per-line set takes the lock.
missing="$(awk '
    FNR == 1 { want = 0 }
    want { if ($0 !~ /NROS_PATCH_ATOMIC_PY/) print FILENAME ":" FNR; want = 0 }
    /python3 - .*<<'"'"'(PY|PYEOF)'"'"'/ { want = 1 }' "$root"/scripts/zephyr/*patch*.sh)"
for s in "$root"/scripts/zephyr/patches/*.sh; do
    nros_grep_q 'nros_zephyr_ws_lock "\$WORKSPACE"' "$s" || missing="$missing ${s#"$root"/}(no lock)"
done
if [ -z "$missing" ]; then
    ok "every patch script's Python body writes atomically, and every per-line set locks"
else bad "missing: $missing"; fi

[ "$failed" -eq 0 ] && echo "zephyr-patch-concurrent-apply tests: OK" || {
    echo "zephyr-patch-concurrent-apply tests: FAILED" >&2
    exit 1
}
