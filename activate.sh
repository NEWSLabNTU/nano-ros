# nano-ros workspace activation — bash / zsh / plain POSIX sh (dash: source
# it FROM the checkout root; a wrong cwd is refused loudly).
#
# Phase 218.C — single source of truth for env exports + PATH wiring.
# Source this once after `git clone`:
#
#     source ./activate.sh
#
# direnv users get it for free via `.envrc` (which sources this file).
# fish users source `./activate.fish` instead — the two files stay
# manually mirrored.
#
# This file does NOT install anything. It WIRES paths to artifacts that
# `just setup` (or `just setup-cli` for the CLI alone) produces. If the
# corresponding binaries / SDKs are absent, the export is harmlessly
# skipped — the script never errors.

# Resolve the workspace root per shell: ${BASH_SOURCE[0]} for bash,
# ${(%):-%N} for zsh, and for a plain POSIX sh the current directory —
# verified, because sh cannot know a sourced file's own path.
# when the script is `source`d.
#
# `cd -P` resolves symlinks, so a checkout reached through a symlinked parent
# (e.g. ~/data -> /mnt/wd) still records the ONE physical path. Plain `cd` +
# `pwd` keeps the alias, and the alias then propagates into PATH, the rc line
# bootstrap.sh proposes, RFC-0048's absolute-path `nros sync` output, and every
# path-keyed build cache — two names for one tree (issue 0375).
# scripts/bootstrap.sh resolves the same way.
# The CONDITION tests shell-version variables, not ${BASH_SOURCE[0]} — a
# plain POSIX sh (dash) rejects that as "Bad substitution" when the line
# EXECUTES, and the old `[ -n "${BASH_SOURCE[0]:-}" ]` guard executed in
# every shell. The branch BODIES are safe unquoted: a substitution a shell
# cannot parse only errors on the line that runs, and each body runs only
# in its own shell (measured: dash runs a file carrying both spellings in
# untaken branches without complaint).
if [ -n "${BASH_VERSION:-}" ]; then
    _nros_root="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
elif [ -n "${ZSH_VERSION:-}" ]; then
    _nros_root="$(cd -P "$(dirname "${(%):-%N}")" && pwd -P)"
else
    # Plain POSIX sh cannot know a sourced file's own path ($0 is the SHELL
    # here, not this file). Fall back to the current directory.
    _nros_root="$(pwd -P)"
fi
# Verify in EVERY shell — a wrong silent root would poison PATH, the patch
# tables, and every path-keyed cache (issue 0375's
# two-names-for-one-tree, worse). This is what catches a shell whose
# self-path idiom quietly broke (an eval'd `${(%):-%N}` returned the CALLER
# under zsh during this fix's own review — root=/tmp, no complaint).
if [ ! -f "$_nros_root/activate.sh" ] || [ ! -f "$_nros_root/nros-sdk-index.toml" ]; then
    echo "activate.sh: resolved workspace root '$_nros_root' does not look like the" >&2
    echo "  nano-ros checkout. Under bash/zsh, source the file by its real path;" >&2
    echo "  under a plain POSIX sh, run it FROM the checkout root" >&2
    echo "  (cd <checkout> && . ./activate.sh)." >&2
    return 1 2>/dev/null || exit 1
fi
# RFC-0103 D6 (amended 2026-10-12) — the checkout root is NOT exported, neither
# as NROS_REPO_DIR nor as CMake's nano_ros_ROOT. The `nros` binary knows its own
# SDK root (an in-tree build reads the checkout it was built in; a release
# reads its own share/nano-ros), cmake modules locate the root from their own
# path, and an explicit root is a flag (`--nano-ros-path`, `-Dnano_ros_ROOT`).
# A path in the shell is what a linked worktree inherits from its parent
# (issue 1280), so contributors and users now follow the same process.
# `_nros_root` stays a private variable for the PATH wiring below, and is unset
# at the end of this file.

# --- SDK-store lookup helpers (issue 0372) ---------------------------------
# THE RULE FOR THIS FILE: never let a glob reach the shell's word expansion.
# zsh's default `nomatch` makes an UNMATCHED glob a FATAL error, and this file
# is `source`d — so a bare `for d in "$store"/*/bin` (or `ls "$d"/*-gcc`) does
# not "skip harmlessly", it kills activation mid-file and silently drops every
# export below it. `find` reports nothing instead of failing, in every shell.
# The lookups below go through these helpers; add a caller here rather than
# reintroducing a glob at the call site.

