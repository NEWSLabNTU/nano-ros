#!/usr/bin/env bash
#
# Build NuttX QEMU ARM virt image with an nros Rust application.
#
# This script:
#   1. Configures NuttX with the nros defconfig (networking + POSIX + virtio-net)
#   2. Builds the NuttX kernel + apps
#   3. Outputs a bootable ELF at $NUTTX_DIR/nuttx
#
# Prerequisites:
#   - ARM cross-compiler: arm-none-eabi-gcc
#   - Run `just setup-nuttx` to download sources
#   - the kconfig-frontends tools (`kconfig-conf`, `kconfig-tweak`); on
#     Debian/Ubuntu the `kconfig-frontends-nox` package. NuttX's own
#     `tools/configure.sh` needs both, and the script refuses without them.
#
# Environment (auto-resolved from project root if not set):
#   - NUTTX_DIR — NuttX source (default: third-party/nuttx/nuttx)
#   - NUTTX_APPS_DIR — NuttX apps source (default: third-party/nuttx/nuttx-apps)
#   - NUTTX_DEFCONFIG — board defconfig (the board overlay supplies this; default
#     is the qemu-arm board). A relative path is taken from the caller's cwd.
#   - NUTTX_BOARD_MAKEDEFS — optional board Make.defs path relative to NUTTX_DIR.
#     Default: DERIVED from the defconfig's CONFIG_ARCH / CONFIG_ARCH_CHIP /
#     CONFIG_ARCH_BOARD; an override for another arch is refused (issue 2914).
#
# Usage:
#   ./build-nuttx.sh                    # Build with default defconfig
#   ./build-nuttx.sh --clean            # Clean build artifacts
#   ./build-nuttx.sh --menuconfig       # Run NuttX menuconfig
#
set -euo pipefail

# This script lives in the shared build-script dir (scripts/nuttx/) so the NuttX
# builders are self-contained — the board-specific input (the defconfig) is
# supplied by the board overlay via NUTTX_DEFCONFIG, not derived from the script's
# location. PROJECT_ROOT resolves two levels up (scripts/nuttx → repo root).
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
DEFCONFIG="${NUTTX_DEFCONFIG:-$PROJECT_ROOT/packages/boards/nros-board-nuttx-qemu/nuttx-config/arm/defconfig}"
# Issues 2914/2915 — the board inputs, resolved once, before any `cd`.
# shellcheck source=scripts/nuttx/build-inputs.sh
. "$SCRIPT_DIR/build-inputs.sh"
DEFCONFIG="$(nros_nuttx_resolve_defconfig "$DEFCONFIG" "$PWD")" || exit 1

# --- Auto-resolve paths from project root if not set ---

# Issue 1840 — an inherited path naming ANOTHER checkout is re-rooted onto
# this one (the one rule, `checkout-paths.sh`); an out-of-tree SDK is kept.
# shellcheck source=scripts/lib/checkout-paths.sh
. "$PROJECT_ROOT/scripts/lib/checkout-paths.sh"
NUTTX_DIR="$(nros_reroot_checkout_path "${NUTTX_DIR:-$PROJECT_ROOT/third-party/nuttx/nuttx}" "$PROJECT_ROOT")"
NUTTX_APPS_DIR="$(nros_reroot_checkout_path "${NUTTX_APPS_DIR:-$PROJECT_ROOT/third-party/nuttx/nuttx-apps}" "$PROJECT_ROOT")"

# --- Validate environment ---

if [ ! -d "$NUTTX_DIR" ]; then
    echo "ERROR: NuttX not found at $NUTTX_DIR."
    echo "Run: just setup-nuttx"
    exit 1
fi

if [ ! -d "$NUTTX_DIR/include" ]; then
    echo "ERROR: NUTTX_DIR ($NUTTX_DIR) does not contain include/"
    echo "Run: just setup-nuttx"
    exit 1
fi

if [ ! -d "$NUTTX_APPS_DIR" ]; then
    echo "ERROR: NuttX apps not found at $NUTTX_APPS_DIR"
    echo "Run: just setup-nuttx"
    exit 1
fi

