#!/usr/bin/env bash
#
# Assert that every label a self-hosted runner CLAIMS is actually true.
# phase-395 W6; design: docs/development/multi-agent-ci-workflow.md.
#
# WHY THIS EXISTS, and why it is the first of the four runner scripts.
#
# A GitHub Actions job is routed by LABEL (`runs-on: [self-hosted, linux,
# nros-sdk-zephyr]`), and a label is a string typed by whoever registered the
# machine. Nothing on GitHub's side checks that the string is true. So a runner
# labelled `nros-sdk-zephyr` with no SDK does not fail to be scheduled — it wins
# the job and then fails INSIDE the build, deep in `FindZephyr-sdk.cmake` or in
# a linker that cannot find a cross compiler. The author of the PR sees a red
# check on their change. That red is indistinguishable from a code failure, and
# it is the most expensive kind of wrong signal this project has: phase-395 W0
# measured that agents run a 40-90 minute local treadmill precisely BECAUSE CI
# reds carry no information.
#
# This is the same class as the vacuous gates catalogued in
# docs/development/multi-agent-ci-workflow.md ("Gates must be able to fail"):
# a claim that is never checked is a claim that is eventually false.
#
# So: `runner-register.sh` refuses to register a runner this script rejects, and
# `runner-provision.sh` finishes by running it, so "provisioned" and "actually
# has it" cannot drift.
#
# WHERE A `[MISSING]` LINE GETS FIXED
#
# Not by hand on the runner box. A self-hosted runner here IS a container
# (`runner-container.sh`), so a system-wide dependency is fixed by declaring it
# in `nros-sdk-index.toml` and rebuilding the image
# (`runner-container.sh <labels> --build`, then `--run`); anything installable
# as the `runner` user is fixed by `runner-provision.sh`, which runs the same
# verbs a contributor runs. Installing it on the host by hand produces a machine
# nobody can account for and that no fresh container reproduces — issues 1457
# and 1482, and see the design doc's "A missing dependency on a self-hosted
# runner is fixed in the IMAGE".
#
# TWO WAYS TO USE THIS FILE
#
#   executed   scripts/ci/runner-doctor.sh <labels> [--check] [--quiet]
#              Standalone. Exit 0 = every claim holds; 1 = at least one does
#              not; 2 = usage error.
#
#   sourced    . scripts/ci/runner-doctor.sh   then call `nros_runner_doctor`.
#              The label vocabulary lives HERE and nowhere else, so
#              provision/register cannot grow a second idea of what a label
#              means. (Issue 0833 is what a second copy of a list does: the
#              installer and the checker disagreed about one cross target and
#              `just doctor` reported OK on a host that could not build.)
#
# READ-ONLY BY CONSTRUCTION. `--check` is accepted and changes nothing, because
# there is nothing to change: this script only probes. The flag exists so the
# four runner scripts share one calling convention and an operator can type
# `--check` at any of them without having to remember which ones are safe.
#
# NO MACHINE-SPECIFIC PATHS. Every location is derived from this file's own
# checkout, from an environment variable the operator sets, or from a repo SSoT
# (`config/rust-targets.txt`, `scripts/dev/zenohd.sh`,
# `scripts/build/riscv64-toolchain.sh`). A runner may be behind NAT, on another
# distro, and owned by a different user than the machine this was written on.

# --- the label vocabulary ----------------------------------------------------
#
# Kept identical to the table in docs/development/multi-agent-ci-workflow.md
# ("Labels, not hostnames"). Adding a label is: a row here, a claim function
# below, and a provisioning arm in runner-provision.sh. Three edits, all in this
# directory, none in a workflow file — which is the point of labelling by
# CAPABILITY rather than by hostname.
NROS_RUNNER_LABELS="nros-sdk-zephyr nros-qemu nros-ros2 nros-big nros-queue nros-heavy nros-disk-tier1"

# The one FAMILY of labels that names a machine rather than a capability:
# `nros-host-<id>`, a routing label (issue 2663, by the user's ruling). It is a
# family rather than a row above because the ids are the fleet's, not the
# repo's. A runner gets it from `NROS_RUNNER_HOST=<id>`
# (scripts/lib/runner-host-label.sh); see `_nros_runner_check_host` below.
NROS_RUNNER_HOST_LABEL_PREFIX="nros-host-"

# Labels GitHub applies itself, or that an operator may add for their own
# routing. They assert nothing about this repo, so there is nothing to verify —
# but see `_nros_runner_unknown_label` below for why a typo is still a failure.
NROS_RUNNER_IMPLICIT_LABELS="self-hosted linux Linux x64 X64 arm64 ARM64"

# Repo root: this file is at <root>/scripts/ci/, so two levels up. Resolved from
# BASH_SOURCE rather than $PWD because provision/register source this file and
# then legitimately `cd` elsewhere. `NROS_RUNNER_REPO_ROOT` overrides it for the
# case where the runner's checkout is not the checkout this script was read from.
_nros_runner_repo_root() {
    if [ -n "${NROS_RUNNER_REPO_ROOT:-}" ]; then
        printf '%s' "${NROS_RUNNER_REPO_ROOT%/}"
        return 0
    fi
    (cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
}

# Wire the checkout's own PATH before probing anything.
#
# NOT a convenience. `activate.sh` is this repo's env/PATH SSoT, and the sweep
# contract in CLAUDE.md is that every lane sources it first — it is what puts
# `~/.nros/sdk/<tool>/<ver>/bin` on PATH. Probing a bare login shell instead
# asks a question no job ever asks, and answers it wrong: measured on the
# machine this was written on, `arm-none-eabi-gcc` reported MISSING while
# `~/.nros/sdk/arm-none-eabi-gcc/13.2-nros1/bin/arm-none-eabi-gcc` was installed
# and every lane could see it. A doctor telling a working host it is broken is
# the failure mode a doctor exists to prevent (issue 0654).
#
# `activate.sh` installs nothing and is documented never to error, but the flags
# are relaxed around it anyway and restored afterwards: this file is also
# SOURCED by runner-provision.sh under `set -euo pipefail`, and an unset
# variable in somebody else's file must not abort provisioning.
_nros_runner_activate() {
    if [ -n "${_NROS_RUNNER_ACTIVATED:-}" ]; then return 0; fi
    _NROS_RUNNER_ACTIVATED=1
    if [ "${NROS_RUNNER_NO_ACTIVATE:-0}" = "1" ]; then return 0; fi
    local root saved
    root="$(_nros_runner_repo_root)"
    if [ ! -r "$root/activate.sh" ]; then return 0; fi
    saved="$-"
    set +eu
    # shellcheck source=/dev/null
    . "$root/activate.sh" >/dev/null 2>&1 || true
    case "$saved" in *e*) set -e ;; esac
    case "$saved" in *u*) set -u ;; esac
    return 0
}

# --- reporting ---------------------------------------------------------------
#
# The `  [OK] ` / `  [MISSING] ` prefixes are `just doctor`'s, deliberately: an
# operator reads both, and two report formats for one question is one format too
# many. Every MISSING line is followed by the REMEDY, because a diagnosis
# without a command is a puzzle.
_nros_runner_ok()      { [ -n "${NROS_RUNNER_QUIET:-}" ] || printf '  [OK] %s\n' "$*"; }
_nros_runner_info()    { [ -n "${NROS_RUNNER_QUIET:-}" ] || printf '  [INFO] %s\n' "$*"; }
_nros_runner_missing() { printf '  [MISSING] %s\n' "$*" >&2; }
_nros_runner_fix()     { printf '            %s\n' "$*" >&2; }
# Evidence, not a remedy. `_fix` lines tell the operator what to DO; a finding
# that names two paths needs somewhere to say what it SAW, and folding the two
# into one helper makes a report where every line reads as an instruction.
_nros_runner_detail()  { printf '          %s\n' "$*" >&2; }