# issue 1563 — the SDK store is CONSTRUCTED from the pin, never enumerated by
# version (phase-365 W4; `check-sdk-store-not-enumerated`). The store is shared
# by every checkout and ACCUMULATES versions, so a PATH built from a `find` over
# `<tool>/<version>/bin` put every provisioned version on it and let readdir
# order choose: measured, `13.2-nros4` beat the pinned `13.2-nros5`.
# shellcheck source=scripts/lib/sdk-pin.sh
. "$_nros_root/scripts/lib/sdk-pin.sh"
# RFC-0103 D6 — the store root is `$NROS_HOME`, else `~/.nros`
# (scripts/lib/store-root.sh). A retired root variable is reported here, once;
# activation carries on, and every `nros`/cmake/build-script run refuses it.
# shellcheck source=scripts/lib/store-root.sh
. "$_nros_root/scripts/lib/store-root.sh"
nros_store_retired || true
_nros_sdk_store() { printf '%s/sdk' "${NROS_HOME:-$HOME/.nros}"; }

# _nros_store_tool_bin <tool> <out-var> — the pinned bin dir of <tool> in the
# store (`nros_sdk_pinned_version`, scripts/lib/sdk-pin.sh — the one shell pin
# reader), else the legacy unversioned `<tool>/bin`, else empty. A pin that is
# NOT in the store is recorded in `_nros_store_stranded` for one notice below,
# and nothing is picked in its place.
#
# "Not in the store" is a statement about the PIN DIRECTORY, never about its
# `bin/`. Those are different questions, and conflating them made the notice
# contradict itself: the guard used to be `<pin>/bin` is not a directory, so a
# tool that ships no `bin/` at all was reported as
#
#   corrosion: pin 0.6.1-nros1 absent (present: 0.6.1-nros1 )
#
# naming the pin in both halves of one line. Two of the five rows printed on a
# fully provisioned host were this shape — `corrosion`, whose store prefix holds
# `lib/` and `share/` because it is a CMake package, and `zephyr-sdk`, whose
# binaries sit one level down in `<pin>/zephyr-sdk-<pin>/`. Neither belongs on
# PATH and neither is missing, so the right answer for both is to add nothing
# and say nothing; the notice exists for the other three rows, where the pinned
# version really is not there.
#
# This is a diagnostic-only fix: what lands on PATH is unchanged, because a
# prefix with no `bin/` was never picked from either. It matters because the
# false rows name issue 1563 in a line printed by every CI job, and a reader who
# believes them concludes that a provisioned Corrosion is unprovisioned — which
# is the confusion issue 1553 already paid for once.
_nros_store_tool_bin() {
    _nros_stb_dir="$(_nros_sdk_store)/$1"
    _nros_stb_out=""
    if _nros_stb_pin="$(nros_sdk_pinned_version "$1" "$_nros_root/nros-sdk-index.toml")"; then
        if [ -d "$_nros_stb_dir/$_nros_stb_pin/bin" ]; then
            _nros_stb_out="$_nros_stb_dir/$_nros_stb_pin/bin"
        elif [ ! -d "$_nros_stb_dir/$_nros_stb_pin" ] && [ -d "$_nros_stb_dir" ] && [ -n "$(find "$_nros_stb_dir" -mindepth 1 -maxdepth 1 -type d -name '[0-9]*' 2>/dev/null)" ]; then
            _nros_store_stranded="${_nros_store_stranded:-}  $1: pin $_nros_stb_pin absent (present: $(find "$_nros_stb_dir" -mindepth 1 -maxdepth 1 -type d -name '[0-9]*' -exec basename {} \; 2>/dev/null | tr '\n' ' '))
"
        fi
    fi
    if [ -z "$_nros_stb_out" ] && [ -d "$_nros_stb_dir/bin" ]; then
        _nros_stb_out="$_nros_stb_dir/bin"
    fi
    eval "$2=\$_nros_stb_out"
    unset _nros_stb_dir _nros_stb_out _nros_stb_pin
}