# 194.1: the cross-compiler is per-board (the board overlay / env sets
# NUTTX_CROSS; arm-none-eabi-gcc is the default for the qemu-arm board). NuttX's
# `make` selects the actual toolchain from the defconfig's CONFIG_ARCH_TOOLCHAIN
# + PATH; this is just a presence check with a board-correct hint.
NUTTX_CROSS="${NUTTX_CROSS:-arm-none-eabi-gcc}"
if ! command -v "$NUTTX_CROSS" &>/dev/null; then
    echo "ERROR: NuttX cross-compiler '$NUTTX_CROSS' not found on PATH."
    echo "Install it (e.g. \`nros setup <board>\` / \`sudo apt install gcc-arm-none-eabi\`)"
    echo "or set NUTTX_CROSS to your board's toolchain."
    exit 1
fi

# kconfig: the board config is a fragment that NuttX's own configure expands
# and resolves, and that needs the kconfig-frontends tools. One helper for
# every script that configures a NuttX tree (this one and the make road,
# `make-road-build.sh`); it refuses, saying how to install them, when they are
# missing.
# shellcheck source=scripts/nuttx/kconfig-frontend.sh
source "$SCRIPT_DIR/kconfig-frontend.sh"
nros_nuttx_kconfig_frontend || exit 1

# --- Handle arguments ---

# Issues 2773 / 2807 -- a distclean that fails is FATAL, with its output. It
# used to run as `make distclean 2>/dev/null || true`, so on an arch switch a
# clean that stopped part-way (2807: in the apps pass, before `boards/`) left
# the previous arch's objects for `ar` to archive into the next arch's
# libraries, and nothing said why. The one legitimate "nothing to clean" is a
# tree with no `.config`: there is no configured build to remove.
# `nros_nuttx_distclean` lives in kconfig-frontend.sh (#6443) beside the
# configure that writes what it cleans, and it is tested there
# (tests/nuttx-distclean-tests.sh).

case "${1:-}" in
    --clean)
        echo "Cleaning NuttX build..."
        cd "$NUTTX_DIR"
        nros_nuttx_distclean || exit 1
        echo "Done."
        exit 0
        ;;
    --menuconfig)
        echo "Running NuttX menuconfig..."
        cd "$NUTTX_DIR"
        if [ ! -f .config ]; then
            # The board config is a fragment (an `#include` of an upstream
            # config plus this board's differences), so it is configured,
            # never copied.
            _mk="$(nros_nuttx_board_makedefs "$NUTTX_DIR" "$DEFCONFIG" "${NUTTX_BOARD_MAKEDEFS:-}")" || exit 1
            nros_nuttx_configure "$NUTTX_DIR" "$NUTTX_APPS_DIR" "$DEFCONFIG" "$_mk" \
                "$PROJECT_ROOT/build/nuttx-configure/menuconfig" || exit 1
        fi
        make menuconfig
        echo "Save defconfig with: make savedefconfig"
        exit 0
        ;;
esac

# --- Configure NuttX ---

echo "=== NuttX Build ==="
echo "  NUTTX_DIR:      $NUTTX_DIR"
echo "  NUTTX_APPS_DIR: $NUTTX_APPS_DIR"
echo "  DEFCONFIG:      $DEFCONFIG"
echo ""

cd "$NUTTX_DIR"

# 194.4: serialize concurrent provisioning. Under the CMake self-provision path
# (`nros_nuttx_build_example`), many parallel example builds invoke this script
# against the *single shared* in-tree NuttX; without a lock their `make` /
# `make export` race (duplicate export dir, `.version.tmp` clobber). The lock +
# the up-to-date short-circuit below make all-but-the-first invocation a no-op.
#
# Issue 2622 — the lock, the markers and the snapshots are nano-ros's own state
# and live BESIDE the tree (`scripts/lib/nuttx-state.sh`), never in it.
# shellcheck source=scripts/lib/nuttx-state.sh
. "$PROJECT_ROOT/scripts/lib/nuttx-state.sh"
NROS_NUTTX_STATE="$(nros_nuttx_state_dir "$NUTTX_DIR")"
mkdir -p "$NROS_NUTTX_STATE"
exec 9>"$NROS_NUTTX_STATE/build.lock"
flock 9
# Under the lock: what a build before issue 2622 left in the tree.
nros_nuttx_retire_in_tree_state "$NUTTX_DIR"

