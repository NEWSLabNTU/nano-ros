#!/usr/bin/env bash
# #6443 -- the NuttX distclean must not depend on a Make.defs link it does not
# own. A tree configured for one arch whose Make.defs link dangled (the stage
# dir under build/ was removed) used to skip `make distclean` as "nothing
# configured", and the next arch's export carried the old arch's objects
# (86 ARM members in a RISC-V export, 243's matrix build of #6440).
#
# Drives `nros_nuttx_distclean` and `nros_nuttx_own_makedefs`
# (scripts/nuttx/kconfig-frontend.sh) over a fake NuttX tree whose Makefile
# records that distclean ran. No NuttX, no toolchain, about a second.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/nuttx/build-inputs.sh
. "$here/scripts/nuttx/build-inputs.sh"
# shellcheck source=scripts/nuttx/kconfig-frontend.sh
. "$here/scripts/nuttx/kconfig-frontend.sh"
t="$(mktemp -d)"
trap 'rm -rf "$t"' EXIT
PROJECT_ROOT="$t/proj"
fails=0
ok()  { echo "  ok   $1"; }
bad() { echo "  FAIL $1" >&2; fails=$((fails + 1)); }

# A configured fake tree for <board>, with an "object" from the configured arch.
mktree() { # <dir> <write CONFIG_ARCH_BOARD: yes|no>
    local d="$1"
    rm -rf "$d"
    mkdir -p "$d/boards/arm/qemu/qemu-armv7a/scripts"
    printf 'MARK = arm\n' >"$d/boards/arm/qemu/qemu-armv7a/scripts/Make.defs"
    {
        echo 'CONFIG_ARCH="arm"'
        echo 'CONFIG_ARCH_CHIP="qemu"'
        [ "$2" = yes ] && echo 'CONFIG_ARCH_BOARD="qemu-armv7a"'
    } >"$d/.config"
    printf 'include Make.defs\ndistclean:\n\trm -f .config Make.defs arm.o\n\ttouch distclean.ran\n' \
        >"$d/Makefile"
    touch "$d/arm.o"
}

# 1. The defect: .config present, Make.defs a DANGLING link (its stage dir gone).
d="$t/tree1"; mktree "$d" yes
ln -s "$t/gone/build/nuttx-configure/arm/Make.defs" "$d/Make.defs"
out="$(cd "$d" && nros_nuttx_distclean 2>&1)"; rc=$?
if [ "$rc" -eq 0 ] && [ -f "$d/distclean.ran" ] && [ ! -e "$d/arm.o" ]; then
    ok "a configured tree with a dangling Make.defs is distcleaned, not skipped"
else
    bad "dangling Make.defs: rc=$rc, ran=$([ -f "$d/distclean.ran" ] && echo y || echo n), arm.o=$([ -e "$d/arm.o" ] && echo kept || echo gone): $out"
fi
case "$out" in
    *"restored from .config's board"*) ok "it says the Make.defs was restored, and from where" ;;
    *) bad "no restore message: $out" ;;
esac

# 2. Nothing configured: no .config is the one legitimate skip.
d="$t/tree2"; mktree "$d" yes; rm -f "$d/.config"
out="$(cd "$d" && nros_nuttx_distclean 2>&1)"; rc=$?
if [ "$rc" -eq 0 ] && [ ! -f "$d/distclean.ran" ]; then
    ok "a tree with no .config is skipped"
else
    bad "no .config: rc=$rc, ran=$([ -f "$d/distclean.ran" ] && echo y || echo n): $out"
fi

# 3. Configured, Make.defs unusable, and the board cannot be derived: REFUSE.
d="$t/tree3"; mktree "$d" no
ln -s "$t/gone/Make.defs" "$d/Make.defs"
out="$(cd "$d" && nros_nuttx_distclean 2>&1)"; rc=$?
if [ "$rc" -ne 0 ] && [ -e "$d/arm.o" ] && [[ "$out" == *"refusing to skip the distclean"* ]]; then
    ok "an underivable board refuses instead of skipping"
else
    bad "underivable board: rc=$rc: $out"