# True when directory $1 holds at least one `*-gcc` (cross-toolchain probe).
_nros_dir_has_gcc() {
    [ -n "$(find "$1" -maxdepth 1 -name '*-gcc' 2>/dev/null)" ]
}
# RFC-0048 (phase-287): the ament shape's `find_package(nano_ros REQUIRED)`
# locates `nano_rosConfig.cmake` through `-Dnano_ros_ROOT=<root>`, which
# `nros build` and the CMakePresets `nros init` writes pass. It is no longer
# exported here (RFC-0103 D6, amended 2026-10-12); a raw `cmake` names it.

# Rustup-managed toolchain: `scripts/bootstrap.sh` installs rustup, but only
# FUTURE shells pick up `~/.cargo/bin` (rustup edits .bashrc/.profile). The
# book's fresh-machine flow stays in the bootstrap shell, so wire it here —
# otherwise `nros setup`'s source builds die with `cargo: not found`
# (issue 0204 probe finding).
if [ -d "$HOME/.cargo/bin" ]; then
    case ":$PATH:" in
        *":$HOME/.cargo/bin:"*) ;;
        *) export PATH="$HOME/.cargo/bin:$PATH" ;;
    esac
fi

# ROS 2 Humble — sourcing setup.bash exports AMENT_PREFIX_PATH,
# CMAKE_PREFIX_PATH, ROS_DISTRO, etc. Required by `nros generate-rust`
# (resolves .msg defs via rosidl_adapter) + the cyclonedds codegen +
# every rmw_zenoh interop test.
#
# Issue 0639 — pick the file the CURRENT shell can actually read, and then
# check that it worked.
#
# This used to source `setup.bash` unconditionally. `setup.bash` is a bash
# script: under zsh it sets NOTHING (it reads `${BASH_SOURCE[0]}`, which zsh
# does not define) and it fails SILENTLY, so a zsh user got an activate.sh that
# reported success and no ROS environment at all. That is how a fixture lane
# launched from zsh invoked `/opt/ros/humble/bin/idlc` with no
# `LD_LIBRARY_PATH` and died `FAILED: [code=127]` on the first `.idl`, which
# reads as a missing tool rather than a missing environment.
#
# Measured on this host:
#
#   bash + setup.bash -> ROS_DISTRO=humble, LD_LIBRARY_PATH set
#   zsh  + setup.bash -> BOTH UNSET
#   zsh  + setup.sh   -> ROS_DISTRO=humble, LD_LIBRARY_PATH set
#   bash + setup.sh   -> ROS_DISTRO=humble, LD_LIBRARY_PATH set
#
# `setup.sh` is the POSIX one and works in both, so it is the fallback. bash
# keeps `setup.bash` so a working setup sees no change at all (it also pulls
# bash completions, which `setup.sh` does not).
#
# `activate.fish` has always handled this correctly — it looks for `setup.fish`
# and, when there is none, says so and names the remedy. This file was the one
# that assumed its own shell.
_nros_ros_setup=""
# Issue 2346 — a ROS 2 the caller already sourced (any edition: Jazzy on 24.04)
# is the one to keep. Sourcing Humble over it would mix two installs, and
# reporting Humble "not found" would tell a correctly set-up Jazzy shell it is
# broken.
if [ -n "${ROS_DISTRO:-}" ] && [ -n "${AMENT_PREFIX_PATH:-}" ]; then
    _nros_ros_sourced=1
elif [ -n "${BASH_VERSION:-}" ] && [ -f /opt/ros/humble/setup.bash ]; then
    _nros_ros_setup=/opt/ros/humble/setup.bash
elif [ -f /opt/ros/humble/setup.sh ]; then
    _nros_ros_setup=/opt/ros/humble/setup.sh
elif [ -f /opt/ros/humble/setup.bash ]; then
    _nros_ros_setup=/opt/ros/humble/setup.bash
fi

if [ -n "${_nros_ros_sourced:-}" ]; then
    unset _nros_ros_sourced