# Set apps directory for NuttX build system
export APPDIR="$NUTTX_APPS_DIR"

# Issue #6532 — the kernel's own `make context` reads its source archives from
# the store (`[source.nuttx-kernel] archives`), never the network.
# shellcheck source=scripts/build/cargo.sh
. "$PROJECT_ROOT/scripts/build/cargo.sh"
# shellcheck source=scripts/nuttx/kernel-archives.sh
. "$SCRIPT_DIR/kernel-archives.sh"
_nros_cli="$(nros_cli_bin)" || { echo "ERROR: no nros CLI — run 'just setup-cli'" >&2; exit 1; }
nros_nuttx_kernel_archives_env "$_nros_cli" || exit 1

# Configure NuttX with its own `tools/configure.sh`: the board config is a
# fragment over an upstream config, which configure.sh expands, links the
# board's Make.defs for, and resolves (`nros_nuttx_configure`).
#
# Also detect a stale build tree: .depend files generated against a previous
# NuttX checkout can reference files that have since been moved (e.g.
# stdio/lib_libbsprintf.c → stream/lib_libbsprintf.c after an upstream
# reorganization), causing "No rule to make target" failures. We track the
# NuttX submodule HEAD in a marker file and distclean when it changes.
# 194.3c.3 / issue 2914: the board Make.defs is per-board (arch/chip/board) and
# DERIVED from the defconfig, which states all three. NUTTX_BOARD_MAKEDEFS
# (relative to NUTTX_DIR) still overrides it, but only within the defconfig's
# arch: a riscv defconfig beside the qemu-arm Make.defs, the old silent default,
# compiled with the host gcc and `-mfloat-abi=soft`.
BOARD_MAKEDEFS="$(nros_nuttx_board_makedefs "$NUTTX_DIR" "$DEFCONFIG" "${NUTTX_BOARD_MAKEDEFS:-}")" || exit 1
# phase-339 W1 — ARCH-KEYED everything below.
#
# Both architectures build in this one tree, so a single marker and a single
# export dir made whichever built last the owner: the other arch's already-linked
# entries went stale and its cells stopped running (issue 0433). The tree stays
# shared (NuttX builds in-tree; one `.config` at a time), but the OUTPUT each
# consumer links is now per-arch and survives the other arch's build.
#
# Derived from the DEFCONFIG, never from `.config` — at decision time the tree
# may still hold the other architecture, which is exactly the case this fixes.
# The file exists (resolved and checked at the top, issue 2915), so an empty
# value here is a defconfig that states none, never a path read from the wrong
# directory.
NUTTX_ARCH="$(nros_nuttx_defconfig_value "$DEFCONFIG" ARCH)"
if [ -z "$NUTTX_ARCH" ]; then
    echo "build-nuttx.sh: $DEFCONFIG declares no CONFIG_ARCH — cannot key the export" >&2
    exit 1
fi
# `risc-v` → `riscv`: the arch name reaches directory names and env vars.
NUTTX_ARCH="${NUTTX_ARCH//-/}"
# The per-arch snapshot consumers link against (phase-339 W2). Its own key file
# records what produced it, so freshness never depends on the shared tree.
# issue 0750 (B) — the snapshot is named for the CONFIG, not the arch.
#
# Two configurations of ONE arch are a real case (`arm` and a future `arm-smp`:
# same CONFIG_ARCH, same e_machine, different kernels), and naming the snapshot
# `-${NUTTX_ARCH}` would land both in one directory. The key file inside would
# still catch it — it is HEAD:sha256(defconfig) — but only as a rebuild thrash
# on every lane switch, and `nuttx_kernel_path_for()`'s `e_machine` check cannot
# tell the two apart at all (that check exists for arm-vs-riscv, issue 0743).
#
# The id is DERIVED from the defconfig's own directory
# (`nuttx-config/<id>/defconfig`), never a hand-maintained list. The existing
# dirs are `arm` and `riscv`, which are exactly the strings the arch produced,
# so this renames nothing today and gives `arm-smp` for free tomorrow.
NUTTX_CONFIG_ID=$(basename "$(dirname "$DEFCONFIG")")
if [ -z "$NUTTX_CONFIG_ID" ] || [ "$NUTTX_CONFIG_ID" = "." ]; then
    echo "build-nuttx.sh: cannot derive a config id from '$DEFCONFIG' — expected .../<id>/defconfig" >&2
    exit 1