# --- nros-sdk-zephyr ---------------------------------------------------------
#
# "the 9.2 GB SDK is provisioned and warm".
#
# Four separate things have to hold, and each has been the sole cause of a
# failure at some point:
#
#   1. `west` resolves — the Zephyr build is driven by it.
#   2. the Zephyr SOURCE workspace exists. native_sim needs the sources and no
#      SDK; every cross Zephyr target needs both.
#   3. the SDK version the workspace's own `zephyr/SDK_VERSION` demands is
#      installed AND REGISTERED. Registration (`~/.cmake/packages/Zephyr-sdk/*`)
#      is what `find_package(Zephyr-sdk)` consults; an unpacked-but-unregistered
#      SDK fails at cmake configure with an error naming neither the version nor
#      the setup step. This mirrors `just zephyr doctor`.
#   4. a toolchain binary is actually THERE. A half-unpacked or interrupted
#      download leaves the directory and the registration behind, so checking
#      for the directory alone is the check that passes on the broken case.
# Where cmake says the Zephyr SDK for <want> is — issue 0980.
#
# `find_package(Zephyr-sdk)` consults the CMake USER PACKAGE REGISTRY,
# `~/.cmake/packages/Zephyr-sdk/<hash>`, each file holding the directory that
# contains `Zephyr-sdkConfig.cmake` — i.e. `<sdk>/cmake`. `scripts/zephyr/
# setup.sh` writes it, and per `scripts/build/zephyr-toolchain.sh` it is the
# branch every SDK-toolchain board in this tree actually takes.
#
# Prints the SDK ROOT (the `cmake` component stripped) for an entry naming
# `zephyr-sdk-<want>`, or nothing. An entry whose directory EXISTS wins over one
# whose does not, so a stale registration left behind by a deleted SDK cannot
# shadow a live one — while a stale entry alone is still printed, because the
# caller reports that as its own diagnosis rather than as "unregistered".
_nros_runner_zephyr_sdk_registry_path() {
    local want="$1" reg dir best="" stale=""
    for reg in "$HOME"/.cmake/packages/Zephyr-sdk/*; do
        [ -f "$reg" ] || continue
        dir="$(tr -d '\r\n' < "$reg" 2>/dev/null || true)"
        [ -n "$dir" ] || continue
        case "$dir" in *"zephyr-sdk-$want"*) ;; *) continue ;; esac
        # The registry records `<sdk>/cmake`; tolerate an entry that records the
        # SDK root itself, which older setup scripts wrote.
        [ "$(basename "$dir")" = "cmake" ] && dir="$(dirname "$dir")"
        if [ -d "$dir" ]; then
            best="$dir"
            break
        fi
        [ -n "$stale" ] || stale="$dir"
    done
    printf '%s' "${best:-$stale}"
}

# Where THIS host's Zephyr SDK <want> is, and what said so.
#
# Prints `<path><TAB><origin>`. Precedence mirrors `FindZephyr-sdk.cmake`:
# the explicit env var, then the cmake user package registry, then the
# checkout-relative location `scripts/zephyr/setup.sh` uses on a dev box.
#
# The last of those is a FALLBACK and nothing more. It cannot be the primary:
# see the long note in `_nros_runner_check_sdk_zephyr` — `actions/checkout`
# git-cleans ignored files, so a self-hosted runner's SDK is necessarily
# outside the checkout.
_nros_runner_zephyr_sdk_path() {
    local want="$1" root="$2" from_registry=""

    if [ -n "${ZEPHYR_SDK_INSTALL_DIR:-}" ]; then
        # Issue 3004 -- the one rule (`nros_zephyr_sdk_callers`): the SDK root,
        # its parent, or the store's `<version>/` directory above it. A value
        # that names no SDK is reported at the path the parent spelling would
        # mean, so the check below fails on it rather than passing over it.
        local _lib _r=""
        _lib="$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" 2>/dev/null && pwd)/zephyr-sdk.sh"
        if [ -r "$_lib" ]; then
            _r="$(. "$_lib" && nros_zephyr_sdk_callers "$ZEPHYR_SDK_INSTALL_DIR" "$want" 2>/dev/null)" || _r=""
        fi
        if [ -z "$_r" ]; then
            case "$(basename "${ZEPHYR_SDK_INSTALL_DIR%/}")" in
                zephyr-sdk-*) _r="${ZEPHYR_SDK_INSTALL_DIR%/}" ;;
                *)            _r="${ZEPHYR_SDK_INSTALL_DIR%/}/zephyr-sdk-$want" ;;
            esac
        fi
        printf '%s\tZEPHYR_SDK_INSTALL_DIR' "$_r"
        return 0
    fi

    from_registry="$(_nros_runner_zephyr_sdk_registry_path "$want")"
    if [ -n "$from_registry" ]; then
        printf '%s\tcmake package registry' "$from_registry"
        return 0
    fi

    # issue 1254 / phase-449 W3 — the STORE arm. Provisioning installs here now
    # (`nros setup --tool zephyr-sdk`, no `--prefix`), so this is where a host
    # set up after that change has its SDK. Existence-checked and placed ABOVE
    # the checkout arm but BELOW the registry, so a host provisioned earlier
    # keeps resolving exactly as it did.
    #
    # The layout is asked for, not restated: `scripts/lib/zephyr-sdk.sh` owns
    # `sdk/<tool>/<version>/zephyr-sdk-<version>` and is the same file
    # `setup.sh` and the `just` recipes read.
    # From THIS script's own location, not from `$root`. `$root` is the tree
    # being examined — in the self-test a staged directory with no `scripts/lib`
    # at all — whereas the resolver is part of the doctor doing the examining.
    # Reading it from `$root` made the arm silently unreachable and the case
    # pass by falling through, which is the failure a self-test exists to catch.
    local _sdk_lib _store=""
    _sdk_lib="$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" 2>/dev/null && pwd)/zephyr-sdk.sh"
    if [ -r "$_sdk_lib" ]; then
        _store="$(NROS_ZEPHYR_VERSION="" bash "$_sdk_lib" --version "$want" store-dir 2>/dev/null || true)"
    fi
    if [ -n "$_store" ] && [ -d "$_store" ]; then
        printf '%s\tstore' "$_store"
        return 0
    fi

    printf '%s/scripts/zephyr/sdk/zephyr-sdk-%s\tcheckout default' "$root" "$want"
}

_nros_runner_check_sdk_zephyr() {
    local root fail=0
    root="$(_nros_runner_repo_root)"

    # The Zephyr venv is this lane's, not the session's (issue 0698) — the same
    # activation `just zephyr doctor` does, so `west` is looked for where the
    # lane would look for it rather than only on the caller's PATH.
    if [ -r "$root/scripts/build/zephyr-python.sh" ]; then
        # shellcheck source=/dev/null
        . "$root/scripts/build/zephyr-python.sh" 2>/dev/null || true
        if command -v nros_zephyr_activate >/dev/null 2>&1; then
            nros_zephyr_activate >/dev/null 2>&1 || true
        fi
    fi

    if command -v west >/dev/null 2>&1; then
        _nros_runner_ok "west: $(west --version 2>/dev/null | head -1)"
    else
        _nros_runner_missing "west is not on PATH"
        _nros_runner_fix "scripts/ci/runner-provision.sh nros-sdk-zephyr"
        fail=1
    fi

    # ASK THE ONE RESOLVER. This used to restate `ZEPHYR_WORKSPACE` from
    # just/zephyr.just, with a comment saying the derivation could not be
    # imported "because it lives in a `just` variable, which no shell can read".
    # That stopped being true: the recipe itself shells out to
    # `scripts/lib/zephyr-workspace.sh`, which is plain shell and needs no
    # `just` — so the reason for the copy is gone, and the copy had drifted.
    #
    # It drifted in the direction that matters. The resolver puts the STORE
    # location FIRST (`~/.nros/workspaces/zephyr/<version>`, RFC-0095), which is
    # where `just setup zephyr` installs; the copy did not know that location
    # exists, so it fell through to `$root/zephyr-workspace` and reported
    # MISSING for a host that had just provisioned successfully. Measured on a
    # contained runner: `west update` and the whole patch set completed into
    # `/home/runner/.nros/workspaces/zephyr/3.7`, and this probe called it
    # absent.
    #
    # A doctor that reports a correct host as broken is worse than no doctor:
    # it is the failure mode this file exists to prevent, pointed the other way.
    local ws="${NROS_ZEPHYR_WORKSPACE:-}"
    if [ -z "$ws" ]; then
        local _zws_resolver="$root/scripts/lib/zephyr-workspace.sh"
        if [ -x "$_zws_resolver" ]; then
            ws="$("$_zws_resolver" --version "${NROS_ZEPHYR_VERSION:-3.7}" resolve-or-default 2>/dev/null || true)"
        fi
        # Only if the resolver is absent or silent — a checkout too old to have
        # it. Never as a second opinion about where the workspace is.
        if [ -z "$ws" ]; then
            if [ "${NROS_ZEPHYR_VERSION:-3.7}" = "4.4" ]; then
                ws="$root/../nano-ros-workspace-4.4"
            elif [ -d "$root/zephyr-workspace" ]; then
                ws="$root/zephyr-workspace"
            elif [ -d "$root/../nano-ros-workspace" ]; then
                ws="$root/../nano-ros-workspace"
            else
                ws="$root/zephyr-workspace"
            fi
        fi
    fi

    if [ -d "$ws/zephyr" ]; then
        # issue 1166 / phase-449 W7 — EXISTS is not the question this step is
        # named for.
        #
        # The step is "Verify this runner's labels are true", and it used to
        # print `[OK] Zephyr workspace: <path>` for any directory containing
        # `zephyr/`. So when the runner's `.env` pinned
        # `NROS_ZEPHYR_WORKSPACE` into a DEVELOPER's working tree, every
        # scheduled tier-2 run built Zephyr images into that tree — sources and
        # `nros` from the runner's checkout, build dirs in someone else's — and
        # the lane's own verification called it OK. Measured on the 07:10
        # nightly: a `CMakeCache.txt` inside the developer tree whose
        # `APPLICATION_SOURCE_DIR` names the runner checkout.
        #
        # A verification that cannot fail on the condition it is named for is
        # the vacuous-pass class this tree gates elsewhere
        # (`check-no-vacuous-tests`), and it is what made the sharing invisible.
        #
        # THE RULE IS THREE-VALUED, not "inside this checkout". A store
        # workspace (RFC-0095 D2, phase-440 W4) is deliberately outside every
        # checkout and shared on purpose, so demanding containment would fail
        # the configuration the tree is moving TO. The same classification
        # issue 1280 settled for inherited paths applies here:
        #
        #   outside any checkout  -> fine, that is the store
        #   inside THIS checkout  -> fine
        #   inside ANOTHER one    -> this defect, and it is reported
        #
        # `nros_checkout_root` is the tree's one marker walk — never `.git`,
        # which is a FILE in a linked worktree (issue 1336).
        # The library comes from THIS script, not from `$root`. `$root` is the
        # tree being examined — in the self-test a staged directory with no
        # `scripts/lib` at all — while the marker walk belongs to the doctor
        # doing the examining. Reading it from `$root` makes the whole arm
        # silently unreachable and the case pass by falling through.
        #
        # Written out because I did exactly that twice in one sitting: here and
        # in the SDK ladder's store arm. Both times a self-test caught it, which
        # is the argument for staging the WRONG configuration rather than only
        # the right one.
        local _ws_owner="" _here="" _cp_lib=""
        _cp_lib="$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" 2>/dev/null && pwd)/checkout-paths.sh"
        # shellcheck source=../lib/checkout-paths.sh
        if [ -r "$_cp_lib" ]; then
            . "$_cp_lib"
            _ws_owner="$(nros_checkout_root "$(cd "$ws" 2>/dev/null && pwd -P)" 2>/dev/null || true)"
            _here="$(cd "$root" 2>/dev/null && pwd -P)"
        fi
        if [ -n "$_ws_owner" ] && [ "$_ws_owner" != "$_here" ]; then
            _nros_runner_missing "Zephyr workspace belongs to another checkout: $ws"
            _nros_runner_detail "  its checkout: $_ws_owner"
            _nros_runner_detail "  this one:     $_here"
            _nros_runner_detail "  Every image this lane builds lands in that tree, while its"
            _nros_runner_detail "  sources come from this one. A result from that pair is a fact"
            _nros_runner_detail "  about neither (issue 1166)."
            _nros_runner_fix "point NROS_ZEPHYR_WORKSPACE at this checkout's workspace or at the store"
            _nros_runner_fix "(the store is \$NROS_HOME/workspaces/zephyr/<version> — shared on purpose)"
            return 1
        fi
        _nros_runner_ok "Zephyr workspace: $ws"
    else
        _nros_runner_missing "no Zephyr workspace at $ws"
        _nros_runner_fix "scripts/ci/runner-provision.sh nros-sdk-zephyr"
        _nros_runner_fix "(or set NROS_ZEPHYR_WORKSPACE if it lives elsewhere)"
        return 1   # nothing below can be judged without the sources
    fi

    # `zephyr/SDK_VERSION` is Zephyr's own statement of what THIS source tree
    # needs. Reading it rather than pinning a version here is what keeps this
    # check correct across the 3.7 / 4.4 lines, which want different SDKs.
    local want=""
    [ -f "$ws/zephyr/SDK_VERSION" ] && want="$(cat "$ws/zephyr/SDK_VERSION" 2>/dev/null)"
    if [ -z "$want" ]; then
        _nros_runner_missing "$ws/zephyr/SDK_VERSION is absent or empty"
        _nros_runner_fix "the workspace is incomplete — re-run:"
        _nros_runner_fix "scripts/ci/runner-provision.sh nros-sdk-zephyr"
        return 1
    fi

    # Where the SDK is, resolved the way the BUILD resolves it — issue 0980.
    #
    # This used to be a path derived from the checkout
    # (`<root>/scripts/zephyr/sdk/zephyr-sdk-<ver>`, where `scripts/zephyr/
    # setup.sh` puts it on a dev box) with `ZEPHYR_SDK_INSTALL_DIR` as the only
    # override. That is not where a self-hosted runner's SDK can be. Both
    # `scripts/zephyr/sdk/` and `/zephyr-workspace` are gitignored, and
    # `actions/checkout` defaults to `git clean -ffdx` — `-x` removes IGNORED
    # files — so anything provisioned inside the job checkout is deleted at the
    # top of the next job. A runner's 9.2 GB SDK must live outside the checkout,
    # which made the derived path wrong by construction and the doctor failed a
    # host that builds fine. That is the exact failure mode this file's header
    # says it exists to prevent (issue 0654).
    #
    # `scripts/build/zephyr-toolchain.sh` already states where the build looks:
    #
    #   With `ZEPHYR_SDK_INSTALL_DIR` still unset the lookup takes the same
    #   `else()` search branch as before, and the in-tree SDK is found the way
    #   it always was — through the CMake user package registry
    #   (`~/.cmake/packages/Zephyr-sdk/*`, written by `scripts/zephyr/setup.sh`)
    #
    # So the registry is not a fallback here, it is the normal answer, and this
    # function's own registration check three blocks down was already reading
    # it — printing the true path in an `[OK]` line while the checks above
    # called the SDK missing from a path nothing uses. One fact, two
    # derivations, and the disagreement reported as a diagnosis.
    #
    # Precedence mirrors `FindZephyr-sdk.cmake`: the env var first, then the
    # registry, then the checkout default for a plain dev box with neither.
    local resolved sdk_path sdk_origin
    resolved="$(_nros_runner_zephyr_sdk_path "$want" "$root")"
    sdk_path="${resolved%%	*}"
    sdk_origin="${resolved#*	}"

    if [ -d "$sdk_path" ]; then
        _nros_runner_ok "Zephyr SDK $want unpacked: $sdk_path (via $sdk_origin)"
    else
        _nros_runner_missing "Zephyr SDK $want is not at $sdk_path (via $sdk_origin)"
        _nros_runner_fix "this workspace's zephyr/SDK_VERSION demands exactly $want."
        if [ "$sdk_origin" = "checkout default" ]; then
            _nros_runner_fix "nothing points anywhere else: ZEPHYR_SDK_INSTALL_DIR is unset and"
            _nros_runner_fix "no ~/.cmake/packages/Zephyr-sdk/ entry names zephyr-sdk-$want."
            _nros_runner_fix "On a self-hosted runner the SDK must live OUTSIDE the job checkout —"
            _nros_runner_fix "actions/checkout git-cleans ignored files, and scripts/zephyr/sdk/ is one."
        fi
        _nros_runner_fix "scripts/ci/runner-provision.sh nros-sdk-zephyr"
        fail=1
    fi

    # A toolchain binary, not merely the directory. See point 4 in the header.
    # arm-zephyr-eabi is the one every Zephyr cross cell in this tree needs; an
    # SDK missing it is an SDK whose `setup.sh -t` list was wrong.
    local armgcc="$sdk_path/arm-zephyr-eabi/bin/arm-zephyr-eabi-gcc"
    if [ -x "$armgcc" ]; then
        _nros_runner_ok "arm-zephyr-eabi toolchain present (SDK is unpacked, not just downloaded)"
    else
        _nros_runner_missing "no arm-zephyr-eabi-gcc under $sdk_path"
        # Only claim the interrupted-install story when the directory is
        # actually there. It was printed unconditionally, so the commonest case
        # — no SDK at that path at all — was reported as a half-unpacked one,
        # which sends the reader to the wrong remedy.
        if [ -d "$sdk_path" ]; then
            _nros_runner_fix "the SDK directory exists but its toolchains are not unpacked —"
            _nros_runner_fix "an interrupted install leaves exactly this state."
        else
            _nros_runner_fix "there is no SDK at that path — see the line above."
        fi
        _nros_runner_fix "scripts/ci/runner-provision.sh nros-sdk-zephyr"
        fail=1
    fi

    # Registration is what cmake actually consults. Unregistered = a configure
    # failure that names neither the version nor the remedy.
    #
    # The registered path must EXIST, not merely be named. A registry entry
    # outlives the SDK it points at (the directory is deleted, the entry is
    # not), and grepping the file's text alone reports `[OK]` for an SDK that
    # is gone — the same "named is not present" mistake one layer up.
    local have=""
    have="$(_nros_runner_zephyr_sdk_registry_path "$want")"
    if [ -n "$have" ] && [ -d "$have" ]; then
        _nros_runner_ok "Zephyr SDK $want registered with cmake ($have/cmake)"
    elif [ -n "$have" ]; then
        _nros_runner_missing "cmake's registry names $have for SDK $want, but nothing is there"
        _nros_runner_fix "a stale ~/.cmake/packages/Zephyr-sdk/ entry outlived its SDK."
        _nros_runner_fix "Re-register from the SDK that IS installed:  (cd <sdk> && ./setup.sh -h -c)"
        fail=1
    else
        _nros_runner_missing "Zephyr SDK $want is not registered with cmake"
        _nros_runner_fix "find_package(Zephyr-sdk) reads ~/.cmake/packages/Zephyr-sdk/;"
        _nros_runner_fix "an unregistered SDK fails at configure, not at download."
        _nros_runner_fix "Run the SDK's own registration:  (cd $sdk_path && ./setup.sh -h -c)"
        fail=1
    fi

    return "$fail"
}

# --- nros-qemu ---------------------------------------------------------------
#
# "QEMU + the RTOS toolchains".
#
# What is asserted is the set a cross-RUN lane (L4) cannot start without, and
# each item is checked the way the platform's own `just <plat> doctor` checks it
# — including the >= 7.2 rule, which exists because `-netdev
# dgram,local.type=unix,...` (the workaround for QEMU 6.2's broken cross-process
# multicast) arrived in 7.2 and the NuttX / ThreadX-RV64 multi-instance cells
# need it.
_nros_runner_check_qemu() {
    local root fail=0
    root="$(_nros_runner_repo_root)"

    # Issue 1851 — the binary the recipes and tests run, from the one QEMU
    # ladder (QEMU_SYSTEM_ARM, build/qemu, the pinned store copy, then PATH).
    # The project-local build is still rung 2, ahead of the store.
    # shellcheck source=../lib/qemu-bin.sh
    . "$root/scripts/lib/qemu-bin.sh"
    local qbin ver major minor
    if qbin="$(nros_qemu_bin qemu-system-arm)"; then
        # `|| true` because this file is also SOURCED by runner-provision.sh,
        # which runs under `set -e` + `pipefail`: a `head -1` that closes the
        # pipe early would otherwise abort provisioning inside a probe.
        ver="$("$qbin" --version 2>/dev/null | head -1 \
               | sed -E 's/^[^0-9]*([0-9]+\.[0-9]+).*/\1/' || true)"
        major="${ver%%.*}"; minor="${ver##*.}"
        if [ -n "$ver" ] && { [ "$major" -gt 7 ] || { [ "$major" -eq 7 ] && [ "$minor" -ge 2 ]; }; }; then
            _nros_runner_ok "qemu-system-arm $ver (>= 7.2, supports -netdev dgram unix): $qbin"
        else
            _nros_runner_missing "qemu-system-arm is $ver ($qbin) — the RTOS multi-instance cells need >= 7.2"
            _nros_runner_fix "-netdev dgram,local.type=unix is a 7.2 feature; below it the"
            _nros_runner_fix "NuttX and ThreadX-RV64 DDS cells fail as delivery timeouts."
            _nros_runner_fix "scripts/ci/runner-provision.sh nros-qemu   (builds build/qemu, no sudo)"
            fail=1
        fi
    else
        _nros_runner_missing "no qemu-system-arm (QEMU_SYSTEM_ARM, $root/build/qemu, the store, PATH)"
        _nros_runner_fix "scripts/ci/runner-provision.sh nros-qemu"
        fail=1
    fi

    if qbin="$(nros_qemu_bin qemu-system-riscv64)"; then
        _nros_runner_ok "qemu-system-riscv64: $qbin"
    else
        _nros_runner_missing "no qemu-system-riscv64 — the ThreadX-RV64 and NuttX-RISCV cells cannot run"
        _nros_runner_fix "scripts/ci/runner-provision.sh nros-qemu"
        fail=1
    fi

    if command -v arm-none-eabi-gcc >/dev/null 2>&1; then
        _nros_runner_ok "arm-none-eabi-gcc: $(arm-none-eabi-gcc -dumpversion 2>/dev/null)"
    else
        _nros_runner_missing "no arm-none-eabi-gcc (FreeRTOS / NuttX / bare-metal ARM)"
        _nros_runner_fix "nros setup --tool arm-none-eabi-gcc   (prebuilt, no sudo — issue 0368 F2)"
        fail=1
    fi

    # The riscv64 bare-metal prefix comes from the repo's ONE resolver (GitHub
    # 0657): the index provisions xPack `riscv-none-elf-*`, while Ubuntu's
    # package is `riscv64-unknown-elf-*`, and twenty files once hardcoded the
    # second. Asking the resolver is the only way to be right on both hosts.
    if [ -r "$root/scripts/build/riscv64-toolchain.sh" ]; then
        # shellcheck source=/dev/null
        . "$root/scripts/build/riscv64-toolchain.sh" 2>/dev/null || true
        local rv=""
        command -v nros_riscv64_prefix >/dev/null 2>&1 && rv="$(nros_riscv64_prefix 2>/dev/null || true)"
        if [ -n "$rv" ]; then
            _nros_runner_ok "riscv64 bare-metal toolchain: ${rv}-gcc"
        else
            _nros_runner_missing "no riscv64 bare-metal cross-gcc"
            _nros_runner_fix "nros setup --tool riscv-none-elf-gcc   (pinned dist, bundles newlib)"
            fail=1
        fi
    fi

    # Cross Rust targets. Read from config/rust-targets.txt through the repo's
    # own reader — never a second copy of the list. Issue 0833 is precisely the
    # bug a second copy causes: `armv8r-none-eabihf` was in the installer and
    # not in the checker, so a host that could not configure the FreeRTOS C++
    # lane reported OK.
    if [ -r "$root/scripts/lib/rust-targets.sh" ] && command -v rustup >/dev/null 2>&1; then
        # shellcheck source=/dev/null
        . "$root/scripts/lib/rust-targets.sh" 2>/dev/null || true
        local installed missing="" t
        # One `rustup target list`, matched with a shell `case`: a no-match and
        # a `grep` FAILURE are both exit>=1, and telling those apart is the
        # whole job of this loop (scripts/lib/grep-q.sh).
        installed=" $(rustup target list --installed 2>/dev/null | tr '\n' ' ') "
        while read -r t; do
            [ -n "$t" ] || continue
            case "$installed" in
                *" $t "*) ;;
                *) missing="$missing $t" ;;
            esac
        done < <(nros_rust_targets rustup 2>/dev/null)
        if [ -z "$missing" ]; then
            _nros_runner_ok "rust cross targets (config/rust-targets.txt)"
        else
            _nros_runner_missing "rust cross targets absent:$missing"
            _nros_runner_fix "just workspace rust-targets"
            fail=1
        fi
    else
        _nros_runner_info "rustup not on PATH — cross targets not verified"
    fi

    return "$fail"
}