elif [ -n "$_nros_ros_setup" ]; then
    # ROS's setup scripts are not `set -u`-clean (`AMENT_TRACE_SETUP_FILES:
    # unbound variable` at setup.bash:8) — a strict-mode shell (`set -u`, the
    # probe's extracted script, any CI runner using `set -euo pipefail`) dies
    # INSIDE the sourced file, which reads as an activate.sh failure. Sourcing
    # someone else's script inherits their hygiene: suspend nounset for the
    # duration, restore whatever the caller had. `case $-` is POSIX and works
    # in bash and zsh (zsh's $- carries the same letters for set-options).
    case $- in *u*) _nros_had_nounset=1 ;; *) _nros_had_nounset="" ;; esac
    set +u
    # shellcheck disable=SC1090,SC1091
    . "$_nros_ros_setup"
    if [ -n "$_nros_had_nounset" ]; then set -u; fi
    unset _nros_had_nounset
    # Sourcing can succeed and set nothing (the zsh/`setup.bash` case above).
    # Say so rather than leave a build to discover it as `code=127` later.
    if [ -z "${ROS_DISTRO:-}" ]; then
        # Name the SHELL, not `$0` — when a file is sourced, `$0` is the file,
        # which would point the reader at activate.sh when the shell is the
        # thing that matters.
        if [ -n "${ZSH_VERSION:-}" ]; then _nros_shell=zsh
        elif [ -n "${BASH_VERSION:-}" ]; then _nros_shell=bash
        else _nros_shell="sh-compatible"; fi
        # issue 0639 — ROS 2 sourced but not loaded; the remedy is spelled out.
        echo "activate.sh: sourced $_nros_ros_setup but ROS_DISTRO is still unset —" \
            "the ROS environment did NOT load (shell: $_nros_shell). ROS-dependent" \
            "recipes will fail with missing tools or 'error while loading shared" \
            "libraries'. Source ROS 2 yourself first (. /opt/ros/<distro>/setup.sh)," \
            "then source activate.sh again; it keeps a ROS 2 already sourced." >&2
    fi
    unset _nros_ros_setup _nros_shell
else
    # issue 0373 F3 — the bare "ROS-dependent recipes will fail" left a
    # first-time reader unable to tell whether their setup was broken. Name
    # what actually needs it. Since issue 2275 that includes BUILDING an image:
    # configure generates its messages from a sourced ROS 2 and refuses an
    # unset AMENT_PREFIX_PATH (issue 2346 corrected the line below, which said
    # every build works without it).
    #
    # issue 0653 — RUNNING split off from BUILDING when RFC-0075 made the zenoh
    # router `rmw_zenoh_cpp/rmw_zenohd`, which ships with ROS. zenoh-pico is a
    # client, so a two-process zenoh example now needs that router and this host
    # has none. Say so here: the alternative is a silent hang in `Executor::open`
    # with nothing connecting it back to the missing ROS install.
    echo "activate.sh: no ROS 2 sourced and /opt/ros/humble/setup.bash not found." \
        "Setup does not need it; BUILDING an image does — configure generates its" \
        "messages from a sourced ROS 2 (source /opt/ros/<distro>/setup.bash first)." \
        "RUNNING a multi-process zenoh example also does: its router is ROS's" \
        "rmw_zenohd (set NROS_RMW_ZENOHD to override), or use --rmw cyclonedds, which" \
        "needs no daemon — see book/src/start/install.md" >&2
fi

# Issues 0359/0378 — the `scripts/bin/cargo` PATH shim that injected
# `--locked` project-wide is RETIRED (phase-485 W4,
# RFC-0104 D9). A leaf lock is seeded from the registry pin set and checked by
# `nros build` after resolution; the locked roots' locks are held to the pin set
# by `check-cargo-registry-pins`, and the recipes that build them pass `--locked`
# themselves. No variable to set, and no escape hatch to remember.

