# nano-ros workspace activation — fish shell.
#
# Phase 218.C — fish-shell mirror of `activate.sh`. Source after clone:
#
#     source ./activate.fish
#
# Hand-maintained sibling of `activate.sh`. When you change one, sync
# the other. The two files share no autogen pipeline by design — a
# generator would be a sharper edge than parallel hand-edits across
# two ~50 LoC files.

# `pwd -P` resolves symlinks so a checkout reached through a symlinked parent
# records the ONE physical path (issue 0375; mirror of activate.sh).
set -l _nros_root (cd (dirname (status -f)); pwd -P)
# RFC-0103 D6 (amended 2026-10-12) — neither NROS_REPO_DIR nor CMake's
# nano_ros_ROOT is exported (mirror of activate.sh). The `nros` binary knows its
# own SDK root, cmake modules locate it from their own path, and an explicit
# root is a flag (`--nano-ros-path`, `-Dnano_ros_ROOT`). A path in the shell is
# what a linked worktree inherits from its parent (issue 1280).

# pyo3 0.24 caps the interpreter at 3.13; a rolling distro ships 3.14 and the
# resolver build dies. Build against the stable ABI instead — inert where the
# interpreter is already supported. Mirror of activate.sh.
set -q PYO3_USE_ABI3_FORWARD_COMPATIBILITY; or set -gx PYO3_USE_ABI3_FORWARD_COMPATIBILITY 1

# Cargo fetches git dependencies through the git CLI, not libgit2, whose TLS
# failed where the git CLI passed. Mirror of activate.sh.
set -q CARGO_NET_GIT_FETCH_WITH_CLI; or set -gx CARGO_NET_GIT_FETCH_WITH_CLI true

# ROS 2 Humble — fish needs `bass` or a hand-port of setup.bash. The
# user `source setup.fish` if their ROS install ships one; otherwise
# we leave AMENT/CMAKE prefix paths unset. The recipes that need ROS
# either source it themselves (just/zephyr.just) or document the
# requirement in their README.
# Issue 2346 — keep a ROS 2 the caller already sourced (any edition), as
# activate.sh does.
if set -q ROS_DISTRO; and set -q AMENT_PREFIX_PATH
    true
else if test -f /opt/ros/humble/setup.fish
    source /opt/ros/humble/setup.fish
else if test -f /opt/ros/humble/setup.bash
    echo "activate.fish: fish shell — /opt/ros/humble/setup.bash exists but no setup.fish." >&2
    echo "Install the 'bass' fish plugin (https://github.com/edc/bass) and run:" >&2
    echo "    bass source /opt/ros/humble/setup.bash" >&2
    echo "or use a bash subshell for ROS-dependent commands." >&2
end

# Rustup-managed toolchain (mirror of activate.sh): bootstrap.sh installs
# rustup, but only future shells pick up ~/.cargo/bin — the shell that just
# ran bootstrap needs it wired here (issue 0204 probe finding).
if test -d $HOME/.cargo/bin; and not contains $HOME/.cargo/bin $PATH
    set -gx PATH $HOME/.cargo/bin $PATH
end

# `nros` CLI resolution: the in-tree per-checkout binary (mirror of
# `activate.sh`). The pre-218 `~/.nros/bin/nros` curl install is
# retired; `packages/cli/target/release/nros` is the sole source.
if test -x $_nros_root/packages/cli/target/release/nros
    set -gx PATH $_nros_root/packages/cli/target/release $PATH
else if not set -q NROS_QUIET_ACTIVATE; and not command -v nros >/dev/null 2>&1
    # Phase 222.F.2 — first-run hint (fish mirror of activate.sh §222.F.1).
    # See activate.sh for rationale; NROS_QUIET_ACTIVATE=1 suppresses.
    echo "[nano-ros] CLI not built yet. Run:" >&2
    echo "  ./scripts/bootstrap.sh           (builds the CLI from source; installs rustup if needed)" >&2
    echo "  Equivalent, if you have cargo:" >&2
    echo "  git submodule update --init packages/cli/third-party/play_launch \\" >&2
    echo "    && cargo build --release --manifest-path packages/cli/Cargo.toml --bin nros" >&2
    echo "  (set NROS_QUIET_ACTIVATE=1 to suppress this hint.)" >&2