# --- nros-ros2 ---------------------------------------------------------------
#
# "a real ROS 2 install for interop lanes".
#
# Three claims, and the third is the one that took 13 of 20
# `check-required-features-tests` red on a host that HAS ROS (issue 0774): the
# router RESOLVING is not the router RUNNING. `rmw_zenohd` links `libzenohc.so`
# by SONAME, so unless the ROS prefix's `opt/zenoh_cpp_vendor/lib` is on the
# loader path, some other correctly-installed `libzenohc.so` wins and the
# router SEGVs mid-startup, reporting only `signal: 11`.
#
# The router path itself comes from `scripts/dev/zenohd.sh` — the SSoT, shared
# with `just doctor` and `nros_tests::process::ros_zenohd_path`. Constructing
# `/opt/ros/$ROS_DISTRO/...` here would tell a working host it is broken, which
# is the failure mode a doctor exists to prevent (issue 0654).
_nros_runner_check_ros2() {
    local root fail=0
    root="$(_nros_runner_repo_root)"

    # A runner's JOB sources setup.bash; this script generally runs outside
    # that. So accept either evidence: a sourced environment
    # (AMENT_PREFIX_PATH), or a named distro whose prefix exists on disk.
    if [ -n "${AMENT_PREFIX_PATH:-}" ]; then
        _nros_runner_ok "ROS environment sourced (AMENT_PREFIX_PATH is set)"
    elif [ -n "${ROS_DISTRO:-}" ] && [ -f "/opt/ros/$ROS_DISTRO/setup.bash" ]; then
        _nros_runner_ok "ROS $ROS_DISTRO installed (/opt/ros/$ROS_DISTRO/setup.bash)"
    else
        _nros_runner_missing "no ROS 2 install this script can name"
        _nros_runner_fix "Set ROS_DISTRO in the runner's environment (its .env file), or"
        _nros_runner_fix "source the setup before invoking this script. nano-ros does not"
        _nros_runner_fix "install ROS: it is a system package and needs root."
        _nros_runner_fix "Ubuntu:      https://docs.ros.org/ — then apt install ros-<distro>-desktop"
        _nros_runner_fix "Other hosts: book-internals/src/dev-env/ros2-on-non-ubuntu.md (Ubuntu distrobox)"
        return 1   # nothing below can resolve without a prefix
    fi

    local zenohd=""
    if [ -r "$root/scripts/dev/zenohd.sh" ]; then
        # shellcheck source=/dev/null
        . "$root/scripts/dev/zenohd.sh" 2>/dev/null || true
        command -v nros_zenohd_bin >/dev/null 2>&1 && zenohd="$(nros_zenohd_bin 2>/dev/null || true)"
    fi
    if [ -n "$zenohd" ] && [ -x "$zenohd" ]; then
        _nros_runner_ok "rmw_zenoh_cpp router: $zenohd"
    else
        _nros_runner_missing "cannot locate rmw_zenoh_cpp/rmw_zenohd (RFC-0075)"
        _nros_runner_fix "Every zenoh interop lane SKIPs without it, and a SKIP reads as green."
        _nros_runner_fix "Install ros-<distro>-rmw-zenoh-cpp, or set NROS_RMW_ZENOHD."
        fail=1
    fi

    # Issue 0774 — the PAIRED zenoh library must exist beside the router.
    # <prefix>/lib/rmw_zenoh_cpp/rmw_zenohd  ->  <prefix>/opt/zenoh_cpp_vendor/lib
    if [ -n "$zenohd" ] && [ -x "$zenohd" ]; then
        local prefix libdir
        prefix="$(cd "$(dirname "$zenohd")/../.." 2>/dev/null && pwd || true)"
        libdir="$prefix/opt/zenoh_cpp_vendor/lib"
        if [ -d "$libdir" ] && [ -e "$libdir/libzenohc.so" ]; then
            _nros_runner_ok "paired libzenohc.so present ($libdir)"
        else
            _nros_runner_missing "no paired libzenohc.so under $libdir"
            _nros_runner_fix "The router links libzenohc by SONAME. Without its own vendor dir on"
            _nros_runner_fix "the loader path, another libzenohc.so wins and the router SEGVs"
            _nros_runner_fix "mid-startup — reported only as \`signal: 11\` (issue 0774)."
            _nros_runner_fix "Install the matching ros-<distro>-zenoh-cpp-vendor package."
            fail=1
        fi
    fi

    return "$fail"
}

