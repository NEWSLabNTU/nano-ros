#!/usr/bin/env bash
# scripts/zephyr/cortex-a9-rust-patch.sh
#
# Apply the two upstream Zephyr workspace patches required to build
# nano-ros DDS examples for `qemu_cortex_a9` (Phase 92.1 + 92.4):
#
#   1. modules/lang/rust/CMakeLists.txt  + Kconfig
#      Add Cortex-A9 / Cortex-A7 (ARMv7-A) to `_rust_map_target` and
#      `RUST_SUPPORTED`, otherwise `west build -b qemu_cortex_a9`
#      fails with "Rust: Add support for other target".
#
#   2. zephyr/soc/xlnx/zynq7000/xc7zxxxs/soc.c
#      Add a flat MMU entry for the SLCR DT node (0xF8000000, 0x1000),
#      otherwise `eth_xlnx_gem_configure_clocks` data-aborts on the
#      first `sys_read32(0xf8000140)` because the SLCR page isn't
#      mapped.
#
# Idempotent: re-running detects the prior application via grep and
# skips. Safe to run from `just zephyr setup` and from CI re-provisioning.
#
# Usage:
#   scripts/zephyr/cortex-a9-rust-patch.sh [<workspace-dir>]
#
# If <workspace-dir> is omitted, falls back to $NROS_ZEPHYR_WORKSPACE env
# var, then $ZEPHYR_WORKSPACE (legacy), then in-tree zephyr-workspace/, then
# the legacy sibling ../nano-ros-workspace/.

set -euo pipefail

# ---- Resolve workspace directory ----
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

# `zephyr/` is the one hard requirement: without it this is not a Zephyr
# workspace at all. `modules/lang/rust` is OPTIONAL — a C/C++-only workspace
# (no zephyr-lang-rust in west.yml) is legitimate (book: zephyr-west-app.md),
# and the patch sets call this script unconditionally. Patch 1 edits only that
# module, so it is skipped, saying so; Patch 2 edits Zephyr itself and is
# needed by a C image on qemu_cortex_a9 just the same.
if [ ! -d "$WORKSPACE/zephyr" ]; then
    echo "ERROR: $WORKSPACE doesn't look like a Zephyr workspace (missing zephyr/)" >&2
    echo "       Run \`just zephyr setup\` first, or pass the workspace dir explicitly." >&2
    exit 1
fi

RUST_MODULE="$WORKSPACE/modules/lang/rust"
CMAKE_FILE="$RUST_MODULE/CMakeLists.txt"
KCONFIG_FILE="$RUST_MODULE/Kconfig"
SOC_FILE="$WORKSPACE/zephyr/soc/xlnx/zynq7000/xc7zxxxs/soc.c"

if [ -d "$RUST_MODULE" ]; then
for f in "$CMAKE_FILE" "$KCONFIG_FILE"; do
    if [ ! -f "$f" ]; then
        echo "ERROR: expected file not found: $f" >&2
        exit 1
    fi
done

# ---- Patch 1a: modules/lang/rust/CMakeLists.txt ----
if grep -q 'CONFIG_CPU_CORTEX_A9\|CONFIG_CPU_AARCH32_CORTEX_A' "$CMAKE_FILE"; then
    echo "[skip] CMakeLists.txt already has Cortex-A case"
else
    nros_patch_would_apply cortex-a9-rust-patch "$CMAKE_FILE: Cortex-A9/A7 case"
    echo "[apply] CMakeLists.txt += Cortex-A9/A7 case"
    # Insert a new branch after the Cortex-M block, before the RISCV
    # branch. The anchor `elseif(CONFIG_RISCV)` is stable across the
    # zephyr-lang-rust v0.1.0 / main lineage we target.
    python3 - "$CMAKE_FILE" <<'PY'
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())  # GitHub #6881: atomic writes
import sys, re
path = sys.argv[1]
with open(path) as f:
    src = f.read()