# pyo3 refuses an interpreter newer than the maximum it knows, and a rolling
# distro outruns that — this fired as:
#
#   error: the configured Python interpreter version (3.14) is newer than
#          PyO3's maximum supported version (3.13)
#
# pyo3's own remedy is to build against the stable ABI. It lived only in
# `just setup-launch-resolve`, so every OTHER lane that builds the resolver
# — `check-cli-clippy`, `check-test-targets`, … — still died on a 3.14 host.
# One export here covers all of them; it is inert where the interpreter is
# already supported, so there is no version probe and no second code path.
#
# The "revisit when the pin moves past 0.24" this comment used to end with has
# happened: `packages/cli` is on pyo3 0.29, which supports 3.14 NATIVELY —
# verified by building `colcon-nano-ros` with this variable explicitly UNSET.
# The export stays anyway, and is not dead weight: it is the forward guard for
# the next interpreter to outrun the pin, which is the same event that produced
# it. What it no longer does is paper over the CURRENT host.
#
# NOTE: `packages/cli/third-party/play_launch` is VENDORED and still pins 0.24,
# so that tree does depend on this. Do not remove the export while that pin
# stands.
: "${PYO3_USE_ABI3_FORWARD_COMPATIBILITY=1}"
export PYO3_USE_ABI3_FORWARD_COMPATIBILITY

# Cargo fetches git dependencies (the `ros-launch-manifest` tag every nano-ros
# crate pins) through the git CLI instead of its built-in libgit2. On host 118
# libgit2 failed twice in one day with `SSL error: unknown error; class=Ssl
# (16)`, once on the host and once in the runner container, while `git
# ls-remote` of the same URL passed 3 of 3 in both. This is a transport choice
# cargo offers, not a retry. A value the caller already exported is kept.
: "${CARGO_NET_GIT_FETCH_WITH_CLI=true}"
export CARGO_NET_GIT_FETCH_WITH_CLI

# `nros` CLI resolution: the in-tree per-checkout binary at
# `packages/cli/target/release/nros`, built by `just setup-cli`. Each
# nano-ros worktree carries its own CLI — no global PATH skew across
# trees. This is the sole source: the pre-218 `~/.nros/bin/nros` curl
# install (`scripts/install-nros.sh`) is retired, and the standalone
# `NEWSLabNTU/nros-cli` repo was merged in-tree at `packages/cli/`.
# Prepend UNCONDITIONALLY, whether or not the binary is there yet.
#
# This used to be `if [ -x <the binary> ]`, which loses the race a CI job runs
# every time: `source ./activate.sh` happens BEFORE `just setup <scope>` builds
# the CLI, so on a fresh checkout the directory was empty, the prepend was
# skipped, and PATH stayed fixed for the rest of the step. `setup-cli` then
# built the CLI into a directory that was not on PATH, and `nros` kept
# resolving to whatever else the host had — on the self-hosted runner, a
# DIFFERENT checkout at /mnt/evo/aeon/nano-ros. That CLI was stale against its
# own sources, so `just setup tier2` died with
#
#     Error: in-tree nros CLI is STALE — its sources changed since it was built
#
# blaming this checkout for another one's state. `build-wide` failed this way on
# every run once the runner was provisioned.
#
# Prepending a not-yet-populated directory is harmless — nothing resolves from
# it until the build lands — and it makes "this checkout's CLI wins" true
# regardless of the order the two steps run in. The hint below still fires
# correctly: `command -v nros` cannot find anything in an empty directory.
export PATH="$_nros_root/packages/cli/target/release:$PATH"
if [ -x "$_nros_root/packages/cli/target/release/nros" ]; then
    :
elif [ -z "${NROS_QUIET_ACTIVATE:-}" ] && ! command -v nros >/dev/null 2>&1; then
    # Phase 222.F.1 — first-run hint. The checkout has no built CLI AND
    # `nros` is not resolvable from any other PATH entry (e.g. ~/.nros/bin).
    # Tell the user how to fix it explicitly instead of letting a silent
    # "command not found" surprise them minutes later. Suppress with
    # NROS_QUIET_ACTIVATE=1 (CI lanes that build the CLI as a separate step).
    echo "[nano-ros] CLI not built yet. Run:" >&2
    echo "  ./scripts/bootstrap.sh           (builds the CLI from source; installs rustup if needed)" >&2
    echo "  Equivalent, if you have cargo:" >&2
    echo "  git submodule update --init packages/cli/third-party/play_launch \\" >&2
    echo "    && cargo build --release --manifest-path packages/cli/Cargo.toml --bin nros" >&2
    echo "  (set NROS_QUIET_ACTIVATE=1 to suppress this hint.)" >&2
fi