# --- nros-big ----------------------------------------------------------------
#
# ">= 16 cores, for fixture fan-out".
#
# The threshold is the design doc's, overridable because "big" is relative to
# the fleet, not absolute. RAM and free disk are REPORTED and not asserted: the
# label makes a claim about cores and only about cores, and a doctor that fails
# on a claim nobody made is a doctor people learn to bypass. Disk pressure is
# `runner-sweep.sh`'s job, which has budgets and can actually fix it.
#
# EXCEPT where the operator makes the claim (issue 2191). A sweep cannot make
# room the disk does not have: newslab-118's work volume shared a disk with
# other people's datasets, refilled within a day, and the job that found out
# died mid-build on ENOSPC — after which the runner could not even write the
# next step's script. `NROS_RUNNER_MIN_FREE_GIB=<n>` asserts n GiB free in the
# runner WORK dir (where jobs build, `NROS_RUNNER_WORK_DIR`, default
# `$HOME/_work` — the container's), so a runner that cannot hold a tier-2 build
# refuses to register instead. Opt-in, per runner: a default floor would stop a
# smaller runner that is doing fine from registering at all, and queue L3 is a
# REQUIRED check, so that is a merge queue waiting forever.
# `nros-queue` — the merge queue's OWN runner. A ROLE, not a capability: what
# it asserts is about the rest of the label set, so it is checked against that.
#
# Why it exists: the queue's L3 and the scheduled self-hosted lanes (run-matrix,
# the nightly) used to ask for overlapping label sets, so one long scheduled run
# held the only runner that could take L3, and L3's constant concurrency group
# then held every later queue run behind it (647 min measured on 2026-11-12).
# So a queue runner must be able to do L3's work AND be unable to win any
# scheduled lane's job:
#
#   - it carries `nros-sdk-zephyr` and `nros-big`, which is what L3 builds with;
#   - it does NOT carry `nros-qemu`, the label every scheduled self-hosted lane
#     requests. GitHub matches a job to a runner holding ALL of its labels, so a
#     runner without it can never be handed one of those jobs.
#
# `check-queue-runner-label` holds the workflow half: only queue-event jobs ask
# for `nros-queue`, and every scheduled self-hosted job asks for `nros-qemu`.
_nros_runner_check_queue() {
    local have=" ${_NROS_RUNNER_DOCTOR_LABELS:-} " fail=0 need
    for need in nros-sdk-zephyr nros-big; do
        case "$have" in
            *" $need "*) _nros_runner_ok "carries $need (L3 builds with it)" ;;
            *)
                _nros_runner_missing "nros-queue without $need — this runner could win L3 and not build it"
                _nros_runner_fix "Register the queue runner as: nros-queue,nros-sdk-zephyr,nros-big"
                fail=1
                ;;
        esac
    done
    case "$have" in
        *" nros-qemu "*)
            _nros_runner_missing "nros-queue together with nros-qemu — scheduled lanes would land here"
            _nros_runner_fix "Every scheduled self-hosted lane requests nros-qemu, so a queue runner"
            _nros_runner_fix "carrying it is no longer reserved for the queue. Run the scheduled"
            _nros_runner_fix "lanes on a second runner (its own NROS_RUNNER_NAME) without nros-queue."
            fail=1
            ;;
        *) _nros_runner_ok "no nros-qemu — no scheduled lane can take this runner" ;;
    esac
    return "$fail"
}

