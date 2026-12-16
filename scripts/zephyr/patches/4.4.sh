#!/usr/bin/env bash
# Phase 199.3 — Zephyr 4.4-line patch set (the version-dispatched applier
# `scripts/zephyr/patches/<NROS_ZEPHYR_VERSION>.sh`). Lifted verbatim from the
# old inline `if NROS_ZEPHYR_VERSION = 4.4` branch in just/zephyr.just.
#
# Contract: one positional arg, the Zephyr workspace dir. Runs from the repo
# root regardless of cwd. Each patch is idempotent. Adding a new Zephyr line is
# a new sibling `<version>.sh` — no applier edit (see patches/README.md).
set -e

# The workspace argument is read, and made ABSOLUTE, BEFORE the `cd` below.
# Every path after this runs from the SDK root, so a relative argument read
# after it resolved against the SDK root instead of the caller's cwd:
# `nros setup board <b> --zephyr-workspace .` then failed as "doesn't look like
# a Zephyr workspace" over a workspace that was fine. Lexical, not `cd && pwd`,
# so a missing directory still reaches the sub-scripts' own clear refusal.
WORKSPACE="${1:?usage: patches/4.4.sh <zephyr-workspace-dir>}"
case "$WORKSPACE" in
    /*) ;;
    *) WORKSPACE="$PWD/$WORKSPACE" ;;
esac

REPO_ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
cd "$REPO_ROOT"
source "$REPO_ROOT/scripts/lib/zephyr-patchset.sh"
# GitHub #6881 -- one writer at a time: parallel configures each apply a new
# set, and one read a file another was rewriting. Held until this script exits.
nros_zephyr_ws_lock "$WORKSPACE" || exit 1
# GitHub #6837 -- never this branch's set on the host's shared workspace.
nros_zephyr_patch_target_ok "$REPO_ROOT" "$WORKSPACE" "patches/$(basename "$0" .sh)" || exit 1

# CHECKS by default; CREATES only when the caller owns its interpreter and says
# so. A CI container is that caller — the zephyr CI image ships `uv` for exactly
# this ("uv (Python 3.12 for the Zephyr 4.4 line)") — and nothing ever ran it, so
# every 4.4 cell died here from the day provisioning was removed. Threaded as an
# env var rather than a separate workflow step so the venv PATH stays derived in
# one place instead of pasted into three jobs.
CREATE_VENV=""
[ "${NROS_ZEPHYR_CREATE_VENV:-0}" = "1" ] && ! nros_patch_checking && CREATE_VENV="--create"
echo "[zephyr setup] 4.4 line: Python 3.12 venv (Zephyr 4.4 requires >=3.12)${CREATE_VENV:+ — creating}..."
bash ./scripts/zephyr/provision-py312-venv.sh "$WORKSPACE" $CREATE_VENV
echo "[zephyr setup] 4.4 line: applying 4.4 NSOS patches (Phase 180.A)..."
# Task 5 — NSOS recvmsg (cyclonedds UDP receive). Task 6 — NSOS
# IPv4-multicast forwarding (SPDP discovery): guest half first
# (constants + struct + nsos_sockets.c marshalling), then the host
# adapt forwarder. Both re-anchored to the 4.4 nsos shape.
bash ./scripts/zephyr/nsos-recvmsg-patch-4.4.sh "$WORKSPACE"
bash ./scripts/zephyr/native-sim-ipproto-ip-patch-4.4.sh "$WORKSPACE"
bash ./scripts/zephyr/nsos-adapt-ipproto-ip-patch-4.4.sh "$WORKSPACE"
# Cyclone DDS runtime: relax pthread_mutex_unlock to Linux/glibc
# NORMAL semantics (Zephyr 4.x k_mutex owner-only-unlock aborts
# ddsrt's xevent thread right after the first publish).
bash ./scripts/zephyr/pthread-mutex-unlock-patch-4.4.sh "$WORKSPACE"
# phase-474 I16: Cortex-M ITCM/DTCM output sections SUBALIGN(4) -> ALIGN(4)
# (backport of upstream de3deb75d44d + c456d2b1279b, not in v4.4.0). Without it
# eDMA's __aligned(32) TCD pool in DTCM can land 8-aligned and the first DMA
# transfer asserts in EDMA_TcdSetTransferConfig.
bash ./scripts/zephyr/tcm-section-align-patch-4.4.sh "$WORKSPACE"
# Issue 2766 -- the CTF `app_marker` event nano-ros's Zephyr trace sink
# forwards to. 4.4 ids are 16-bit and 0x70 is taken
# (gpio_port_set_bits_raw_exit), so this line's id sits far above upstream's
# sequential range: a pin move that grows the table does not reach it. The
# priority-change event needs no patch here; 4.4 carries upstream's mapping.
echo "[zephyr setup] 4.4 line: applying CTF app_marker patch (idempotent)..."
bash ./scripts/zephyr/ctf-app-marker-patch.sh "$WORKSPACE" 0xF000
# Issue 2878 -- the same two symbols as the 3.7 line, so one prj.conf selects
# an image's own tracing backend on both. 4.4 reads CONFIG_TRACING_BACKEND_NAME,
# but that string has no prompt and the choice no out-of-tree member.
echo "[zephyr setup] 4.4 line: applying out-of-tree tracing backend patch (idempotent)..."
bash ./scripts/zephyr/tracing-custom-backend-patch.sh "$WORKSPACE"
# Issue 2187 — the zephyr-lang-rust gpio pair (issue 0432) is NOT a 3.7-only
# patch: 4.4's pin (a763400) still emits a one-cell `GpioPin::new` call for
# mps2/an385's `#gpio-cells = <1>` controller, so every Rust mps2 image failed
# to compile the `zephyr` crate on this line (4 x E0061). The same hunks apply.
echo "[zephyr setup] 4.4 line: applying zephyr-lang-rust gpio patch (idempotent)..."
bash ./scripts/zephyr/zephyr-lang-rust-gpio-patch.sh "$WORKSPACE"
# Issue 2203 — CMSIS_6 includes <arm_acle.h>, and with the C compiler's builtin
# include dir on bindgen's `-I` list clang parses GCC's copy and fails
# (`argument to '__builtin_arm_cdp' must be a constant integer`), so no Rust
# Cortex-M image builds on this line without it.
echo "[zephyr setup] 4.4 line: applying zephyr-lang-rust bindgen include patch (idempotent)..."
bash ./scripts/zephyr/zephyr-lang-rust-bindgen-include-patch.sh "$WORKSPACE"
# GitHub #6757 -- the `zephyr` crate's build script watches `.config` (its
# rerun directive was spelled with a hyphen, so cargo ignored it).
echo "[zephyr setup] applying zephyr-lang-rust .config rerun patch (idempotent)..."
bash ./scripts/zephyr/zephyr-lang-rust-rerun-dotconfig-patch.sh "$WORKSPACE"
# GitHub #6829 -- a stack-sentinel overflow under deferred logging reaches the
# console instead of deadlocking on the scheduler lock.
echo "[zephyr setup] applying stack-sentinel log-panic patch (idempotent)..."
bash ./scripts/zephyr/sentinel-log-panic-patch.sh "$WORKSPACE"
# Issue 2185 -- the one carrier of nano-ros's settings to a Rust image's cargo
# (`${NROS_BOARD_FACTS_ENV}`). `scripts/zephyr/setup.sh` applies it on both
# lines, and the module refuses a Rust image without it, so a workspace that
# only `nros setup board` provisions needs it from here too. Its self-test
# covers the 4.4 (inlined) layout.
echo "[zephyr setup] 4.4 line: applying cargo-features patch (idempotent)..."
bash ./scripts/zephyr/cargo-features-patch.sh "$WORKSPACE"
echo "[zephyr setup] 4.4 line: legacy 3.7 Rust/cyclone-submodule patches skipped (Tasks 4-9)"

# Issue 2831 — under `NROS_PATCH_CHECK=1` every script above only ASKS whether
# its edit is present (exiting 1, naming it, at the first that is not), so a
# run that gets here means every edit is in the tree. That check is how a
# workspace is judged now; the set records nothing.
if nros_patch_checking; then
    echo "[patches/4.4] every edit of the 4.4 patch set is present in $WORKSPACE"
fi
