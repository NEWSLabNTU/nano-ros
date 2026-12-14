#!/usr/bin/env bash
# Build-stage fixture for `tests/nuttx_nsh_env.rs` (phase-581 W10): a NuttX
# QEMU arm-virt kernel that boots to the NSH prompt with one builtin,
# `nros_env_probe` (`app/`), which prints the ROS_DOMAIN_ID nano-ros' run-time
# reader resolves from the task's environment.
#
#   build.sh <out-dir>
#
# The `fixture-script` builder's script for the `nuttx_env_probe`
# `[[compile_check_fixture]]` row (platform `nuttx`, so only a lane holding a
# nuttx coordinate builds it). The image is built on the MAKE road, the way a
# NuttX user adds nano-ros to a kernel they build with `make` (book:
# platforms/nuttx.md, "Add nano-ros to a NuttX tree you build with make"),
# which is the road whose kernel boots NSH and registers each app as a
# builtin. A `nros build` image runs its app as the init task instead
# (`CONFIG_INIT_ENTRYPOINT="nros_nuttx_entry"`), so nothing could `set` a
# variable before it starts.
#
# Into <out-dir>:
#   nuttx              the kernel ELF the test boots
#   trees/{nuttx,apps} this fixture's OWN kernel and apps trees, at the
#                      pinned sources' HEAD (`scripts/nuttx/own-tree.sh`): the
#                      kernel is configured here, never in the shared
#                      `third-party/nuttx/nuttx` (issue 0525). The clones are
#                      kept between runs and `make distclean`ed before each
#                      build.
#   stage/             the kernel config as configured: `nsh-entry.defconfig`
#                      over the board's arm fragment
#   nuttx-inputs.d     the in-repo files this build reads that no compiler
#                      records (the shell, the board fragment), as Make
#                      dep-info, so the row's signature covers them. The
#                      archive's cargo dep-info under trees/apps covers the
#                      Rust sources it compiled.
#   make.log
#   make-distclean.log the clean of a kept, configured tree
#
# Needs what the make road needs: the NuttX kernel and apps sources
# (`nros setup --source nuttx-kernel`/`nuttx-apps`, or NUTTX_DIR /
# NUTTX_APPS_DIR), the kconfig-frontends tools, the board's arm-none-eabi
# toolchain on PATH and the nros CLI (`just setup-cli`). A host without one of
# them fails here, naming it (issue 1758).
set -euo pipefail

out_dir="${1:?usage: build.sh <out-dir>}"
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$script_dir/../../../../.." && pwd)"
cd "$ROOT"

# shellcheck source=scripts/build/cargo.sh
source "$ROOT/scripts/build/cargo.sh"
# shellcheck source=scripts/lib/grep-q.sh
source "$ROOT/scripts/lib/grep-q.sh"
# shellcheck source=scripts/nuttx/kconfig-frontend.sh
source "$ROOT/scripts/nuttx/kconfig-frontend.sh"
# shellcheck source=scripts/nuttx/own-tree.sh
source "$ROOT/scripts/nuttx/own-tree.sh"
# shellcheck source=scripts/nuttx/kernel-archives.sh
source "$ROOT/scripts/nuttx/kernel-archives.sh"

echo "== nuttx-env-probe fixture: an NSH kernel with the nros_env_probe builtin =="

if ! NROS_CLI="$(nros_cli_bin)"; then
    echo "nuttx-env-probe: no nros CLI — run 'just setup-cli' (the shell's Make.defs asks it where the archive lands)" >&2
    exit 1
fi
export NROS_CLI
nros_nuttx_kconfig_frontend || exit 1
# GitHub #6532 -- the kernel's make takes its source archives (dtc, ...) from
# the store, never the network: an offline build must not reach github.com.
nros_nuttx_kernel_archives_env "$NROS_CLI" || exit 1

board_defconfig="$ROOT/packages/boards/nros-board-nuttx-qemu/nuttx-config/arm/defconfig"
fragment="$script_dir/nsh-entry.defconfig"

mkdir -p "$out_dir/trees"
rm -f "$out_dir/nuttx" "$out_dir/nuttx-inputs.d"
nros_nuttx_own_tree nuttx-kernel "$out_dir/trees/nuttx"
nros_nuttx_own_tree nuttx-apps "$out_dir/trees/apps"
kernel="$out_dir/trees/nuttx"
export APPDIR="$out_dir/trees/apps"