_nros_runner_check_big() {
    local want="${NROS_RUNNER_BIG_CORES:-16}" have
    have="$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 0)"
    if [ "$have" -ge "$want" ] 2>/dev/null; then
        _nros_runner_ok "cores: $have (>= $want)"
    else
        _nros_runner_missing "cores: $have — the nros-big label claims >= $want"
        _nros_runner_fix "This is a hardware fact; nothing can provision it."
        _nros_runner_fix "Either drop nros-big from this runner's labels, or lower the bar"
        _nros_runner_fix "deliberately with NROS_RUNNER_BIG_CORES=<n>."
        return 1
    fi

    # Informational context an operator wants at the same moment.
    local memkb="" avail=""
    [ -r /proc/meminfo ] && memkb="$(awk '/^MemTotal:/ {print $2; exit}' /proc/meminfo 2>/dev/null)"
    [ -n "$memkb" ] && _nros_runner_info "RAM: $((memkb / 1024 / 1024)) GiB"
    avail="$(df -P -BG "$(_nros_runner_repo_root)" 2>/dev/null | awk 'NR==2 {print $4}' || true)"
    if [ -n "$avail" ]; then
        _nros_runner_info "free disk on the checkout's filesystem: $avail"
    fi

    local floor="${NROS_RUNNER_MIN_FREE_GIB:-}" workdir free
    [ -n "$floor" ] && [ "$floor" != 0 ] || return 0
    workdir="${NROS_RUNNER_WORK_DIR:-$HOME/_work}"
    [ -d "$workdir" ] || workdir="$(_nros_runner_repo_root)"
    free="$(df -P -BG "$workdir" 2>/dev/null | awk 'NR==2 {sub(/G$/, "", $4); print $4}' || true)"
    if [ -z "$free" ]; then
        _nros_runner_missing "free disk in $workdir: could not be measured (NROS_RUNNER_MIN_FREE_GIB=$floor)"
        return 1
    fi
    if [ "$free" -ge "$floor" ] 2>/dev/null; then
        _nros_runner_ok "free disk in $workdir: ${free}G (>= ${floor}G, NROS_RUNNER_MIN_FREE_GIB)"
        return 0
    fi
    _nros_runner_missing "free disk in $workdir: ${free}G — this runner claims >= ${floor}G (NROS_RUNNER_MIN_FREE_GIB)"
    _nros_runner_fix "Sweep the work volume (runner-container.sh <labels> --sweep), move it to a"
    _nros_runner_fix "disk with room, or lower the floor deliberately (issue 2191)."
    return 1
}

# Issue 1755 — not a label, a property of EVERY runner: the user cache dir can
# hold new directories. `nros::main!` writes its model cache under it and Miri
# its sysroot, and both failed on a container whose `~/.cache` the engine had
# created as root (the parent of a volume mount point the image lacked). The
# sccache volume inside it stayed writable, so "is ~/.cache usable" by any
# narrower test read yes. Probe by creating a directory, the operation that
# failed.
_nros_runner_check_cache_home() {
    local base="${XDG_CACHE_HOME:-$HOME/.cache}" probe
    probe="$base/.nros-runner-doctor.$$"
    if mkdir -p "$probe" 2>/dev/null && rmdir "$probe" 2>/dev/null; then
        _nros_runner_ok "user cache dir is writable: $base"
        return 0
    fi
    _nros_runner_missing "user cache dir is not writable: $base ($(ls -lnd "$base" 2>/dev/null || echo absent))"
    _nros_runner_fix "nros::main!'s model cache and Miri's sysroot are created under it (issue 1755)."
    _nros_runner_fix "In the runner container, rebuild the image: scripts/ci/runner-container.sh <labels> --build"
    return 1
}

# --- dispatch ----------------------------------------------------------------

# `nros_runner_label_known <label>` — is this one of ours?
nros_runner_label_known() {
    local l
    for l in $NROS_RUNNER_LABELS; do [ "$l" = "$1" ] && return 0; done
    return 1
}

# An unknown label is only a failure when it LOOKS like one of ours.
#
# `self-hosted`, `linux`, `X64` are GitHub's own; an operator's fleet may carry
# site labels we know nothing about. Those assert nothing here and are reported,
# not failed. But `nros-sdk-zepyhr` is a typo, and a typo is the exact shape
# this script exists to catch: the runner would advertise a capability nobody
# routes to, or — worse, once someone fixes the workflow — one it does not have.
_nros_runner_unknown_label() {
    local label="$1" l
    for l in $NROS_RUNNER_IMPLICIT_LABELS; do
        [ "$l" = "$label" ] && { _nros_runner_info "$label — GitHub's own label; nothing to assert"; return 0; }
    done
    case "$label" in
        nros-*)
            _nros_runner_missing "$label is not a nano-ros capability label"
            _nros_runner_fix "Known labels: $NROS_RUNNER_LABELS"
            _nros_runner_fix "An 'nros-' label we do not define is a typo, and a typo here"
            _nros_runner_fix "registers a runner that advertises a capability nothing checks."
            return 1
            ;;
        *)
            _nros_runner_info "$label — not a nano-ros label; nothing to assert"
            return 0
            ;;
    esac
}

# --- nros-host-<id> ------------------------------------------------------------
#
# "This runner runs on host <id>." The only label that names a machine
# (issue 2663). No job is pinned to it: the heavy jobs ask for the ROLE
# `nros-heavy`, so a host that fails or a new host is a label change, not a
# workflow edit. The host label is for a like-for-like dispatch and for
# reading which machine ran a job. What can be checked is the PAIRING, since
# the id is the operator's word and not a fact a probe can read off the box (a
# container's hostname is its container id):
#
#   - `NROS_RUNNER_HOST` is set, and the label is `nros-host-$NROS_RUNNER_HOST`.
#     A label typed by hand that disagrees with the setting would send a
#     like-for-like dispatch to the wrong machine, silently.
#   - The set carries no second host label. One runner on two hosts is a typo,
#     and it would answer for both.
_nros_runner_check_host() {
    local label="$1" want n=0 l
    if [ -z "${NROS_RUNNER_HOST:-}" ]; then
        _nros_runner_missing "$label without NROS_RUNNER_HOST — nothing says which host this is"
        _nros_runner_fix "Set NROS_RUNNER_HOST=<id> and let runner-container.sh or runner-register.sh"
        _nros_runner_fix "add the label, rather than typing it."
        return 1
    fi
    want="${NROS_RUNNER_HOST_LABEL_PREFIX}${NROS_RUNNER_HOST}"
    if [ "$label" != "$want" ]; then
        _nros_runner_missing "$label, but NROS_RUNNER_HOST=${NROS_RUNNER_HOST} says this host is $want"
        _nros_runner_fix "A pinned job would land on the wrong machine. Drop the hand-typed label."
        return 1
    fi
    for l in ${_NROS_RUNNER_DOCTOR_LABELS:-}; do
        case "$l" in "$NROS_RUNNER_HOST_LABEL_PREFIX"*) n=$((n + 1)) ;; esac
    done
    if [ "$n" -gt 1 ]; then
        _nros_runner_missing "$n host labels on one runner — it would take every one of those hosts' pinned jobs"
        return 1
    fi
    _nros_runner_ok "$label matches NROS_RUNNER_HOST, and is this runner's only host label"
    return 0
}

# --- nros-heavy -----------------------------------------------------------------
#
# "This host shares no cores with local gates or fixture builds, so the heavy
# scheduled jobs may run here" (issue 2663). A ROLE the operator grants, like
# `nros-queue`, and for the same reason not provable by a probe: whether the
# box also runs someone's local gates is a fact about how it is USED. Host 241
# runs the agents' gates beside its runners, and the pairwise nightly's build
# took 400 min there where it had taken 188, until the job hit its limit.
#
# What can be checked is the rest of the set, since the jobs that ask for
# `nros-heavy` also ask for the rest of it:
#
#   - it carries `nros-qemu`, `nros-sdk-zephyr` and `nros-big`. A heavy runner
#     without them would win a tier 2 job and fail to build it;
#   - it does NOT carry `nros-queue`. The queue runner must stay free for L3,
#     and a heavy job holds a runner for hours.
_nros_runner_check_heavy() {
    local have=" ${_NROS_RUNNER_DOCTOR_LABELS:-} " fail=0 need
    for need in nros-qemu nros-sdk-zephyr nros-big; do
        case "$have" in
            *" $need "*) _nros_runner_ok "carries $need (the heavy jobs request it)" ;;
            *)
                _nros_runner_missing "nros-heavy without $need — this runner could win a heavy job and not run it"
                _nros_runner_fix "Register a heavy runner as: nros-qemu,nros-sdk-zephyr,nros-big,nros-heavy"
                fail=1
                ;;
        esac
    done
    case "$have" in
        *" nros-queue "*)
            _nros_runner_missing "nros-heavy together with nros-queue — a heavy job would hold the queue's runner for hours"
            fail=1
            ;;
        *) _nros_runner_ok "no nros-queue — a heavy job cannot hold the merge queue's runner" ;;
    esac
    return "$fail"
}

