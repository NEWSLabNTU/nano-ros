#!/usr/bin/env bash
# Phase 199.3 — Zephyr 3.7-line (LTS) patch set (the version-dispatched applier
# `scripts/zephyr/patches/<NROS_ZEPHYR_VERSION>.sh`). Lifted verbatim from the
# old inline `else` (3.7) branch in just/zephyr.just.
#
# Contract: one positional arg, the Zephyr workspace dir. Runs from the repo
# root regardless of cwd. Each patch is idempotent. Adding a new Zephyr line is
# a new sibling `<version>.sh` — no applier edit (see patches/README.md).
#
# Most of these are native_sim / NSOS / CycloneDDS-on-native_sim shims that edit
# Zephyr internals (not stable APIs) — the churn Phase 199 tracks for upstreaming.
set -e

# The workspace argument is read, and made ABSOLUTE, BEFORE the `cd` below.
# Every path after this runs from the SDK root, so a relative argument read
# after it resolved against the SDK root instead of the caller's cwd:
# `nros setup board <b> --zephyr-workspace .` then failed as "doesn't look like
# a Zephyr workspace" over a workspace that was fine. Lexical, not `cd && pwd`,
# so a missing directory still reaches the sub-scripts' own clear refusal.
WORKSPACE="${1:?usage: patches/3.7.sh <zephyr-workspace-dir>}"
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

# Issue 2177 — the cyclonedds steps patch nano-ros's OWN source tree
# (`third-party/dds/cyclonedds`), not the Zephyr workspace. An installed SDK
# (`<prefix>/share/nano-ros`) ships no `third-party/`, so each step exited 1
# and `set -e` took the whole patch set down with it — including the
# zephyr-lang-rust patch every Rust image needs, which is what `nros setup
# board <b> --zephyr-workspace <ws>` exists to apply. Skip them there, saying
# so. Nothing is lost: the pinned fork already carries each change (every step
# reports "already applied" against a clean checkout), and the 4.4 line runs
# none of them.
CYCLONE_TREE="$REPO_ROOT/third-party/dds/cyclonedds/src"
cyclone_patch() {
    if [ -d "$CYCLONE_TREE" ]; then
        bash "$@"
    else
        echo "[zephyr setup] skip $1: no cyclonedds source tree under $REPO_ROOT (an installed SDK carries none; the pinned fork already has this change)"
    fi
}