end

# issue 1563 — the SDK store is CONSTRUCTED from the pin, never enumerated by
# version (mirror of activate.sh; the pin reader is the one shell spelling,
# scripts/lib/sdk-pin.sh, called through bash).
# RFC-0103 D6 — one store-root variable, `$NROS_HOME` (mirror of
# scripts/lib/store-root.sh). A retired one is reported, activation continues.
if set -q NROS_STORE
    echo "error: \$NROS_STORE is retired — set NROS_HOME to the same directory" >&2
end
if set -q NROS_SDK_STORE
    echo "error: \$NROS_SDK_STORE is retired — set NROS_HOME to its PARENT (it named <store>/sdk)" >&2
end
function _nros_sdk_store
    if set -q NROS_HOME
        echo $NROS_HOME/sdk
    else
        echo $HOME/.nros/sdk
    end
end
set -g _nros_store_stranded
function _nros_store_tool_bin -a root tool
    set -l dir (_nros_sdk_store)/$tool
    set -l pin (bash -c '. "$0"; nros_sdk_pinned_version "$1" "$2"' $root/scripts/lib/sdk-pin.sh $tool $root/nros-sdk-index.toml 2>/dev/null)
    if test -n "$pin"
        if test -d $dir/$pin/bin
            echo $dir/$pin/bin
            return
        end
        # Absent means the PIN DIRECTORY is not there — not that it holds no
        # `bin/`. See the long note on `_nros_store_tool_bin` in activate.sh.
        # Issue 3123 — the one predicate, shared with activate.sh and the gate
        # preflight (`nros_sdk_pin_stranded`, scripts/lib/sdk-pin.sh).
        set -l present (bash -c '. "$0"; nros_sdk_pin_stranded "$1" "$2" "$3"' $root/scripts/lib/sdk-pin.sh $tool (_nros_sdk_store) $root/nros-sdk-index.toml 2>/dev/null)
        if test -n "$present"
            set -g _nros_store_stranded $_nros_store_stranded "  $tool: pin $pin absent (present: $present)"
        end
    end
    if test -d $dir/bin
        echo $dir/bin
    end
end