# --- nros-disk-tier1 ------------------------------------------------------------
#
# "This host keeps >= the tier-1 lane's measured need + the guard floor free"
# (#6177). A ROLE the operator grants after measuring the host over time, like
# `nros-heavy`, because one reading cannot prove it: the free space moves with
# everything else on that filesystem (runner 118: 117 GiB on 2026-12-11, 151
# the next day, against a need of 163). The binding per-job check is
# `scripts/ci/lane-disk-need.sh tier1`, which refuses the job in seconds; this
# check does not duplicate it as a refusal, so a brief dip cannot fail a
# runner's other jobs.
#
# What it checks is the rest of the set, since the tier-1 job asks for it
# (`nros-qemu`, `nros-sdk-zephyr`, `nros-big`). What it reports, as INFO, is
# today's free space under the work dir against the lane's measured need, read
# from the same table lane-disk-need.sh reads.
_nros_runner_check_disk_tier1() {
    local have=" ${_NROS_RUNNER_DOCTOR_LABELS:-} " fail=0 need
    for need in nros-qemu nros-sdk-zephyr nros-big; do
        case "$have" in
            *" $need "*) _nros_runner_ok "carries $need (the tier-1 job requests it)" ;;
            *)
                _nros_runner_missing "nros-disk-tier1 without $need — this runner could win the tier-1 job and not run it"
                _nros_runner_fix "Register it as: nros-qemu,nros-sdk-zephyr,nros-big,nros-disk-tier1"
                fail=1
                ;;
        esac
    done
    local table workdir free lane_need floor="${NROS_DISK_GUARD_MIN_FREE_GIB:-10}"
    table="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lane-disk-needs.tsv"
    lane_need="$(awk -F'\t' '!/^#/ && $1 == "tier1" {print $2; exit}' "$table" 2>/dev/null || true)"
    workdir="${NROS_RUNNER_WORK_DIR:-$HOME/_work}"
    [ -d "$workdir" ] || workdir="$(_nros_runner_repo_root)"
    free="$(df -P -BG "$workdir" 2>/dev/null | awk 'NR==2 {sub(/G$/, "", $4); print $4}' || true)"
    if [ -n "$lane_need" ] && [ -n "$free" ]; then
        _nros_runner_info "free under $workdir: ${free} GiB; tier 1 needs $((lane_need + floor)) GiB (${lane_need} measured + ${floor} floor)"
    fi
    return "$fail"
}

# `nros_runner_check_label <label>` — verify one label. 0 = holds.
nros_runner_check_label() {
    case "$1" in
        nros-sdk-zephyr) _nros_runner_check_sdk_zephyr ;;
        nros-qemu)       _nros_runner_check_qemu ;;
        nros-ros2)       _nros_runner_check_ros2 ;;
        nros-big)        _nros_runner_check_big ;;
        nros-queue)      _nros_runner_check_queue ;;
        nros-heavy)      _nros_runner_check_heavy ;;
        nros-disk-tier1) _nros_runner_check_disk_tier1 ;;
        "$NROS_RUNNER_HOST_LABEL_PREFIX"?*) _nros_runner_check_host "$1" ;;
        *)               _nros_runner_unknown_label "$1" ;;
    esac
}

# `nros_runner_labels_split <csv-or-spaces>` — one label per line.
# Accepts the comma form the GitHub runner's `--labels` takes, so an operator
# can paste the same string at any of the four scripts.
nros_runner_labels_split() {
    # `printf '%s\n'`, NOT `printf '%s'`. Without the trailing newline the final
    # label reaches `read` with a non-zero status, so a `while read` loop drops
    # it — silently, and only ever the LAST one, which is the shape that looks
    # like "the check for that label passed". Caught by running the four labels
    # against this host and noticing `nros-big` never printed a section.
    printf '%s\n' "$1" | tr ',' '\n' | tr ' ' '\n' | sed '/^$/d'
}

# `nros_runner_doctor <labels>` — check them all. 0 = every claim holds.
#
# Every label is checked even after one fails. An operator provisioning a
# machine wants the whole list of what is missing, not the first item; the
# one-at-a-time shape is what makes provisioning a machine an afternoon of
# round trips. Same reasoning as `just doctor`'s `set +e`.
# Run this file's own selftest on the NORMAL path, not only behind
# `--self-test` — `check-gate-selftests`, and the reason it gives: a negative
# control nobody runs decays into a comment.
#
# Output is DISCARDED on success. An operator ran this to be told about the
# HOST, and nine `ok` lines about temp directories would bury that. On failure
# it is printed in full and the run STOPS: a broken SDK resolver means every
# verdict below it is about a path nobody uses, which is issue 0980 itself.
#
# Costs ~50 ms (temp dirs and two re-invocations of this script; the child skips
# this guard via `_NROS_RUNNER_SELFTEST_CHILD`, or it would recurse forever).
_nros_runner_selftest_guard() {
    [ "${_NROS_RUNNER_SELFTEST_CHILD:-0}" = "1" ] && return 0
    local out
    if ! out="$(_nros_runner_self_test 2>&1)"; then
        printf '%s\n' "$out" >&2
        echo "runner-doctor: its OWN selftest failed, so the SDK resolver is broken —" >&2
        echo "  nothing this run would report about the host can be trusted." >&2
        return 1
    fi
    return 0
}

# GitHub #6616 — the record of a PARTIAL provisioning. runner-provision writes
# it when a step fails and removes it when every step succeeds; the doctor
# prints it as a WARNING on every run. It never fails the doctor (issue 1276:
# a step can fail for a reason none of the labels depend on, and the labels
# are the contract), but it keeps a silent partial provisioning visible in
# every job's registration log rather than only in the bootstrap's.
nros_runner_partial_record() {
    printf '%s/runner-provision-partial.txt\n' "${NROS_HOME:-$HOME/.nros}"
}

_nros_runner_warn_partial() {
    local rec
    rec="$(nros_runner_partial_record)"
    [ -f "$rec" ] || return 0
    echo "" >&2
    echo "runner-doctor: WARNING — the last provisioning was PARTIAL ($rec):" >&2
    sed 's/^/    /' "$rec" >&2
    echo "  The labels are checked below on their own; this warning does not fail" >&2
    echo "  them. Re-run the failed step(s), or the bootstrap, to clear it." >&2
}

nros_runner_doctor() {
    local labels="$1" label fail=0 n=0
    if [ -z "$labels" ]; then
        echo "runner-doctor: no labels given" >&2
        return 2
    fi
    _nros_runner_selftest_guard || return 1
    _nros_runner_activate
    _nros_runner_warn_partial
    [ -n "${NROS_RUNNER_QUIET:-}" ] || printf '\n=== every runner ===\n'
    _nros_runner_check_cache_home || fail=1
    # The whole set, for the one label whose claim is about the OTHERS
    # (`nros-queue`): every other label is a fact about the host on its own.
    _NROS_RUNNER_DOCTOR_LABELS="$(nros_runner_labels_split "$labels" | tr '\n' ' ')"
    while read -r label; do
        [ -n "$label" ] || continue
        n=$((n + 1))
        [ -n "${NROS_RUNNER_QUIET:-}" ] || printf '\n=== %s ===\n' "$label"
        nros_runner_check_label "$label" || fail=1
    done < <(nros_runner_labels_split "$labels")

    echo ""
    if [ "$fail" -ne 0 ]; then
        echo "runner-doctor: FAIL — at least one label claims something this host does not have." >&2
        echo "  A runner that lies about its labels wins jobs it cannot run, and the red" >&2
        echo "  lands on the PR author's change looking like a code failure." >&2
        echo "  Fix the host (scripts/ci/runner-provision.sh <labels>) or drop the label." >&2
        return 1
    fi
    echo "runner-doctor: OK — all $n label(s) verified."
    return 0
}