fi

# 4. A healthy linked Make.defs still distcleans (no behaviour change).
d="$t/tree4"; mktree "$d" yes
ln -s "$d/boards/arm/qemu/qemu-armv7a/scripts/Make.defs" "$d/Make.defs"
out="$(cd "$d" && nros_nuttx_distclean 2>&1)"; rc=$?
[ "$rc" -eq 0 ] && [ -f "$d/distclean.ran" ] && [[ "$out" != *restored* ]] \
    && ok "a live Make.defs link distcleans as before" || bad "live link: rc=$rc: $out"

# 5. The configure leaves a COPY: the tree's Make.defs names nothing outside it.
d="$t/tree5"; mktree "$d" yes
ln -s "$d/boards/arm/qemu/qemu-armv7a/scripts/Make.defs" "$d/Make.defs"
if nros_nuttx_own_makedefs "$d" && [ -f "$d/Make.defs" ] && [ ! -L "$d/Make.defs" ] \
    && [ "$(cat "$d/Make.defs")" = "MARK = arm" ]; then
    ok "own_makedefs turns the link into a copy of its target"
else
    bad "own_makedefs: $(ls -l "$d/Make.defs" 2>&1)"
fi
rm -f "$d/Make.defs"; ln -s "$t/gone/x" "$d/Make.defs"
if nros_nuttx_own_makedefs "$d" 2>/dev/null; then
    bad "own_makedefs accepted a dangling link"
else
    ok "own_makedefs refuses a dangling link"
fi

# 6. The second leg (243's m596 tree): an UNKEYED export holding foreign
#    objects, beside a tree marker that still matches. It must be found, and
#    finding it must lead to the distclean that recovers the tree.
fake_check="$t/check"
printf '#!/bin/sh\n[ -e "$1/FOREIGN" ] && exit 1\nexit 0\n' >"$fake_check"; chmod +x "$fake_check"
export NROS_NUTTX_EXPORT_CHECK="$fake_check"
exp="$t/export-riscv"; mkdir -p "$exp"; touch "$exp/FOREIGN"   # no .nros-export-key
if nros_nuttx_export_foreign "$exp" riscv; then
    ok "an unkeyed export holding foreign objects is found"
else
    bad "an unkeyed poisoned export was not found"
fi
d="$t/tree6"; mktree "$d" yes
ln -s "$d/boards/arm/qemu/qemu-armv7a/scripts/Make.defs" "$d/Make.defs"
if nros_nuttx_export_foreign "$exp" riscv && (cd "$d" && nros_nuttx_distclean >/dev/null 2>&1) \
    && [ -f "$d/distclean.ran" ] && [ ! -e "$d/arm.o" ]; then
    ok "a found poisoned export leads to the distclean that recovers the tree"
else
    bad "poisoned export did not lead to a distclean"
fi
rm -f "$exp/FOREIGN"
nros_nuttx_export_foreign "$exp" riscv && bad "a clean export read as foreign" || ok "a clean export is not foreign"
nros_nuttx_export_foreign "$t/no-such-export" riscv && bad "a missing export read as foreign" \
    || ok "a missing export is not foreign"

# 7. A refused export drops the tree marker, so the next run reconfigures.
marker="$t/build-head-riscv"; echo key >"$marker"; touch "$exp/FOREIGN"
if ! nros_nuttx_accept_export "$exp" riscv "$marker" && [ ! -e "$marker" ]; then
    ok "a refused export drops the tree marker"
else
    bad "refused export: marker $([ -e "$marker" ] && echo kept || echo dropped)"
fi
rm -f "$exp/FOREIGN"; echo key >"$marker"
nros_nuttx_accept_export "$exp" riscv "$marker" && [ -e "$marker" ] \
    && ok "an accepted export keeps the marker" || bad "accepted export lost its marker"
unset NROS_NUTTX_EXPORT_CHECK

if [ "$fails" -ne 0 ]; then
    echo "nuttx-distclean tests: $fails FAILED" >&2
    exit 1
fi
echo "nuttx-distclean tests: OK"