# Cross-compiler toolchains installed by `nros setup` land in the SDK store
# (~/.nros/sdk/<tool>/<version>/bin). Unlike qemu — which the test harness
# resolves via a build/<tool> prefix and deliberately keeps OFF the global
# PATH — a cross-gcc MUST be on PATH for cargo's `linker=` and the
# NuttX/Zephyr `make` to find it (e.g. riscv-none-elf-gcc for the riscv NuttX
# board, Phase 194.3c). Scope to store bin dirs that hold a whitelisted tool
# so the build/<tool> convention for qemu is preserved. A system cross-gcc
# (e.g. /usr/bin/arm-none-eabi-gcc) still resolves when the store has none.
#
# THAT FALLBACK STAYS, AND IT IS NO LONGER SILENT — issue 1117. PATH is not the
# whole story for a CMake cross build, and reading it as if it were cost two
# wrong diagnoses (issue 1113): this loop runs when activate.sh is SOURCED, so
# `nros setup --tool arm-none-eabi-gcc` in an already-active shell never reached
# PATH, and the build kept using the distro's 10.3.1 against a 13.2.rel1 pin
# with nothing printed. `cmake/toolchain/NanoRosCrossToolchain.cmake` now
# resolves the store DIRECTLY, so provisioning takes effect immediately, and it
# prints which compiler it picked and from where:
#
#   -- nano-ros: arm-none-eabi-gcc 13.2.1 via SDK store - <path> (pin 13.2.rel1)
#
# Its order is: -D/env NROS_<PREFIX>_PREFIX  ->  SDK store (the PINNED
# version only, issue 1546)  ->  this PATH. Point it at a toolchain of your own with, e.g.,
# `NROS_ARM_NONE_EABI_PREFIX=/opt/gcc/bin/arm-none-eabi`; before issue 1117 the
# only such knob was NROS_RISCV64_PREFIX, documented nowhere outside its own
# file. That one is retired (phase-581 W17): the riscv toolchain takes its index
# row's install root, RISCV_NONE_ELF_GCC_DIR, which `nros locate` reads too.
# `zenohd` was on this whitelist for the book's first-node flow (issue 0204),
# back when `nros setup native` installed a router into the store. It is gone:
# RFC-0075 / phase-362 retired the vendored router, nothing provisions one, and
# the entry outlived it — a RETIRED store copy kept winning `command -v` for
# months (issue 0653). Removing the name from `scripts/sdk-path-tools.txt` is
# what stopped that; `just doctor` reports a leftover directory.
#
# The router is resolved, never found on PATH: `nros_zenohd_bin` reads
# NROS_RMW_ZENOHD, then AMENT_PREFIX_PATH, then $ROS_DISTRO under /opt/ros.
_nros_sdk="$(_nros_sdk_store)"
if [ -d "$_nros_sdk" ]; then
    # One candidate per TOOL: its pinned `<tool>/<pin>/bin`, or the older
    # unversioned `<tool>/bin` (issue 1563). Enumerating the TOOLS is fine —
    # what a tool is called is not a version choice; which version is.
    while IFS= read -r _nros_tooldir; do
        [ -n "$_nros_tooldir" ] || continue
        _nros_store_tool_bin "${_nros_tooldir##*/}" _nros_tcbin
        [ -n "$_nros_tcbin" ] || continue
        # Cross-gcc toolchains, plus build host tools the RTOS `make` invokes by
        # bare name (genromfs — the NuttX rv-virt etc/ ROMFS bake, Phase 194.3c),
        # and sccache (issue 0074) — the justfile's `RUSTC_WRAPPER` + the zephyr
        # fixture CMake launcher auto-use it once it's on PATH.
        # espflash joined for issue 0486: `just esp32 build-qemu` packs its
        # flash image by invoking `espflash` by BARE NAME, so provisioning it
        # into the store is not enough.
        # issue 0663 — the list is DATA, in scripts/sdk-path-tools.txt, read by
        # this file and by activate.fish.
        _nros_want=0
        if _nros_dir_has_gcc "$_nros_tcbin"; then
            _nros_want=1
        else
            while IFS= read -r _nros_tool; do
                case "$_nros_tool" in ''|\#*) continue ;; esac
                if [ -x "$_nros_tcbin/$_nros_tool" ]; then
                    _nros_want=1
                    break
                fi
            done < "$_nros_root/scripts/sdk-path-tools.txt"
        fi
        if [ "$_nros_want" = "1" ]; then
            export PATH="$_nros_tcbin:$PATH"
        fi
    done <<EOF