# Cross-compiler toolchains installed by `nros setup` (SDK store
# ~/.nros/sdk/<tool>/<version>/bin). A cross-gcc MUST be on PATH for cargo's
# `linker=` and NuttX/Zephyr `make` to find it (e.g. riscv-none-elf-gcc, Phase
# 194.3c). Scoped to a store-bin whitelist so qemu stays off
# PATH (resolved via build/<tool>); zenohd is whitelisted for the book's
# first-node flow (issue 0204). Mirror of the activate.sh block.
set -l _nros_sdk (_nros_sdk_store)
if test -d $_nros_sdk
    # issue 1563 — one candidate per TOOL, constructed from its pin (or the
    # older unversioned `<tool>/bin`); never `$_nros_sdk/*/*/bin`, which put
    # every provisioned version on PATH in glob order.
    for _nros_tooldir in (find $_nros_sdk -mindepth 1 -maxdepth 1 -type d 2>/dev/null)
        set -l _nros_tcbin (_nros_store_tool_bin $_nros_root (basename $_nros_tooldir))
        test -n "$_nros_tcbin"; or continue
        # issue 0663 — the tool list is DATA, in scripts/sdk-path-tools.txt,
        # shared with activate.sh. This copy was a hand-written chain and had
        # already drifted from the bash one (it lacked `espflash`), so the same
        # provisioned host behaved differently depending on the shell.
        set -l _nros_want 0
        if test -d $_nros_tcbin
            if count $_nros_tcbin/*-gcc >/dev/null 2>&1
                set _nros_want 1
            else
                for _nros_tool in (string trim (string replace -r '#.*' '' < $_nros_root/scripts/sdk-path-tools.txt))
                    test -n "$_nros_tool"; or continue
                    if test -x $_nros_tcbin/$_nros_tool
                        set _nros_want 1
                        break
                    end
                end
            end
        end
        if test $_nros_want -eq 1
            set -gx PATH $_nros_tcbin $PATH
        end
    end
end
# The one notice: a pinned tool whose pin is not provisioned, NAMED with what
# is there — never picked from (mirror of activate.sh).
if test (count $_nros_store_stranded) -gt 0; and not set -q NROS_QUIET_ACTIVATE
    # issue 1563 — the pin is the version; a stale neighbour is never picked.
    echo "nano-ros: pinned SDK tool(s) not in the store — NOT put on PATH:" >&2
    printf '%s\n' $_nros_store_stranded >&2
    echo "  provision the pin: nros setup --tool <tool>   (set NROS_QUIET_ACTIVATE=1 to silence)" >&2
end
set -e _nros_store_stranded
functions -e _nros_store_tool_bin _nros_sdk_store

# Pinned ninja + make (Phase 176 jobserver tooling) — no block here any more:
# both are ordinary SDK-store tools, so the generic store loop above puts them
# on PATH via `scripts/sdk-path-tools.txt`. Keeping a hand-written block in each
# shell is exactly the drift that file was created to end (issue 0663 —
# `espflash` was in the bash one and not this one).

# Project `.env` — fish doesn't natively `source` POSIX dotenv files;
# parse KEY=value pairs manually. Lines with comments or empty are
# skipped. Quotes are stripped if the value is fully wrapped in them.
if test -f $_nros_root/.env
    while read -l line
        # strip leading whitespace
        set line (string trim $line)
        # skip comments + empties
        if test -z "$line"; or string match -q '#*' -- $line
            continue
        end
        set -l kv (string split -m 1 = $line)
        if test (count $kv) -ne 2
            continue
        end
        set -l key (string trim $kv[1])
        set -l val (string trim $kv[2])
        # unwrap matched quotes
        set val (string replace -r '^"(.*)"$' '$1' -- $val)
        set val (string replace -r "^'(.*)'\$" '$1' -- $val)
        set -gx $key $val
    end <$_nros_root/.env
end

# sdk-env.sh is POSIX — fish can't `source` it directly, so ask it to EMIT
# fish. It has a `--fish` printer whose variable list is derived from the
# `just/sdk-env.just` SSoT, so this stays in step with bash by construction.
#
# Issue 0451 — this used to dump the subshell's whole `env` and import only
# names matching `NROS_*`. That filter dropped every third-party SDK root:
# measured in a clean environment, a fish user got 2 of 15 probed variables —
# no FREERTOS_DIR, NUTTX_DIR, THREADX_DIR, IDF_PATH, LWIP_DIR,
# PX4_AUTOPILOT_DIR or TBAND_DIR. The filter existed only because an `env` dump
# also carries PATH and everything else; emitting exactly the SSoT variables
# removes the reason for a filter, and with it the third place this list was
# spelled.
if test -f $_nros_root/scripts/sdk-env.sh
    bash $_nros_root/scripts/sdk-env.sh --fish 2>/dev/null | source
end

set -e _nros_root

# phase-569 W4 — `<Tab>` completes `nros` verbs and names (boards, RMWs, knobs)
# in an interactive fish; the activate.sh twin does it for bash and zsh.
if status is-interactive; and command -q nros
    COMPLETE=fish nros 2>/dev/null | source
end

# Zephyr's `west` is NOT put on PATH here — see the activate.sh twin. It is
# resolved on demand by `nros_zephyr_activate` (scripts/build/zephyr-python.sh).
#
# Worth recording that this block could never have worked anyway: `_nros_root`
# is erased by the `set -e _nros_root` a few lines above, so the test ran
# against an empty path and was always false. Two shells claiming the same
# behaviour, one of them dead — which is the argument for resolving in ONE
# place that both shells reach rather than mirroring logic per shell.
