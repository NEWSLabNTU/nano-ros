#!/usr/bin/env bash
# #5201 / phase-596 W4 — a REAL `disk-sweep.py --apply` run, end to end, in a
# scratch repository with a stub `cargo sweep`:
#   * a sweep that removes only ignored output passes, prints its proof, and
#     records one `sweep-run` (the line `just disk-incidents --hosts` reads);
#   * a sweep that removes a TRACKED file fails, names the file, and records a
#     `sweep-loss` incident;
#   * nothing is written to the caller's own incident file.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$here/scripts/lib/grep-q.sh"
# shellcheck source=scripts/lib/git-hook-env.sh
source "$here/scripts/lib/git-hook-env.sh"
nros_clear_inherited_git_env
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
fail=0
check() { if eval "$2"; then echo "  ok   $1"; else echo "  FAIL $1"; fail=1; fi; }

mkdir -p "$t/stub" "$t/main"
# `cargo sweep ... <project>`: delete the target dir's artifact, and, when
# asked to misbehave, a tracked file of the project too.
cat >"$t/stub/cargo" <<'EOF'
#!/bin/sh
rm -f "$CARGO_TARGET_DIR/artifact"
[ -n "${STUB_ALSO_DELETE:-}" ] && rm -f "$STUB_ALSO_DELETE"
echo "Cleaned 1 file"
EOF
printf '#!/bin/sh\nexit 0\n' >"$t/stub/cargo-sweep"
chmod +x "$t/stub/cargo" "$t/stub/cargo-sweep"

g() { git -C "$1" -c user.name=t -c user.email=t@t "${@:2}" >/dev/null 2>&1; }
g "$t/main" init -q
printf '/target*/\n' >"$t/main/.gitignore"; echo x >"$t/main/keep"
g "$t/main" add .gitignore keep; g "$t/main" commit -qm init
g "$t/main" worktree add -q --detach "$t/wt"
printf "me\norigin=created\n" >"$(git -C "$t/wt" rev-parse --absolute-git-dir)/nros-owner"
reset() { mkdir -p "$t/wt/target"; echo "{}" >"$t/wt/target/.rustc_info.json"; echo built >"$t/wt/target/artifact"; g "$t/wt" checkout -- keep; }

sweep() {  # <events file> [STUB_ALSO_DELETE=...]
    ( cd "$t/main" && env -i HOME="$t" PATH="$t/stub:/usr/bin:/bin" NROS_WORKTREE_OWNER=me \
        NROS_DISK_INCIDENTS_FILE="$1" "${@:2}" python3 "$here/scripts/maint/disk-sweep.py" --apply )
}

reset
sweep "$t/ok.jsonl" >"$t/ok.out" 2>&1; rc=$?
check "a sweep of ignored output only passes" '[ $rc -eq 0 ]'
check "and prints its proof" 'nros_grep_q "proof: no tracked or unignored file was removed" "$t/ok.out"'
check "the ignored artifact is gone, the tracked file is not" '[ ! -e "$t/wt/target/artifact" ] && [ -e "$t/wt/keep" ]'
check "one sweep-run is recorded, with no loss" \
    '[ "$(grep -c "\"kind\": \"sweep-run\"" "$t/ok.jsonl")" = 1 ] && nros_grep_q "\"losses\": 0" "$t/ok.jsonl" && ! nros_grep_q sweep-loss "$t/ok.jsonl"'

reset
sweep "$t/bad.jsonl" STUB_ALSO_DELETE="$t/wt/keep" >"$t/bad.out" 2>&1; rc=$?
check "a sweep that removes a tracked file fails" '[ $rc -ne 0 ]'
check "and names the file" 'nros_grep_q "LOSS: 1 tracked or unignored file(s) are gone after the sweep, e.g. keep" "$t/bad.out"'
check "a sweep-loss incident is recorded, and the run says rc 1" \
    'nros_grep_q "\"kind\": \"sweep-loss\"" "$t/bad.jsonl" && nros_grep_q "\"rc\": 1" "$t/bad.jsonl"'
check "disk-incidents counts the loss" \
    'out="$(python3 "$here/scripts/maint/disk-incidents.py" --file "$t/bad.jsonl")" && nros_grep_q "^1 disk incident" <<<"$out"'
check "and lists this host from the sweep runs" \
    '[ "$(python3 "$here/scripts/maint/disk-incidents.py" --hosts --file "$t/ok.jsonl" --file "$t/bad.jsonl" | grep -c "runs 2")" = 1 ]'

[ "$fail" -eq 0 ] || { sed 's/^/      /' "$t/ok.out" "$t/bad.out"; }
[ "$fail" -eq 0 ] && echo "disk-sweep run tests: OK" || { echo "disk-sweep run tests: FAILED" >&2; exit 1; }
