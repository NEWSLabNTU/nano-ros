#!/usr/bin/env bash
# scripts/zephyr/aarch64-rust-patch.sh
#
# Phase 117.10/13 — adds AArch64 Cortex-A support to zephyr-lang-rust
# so `west build -b fvp_baser_aemv8r/fvp_aemv8r_aarch64/smp` (and
# future Cortex-A53/A72 targets) doesn't fail in `_rust_map_target`
# with "Rust: Add support for other target".
#
# Two-line edit:
#
#   1. modules/lang/rust/CMakeLists.txt
#      Add an `elseif(CONFIG_ARM64 ...)` branch returning
#      `aarch64-unknown-none` (rustc tier-2 bare-metal target).
#
#   2. modules/lang/rust/Kconfig
#      Add `CPU_AARCH64_CORTEX_A` to `RUST_SUPPORTED` so `CONFIG_RUST=y`
#      isn't silently auto-disabled on AArch64 boards.
#
# Idempotent — re-running detects prior application via grep.
#
# Usage:
#   scripts/zephyr/aarch64-rust-patch.sh [<workspace-dir>]

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
NROS_REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
# shellcheck source=scripts/lib/zephyr-patchset.sh
source "$NROS_REPO_DIR/scripts/lib/zephyr-patchset.sh"
IN_TREE_WORKSPACE="$NROS_REPO_DIR/zephyr-workspace"
LEGACY_WORKSPACE="$(cd "$NROS_REPO_DIR/.." && pwd)/nano-ros-workspace"

if [ -n "${1:-}" ]; then
    WORKSPACE="$1"
elif [ -n "${NROS_ZEPHYR_WORKSPACE:-}" ]; then
    WORKSPACE="$NROS_ZEPHYR_WORKSPACE"
elif [ -n "${ZEPHYR_WORKSPACE:-}" ]; then
    WORKSPACE="$ZEPHYR_WORKSPACE"
elif [ -d "$IN_TREE_WORKSPACE/zephyr" ]; then
    WORKSPACE="$IN_TREE_WORKSPACE"
else
    WORKSPACE="$LEGACY_WORKSPACE"
fi

# `zephyr/` is the one hard requirement. `modules/lang/rust` is OPTIONAL: a
# C/C++-only workspace (no zephyr-lang-rust in west.yml) is legitimate (book:
# zephyr-west-app.md), the patch sets call this script unconditionally, and
# every edit below is inside that module, so with no module there is nothing
# to patch. Skip, saying so; never fail the whole set over it.
if [ ! -d "$WORKSPACE/zephyr" ]; then
    echo "ERROR: $WORKSPACE doesn't look like a Zephyr workspace (missing zephyr/)" >&2
    exit 1
fi
if [ ! -d "$WORKSPACE/modules/lang/rust" ]; then
    echo "[skip] aarch64-rust-patch: no zephyr-lang-rust module at $WORKSPACE/modules/lang/rust, nothing to patch (C/C++-only workspace)"
    exit 0
fi

CMAKE_FILE="$WORKSPACE/modules/lang/rust/CMakeLists.txt"
KCONFIG_FILE="$WORKSPACE/modules/lang/rust/Kconfig"

for f in "$CMAKE_FILE" "$KCONFIG_FILE"; do
    [ -f "$f" ] || { echo "ERROR: expected file not found: $f" >&2; exit 1; }
done

# ---- Patch 1: modules/lang/rust/CMakeLists.txt ----
if grep -q 'CONFIG_CPU_AARCH64_CORTEX_A\|CONFIG_ARM64' "$CMAKE_FILE"; then
    echo "[skip] CMakeLists.txt already has AArch64 case"
else
    nros_patch_would_apply aarch64-rust-patch "$CMAKE_FILE: AArch64 Cortex-A case"
    echo "[apply] CMakeLists.txt += AArch64 Cortex-A case"
    python3 - "$CMAKE_FILE" <<'PY'
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())  # GitHub #6881: atomic writes
import sys
path = sys.argv[1]
with open(path) as f:
    src = f.read()