echo "[zephyr setup] applying Cortex-A9 / SLCR patches (idempotent)..."
bash ./scripts/zephyr/cortex-a9-rust-patch.sh "$WORKSPACE"
echo "[zephyr setup] applying AArch64 / Cortex-R Rust patches (idempotent)..."
bash ./scripts/zephyr/aarch64-rust-patch.sh "$WORKSPACE"
bash ./scripts/zephyr/cortex-r-rust-patch.sh "$WORKSPACE"
# Issue 0432 — the gpio pair, without which the `zephyr` crate does not compile
# for any board with gpio nodes in its devicetree (mps2-an385:
# `GpioPin::new` "takes 6 arguments but 5 arguments were supplied"). Every
# `just` lane ran it beside the two above; this set, which is what `nros setup
# board` applies to a reader's workspace, did not (issue 2177).
echo "[zephyr setup] applying zephyr-lang-rust gpio patch (idempotent)..."
bash ./scripts/zephyr/zephyr-lang-rust-gpio-patch.sh "$WORKSPACE"
# Issue 2203 — bindgen must not see the C compiler's builtin include dir. 3.7
# (CMSIS 5) never reaches GCC's arm_acle.h, so this is latent here; applied
# on both lines so the include path bindgen sees does not differ by line.
echo "[zephyr setup] applying zephyr-lang-rust bindgen include patch (idempotent)..."
bash ./scripts/zephyr/zephyr-lang-rust-bindgen-include-patch.sh "$WORKSPACE"
# GitHub #6757 -- the `zephyr` crate's build script watches `.config` (its
# rerun directive was spelled with a hyphen, so cargo ignored it).
echo "[zephyr setup] applying zephyr-lang-rust .config rerun patch (idempotent)..."
bash ./scripts/zephyr/zephyr-lang-rust-rerun-dotconfig-patch.sh "$WORKSPACE"
# GitHub #6829 -- a stack-sentinel overflow under deferred logging reaches the
# console instead of deadlocking on the scheduler lock.
echo "[zephyr setup] applying stack-sentinel log-panic patch (idempotent)..."
bash ./scripts/zephyr/sentinel-log-panic-patch.sh "$WORKSPACE"
echo "[zephyr setup] applying Phase 168.1 cargo-features patch (idempotent)..."
bash ./scripts/zephyr/cargo-features-patch.sh "$WORKSPACE"
echo "[zephyr setup] applying Phase 97.4 native_sim IPPROTO_IP patch (idempotent)..."
bash ./scripts/zephyr/native-sim-ipproto-ip-patch.sh "$WORKSPACE"
echo "[zephyr setup] applying Phase 168.X.fvp llext-edk conditional patch (idempotent)..."
bash ./scripts/zephyr/llext-edk-conditional-patch.sh "$WORKSPACE"
# Issue 2766 -- the CTF `app_marker` event nano-ros's Zephyr trace sink
# forwards to, and the priority-change event stock 3.7 drops. Inert unless an
# image enables CONFIG_TRACING_CTF. 0x70 is the id the safety island's own
# copy of the event used, and is free on this line's 8-bit id space.
echo "[zephyr setup] applying CTF app_marker + priority-set patches (idempotent)..."
bash ./scripts/zephyr/ctf-app-marker-patch.sh "$WORKSPACE" 0x70
bash ./scripts/zephyr/ctf-priority-set-patch.sh "$WORKSPACE"
# Issue 2878 -- an image selects a tracing backend it registers itself
# (CONFIG_TRACING_BACKEND_CUSTOM + _CUSTOM_NAME). Inert unless selected.
echo "[zephyr setup] applying out-of-tree tracing backend patch (idempotent)..."
bash ./scripts/zephyr/tracing-custom-backend-patch.sh "$WORKSPACE"
echo "[zephyr setup] applying Phase 11W.6 cyclonedds threads patch (idempotent)..."
cyclone_patch ./scripts/zephyr/cyclonedds-zephyr-threads-patch.sh
echo "[zephyr setup] applying Phase 11W.7 cyclonedds log eager-flush patch (idempotent)..."
cyclone_patch ./scripts/zephyr/cyclonedds-zephyr-log-flush-patch.sh
echo "[zephyr setup] applying Phase 11W.7/.8 cyclonedds udp sockopt patch (idempotent)..."
cyclone_patch ./scripts/zephyr/cyclonedds-zephyr-udp-rcvbuf-patch.sh
# NSOS (Native Simulator Offloaded Sockets) patches edit the consumer's
# Zephyr tree — they MUST get "$WORKSPACE". Called bare, they fall back to
# nano-ros's in-tree `../nano-ros-workspace` default, which does not exist for
# a downstream consumer (a board-provisioning run via `nros setup board`).
# These edit native_sim driver files (nsos_*.c/h) that exist in stock Zephyr
# regardless of board, so they apply idempotently and are inert for non-
# native_sim targets (e.g. FVP, which does not compile the NSOS driver).
echo "[zephyr setup] applying Phase 11W.8 NSOS getsockname patch (idempotent)..."
bash ./scripts/zephyr/nsos-getsockname-patch.sh "$WORKSPACE"
echo "[zephyr setup] applying Phase 11W.10 NSOS recvmsg patch (idempotent)..."
bash ./scripts/zephyr/nsos-recvmsg-patch.sh "$WORKSPACE"
echo "[zephyr setup] applying Phase 11W.11 NSOS mcast-join dual-mreq patch (idempotent)..."
bash ./scripts/zephyr/nsos-mcjoin-mreq-patch.sh "$WORKSPACE"
echo "[zephyr setup] applying Phase 11W.12 NSOS getifaddrs patch (idempotent)..."
bash ./scripts/zephyr/nsos-getifaddrs-patch.sh "$WORKSPACE"
echo "[zephyr setup] applying Phase 11W.8 cyclonedds multicast-join best-effort patch (idempotent)..."
cyclone_patch ./scripts/zephyr/cyclonedds-zephyr-mcjoin-patch.sh
echo "[zephyr setup] applying Phase 11W.8 cyclonedds sockwaitset self-pipe patch (idempotent)..."
cyclone_patch ./scripts/zephyr/cyclonedds-zephyr-sockwaitset-patch.sh

# Issue 2831 — under `NROS_PATCH_CHECK=1` every script above only ASKS whether
# its edit is present (exiting 1, naming it, at the first that is not), so a
# run that gets here means every edit is in the tree. That check is how a
# workspace is judged now; the set records nothing.
if nros_patch_checking; then
    echo "[patches/3.7] every edit of the 3.7 patch set is present in $WORKSPACE"
fi