$(find "$_nros_sdk" -mindepth 1 -maxdepth 1 -type d 2>/dev/null)
EOF
    unset _nros_tooldir _nros_tcbin _nros_want _nros_tool
fi
unset _nros_sdk
# The one notice: a pinned tool whose pin is not provisioned, NAMED with what
# is there instead — never picked from (the NanoRosCrossToolchain.cmake shape).
if [ -n "${_nros_store_stranded:-}" ] && [ -z "${NROS_QUIET_ACTIVATE:-}" ]; then
    # issue 1563 — the pin is the version; a stale neighbour is never picked.
    {
        echo "nano-ros: pinned SDK tool(s) not in the store — NOT put on PATH:"
        printf '%s' "$_nros_store_stranded"
        echo "  provision the pin: nros setup --tool <tool>   (set NROS_QUIET_ACTIVATE=1 to silence)"
    } >&2
fi
unset _nros_store_stranded

# Pinned make (>=4.4, fifo jobserver server) and ninja (>=1.13, its client) —
# Phase 176. NO block here any more: both are ordinary SDK-store tools now
# (`nros setup --tool make` / `--tool ninja`), so the generic store loop above
# puts them on PATH via `scripts/sdk-path-tools.txt`. They used to live under
# `third-party/` behind two bespoke `just workspace install-*` recipes, which
# meant a second version pin (`MAKE_VERSION`/`NINJA_VERSION`) that could drift
# from the index's.

# Zephyr's `west` is NOT put on PATH here. It is resolved when a Zephyr lane
# needs it, by `nros_zephyr_activate` in scripts/build/zephyr-python.sh.
#
# This used to prepend `scripts/zephyr/.venv/bin` whenever that directory held
# an executable `west`, which was wrong twice over. The venv serves ONE lane but
# PATH is the whole session, so it also replaced `python3` for the 37
# `check-*.py` gates, colcon, rosidl_adapter and the cyclonedds descriptor
# codegen — the 4.4 line already refused to do that (just/zephyr-dev.just
# invokes west THROUGH the venv interpreter for exactly this reason) while the
# 3.7 line did it globally. And the test was presence, not usability: a venv's
# `bin/python3` is a symlink and its packages live in
# `lib/python3.<minor>/site-packages`, so a tree copied to a host with a
# different minor version passes `-x` and still cannot import west. Measured in
# the ROS distrobox: venv built by Arch 3.14, symlink resolving to Ubuntu 3.10,
# `west --version` dying on ImportError with the venv first on PATH.

# Project `.env` overrides (runtime config, buffer tuning, SDK paths)
# + the just/sdk-env.just SSoT defaults. direnv loads `.env` via
# `dotenv_if_exists`; outside direnv we shell-source it here.
if [ -f "$_nros_root/.env" ]; then
    set -a
    # shellcheck disable=SC1091
    . "$_nros_root/.env"
    set +a
fi
# shellcheck disable=SC1091
. "$_nros_root/scripts/sdk-env.sh"

# phase-569 W4 — `<Tab>` completes `nros` verbs and names (boards, RMWs,
# knobs) in an interactive bash or zsh. The glue asks `nros` itself on each
# `<Tab>`; `nros completions` prints the same line for a startup file. zsh
# needs its completion system loaded (`compinit`) first; without it nothing
# is registered.
case $- in
    *i*)
        if command -v nros >/dev/null 2>&1; then
            if [ -n "${BASH_VERSION:-}" ]; then
                eval "$(COMPLETE=bash nros 2>/dev/null)"
            elif [ -n "${ZSH_VERSION:-}" ] && command -v compdef >/dev/null 2>&1; then
                eval "$(COMPLETE=zsh nros 2>/dev/null)"
            fi
        fi
        ;;
esac

unset _nros_root
unset -f _nros_dir_has_gcc _nros_store_tool_bin _nros_sdk_store 2>/dev/null || true