# --- self-test ---------------------------------------------------------------
#
# Issue 0980. The SDK resolver is the one part of this file that can be checked
# without a provisioned host, and it is the part that was wrong: it answered
# "where is the SDK?" from the checkout while the build answers it from the
# cmake user package registry, so a runner whose SDK lives outside the checkout
# — which is every self-hosted runner, since `actions/checkout` git-cleans
# ignored files — was told it was broken while building fine.
#
# Temp dirs only: no cmake, no cargo, no SDK, no network. `just check
# runner-doctor-sdk-resolution` runs it on the fast line.
_nros_runner_self_test() {
    local tmp fails=0 saved_home="${HOME}" saved_env="${ZEPHYR_SDK_INSTALL_DIR:-}"
    # The SDK version the cases stage, READ from the index (the 3.7 line's
    # `[tool.zephyr-sdk]`) rather than spelled here: the store arm answers
    # through `nros dev sdk path`, which names the PINNED version whatever is
    # asked, so a literal here passes only while it equals the pin (issue 2389:
    # the 0.16.8 -> 0.16.9 bump turned the store case red).
    local _stv
    _stv="$(NROS_ZEPHYR_VERSION="" bash "$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" && pwd)/zephyr-sdk.sh" version)" || {
        printf 'runner-doctor self-test: cannot read the SDK version from the index\n' >&2
        return 1
    }
    tmp="$(mktemp -d)"
    # shellcheck disable=SC2064
    trap "rm -rf '$tmp'; HOME='$saved_home'" RETURN

    _st_ok()  { printf '  ok   %s\n' "$1"; }
    _st_bad() { printf '  FAIL %s: %s\n' "$1" "$2" >&2; fails=$((fails + 1)); }

    # <case> -> a HOME with a registry, and a checkout root, both empty.
    _st_stage() {
        local d="$tmp/$1"
        mkdir -p "$d/home/.cmake/packages/Zephyr-sdk" "$d/root/scripts/zephyr/sdk"
        printf '%s' "$d"
    }
    # _st_register <case-dir> <entry-name> <sdk-dir> <create|absent>
    _st_register() {
        [ "$4" = "create" ] && mkdir -p "$3/cmake"
        printf '%s\n' "$3/cmake" > "$1/home/.cmake/packages/Zephyr-sdk/$2"
    }
    # _st_resolve <case-dir> -> "<path>\t<origin>"
    # `NROS_HOME` is pointed at the case alongside `HOME` because the store arm
    # (issue 1254) reads it: a developer running this with a real store set
    # would otherwise have their own SDK leak into a staged case.
    _st_resolve() {
        HOME="$1/home" NROS_HOME="$1/store" \
            _nros_runner_zephyr_sdk_path "${_stv}" "$1/root"
    }
    _st_expect() { # <label> <got> <want>
        [ "$2" = "$3" ] && _st_ok "$1" || _st_bad "$1" "got '$2'"
    }

    unset ZEPHYR_SDK_INSTALL_DIR

    # Issue 0980 — the regression. The SDK is outside the checkout and only the
    # registry knows where; the checkout path must NOT win merely by being the
    # default. This is the case that failed every merge-group L3 job.
    local d got
    d="$(_st_stage outside)"
    _st_register "$d" aaa "$tmp/elsewhere/zephyr-sdk-${_stv}" create
    got="$(_st_resolve "$d")"
    _st_expect "an SDK outside the checkout is found via the cmake registry" \
        "$got" "$tmp/elsewhere/zephyr-sdk-${_stv}	cmake package registry"

    # A live entry beats a stale one whatever order the glob yields them in —
    # `aaa` sorts first and points at nothing.
    d="$(_st_stage stale_and_live)"
    _st_register "$d" aaa "$tmp/gone/zephyr-sdk-${_stv}" absent
    _st_register "$d" bbb "$tmp/live/zephyr-sdk-${_stv}" create
    got="$(_st_resolve "$d")"
    _st_expect "a live registry entry beats a stale one" \
        "$got" "$tmp/live/zephyr-sdk-${_stv}	cmake package registry"

    # A stale entry ALONE is still returned, so the caller can report "cmake
    # names this path and nothing is there" instead of the misleading
    # "not registered with cmake".
    d="$(_st_stage stale_only)"
    _st_register "$d" aaa "$tmp/gone2/zephyr-sdk-${_stv}" absent
    got="$(_st_resolve "$d")"
    _st_expect "a stale-only entry is reported, not silently discarded" \
        "$got" "$tmp/gone2/zephyr-sdk-${_stv}	cmake package registry"

    # An entry for a DIFFERENT version must not be mistaken for this one —
    # `zephyr/SDK_VERSION` demands an exact version.
    d="$(_st_stage wrong_version)"
    _st_register "$d" aaa "$tmp/other/zephyr-sdk-0.17.4" create
    got="$(_st_resolve "$d")"
    _st_expect "an entry for another SDK version is ignored" \
        "$got" "$d/root/scripts/zephyr/sdk/zephyr-sdk-${_stv}	checkout default"

    # Neither env nor registry: the dev-box default, preserved.
    d="$(_st_stage bare)"
    got="$(_st_resolve "$d")"
    _st_expect "with no env and no registry the checkout default is used" \
        "$got" "$d/root/scripts/zephyr/sdk/zephyr-sdk-${_stv}	checkout default"

    # issue 1254 — the STORE arm, and its ORDER. Both halves matter: that a
    # store copy is found at all, and that it beats the checkout copy, which is
    # staged here too so the case cannot pass by the checkout arm being absent.
    d="$(_st_stage store)"
    mkdir -p "$d/store/sdk/zephyr-sdk/${_stv}/zephyr-sdk-${_stv}"
    mkdir -p "$d/root/scripts/zephyr/sdk/zephyr-sdk-${_stv}"
    got="$(_st_resolve "$d")"
    _st_expect "the store copy is used, and beats the in-checkout copy" \
        "$got" "$d/store/sdk/zephyr-sdk/${_stv}/zephyr-sdk-${_stv}	store"

    # ...and the registry still outranks the store, so a host that deliberately
    # registered one SDK is not silently moved to another.
    d="$(_st_stage store_vs_registry)"
    mkdir -p "$d/store/sdk/zephyr-sdk/${_stv}/zephyr-sdk-${_stv}"
    _st_register "$d" aaa "$tmp/live/zephyr-sdk-${_stv}" create
    got="$(_st_resolve "$d")"
    _st_expect "the cmake registry still outranks the store" \
        "$got" "$tmp/live/zephyr-sdk-${_stv}	cmake package registry"

    # The explicit override wins over the registry, in both spellings.
    d="$(_st_stage env_sdk)"
    _st_register "$d" aaa "$tmp/live/zephyr-sdk-${_stv}" create
    got="$(ZEPHYR_SDK_INSTALL_DIR="$tmp/chosen/zephyr-sdk-${_stv}" _st_resolve "$d")"
    _st_expect "ZEPHYR_SDK_INSTALL_DIR naming the SDK beats the registry" \
        "$got" "$tmp/chosen/zephyr-sdk-${_stv}	ZEPHYR_SDK_INSTALL_DIR"

    d="$(_st_stage env_parent)"
    _st_register "$d" aaa "$tmp/live/zephyr-sdk-${_stv}" create
    got="$(ZEPHYR_SDK_INSTALL_DIR="$tmp/parent" _st_resolve "$d")"
    _st_expect "ZEPHYR_SDK_INSTALL_DIR naming the parent appends the version" \
        "$got" "$tmp/parent/zephyr-sdk-${_stv}	ZEPHYR_SDK_INSTALL_DIR"

    # Issue 3004 -- the store's `<version>/` directory, one level above the
    # SDK root, resolves to the one root below it even when its name is not
    # the pinned version.
    d="$(_st_stage env_one_level_up)"
    mkdir -p "$tmp/up/0.0.0-other/zephyr-sdk-0.0.0-other"
    echo 0.0.0-other > "$tmp/up/0.0.0-other/zephyr-sdk-0.0.0-other/sdk_version"
    got="$(ZEPHYR_SDK_INSTALL_DIR="$tmp/up/0.0.0-other" _st_resolve "$d")"
    _st_expect "ZEPHYR_SDK_INSTALL_DIR one level above the SDK root names that root" \
        "$got" "$tmp/up/0.0.0-other/zephyr-sdk-0.0.0-other	ZEPHYR_SDK_INSTALL_DIR"


    # The whole zephyr check, on a host shaped like the runner that failed:
    # workspace and SDK outside the checkout, registry pointing at the SDK,
    # ZEPHYR_SDK_INSTALL_DIR unset. Every sub-check must agree. Before the fix
    # this printed two `[MISSING]` lines and an `[OK]` naming the very path it
    # had just called missing — one fact, two derivations, the disagreement
    # reported as a diagnosis.
    local self e2e out st
    self="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
    e2e="$tmp/e2e"
    mkdir -p "$e2e"/{home/.cmake/packages/Zephyr-sdk,root,ws/zephyr,bin} \
             "$e2e"/sdk/zephyr-sdk-${_stv}/{cmake,arm-zephyr-eabi/bin}
    printf '%s\n' "$_stv" > "$e2e/ws/zephyr/SDK_VERSION"
    printf '#!/bin/sh\necho "West version: v1.5.0"\n' > "$e2e/bin/west"
    printf '#!/bin/sh\nexit 0\n' > "$e2e/sdk/zephyr-sdk-${_stv}/arm-zephyr-eabi/bin/arm-zephyr-eabi-gcc"
    chmod +x "$e2e/bin/west" "$e2e/sdk/zephyr-sdk-${_stv}/arm-zephyr-eabi/bin/arm-zephyr-eabi-gcc"
    printf '%s\n' "$e2e/sdk/zephyr-sdk-${_stv}/cmake" > "$e2e/home/.cmake/packages/Zephyr-sdk/aaa"

    _st_doctor() { # <home> -> runs the label check in a clean environment
        # `_NROS_RUNNER_SELFTEST_CHILD` stops the child re-entering the
        # normal-path selftest that invoked it — this case IS that selftest.
        PATH="$e2e/bin:$PATH" HOME="$1" NROS_RUNNER_REPO_ROOT="$e2e/root" \
        NROS_ZEPHYR_WORKSPACE="$e2e/ws" NROS_RUNNER_NO_ACTIVATE=1 \
        _NROS_RUNNER_SELFTEST_CHILD=1 XDG_CACHE_HOME= \
        ZEPHYR_SDK_INSTALL_DIR= bash "$self" nros-sdk-zephyr 2>&1
    }

    # A `case` glob, not `grep -q` — issue 0726: a forked grep that fails to
    # START is exit >= 2, indistinguishable from "no match" to `grep -q`, and
    # this runs under a 32-way gate fan-out. Bash pattern matching forks
    # nothing and cannot fail this way.
    out="$(_st_doctor "$e2e/home")" && st=0 || st=1
    case "$st$out" in
        0*MISSING*) st=1 ;;
    esac
    if [ "$st" -eq 0 ]; then
        _st_ok "a runner with its SDK outside the checkout verifies clean"
    else
        _st_bad "a runner with its SDK outside the checkout verifies clean" \
            "$(printf '%s' "$out" | grep -E 'MISSING|FAIL' | head -2 | tr '\n' ';')"
    fi

    # issue 1166 / phase-449 W7 — THE CONFIGURATION THIS STEP USED TO CALL OK.
    #
    # The workspace is moved inside a SECOND checkout (a directory carrying the
    # checkout marker). Before the fix this printed
    # `[OK] Zephyr workspace: <path>` and the lane went on to build the runner's
    # sources into that tree.
    #
    # Three assertions, because the first alone would pass against a check that
    # simply refuses every workspace:
    #   1. it FAILS when the workspace is in another checkout;
    #   2. it names BOTH trees, so the operator can act on the message;
    #   3. the same workspace OUTSIDE any checkout still passes — that is the
    #      shared store (RFC-0095 D2), which must not be collateral damage.
    mkdir -p "$e2e/other/packages/core/nros-core" "$e2e/other/ws/zephyr"
    : > "$e2e/other/packages/core/nros-core/Cargo.toml"
    printf '%s\n' "$_stv" > "$e2e/other/ws/zephyr/SDK_VERSION"
    _st_doctor_ws() { # <workspace>
        PATH="$e2e/bin:$PATH" HOME="$e2e/home" NROS_RUNNER_REPO_ROOT="$e2e/root" \
        NROS_ZEPHYR_WORKSPACE="$1" NROS_RUNNER_NO_ACTIVATE=1 \
        _NROS_RUNNER_SELFTEST_CHILD=1 XDG_CACHE_HOME= \
        ZEPHYR_SDK_INSTALL_DIR= bash "$self" nros-sdk-zephyr 2>&1
    }
    # Issue 1755 — the every-runner cache check, both directions: a HOME whose
    # `.cache` cannot hold a new directory fails, and the probe leaves nothing
    # behind in one that can.
    # The unwritable case must hold for root too: CI runs this self-test in a
    # root container, where `chmod 555` grants nothing (root ignores the
    # mode). A `.cache` that is a regular FILE cannot hold a new directory for
    # any uid, which is the property the check probes.
    mkdir -p "$tmp/cache-ro" "$tmp/cache-rw/.cache"
    : > "$tmp/cache-ro/.cache"
    out="$(HOME="$tmp/cache-ro" XDG_CACHE_HOME= _nros_runner_check_cache_home 2>&1)" && st=0 || st=1
    case "$st$out" in
        1*"not writable"*) _st_ok "a ~/.cache that cannot hold a directory is REFUSED" ;;
        *) _st_bad "a ~/.cache that cannot hold a directory is REFUSED" "rc=$st, got '$out'" ;;
    esac
    out="$(HOME="$tmp/cache-rw" XDG_CACHE_HOME= _nros_runner_check_cache_home 2>&1)" && st=0 || st=1
    if [ "$st" = 0 ] && [ -z "$(ls -A "$tmp/cache-rw/.cache")" ]; then
        _st_ok "a writable ~/.cache passes and is left empty"
    else
        _st_bad "a writable ~/.cache passes and is left empty" "rc=$st, left: $(ls -A "$tmp/cache-rw/.cache")"
    fi

    out="$(_st_doctor_ws "$e2e/other/ws")"
    case "$out" in
        *"belongs to another checkout"*) _st_ok "a workspace inside another checkout is REFUSED" ;;
        *) _st_bad "a workspace inside another checkout is REFUSED" "got '$(printf '%s' "$out" | head -2 | tr '\n' ';')'" ;;
    esac
    case "$out" in
        *"$e2e/other"*"$e2e/root"*|*"$e2e/root"*"$e2e/other"*)
            _st_ok "the refusal names both trees" ;;
        *) _st_bad "the refusal names both trees" "got '$(printf '%s' "$out" | head -3 | tr '\n' ';')'" ;;
    esac
    out="$(_st_doctor_ws "$e2e/ws")"
    case "$out" in
        *"belongs to another checkout"*)
            _st_bad "a workspace outside every checkout still passes" "the store was refused" ;;
        *) _st_ok "a workspace outside every checkout still passes" ;;
    esac

    # ...and it can still FAIL. With no registry entry and no SDK anywhere, the
    # check must go red — a doctor that cannot fail is the vacuous gate this
    # file's header is about.
    mkdir -p "$e2e/empty-home/.cmake/packages/Zephyr-sdk"
    if _st_doctor "$e2e/empty-home" >/dev/null 2>&1; then
        _st_bad "a host with no SDK at all still fails" "exited 0"
    else
        _st_ok "a host with no SDK at all still fails"
    fi

    # Issue 2191 — the free-space floor is opt-in, binds when set, and is
    # measured in the WORK dir, not wherever the checkout happens to sit.
    local wd="$tmp/work"
    mkdir -p "$wd"
    if NROS_RUNNER_BIG_CORES=1 NROS_RUNNER_WORK_DIR="$wd" NROS_RUNNER_MIN_FREE_GIB= \
        _nros_runner_check_big >/dev/null 2>&1; then
        _st_ok "free-space floor unset: reported only"
    else
        _st_bad "free-space floor unset: reported only" "nros-big failed with no floor set"
    fi
    if NROS_RUNNER_BIG_CORES=1 NROS_RUNNER_WORK_DIR="$wd" NROS_RUNNER_MIN_FREE_GIB=1 \
        _nros_runner_check_big >/dev/null 2>&1; then
        _st_ok "free-space floor met passes"
    else
        _st_bad "free-space floor met passes" "1 GiB floor refused"
    fi
    local floor_out=""
    if floor_out="$(NROS_RUNNER_BIG_CORES=1 NROS_RUNNER_WORK_DIR="$wd" \
        NROS_RUNNER_MIN_FREE_GIB=999999999 _nros_runner_check_big 2>&1)"; then
        _st_bad "free-space floor above the disk refuses" "exited 0"
    elif [ "${floor_out#*free disk in $wd}" = "$floor_out" ]; then
        _st_bad "free-space floor above the disk refuses" "did not name the work dir: $floor_out"
    else
        _st_ok "free-space floor above the disk refuses, naming the work dir"
    fi

    # GitHub #6616 — a partial-provisioning record WARNS and never fails, and
    # no record prints nothing (the negative control: the warning is keyed on
    # the record, not printed unconditionally).
    local pstore="$tmp/partial-store" pout=""
    mkdir -p "$pstore"
    if pout="$(NROS_HOME="$pstore" _nros_runner_warn_partial 2>&1)" && [ -z "$pout" ]; then
        _st_ok "no partial-provisioning record: no warning"
    else
        _st_bad "no partial-provisioning record: no warning" "printed: $pout"
    fi
    printf 'failed: just setup qemu   (could affect: nros-qemu)\n' \
        >"$(NROS_HOME="$pstore" nros_runner_partial_record)"
    if ! pout="$(NROS_HOME="$pstore" _nros_runner_warn_partial 2>&1)"; then
        _st_bad "a partial-provisioning record warns" "it failed instead of warning"
    elif [ "${pout#*WARNING*just setup qemu*nros-qemu}" = "$pout" ]; then
        _st_bad "a partial-provisioning record warns" "did not name the step and label: $pout"
    else
        _st_ok "a partial-provisioning record warns, naming the step and label"
    fi

    [ -n "$saved_env" ] && export ZEPHYR_SDK_INSTALL_DIR="$saved_env"
    HOME="$saved_home"

    if [ "$fails" -ne 0 ]; then
        echo "runner-doctor self-test: FAIL ($fails)" >&2
        return 1
    fi
    echo "runner-doctor self-test OK"
    return 0
}

