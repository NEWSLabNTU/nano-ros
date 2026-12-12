#!/usr/bin/env bash
# #5468 -- run one `cargo test --doc` and decide it the way every gate's tests
# are decided, so the flake quarantine reaches a doctest.
#
#   scripts/test/doctest-verdict.sh <name> <cargo test args...>
#
# nextest does not run doctests, so `gate-nextest.sh` cannot run them. This runs
# cargo itself, reads its output into a junit (`doctest-junit.py`; a doctest is
# `classname="<crate>::doc"`, `name="<file> - <item> (line N)"`), and hands
# that to `gate-nextest.sh --verdict`:
#   * cargo exit 0                              -> pass;
#   * a run that stopped before every crate's `test result:` line (a compile
#     error, a missing dep) -> a build failure, never tolerated;
#   * otherwise the failures, after the quarantine's demotion, decide it.
# The junit stays at `<target>/doctest/<name>/junit.xml` for whoever reads the
# lane's artifacts, and the cargo output beside it.
set -uo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
name="${1:?usage: doctest-verdict.sh <name> <cargo test args...>}"
shift
dir="${CARGO_TARGET_DIR:-$root/target}/doctest/$name"
mkdir -p "$dir"
out="$dir/cargo.log"
junit="$dir/junit.xml"
rm -f "$junit"
rc=0
cargo test "$@" 2>&1 | tee "$out" || rc=$?
[ "$rc" -eq 0 ] && { python3 "$root/scripts/test/doctest-junit.py" "$out" "$junit" >/dev/null || true; exit 0; }
if ! python3 "$root/scripts/test/doctest-junit.py" "$out" "$junit"; then
    echo "doctest-verdict $name: cargo exited $rc before every doctest ran: a build failure, not a test result" >&2
    exit 1
fi
# Exit 100 is nextest's "tests failed", which is what the junit now says.
exec bash "$root/scripts/test/gate-nextest.sh" --verdict "doctest-$name" 100 "$junit"