# A kept tree that has been configured is cleaned the way a make-road user
# cleans one: re-stage the shell (the book's step 1 after an update of
# nano-ros: it installs apps/external/Makefile, so a tree staged before that
# file existed gets it), then `make distclean`, which through that Makefile
# also cleans the external apps (issue 2781). The stage and configure below
# then run again. A fresh clone has no `.config` and needs no clean.
if [ -f "$kernel/.config" ]; then
    bash "$ROOT/scripts/nuttx/stage-external-apps.sh" "$APPDIR" >/dev/null
    rc=0
    (cd "$kernel" && make distclean) >"$out_dir/make-distclean.log" 2>&1 || rc=$?
    if [ "$rc" -ne 0 ]; then
        echo "nuttx-env-probe: make distclean FAILED (exit $rc); see $out_dir/make-distclean.log" >&2
        tail -n 15 "$out_dir/make-distclean.log" >&2
        exit 1
    fi
fi

# The make-road shell, then the probe, staged as a user stages an app: a
# directory under apps/external and one `source` line in the generated
# apps/external/Kconfig (NuttX's kconfig has no `osource` glob). COPIED, not
# linked: Application.mk writes objects beside an app's sources, which through
# a link would land in this checkout.
bash "$ROOT/scripts/nuttx/stage-external-apps.sh" "$APPDIR" >/dev/null
mkdir -p "$APPDIR/external/nros-env-probe"
cp "$script_dir"/app/* "$APPDIR/external/nros-env-probe/"
# shellcheck disable=SC2016  # $APPSDIR is kconfig's variable, expanded by kconfig
echo 'source "$APPSDIR/external/nros-env-probe/Kconfig"' >> "$APPDIR/external/Kconfig"

# The board's Make.defs, from the board fragment's own arch/chip/board.
defval() { sed -n "s/^$1=\"\{0,1\}\([^\"]*\)\"\{0,1\}$/\1/p" "$board_defconfig" | head -1; }
makedefs="$kernel/boards/$(defval CONFIG_ARCH)/$(defval CONFIG_ARCH_CHIP)/$(defval CONFIG_ARCH_BOARD)/scripts/Make.defs"

# The stage: the board fragment under the name `nsh-entry.defconfig`
# includes; `nros_nuttx_configure` copies the fragment in as `defconfig`.
stage="$out_dir/stage"
mkdir -p "$stage"
cp "$board_defconfig" "$stage/qemu-armv7a-nuttx.defconfig"
nros_nuttx_configure "$kernel" "$APPDIR" "$fragment" "$makedefs" "$stage" >/dev/null || exit 1
(cd "$kernel" && make olddefconfig >/dev/null)
for want in 'CONFIG_INIT_ENTRYPOINT="nsh_main"' CONFIG_NSH_BUILTIN_APPS=y CONFIG_NROS=y CONFIG_NROS_ENV_PROBE=y; do
    if ! nros_grep_q -Fx "$want" "$kernel/.config"; then
        echo "nuttx-env-probe: $want did not survive configure (a dependency is unmet over the board's arm config)" >&2
        exit 1
    fi
done

log="$out_dir/make.log"
echo "   make (log: $log)"
rc=0
(
    cd "$kernel"
    # issue 1403 — every `make -j` runs under the stall watchdog.
    python3 "$ROOT/scripts/build/make-stall-watchdog.py" \
        --label "nuttx-env-probe fixture" --diag-dir "$out_dir" -- \
        make -j"$(nproc)"
) >"$log" 2>&1 || rc=$?
if [ "$rc" -ne 0 ]; then
    echo "nuttx-env-probe: make FAILED (exit $rc). Error lines of $log:" >&2
    grep -nE '(^|[^a-z_])(error|Error)([:[ ]|$)|\*\*\*' "$log" | cut -c1-300 | head -n 30 >&2 || true
    echo "--- last lines:" >&2
    tail -n 15 "$log" >&2
    exit 1
fi

elf="$kernel/nuttx"
[ -f "$elf" ] || {
    echo "nuttx-env-probe: make succeeded but wrote no $elf" >&2
    exit 1
}
# The builtin and the reader it calls are in the image: `readelf` reads any
# ELF whatever the host's binutils target.
funcs="$(readelf -sW "$elf" | awk '$4 == "FUNC" && $7 != "UND" { print $8 }')"
for want in nros_env_probe_main nros_env_resolve_u32 nros_env_get nsh_main; do
    nros_grep_q -Fx "$want" <<<"$funcs" || {
        echo "nuttx-env-probe: $elf links, but lacks $want" >&2
        exit 1
    }
done
cp -f "$elf" "$out_dir/nuttx"

{
    printf 'nuttx:'
    printf ' %s' "$board_defconfig"
    git -C "$ROOT" ls-files -z -- integrations/nuttx scripts/nuttx/stage-external-apps.sh \
        scripts/nuttx/kconfig-frontend.sh scripts/nuttx/own-tree.sh scripts/nuttx/kernel-archives.sh \
        | while IFS= read -r -d '' f; do printf ' %s' "$ROOT/$f"; done
    printf '\n'
} > "$out_dir/nuttx-inputs.d"
echo "   built $out_dir/nuttx ($(stat -c %s "$out_dir/nuttx") bytes)"