fi
NUTTX_SNAPSHOT="$(nros_nuttx_export_snapshot "$NUTTX_DIR" "$NUTTX_CONFIG_ID")"
NUTTX_SNAPSHOT_KEY="${NUTTX_SNAPSHOT}/.nros-export-key"

MARKER="$NROS_NUTTX_STATE/build-head-${NUTTX_CONFIG_ID}"
CURRENT_HEAD=$(git -C "$NUTTX_DIR" rev-parse HEAD 2>/dev/null || echo "unknown")
# 194.5: key the marker on the NuttX HEAD *and* this board's defconfig (content
# hash) so a board/config switch — not just a submodule-HEAD change — forces a
# reconfigure. The old HEAD-only marker silently built a stale or *other-board*
# config when the shared NuttX tree was already configured for a different board
# (the single in-tree .config can only hold one board at a time).
DEFCONFIG_HASH=$(sha256sum "$DEFCONFIG" 2>/dev/null | cut -d' ' -f1)
# The scripts that build the export are inputs too: a change to WHAT gets
# built or packed (the configure, the `pass2` targets, the board library) must
# rebuild an export the old script produced. Without this edge an export
# missing the board library read as current after the script learned to build it.
BUILD_SCRIPTS_HASH=$(cat "$SCRIPT_DIR/build-nuttx.sh" "$SCRIPT_DIR/kconfig-frontend.sh" \
    | sha256sum | cut -d' ' -f1)
CURRENT_KEY="${CURRENT_HEAD}:${DEFCONFIG_HASH}:${BUILD_SCRIPTS_HASH}"
STORED_KEY=$(cat "$MARKER" 2>/dev/null || echo "none")

# phase-339 W1 — SNAPSHOT SHORT-CIRCUIT, deliberately ahead of every tree check.
#
# This arch's snapshot is valid or not on its own terms: it records the
# `HEAD:defconfig-hash` that produced it, and consumers link IT rather than the
# shared tree. So when the key matches there is nothing to do — no matter which
# architecture the tree currently holds.
#
# Ordering is the whole point. Behind the `NEEDS_RECONFIG` checks below this
# never fires in the case that matters: those checks compare the DEFCONFIG's
# board against the live `.config`, which is the OTHER arch exactly when we most
# want to skip. That is what made `build-fixtures` reconfigure the tree twice per
# run (issue 0433) — and with the snapshot in place, rebuilding is not just slow
# but pointless.
# phase-550 W3b — what NuttX says about the CPU, as a cargo config fragment.
#
# The export's `scripts/Make.defs` states the CPU flags the kernel was built
# with (`ARCHCPUFLAGS`). Every cargo run for a NuttX image passes this file with
# `--config` (`nros build`, and the cmake road's `nros_nuttx_build_example`), so
# rustc's link driver and cc-rs take NuttX's flags and nothing restates them:
#
#   [target.'cfg(target_os = "nuttx")'] rustflags  -> `-C link-args=<flags>`,
#       joined by cargo with the board's own `[target.<triple>]` rustflags;
#   [env] TARGET_CFLAGS / TARGET_CXXFLAGS           -> cc-rs's cross-compile
#       flags (it reads the `TARGET_` spelling only when target != host).
#
# Written beside the snapshot on every run, and only when its text changes, so
# an unchanged kernel leaves its mtime (and every cargo fingerprint) alone.
nros_nuttx_write_cargo_cpu_config() {
    local snap="$1" defs="$1/scripts/Make.defs" out="$1/nros-cargo.toml" flags tmp
    flags=$(sed -n 's/^ARCHCPUFLAGS[[:space:]]*=[[:space:]]*//p' "$defs" 2>/dev/null \
        | head -1 | sed 's/[[:space:]]*$//')
    if [ -z "$flags" ]; then
        echo "build-nuttx.sh: $defs states no ARCHCPUFLAGS; cannot write $out" >&2
        return 1
    fi
    tmp="$out.tmp"
    {
        echo "# GENERATED by scripts/nuttx/build-nuttx.sh from scripts/Make.defs (ARCHCPUFLAGS)."
        echo "# The CPU flags NuttX built this kernel with; do not edit."
        echo "[target.'cfg(target_os = \"nuttx\")']"
        echo "rustflags = [\"-C\", \"link-args=$flags\"]"
        echo ""
        echo "[env]"
        echo "TARGET_CFLAGS = \"$flags\""
        echo "TARGET_CXXFLAGS = \"$flags\""
    } > "$tmp"
    if cmp -s "$tmp" "$out"; then
        rm -f "$tmp"
    else
        mv "$tmp" "$out"
    fi
}