insert = """  elseif(CONFIG_CPU_AARCH32_CORTEX_A OR CONFIG_CPU_CORTEX_A9 OR CONFIG_CPU_CORTEX_A7)
    # ARMv7-A (Cortex-A7 / A9). Hard-float when the FPU is present.
    if(CONFIG_FPU)
      set(RUST_TARGET "armv7a-none-eabihf" PARENT_SCOPE)
    else()
      set(RUST_TARGET "armv7a-none-eabi" PARENT_SCOPE)
    endif()
"""
anchor = "  elseif(CONFIG_RISCV)"
if anchor not in src:
    sys.exit(f"anchor missing: {anchor!r}")
new = src.replace(anchor, insert + anchor, 1)
with open(path, "w") as f:
    f.write(new)
PY
fi

# ---- Patch 1b: modules/lang/rust/Kconfig ----
if grep -q 'CPU_CORTEX_A9\|CPU_AARCH32_CORTEX_A' "$KCONFIG_FILE"; then
    echo "[skip] Kconfig already lists Cortex-A in RUST_SUPPORTED"
else
    nros_patch_would_apply cortex-a9-rust-patch "$KCONFIG_FILE: Cortex-A9/A7 in RUST_SUPPORTED"
    echo "[apply] Kconfig += Cortex-A9/A7 to RUST_SUPPORTED"
    python3 - "$KCONFIG_FILE" <<'PY'
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())  # GitHub #6881: atomic writes
import sys
path = sys.argv[1]
with open(path) as f:
    src = f.read()
old = "default y if ((CPU_CORTEX_M ||"
new = "default y if ((CPU_CORTEX_M || CPU_AARCH32_CORTEX_A ||"
if old not in src:
    sys.exit(f"anchor missing: {old!r}")
src = src.replace(old, new, 1)
with open(path, "w") as f:
    f.write(src)
PY
fi

else
    echo "[skip] no zephyr-lang-rust module at $RUST_MODULE — skipping the Cortex-A9 Rust target patch (C/C++-only workspace)"
fi

# ---- Patch 2: zephyr/soc/xlnx/zynq7000/xc7zxxxs/soc.c ----
# The Zynq-7000 SoC source moved across Zephyr lines (3.7 vs 4.4). This patch
# targets the qemu_cortex_a9 / Zynq board only — if the SoC file isn't where we
# expect (e.g. a newer Zephyr that relocated it), skip it, saying so, instead
# of failing the whole workspace setup. native_sim never needs the SLCR entry.
if [ ! -f "$SOC_FILE" ]; then
    echo "[skip] Zynq-7000 SoC source not at $SOC_FILE — skipping Cortex-A9 SLCR patch (not needed for native_sim)" >&2
elif grep -q 'MMU_REGION_FLAT_ENTRY("slcr"' "$SOC_FILE"; then
    echo "[skip] soc.c already has SLCR MMU entry"
else
    nros_patch_would_apply cortex-a9-rust-patch "$SOC_FILE: SLCR MMU entry"
    echo "[apply] soc.c += SLCR MMU entry (0xF8000000, 0x1000)"
    python3 - "$SOC_FILE" <<'PY'
exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())  # GitHub #6881: atomic writes
import sys
path = sys.argv[1]
with open(path) as f:
    src = f.read()

# Insert the SLCR entry just after the "mpcore" entry, so it sits
# alongside the other always-on system mappings.
anchor = '\tMMU_REGION_FLAT_ENTRY("mpcore",\n\t\t\t      0xF8F00000,\n\t\t\t      0x2000,\n\t\t\t      MT_STRONGLY_ORDERED | MPERM_R | MPERM_W),'
if anchor not in src:
    sys.exit(f"anchor missing — soc.c shape changed; update the patch script")

insert = '''
\tMMU_REGION_FLAT_ENTRY("slcr",
\t\t\t      0xF8000000,
\t\t\t      0x1000,
\t\t\t      MT_DEVICE | MATTR_SHARED | MPERM_R | MPERM_W),'''

src = src.replace(anchor, anchor + insert, 1)
with open(path, "w") as f:
    f.write(src)
PY
fi

echo "Cortex-A9 patch set done for $WORKSPACE"
