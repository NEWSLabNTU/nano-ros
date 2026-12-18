#!/usr/bin/env bash
#
# GitHub #6849 -- the cache trim must treat a profile a RUNNING cargo build
# holds as in use, as a whole. A hand-taken flock cannot prove that: which
# lock file cargo takes, and in which mode, is cargo's choice and has moved
# (cargo 1.98 holds `.cargo-lock` SHARED and takes its exclusive locks on
# `.cargo-build-lock` / `.cargo-artifact-lock`), and the trim's shared probe of
# `.cargo-lock` read a live build as idle: a report at a 1 G budget planned to
# evict the build's own artifacts.
#
# So this runs a REAL `cargo build` of a scratch crate whose build script waits
# for a release file, runs the trim report (never `--apply`) over that target
# dir as an `artifacts` area with a zero budget while the build holds it, and
# asserts the report evicts nothing from the profile and names the lock. It
# then releases the build, waits for it, and asserts the same report WOULD
# evict once nothing holds the profile -- the negative control that keeps the
# first assertion from passing on a report that evicts nothing ever.
#
# Needs only cargo and rustc; skips (reported) without them.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
tmp="$(mktemp -d)"
cargo_pid=""
cleanup() {
    # Release the build script before killing cargo: it is cargo's child, and
    # a SIGTERM to cargo does not reach it.
    : >"$tmp/release" 2>/dev/null || true
    if [ -n "$cargo_pid" ]; then
        kill "$cargo_pid" 2>/dev/null || true
        wait "$cargo_pid" 2>/dev/null || true
    fi
    rm -rf "$tmp"
}
trap cleanup EXIT

echo "trim-caches live cargo tests:"
if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
    echo "  SKIP no cargo/rustc on PATH"
    exit 0
fi

crate="$tmp/crate"
mkdir -p "$crate/src"
printf '%s\n' '[package]' 'name = "trimlive"' 'version = "0.0.0"' 'edition = "2021"' \
    'build = "build.rs"' '[workspace]' >"$crate/Cargo.toml"
printf '%s\n' 'fn main() {}' >"$crate/src/main.rs"
# The build script signals it is running, then holds the build until the test
# releases it. The hold is not a time budget: a report that runs long under
# load must still see the build held, so the only bound (30 min) is a backstop
# for a test killed before its cleanup could release it.
printf '%s\n' \
    'fn main() {' \
    '    let dir = std::env::var("TRIMLIVE_DIR").unwrap();' \
    '    std::fs::write(format!("{dir}/started"), b"").unwrap();' \
    '    for _ in 0..18000 {' \
    '        if std::path::Path::new(&format!("{dir}/release")).exists() { return; }' \
    '        std::thread::sleep(std::time::Duration::from_millis(100));' \
    '    }' \
    '}' >"$crate/build.rs"

# The scratch crate lives outside the checkout, so rustup would build it with
# the host's DEFAULT toolchain, not the one the trim is written against: a
# newer cargo lays out its build dir differently (no `.fingerprint/`), and the
# report then reads zero units whatever holds them. Name the pinned channel.
pinned="$(sed -n 's/^channel *= *"\([^"]*\)".*/\1/p' "$root/rust-toolchain.toml")"
[ -n "$pinned" ] || { echo "  FAIL no channel in $root/rust-toolchain.toml"; exit 1; }

target="$tmp/target"
# The scratch build runs outside the pools a gate shares: no inherited
# jobserver (a gate's parallel cargo builds hold every token, so a client
# waits for one before it compiles anything), its own CARGO_HOME (no wait on
# the shared package-cache lock), and offline (it has no dependencies).
(cd "$crate" && exec env -u MAKEFLAGS -u MFLAGS -u CARGO_MAKEFLAGS \
    TRIMLIVE_DIR="$tmp" RUSTC_WRAPPER= CARGO_HOME="$tmp/cargo-home" RUSTUP_TOOLCHAIN="$pinned" \
    cargo build --offline --target-dir "$target" >"$tmp/cargo.log" 2>&1) &
cargo_pid=$!
# Wait on the build script's signal for as long as cargo is alive; how long
# compiling build.rs takes is the host's load, not something under test. The
# bound only keeps a wedged cargo from hanging the gate, and says so.
waited=0
until [ -e "$tmp/started" ]; do
    if ! kill -0 "$cargo_pid" 2>/dev/null; then
        echo "  FAIL cargo exited before its build script ran:"
        sed 's/^/       /' "$tmp/cargo.log"
        exit 1
    fi
    if [ "$waited" -ge 9000 ]; then
        echo "  FAIL cargo is alive but its build script has not started after 15 min:"
        sed 's/^/       /' "$tmp/cargo.log"
        exit 1
    fi
    sleep 0.1
    waited=$((waited + 1))
done

printf '%s\n' '[area.live]' 'budget_gib = 0' 'unit = "artifacts"' >"$tmp/budgets.toml"

report() {
    python3 - "$root/scripts/build/trim-caches.py" "$target" "$tmp/budgets.toml" <<'PY'
import importlib.util, sys
from pathlib import Path
spec = importlib.util.spec_from_file_location("trim_caches", sys.argv[1])
m = importlib.util.module_from_spec(spec)
sys.modules["trim_caches"] = m
spec.loader.exec_module(m)
target = Path(sys.argv[2])
m.area_path = lambda kind, spec: target
m.load_state = lambda: {}
sys.exit(m.trim(False, Path(sys.argv[3])))
PY
}

failed=0
held="$(report 2>&1)"
# The report's line for the area, matched by bash patterns rather than a
# `grep -q` in a pipe (pipefail turns its early exit into a failure).
area_line() {
    local l
    while IFS= read -r l; do
        case "$l" in "trim-caches: live:"*) printf '%s' "$l"; return 0 ;; esac
    done <<<"$1"
}
line="$(area_line "$held")"
if [[ "$line" == *"would evict"* ]]; then
    echo "  FAIL a profile a running cargo build holds is planned for eviction:"
    echo "       $line"
    failed=1
else
    echo "  ok   a running build's profile is not evicted"
fi
if [[ "$line" == *"cargo lock held on $target/debug"* ]]; then
    echo "  ok   the report names the held lock"
else
    echo "  FAIL the report does not name the lock on $target/debug:"
    echo "       $line"
    failed=1
fi

: >"$tmp/release"
if ! wait "$cargo_pid"; then
    echo "  FAIL the released build failed:"
    sed 's/^/       /' "$tmp/cargo.log"
    exit 1
fi
cargo_pid=""

idle="$(area_line "$(report 2>&1)")"
if [[ "$idle" == *"would evict"* ]]; then
    echo "  ok   the same profile, released, would be evicted (negative control)"
else
    echo "  FAIL with no build holding it the report still evicts nothing:"
    echo "       $idle"
    failed=1
fi

if [ "$failed" -eq 0 ]; then
    echo "trim-caches live cargo tests: OK"
else
    echo "trim-caches live cargo tests: FAILED" >&2
    exit 1
fi
