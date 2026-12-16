#!/usr/bin/env bash
# scripts/zephyr/zephyr-lang-rust-rerun-dotconfig-patch.sh
#
# GitHub #6757 -- make the `zephyr` crate's build script rerun when the
# image's `.config` changes.
#
# `zephyr-build/src/lib.rs` (`export_bool_kconfig`) asks cargo to watch the
# `.config` it turns into `CONFIG_*` cfgs, but spells the directive with a
# hyphen:
#
#     println!("cargo-rerun-if-changed={}", dotconfig);
#
# Cargo only reads `cargo:` (or `cargo::`) lines, so it ignores this one, and
# the build script's only watched input is the `DOTCONFIG` variable, which
# holds the same path on every build. A Kconfig change therefore never
# reaches the crate on an incremental build: it keeps the cfgs its first run
# wrote. Measured on qemu_cortex_a53 (#6753): after `CONFIG_RUST` went from
# unset to `y`, the crate still failed `CONFIG_RUST must be set to build Rust
# in Zephyr` until its build-script output was deleted by hand.
#
# Upstreamable and not nano-ros-specific; `zephyr/patches.yml` (module
# `zephyr-lang-rust`) carries the same change for `west patch`.
#
# Idempotent: applied when the hyphenated line is present, and a no-op once
# it reads `cargo:rerun-if-changed`.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
NROS_REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
WORKSPACE="${1:?usage: zephyr-lang-rust-rerun-dotconfig-patch.sh <zephyr-workspace-dir>}"

RUST_MODULE="$WORKSPACE/modules/lang/rust"
LIB_RS="$RUST_MODULE/zephyr-build/src/lib.rs"

if [ ! -d "$RUST_MODULE" ]; then
    echo "zephyr-lang-rust-rerun-dotconfig-patch: no rust module at $RUST_MODULE — skipping"
    exit 0
fi
if [ ! -f "$LIB_RS" ]; then
    echo "ERROR: $LIB_RS missing (unexpected layout for zephyr-lang-rust)" >&2
    exit 1
fi

# shellcheck source=scripts/lib/grep-q.sh
source "$NROS_REPO_DIR/scripts/lib/grep-q.sh"
# shellcheck source=scripts/lib/zephyr-patchset.sh
source "$NROS_REPO_DIR/scripts/lib/zephyr-patchset.sh"
_rc=0
nros_grep_q 'println!("cargo-rerun-if-changed={}", dotconfig);' "$LIB_RS" || _rc=$?
if [ "$_rc" -eq 1 ]; then
    echo "zephyr-lang-rust-rerun-dotconfig-patch: already applied (or upstream fixed it)"
    exit 0
elif [ "$_rc" -ne 0 ]; then
    echo "ERROR: could not read $LIB_RS (grep exit $_rc)" >&2
    exit 1
fi

nros_patch_would_apply zephyr-lang-rust-rerun-dotconfig-patch "$LIB_RS: rerun the build script when .config changes"
python3 - "$LIB_RS" <<'PY'
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())  # GitHub #6881: atomic writes
import sys, pathlib
p = pathlib.Path(sys.argv[1])
t = p.read_text()
old = 'println!("cargo-rerun-if-changed={}", dotconfig);'
assert t.count(old) == 1, "zephyr-build/src/lib.rs: the hyphenated directive is not where expected"
p.write_text(t.replace(old, 'println!("cargo:rerun-if-changed={}", dotconfig);', 1))
PY
echo "  [patched] $LIB_RS — cargo:rerun-if-changed on .config"
echo "zephyr-lang-rust-rerun-dotconfig-patch: done"