# Issues 2773 / 2807 -- an export recorded before the machine check below
# existed may already hold another arch's object, and its key alone would keep
# it "up-to-date" forever. Re-check it here (it reads the archives, about a
# second); a foreign member drops the key and forces the distclean below,
# since the tree that produced it still holds the objects (an object newer
# than its source is not recompiled, and `ar` replaces only what it re-adds).
#
# #6443 -- checked whether or not the export carries a key. A refused export
# never gets one (the refusal below exits before writing it), and this check
# used to run only for a KEYED export. So a poisoned export was never
# re-examined, the tree's own marker and board still matched, nothing forced a
# distclean, and every later run rebuilt incrementally over the same foreign
# objects and was refused again (243's m596 tree, #6440 then #6432).
FOREIGN_EXPORT=0
if nros_nuttx_export_foreign "$NUTTX_SNAPSHOT" "$NUTTX_ARCH"; then
    echo "NuttX ${NUTTX_ARCH} export holds another machine's objects — not current; rebuilding."
    rm -f "$NUTTX_SNAPSHOT_KEY"
    FOREIGN_EXPORT=1
fi
if [ -f "$NUTTX_SNAPSHOT_KEY" ] \
    && [ "$(cat "$NUTTX_SNAPSHOT_KEY" 2>/dev/null)" = "$CURRENT_KEY" ]; then
    echo "NuttX ${NUTTX_ARCH} export up-to-date ($NUTTX_SNAPSHOT) — skipping build/export."
    # Issue 0525 — say so when the SHARED tree is left holding another arch.
    #
    # Skipping is right (issue 0433: reconfiguring twice per `build-fixtures`
    # run is pointless once the snapshot exists), but it has a side effect the
    # caller cannot see: `$NUTTX_DIR/.config` and the generated
    # `include/nuttx/config.h` still describe whichever arch was configured
    # LAST. Anything deriving a compile input from the tree then gets the wrong
    # memory map and the wrong ABI — that is issue 0511, where the ARM image
    # linked against RISC-V's `CONFIG_FLASH_SIZE=0` and every ROM byte
    # "overflowed".
    #
    # The contract is: this path guarantees the SNAPSHOT, never the tree. Making
    # it audible costs one grep and turns a silent trap into a stated fact.
    _want_board=$(sed -n 's/^CONFIG_ARCH_BOARD=//p' "$DEFCONFIG" 2>/dev/null | head -1)
    _have_board=$(sed -n 's/^CONFIG_ARCH_BOARD=//p' .config 2>/dev/null | head -1)
    if [ -n "$_have_board" ] && [ -n "$_want_board" ] && [ "$_have_board" != "$_want_board" ]; then
        echo "  NOTE: the shared tree stays configured for ${_have_board}, not ${_want_board}."
        echo "        This path guarantees the snapshot, not \$NUTTX_DIR. Build inputs must"
        echo "        resolve headers via nros_build_paths::nuttx_include_root, which reads"
        # issue 0525: the shared tree is last-configured-wins; the snapshot is
        # per-arch, and check-nuttx-shared-tree-headers gates the readers.
        echo "        ${NUTTX_SNAPSHOT}/include."
    fi
    nros_nuttx_write_cargo_cpu_config "$NUTTX_SNAPSHOT" || exit 1
    exit 0