insert = """  elseif(CONFIG_ARM64 OR CONFIG_CPU_AARCH64_CORTEX_A OR CONFIG_CPU_AARCH64_CORTEX_R OR CONFIG_CPU_CORTEX_A53 OR CONFIG_CPU_CORTEX_A72)
    # AArch64 Cortex-A / Cortex-R (Phase 117.10's FVP Base_RevC AEMv8-R SMP
    # is actually AArch64 Cortex-R despite the name; CPU_AARCH64_CORTEX_R
    # covers it).
    set(RUST_TARGET "aarch64-unknown-none" PARENT_SCOPE)
"""
anchor = "  elseif(CONFIG_RISCV)"
if anchor not in src:
    sys.exit(f"anchor missing: {anchor!r}")
src = src.replace(anchor, insert + anchor, 1)
with open(path, "w") as f:
    f.write(src)
PY
fi

# ---- Patch 2: modules/lang/rust/Kconfig ----
if grep -q 'CPU_AARCH64_CORTEX_A\|ARM64' "$KCONFIG_FILE"; then
    echo "[skip] Kconfig already lists AArch64 in RUST_SUPPORTED"
else
    nros_patch_would_apply aarch64-rust-patch "$KCONFIG_FILE: AArch64 Cortex-A in RUST_SUPPORTED"
    echo "[apply] Kconfig += AArch64 Cortex-A to RUST_SUPPORTED"
    python3 - "$KCONFIG_FILE" <<'PY'
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())  # GitHub #6881: atomic writes
import sys
path = sys.argv[1]
with open(path) as f:
    src = f.read()
# Inject after CPU_AARCH32_CORTEX_A (added by cortex-a9-rust-patch.sh)
# if present, else after CPU_CORTEX_M (vanilla zephyr-lang-rust).
candidates = [
    ("CPU_AARCH32_CORTEX_A ||",
     "CPU_AARCH32_CORTEX_A || CPU_AARCH64_CORTEX_A || CPU_AARCH64_CORTEX_R ||"),
    ("default y if ((CPU_CORTEX_M ||",
     "default y if ((CPU_CORTEX_M || CPU_AARCH64_CORTEX_A || CPU_AARCH64_CORTEX_R ||"),
]
done = False
for old, new in candidates:
    if old in src:
        src = src.replace(old, new, 1)
        done = True
        break
if not done:
    sys.exit("Kconfig anchor missing — RUST_SUPPORTED line shape changed")
with open(path, "w") as f:
    f.write(src)
PY
fi

# ---- Patch 2b: modules/lang/rust/Kconfig, ARM64 ----
# GitHub #6753 -- Patch 2 named the two AArch64 CPU families, but Zephyr 3.7's
# Cortex-A53 and A72 SoCs (qemu_cortex_a53) select CPU_CORTEX_A53 / CPU_CORTEX_A72
# under CPU_CORTEX_A, not CPU_AARCH64_CORTEX_A. RUST_SUPPORTED stayed n there,
# so `CONFIG_RUST=y` was dropped with a Kconfig warning and the Rust build
# failed on `CONFIG_RUST must be set`. ARM64 covers every AArch64 core, as
# Patch 1's CMake branch already does. Its own step, so a workspace that had
# Patch 2 applied before gets it too.
# shellcheck source=scripts/lib/grep-q.sh
source "$NROS_REPO_DIR/scripts/lib/grep-q.sh"
arm64_rc=0
nros_grep_q -E '(^|[^_A-Z0-9])ARM64([^_A-Z0-9]|$)' "$KCONFIG_FILE" || arm64_rc=$?
case "$arm64_rc" in
    0) echo "[skip] Kconfig already lists ARM64 in RUST_SUPPORTED" ;;
    1) ;;
    *) echo "aarch64-rust-patch: cannot read $KCONFIG_FILE" >&2; exit 1 ;;
esac
if [ "$arm64_rc" -eq 1 ]; then
    nros_patch_would_apply aarch64-rust-patch "$KCONFIG_FILE: ARM64 in RUST_SUPPORTED"
    echo "[apply] Kconfig += ARM64 to RUST_SUPPORTED"
    python3 - "$KCONFIG_FILE" <<'PY'
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())  # GitHub #6881: atomic writes
import sys
path = sys.argv[1]
with open(path) as f:
    src = f.read()
old = "CPU_AARCH64_CORTEX_R ||"
if old not in src:
    sys.exit("Kconfig anchor missing -- RUST_SUPPORTED has no CPU_AARCH64_CORTEX_R term")
src = src.replace(old, "CPU_AARCH64_CORTEX_R || ARM64 ||", 1)
with open(path, "w") as f:
    f.write(src)
PY
fi

echo "AArch64 Rust patch applied to $WORKSPACE"
