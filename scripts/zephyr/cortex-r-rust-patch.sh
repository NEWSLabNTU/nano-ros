#!/usr/bin/env bash
# scripts/zephyr/cortex-r-rust-patch.sh
#
# Phase 117.11/13 — adds AArch32 Cortex-R (ARMv7-R / ARMv8-R) support to
# zephyr-lang-rust so `west build -b s32z2xxdc2/.../rtu0` and other
# Cortex-R targets don't fail with "Rust: Add support for other target".
#
# `_rust_map_target` returns `armv7r-none-eabihf` (Rust tier-2 target,
# installed by the project's rust-toolchain). Cortex-R52 implements
# ARMv8-R which is a superset of ARMv7-R; armv7r code runs natively.
#
# Idempotent — re-running detects prior application via grep.
#
# Usage:
#   scripts/zephyr/cortex-r-rust-patch.sh [<workspace-dir>]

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
    echo "[skip] cortex-r-rust-patch: no zephyr-lang-rust module at $WORKSPACE/modules/lang/rust, nothing to patch (C/C++-only workspace)"
    exit 0
fi

CMAKE_FILE="$WORKSPACE/modules/lang/rust/CMakeLists.txt"
KCONFIG_FILE="$WORKSPACE/modules/lang/rust/Kconfig"

for f in "$CMAKE_FILE" "$KCONFIG_FILE"; do
    [ -f "$f" ] || { echo "ERROR: expected file not found: $f" >&2; exit 1; }
done

# ---- Patch 1: modules/lang/rust/CMakeLists.txt ----
if grep -q 'CONFIG_CPU_AARCH32_CORTEX_R' "$CMAKE_FILE"; then
    echo "[skip] CMakeLists.txt already has Cortex-R case"
else
    nros_patch_would_apply cortex-r-rust-patch "$CMAKE_FILE: Cortex-R AArch32 case"
    echo "[apply] CMakeLists.txt += Cortex-R AArch32 case"
    python3 - "$CMAKE_FILE" <<'PY'
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())  # GitHub #6881: atomic writes
import sys
path = sys.argv[1]
with open(path) as f:
    src = f.read()
insert = """  elseif(CONFIG_CPU_AARCH32_CORTEX_R OR CONFIG_CPU_CORTEX_R52 OR CONFIG_CPU_CORTEX_R5)
    # AArch32 Cortex-R (ARMv7-R / ARMv8-R). Phase 117.11's NXP S32Z
    # R52 lands here. armv7r is the highest tier-2 Rust target that
    # covers both ISAs — Cortex-R52 (ARMv8-R) executes armv7r code
    # natively.
    if(CONFIG_FPU)
      set(RUST_TARGET "armv7r-none-eabihf" PARENT_SCOPE)
    else()
      set(RUST_TARGET "armv7r-none-eabi" PARENT_SCOPE)
    endif()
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
if grep -q 'CPU_AARCH32_CORTEX_R\|CPU_CORTEX_R\b' "$KCONFIG_FILE"; then
    echo "[skip] Kconfig already lists Cortex-R in RUST_SUPPORTED"
elif [ ! -w "$KCONFIG_FILE" ]; then
    echo "[skip] Kconfig is not writable: $KCONFIG_FILE"
else
    nros_patch_would_apply cortex-r-rust-patch "$KCONFIG_FILE: Cortex-R in RUST_SUPPORTED"
    echo "[apply] Kconfig += Cortex-R to RUST_SUPPORTED"
    python3 - "$KCONFIG_FILE" <<'PY'
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())  # GitHub #6881: atomic writes
import sys
path = sys.argv[1]
with open(path) as f:
    src = f.read()
candidates = [
    ("CPU_AARCH64_CORTEX_R ||",
     "CPU_AARCH64_CORTEX_R || CPU_AARCH32_CORTEX_R ||"),
    ("CPU_AARCH32_CORTEX_A ||",
     "CPU_AARCH32_CORTEX_A || CPU_AARCH32_CORTEX_R ||"),
    ("default y if ((CPU_CORTEX_M ||",
     "default y if ((CPU_CORTEX_M || CPU_AARCH32_CORTEX_R ||"),
]
done = False
for old, new in candidates:
    if old in src:
        src = src.replace(old, new, 1)
        done = True
        break
if not done:
    sys.exit("Kconfig anchor missing")
with open(path, "w") as f:
    f.write(src)
PY
fi

echo "Cortex-R Rust patch applied to $WORKSPACE"