fi
# Self-validate the in-tree config against this board (catches an external
# reconfigure that didn't touch the marker).
EXPECTED_BOARD=$(grep -E '^CONFIG_ARCH_BOARD=' "$DEFCONFIG" 2>/dev/null || true)
ACTUAL_BOARD=$(grep -E '^CONFIG_ARCH_BOARD=' .config 2>/dev/null || true)
NEEDS_RECONFIG=0

if [ ! -f .config ] || [ ! -f Make.defs ]; then
    NEEDS_RECONFIG=1
fi
if [ "$FOREIGN_EXPORT" -eq 1 ]; then
    echo "NuttX tree built an export with another machine's objects — distcleaning and reconfiguring."
    NEEDS_RECONFIG=1
fi
if [ "$CURRENT_KEY" != "$STORED_KEY" ]; then
    echo "NuttX HEAD/defconfig changed ($STORED_KEY → $CURRENT_KEY) — reconfiguring."
    NEEDS_RECONFIG=1
fi
if [ -n "$EXPECTED_BOARD" ] && [ "$EXPECTED_BOARD" != "$ACTUAL_BOARD" ]; then
    echo "NuttX tree is configured for '${ACTUAL_BOARD:-<none>}', need '$EXPECTED_BOARD' — reconfiguring."
    NEEDS_RECONFIG=1
fi

if [ "$NEEDS_RECONFIG" -eq 1 ]; then
    echo "Configuring NuttX..."
    nros_nuttx_distclean || exit 1
    # #165 — regenerate a VALID apps/external staging before the configure. The
    # kernel distclean above does NOT touch the apps tree, so a STALE
    # external/Kconfig survives across reconfigures/arch-switches — e.g. an old
    # per-example staging (pre-212.M-F.12) that `source`s per-example Kconfigs
    # which no longer exist, or apps for the other arch. `make olddefconfig` then
    # hard-fails sourcing a missing Kconfig (observed 2026-07-09 on the arm→riscv
    # switch). stage-external-apps writes the current minimal integration-shell
    # Kconfig, so the staging always matches this script's version. Best-effort
    # (a NuttX tree that is not a nano-ros apps tree just keeps its own external/).
    bash "$PROJECT_ROOT/scripts/nuttx/stage-external-apps.sh" "$NUTTX_APPS_DIR" \
        >/dev/null 2>&1 || true
    nros_nuttx_configure "$NUTTX_DIR" "$NUTTX_APPS_DIR" "$DEFCONFIG" "$BOARD_MAKEDEFS" \
        "$PROJECT_ROOT/build/nuttx-configure/$NUTTX_CONFIG_ID" || exit 1
    echo "$CURRENT_KEY" > "$MARKER"
fi

# 194.4: true up-to-date short-circuit. When no reconfigure was needed (HEAD +
# defconfig + board all match the marker) AND a completed export is present,
# the export is already current — skip `make`/`make export` entirely so the
# provision is a real no-op (build-once-link-many). The export-presence check
# also recovers from a prior run that reconfigured but failed mid-build (fresh
# marker, missing export ⇒ NEEDS_RECONFIG=0 but no tarball ⇒ rebuild).
if [ "$NEEDS_RECONFIG" -eq 0 ]; then
    :
fi

# --- Build NuttX ---

echo "Building NuttX..."
NCPUS=$(nproc 2>/dev/null || echo 4)
# `pass2`, not the default target: the libraries `make export` packs, and no
# final link. The board config names the image's entry in
# CONFIG_INIT_ENTRYPOINT (`nros_nuttx_entry`), which only an image defines,
# so a bare kernel has nothing to start and cannot link. Nothing links the
# shared tree's `nuttx` anyway: every consumer links the per-arch export.
# issue 1403 — every `make -j` runs under the stall watchdog
# (`check-jobserver-makes-watched`): a kernel make that stalls inside a fixture
# fan-out keeps the OUTER make's child alive, so only a watchdog on this make
# can turn it into a verdict. Fires only on "no live child, no CPU" for
# NROS_JOBSERVER_STALL_SECS; otherwise transparent.
python3 "$PROJECT_ROOT/scripts/build/make-stall-watchdog.py" \
    --label "nuttx kernel" --diag-dir "$PWD" -- \
    make -j"$NCPUS" pass2