# --- standalone entry point --------------------------------------------------
#
# Guarded so `. scripts/ci/runner-doctor.sh` defines the functions and runs
# nothing. Note `set -e` is deliberately NOT used even on this path: the point
# of the script is to report EVERY unmet claim in one pass, and `-e` would stop
# at the first. `set -u` and `pipefail` still apply, matching
# scripts/check-issue-index.sh.
_nros_runner_doctor_main() {
    set -uo pipefail
    local labels="" arg
    for arg in "$@"; do
        case "$arg" in
            --check|--dry-run)
                # Accepted and inert: this script only probes, so its normal
                # mode already makes no changes. The flag exists so all four
                # runner scripts take the same one.
                ;;
            --quiet) NROS_RUNNER_QUIET=1 ;;
            --self-test)
                # Probes nothing on this host; see `_nros_runner_self_test`.
                _nros_runner_self_test
                return $?
                ;;
            -h|--help)
                cat <<EOF
usage: scripts/ci/runner-doctor.sh <labels> [--check] [--quiet]
       scripts/ci/runner-doctor.sh --self-test

  <labels>   comma- or space-separated, e.g. nros-qemu,nros-sdk-zephyr,nros-big
             GitHub's own labels (self-hosted, linux, X64) are accepted and
             assert nothing.

  --check    accepted and inert — this script never changes anything.
  --quiet    print only failures.

  --self-test  check this file's own SDK-location resolver against temp dirs.
               Probes nothing on this host; needs no SDK. Issue 0980.

Known labels: $NROS_RUNNER_LABELS

Env:
  NROS_RUNNER_REPO_ROOT   the checkout to inspect (default: this file's own)
  NROS_RUNNER_BIG_CORES   the nros-big threshold (default 16)
  NROS_RUNNER_MIN_FREE_GIB  nros-big: refuse below this many GiB free in the
                          runner work dir (NROS_RUNNER_WORK_DIR, default
                          $HOME/_work). Unset or 0: reported only (issue 2191)
  NROS_ZEPHYR_WORKSPACE   where the Zephyr sources live
  ZEPHYR_SDK_INSTALL_DIR  where the Zephyr SDK was unpacked

Exit: 0 every claim holds, 1 at least one does not, 2 usage error.
EOF
                return 0
                ;;
            -*)
                echo "runner-doctor: unknown option '$arg'" >&2
                return 2
                ;;
            *)
                if [ -n "$labels" ]; then
                    labels="$labels,$arg"
                else
                    labels="$arg"
                fi
                ;;
        esac
    done
    if [ -z "$labels" ]; then
        echo "runner-doctor: usage: scripts/ci/runner-doctor.sh <labels> [--check]" >&2
        echo "  Known labels: $NROS_RUNNER_LABELS" >&2
        return 2
    fi
    nros_runner_doctor "$labels"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    _nros_runner_doctor_main "$@"
    exit $?
fi