# Two things only the final link's rule builds, which `pass2` therefore
# skips: the board library (`make export` packs it only if it exists; without
# it an image links with no `board_app_initialize` / `board_autoled_on`) and
# the arch's head object (arm's `arm_vectortab.o`, which the snapshot copies
# below and the board crate links; without it the crate skips its image-link
# staging and the link finds no kernel libraries). The arch Makefile's `all`
# builds the head object (and the already-built `libarch`).
make -C "arch/$(sed -n 's/^CONFIG_ARCH="\(.*\)"$/\1/p' .config)/src" TOPDIR="$PWD" \
    all "board/libboard.a"

# --- Export NuttX for external C/C++ apps ---

# `make export` is not idempotent: it mkdir's `nuttx-export-<ver>/` and fails
# ("File exists") if a prior run left that dir (or a stale tarball) behind.
# Clear both so export always starts clean (194.4 — repeated cmake-driven
# provisioning would otherwise wedge on the leftover from an interrupted run).
echo "Exporting NuttX..."
# `make export` is not idempotent: it mkdir's `nuttx-export-<ver>/` and fails
# ("File exists") on a leftover. Clear only the UNVERSIONED staging products it
# writes — never `nros-nuttx-export-*`, which is the other architecture's
# snapshot (phase-339 W1; the old `rm -rf nuttx-export-*` wiped it).
rm -rf nuttx-export-*.tar.gz nuttx-export-*/
make export
# `|| true` — `make export` producing no tarball is what the `[ -n ]` below
# handles; an unmatched glob is `ls` exiting non-zero (issue 1249).
EXPORT_TAR=$(ls nuttx-export-*.tar.gz 2>/dev/null | head -1 || true)
if [ -n "$EXPORT_TAR" ]; then
    EXPORT_DIR="${EXPORT_TAR%.tar.gz}"
    rm -rf "$EXPORT_DIR"
    tar xzf "$EXPORT_TAR"
    # Move the freshly extracted export into this arch's stable snapshot path.
    # Consumers link `<snapshot>/libs`, so the path must not carry the NuttX
    # version (it would change under them on a submodule bump) nor be shared
    # between architectures (the whole defect).
    rm -rf "$NUTTX_SNAPSHOT"
    mv "$EXPORT_DIR" "$NUTTX_SNAPSHOT"
    rm -f "$EXPORT_TAR"

    # The vector table is an intermediate object `make export` does not ship,
    # and the arm image link needs it (riscv sets NUTTX_VECTORTAB="" and skips).
    # Snapshot it beside the other startup objects so nothing reaches back into
    # the live tree.
    for _vt in arch/*/src/*_vectortab.o; do
        if [ -f "$_vt" ]; then
            mkdir -p "$NUTTX_SNAPSHOT/startup"
            cp "$_vt" "$NUTTX_SNAPSHOT/startup/"
        fi
    done

    # Record what produced this snapshot. The short-circuit above reads it, so
    # freshness is a property of the SNAPSHOT rather than of the shared tree.
    nros_nuttx_write_cargo_cpu_config "$NUTTX_SNAPSHOT" || exit 1
    # Issues 2773 / 2807 -- no key for an export holding another machine's
    # object. `ar` checks no machine type, and the key is what makes the next
    # run skip the build, so a poisoned export recorded here stayed "current"
    # until HEAD, defconfig or board moved. Refused, it is rebuilt next run.
    # #6443 -- a refusal also drops the tree marker: the tree that built it
    # still holds the foreign objects, so the next run must reconfigure and
    # distclean instead of rebuilding over them.
    nros_nuttx_accept_export "$NUTTX_SNAPSHOT" "$NUTTX_ARCH" "$MARKER" || exit 1
    echo "$CURRENT_KEY" > "$NUTTX_SNAPSHOT_KEY"
    echo "  Export: $NUTTX_SNAPSHOT (arch ${NUTTX_ARCH})"
else
    echo "  WARNING: make export did not produce a tarball"
fi

echo ""
echo "=== Build Complete ==="
echo "  NuttX export: $NUTTX_SNAPSHOT"
echo "  An image links against it; \`nros run\` boots the image."
