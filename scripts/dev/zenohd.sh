#!/usr/bin/env bash
# Resolve and run the zenoh router — the one ROS ships (phase-362 / RFC-0075).
#
# The router is `rmw_zenoh_cpp/rmw_zenohd`, not a router of ours. It links the
# same `libzenohc.so` that `rmw_zenoh_cpp` does, so it cannot drift from the RMW
# a ROS 2 node is actually using, and it is what a ROS 2 deployment runs. The
# vendored `zenohd` this file used to resolve could drift, and did: issue 0609
# measured `ros-humble-rmw-zenoh-cpp` 0.1.1 -> 0.1.9 moving its vendored zenoh
# 1.2.0 -> 1.8.0, with our pin taking no part in the failure or the fix.
#
# `nros_zenohd_bin` echoes the resolved binary. `nros_router_exec <locator>`
# runs it on that locator — use the latter unless you have a reason not to,
# because the configuration does not travel on the command line (see below).

# Locate the ROS-shipped router. Mirrors `nros_tests::process::ros_zenohd_path`;
# the two must agree, since a contributor's `just <plat> zenohd` and the test
# harness are expected to start the same thing. `check-zenohd-resolution-parity`
# parses both and enforces it — the sentence above was here on its own for a
# phase, and the two drifted anyway.
#
# Order (issue 0653), most explicit first. Every step is something the USER
# stated; nothing here searches for a router the user did not name:
#   1. NROS_RMW_ZENOHD        an explicit path, for a non-standard install
#   2. AMENT_PREFIX_PATH      every prefix the caller has SOURCED
#   3. $ROS_DISTRO            under /opt/ros — the distro the caller named
#
# Step 2 is what makes "source setup.bash, then run the lanes" true, and
# `/opt/ros` alone did not: a ROS install need not be there. This repo documents
# building one on Arch/Fedora/NixOS (book-internals/src/dev-env/ros2-on-non-ubuntu.md), and
# a colcon overlay is a prefix wherever the user chose. AMENT_PREFIX_PATH is the
# sourced environment's own answer to which prefixes are active, so neither case
# needs this code to guess a layout.
#
# PATH IS DELIBERATELY NOT SEARCHED. It was, briefly, on the reasoning that a
# caller who put the router there expects it found — and that is the wrong trade
# for THIS binary. RFC-0075 exists so the router is the one paired with the
# `rmw_zenoh_cpp` a ROS node is using, and PATH is exactly where an unrelated
# router accumulates. On the machine this was written:
#
#     /usr/bin/zenohd                            # a system install: zenohd v1.4.0
#     ~/.nros/sdk/zenohd/1.7.2-nros2/bin/zenohd  # nano-ros's own RETIRED entry: 1.7.2
#     #define ZENOH_C "1.8.0"                    # what ROS actually ships
#
# TWO unpaired routers, four and one minor versions behind, and one of them was
# first on PATH because nano-ros itself put it there. Letting either shadow the
# paired one reintroduces the drift issue 0609 measured, with no version to point
# at. NROS_RMW_ZENOHD covers the deliberate case.
#
# Note the search never looks for the NAME `zenohd` either: that is the retired
# vendored router, and both paths above carry one.
nros_zenohd_bin() {
    local relative="lib/rmw_zenoh_cpp/rmw_zenohd"
    # The conventional root, overridable ONLY so the parity gate can drive steps
    # 4 and 5 over a synthetic tree. Untouched, this is `/opt/ros`, and no
    # non-test caller sets it — the alternative is a gate that checks the two
    # cheap steps and leaves the two legacy ones unwatched on both sides.
    local opt_ros="${NROS_ZENOHD_OPT_ROS:-/opt/ros}"

    if [ -n "${NROS_RMW_ZENOHD:-}" ] && [ -x "$NROS_RMW_ZENOHD" ]; then
        printf '%s\n' "$NROS_RMW_ZENOHD"
        return 0
    fi
    # 2 — the sourced prefixes, in ament's own precedence order.
    #
    # Split with the shell's own field splitting rather than `tr`: this function
    # must not depend on anything outside bash. A resolver that shells out is a
    # resolver that fails differently depending on PATH, and PATH is one of the
    # things it is resolving over — the parity gate caught exactly that, both
    # here and in step 5 below.
    if [ -n "${AMENT_PREFIX_PATH:-}" ]; then
        local prefix
        local -a prefixes
        IFS=':' read -r -a prefixes <<< "$AMENT_PREFIX_PATH"
        for prefix in "${prefixes[@]}"; do
            [ -n "$prefix" ] || continue
            if [ -x "$prefix/$relative" ]; then
                printf '%s\n' "$prefix/$relative"
                return 0
            fi
        done
    fi
    if [ -n "${ROS_DISTRO:-}" ] && [ -x "$opt_ros/$ROS_DISTRO/$relative" ]; then
        printf '%s\n' "$opt_ros/$ROS_DISTRO/$relative"
        return 0
    fi
    # There is deliberately no fourth step. Globbing "$opt_ros"/* and taking the
    # newest name resolves a router the user never asked for: on a host with
    # humble AND jazzy installed it picks jazzy by COLLATION, whatever the user
    # sourced or intended. Same defect as searching PATH — an answer arrived at
    # quickly and belonging to somebody else — and worse here, because both are
    # plausible, so nothing about the result looks wrong.

    printf 'ERROR: cannot locate `rmw_zenoh_cpp/rmw_zenohd`.\n' >&2
    printf '       Looked in AMENT_PREFIX_PATH=%s and under %s (ROS_DISTRO=%s).\n' \
        "${AMENT_PREFIX_PATH:-unset}" "$opt_ros" "${ROS_DISTRO:-unset}" >&2
    printf '       PATH is not searched: the router must be the one PAIRED with your\n' >&2
    printf '       rmw_zenoh_cpp, and a `zenohd` on PATH is usually neither (RFC-0075).\n' >&2
    printf '       The zenoh lanes run the router a ROS 2 deployment actually runs.\n' >&2
    printf '       Source your ROS setup (`source /opt/ros/<distro>/setup.bash`), install\n' >&2
    printf '       `ros-<distro>-rmw-zenoh-cpp`, or set NROS_RMW_ZENOHD to its path.\n' >&2
    printf '       No ROS on this host? `--rmw cyclonedds` needs no router at all.\n' >&2
    return 1
}

# Run the router on `$1` (a zenoh locator, e.g. `tcp/127.0.0.1:7447`).
#
# `rmw_zenohd` takes NO command-line configuration: it ignores its argv (a
# `--help` starts a router) and reads `ZENOH_CONFIG_OVERRIDE` /
# `ZENOH_ROUTER_CONFIG_URI` instead. So the `--listen` / `--no-multicast-scouting`
# these recipes used to pass become override entries — `;`-separated, `=` where
# the CLI used `:`.
#
# Multicast scouting is stated explicitly even though the ROS default config
# already disables it: it is the one property these lanes depend on, and a
# default is a thing that can change under us.
# The canonical "how to start the router" line, as TEXT — issue 0654.
#
# `nros_router_exec` is for callers that can start it. A caller that can only
# TELL somebody how needs the same knowledge, and until now composed its own
# string: eight scripts each hand-rolled the `ZENOH_CONFIG_OVERRIDE` spelling
# and a `/opt/ros/$ROS_DISTRO/lib/rmw_zenoh_cpp/rmw_zenohd` path. That is one
# fact in nine places, and it drifted — a rewrite of those strings broke five
# scripts twice over (see issue 0654's own note), and the hardcoded path
# contradicts the resolver: issue 0653 established that `/opt/ros/$ROS_DISTRO`
# is only the THIRD of three steps, so the printed line fails on exactly the
# hosts `AMENT_PREFIX_PATH` was added for.
#
# `ros2 run rmw_zenoh_cpp rmw_zenohd` is the spelling printed instead. It is
# ROS's own documented invocation, needs only a sourced ROS, and is therefore
# correct wherever the router is installed — including the source builds and
# colcon overlays that the literal path misses. Verified to honour
# ZENOH_CONFIG_OVERRIDE.
nros_router_hint() {
    local locator="${1:-tcp/127.0.0.1:7447}"
    local extra
    extra="$(nros_router_overrides)" || return 1
    printf "ZENOH_CONFIG_OVERRIDE='listen/endpoints=[\"%s\"];scouting/multicast/enabled=false;%s' ros2 run rmw_zenoh_cpp rmw_zenohd\n" "$locator" "$extra"
}

# GitHub #7143 -- the config every router nano-ros starts runs with, as one
# `;`-separated `ZENOH_CONFIG_OVERRIDE` fragment. The list is ONE file, which
# `nros run` and the test harness's router fixture read too
# (`nros_zenoh_session_config::router_overrides`); it says why each entry is
# there.
nros_router_overrides() {
    local here file
    here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
    # The list sits beside this file in the runner image (both are copied to
    # /opt/nros-ros by scripts/ci/lib/image-context.sh), and in its package in
    # a checkout. Without the first, the image's router check found no list
    # and the image did not build.
    file="$here/router-overrides.txt"
    if [ ! -f "$file" ]; then
        file="$here/../../packages/rmw/zenoh/nros-zenoh-session-config/router-overrides.txt"
    fi
    if [ ! -f "$file" ]; then
        echo "error: the router config list is missing: $file" >&2
        return 1
    fi
    grep -v -e '^[[:space:]]*#' -e '^[[:space:]]*$' "$file" | paste -sd ';' -
}

# Warn when `$1` is not the router `rmw_zenoh_cpp` ships (issue 0653).
#
# Only NROS_RMW_ZENOHD can reach here un-paired — the search steps look inside
# ament prefixes and cannot produce anything else. But that override is exactly
# where a user points at a `zenohd` built from zenoh's own instructions, whose
# version has no relation to the `rmw_zenoh_cpp` the ROS side runs. A warning,
# not an error: the override is deliberate. What it must not be is silent.
nros_zenohd_warn_if_unpaired() {
    local bin="$1" dir prefix
    dir="$(dirname "$bin")"
    if [ "$(basename "$dir")" = "rmw_zenoh_cpp" ] \
       && [ "$(basename "$(dirname "$dir")")" = "lib" ]; then
        prefix="$(dirname "$(dirname "$dir")")"
        [ -f "$prefix/opt/zenoh_cpp_vendor/include/zenoh_configure.h" ] && return 0
        printf 'WARNING: %s has the ROS layout but its prefix ships no\n' "$bin" >&2
        printf '         zenoh_cpp_vendor header, so the pairing cannot be confirmed.\n' >&2
        return 0
    fi
    printf 'WARNING: %s is NOT a ROS-shipped router — it is not\n' "$bin" >&2
    printf '         <prefix>/lib/rmw_zenoh_cpp/rmw_zenohd, so it is paired with no\n' >&2
    printf '         rmw_zenoh_cpp. Results say nothing about the paired\n' >&2
    printf '         configuration (RFC-0075).\n' >&2
}

# Issue 1695 — exec `$1` (a resolved router) in its OWN prefix's environment.
#
# A router that RESOLVES is not a router that RUNS (issue 0774), and pairing
# the zenoh is only part of it. Measured in the self-hosted runner image, where
# ROS_DISTRO names the install and nothing sourced it: `rmw_zenohd` has no
# RUNPATH, so it needs `librmw`, `librcutils` and `libament_index_cpp` from
# `<prefix>/lib` as well as `libzenohc` — and once those load it ABORTS on
# `Environment variable 'AMENT_PREFIX_PATH' is not set or empty`, because it
# finds its own default config through the ament index. Resolution step 3
# (`$ROS_DISTRO`) exists for exactly that unsourced host, so every router it
# finds was one that could not start.
#
# So: when the caller has not sourced the router's prefix, source it here, for
# this process only — ROS's own `setup.bash`, never a hand-written list of its
# variables (ci-base's rule: "captured, not hand-written"), and never the caller's environment: a build
# that sees AMENT_PREFIX_PATH finds ament MESSAGE packages, which is a different
# decision from "may run the router". A prefix the caller already sourced is
# left alone, as is a router that does not have the ROS layout (the
# NROS_RMW_ZENOHD escape hatch, which `nros_zenohd_warn_if_unpaired` reports).
# The test harness does the same (`nros_tests::fixtures::zenohd_router`).
#
# And the router dies with whoever started it. A script that backgrounds this
# (`( nros_router_env_exec "$bin" ) &`) and is then killed — a timeout, a
# closed pipe, Ctrl-C — used to leave the router listening, holding its port,
# with no trace of who started it; a QEMU bring-up session leaked twelve that
# way. `setpriv --pdeathsig KILL` (util-linux) gives it the parent-death
# signal the Rust harness sets with `prctl(PR_SET_PDEATHSIG)`
# (`nros_tests::process::set_new_process_group`). Without `setpriv` (a host
# that is not Linux, or a util-linux older than 2.33) it starts as before.
# GitHub #6916 -- the router's OWN zenoh library dir, the shell twin of
# `paired_zenoh_library_dir` (nros-tests' zenohd_router.rs):
#   <prefix>/lib/rmw_zenoh_cpp/rmw_zenohd -> <prefix>/opt/zenoh_cpp_vendor/lib
# printed only when it holds `libzenohc.so`. `rmw_zenohd` loads libzenohc by
# SONAME from there, a different dir from `<prefix>/lib`, so a shell that has
# `<prefix>/lib` on the loader path but not this dir (part of a ROS setup
# inherited) skips the `setup.bash` below and then cannot start the router:
# `libzenohc.so: cannot open shared object file`.
nros_router_paired_lib_dir() {
    local bin="${1:?nros_router_paired_lib_dir: a router path is required}" prefix dir
    prefix="$(dirname "$(dirname "$(dirname "$bin")")")"
    dir="$prefix/opt/zenoh_cpp_vendor/lib"
    [ -e "$dir/libzenohc.so" ] && printf '%s\n' "$dir"
    return 0
}

nros_router_env_exec() {
    local bin="${1:?nros_router_env_exec: a router path is required}" dir prefix paired
    dir="$(dirname "$bin")"
    prefix="$(dirname "$(dirname "$dir")")"
    # "Sourced" means both things running needs: the prefix's lib dir on the
    # loader path AND AMENT_PREFIX_PATH naming the prefix (the router finds its
    # default config through the ament index). Neither alone: issue 2344's
    # runner image sets AMENT_PREFIX_PATH as a plain ENV with nothing sourced,
    # and a shell that inherited the loader path without it aborted on
    # `Environment variable 'AMENT_PREFIX_PATH' is not set or empty` (#6919).
    if [ "$(basename "$dir")" = "rmw_zenoh_cpp" ] && [ -f "$prefix/setup.bash" ] \
       && { [[ ":${LD_LIBRARY_PATH:-}:" != *":$prefix/lib:"* ]] \
            || [[ ":${AMENT_PREFIX_PATH:-}:" != *":$prefix:"* ]]; }; then
        # setup.bash reads unset variables, so it cannot run under `set -u`.
        set +u
        # shellcheck disable=SC1091
        . "$prefix/setup.bash"
    fi
    # GitHub #6916 -- pair the zenoh library whatever was sourced, and FIRST,
    # so neither a partial ROS environment nor another libzenohc on the loader
    # path (issue 0774) decides which one the router loads.
    paired="$(nros_router_paired_lib_dir "$bin")"
    if [ -n "$paired" ]; then
        export LD_LIBRARY_PATH="$paired${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    fi
    if command -v setpriv >/dev/null 2>&1 \
       && setpriv --help 2>&1 | grep -q -- '--pdeathsig'; then
        exec setpriv --pdeathsig KILL -- "$bin"
    fi
    exec "$bin"
}

# Refuse a locator whose protocol is not a protocol name, before the router
# sees it (issue 1818).
#
# `just` recipe parameters are POSITIONAL, so `just zenohd locator=tcp/…` does
# not set `locator`: it passes the literal string `locator=tcp/…`. The router
# then splits at the first `/` and reports
#
#     Unicast not supported for locator=tcp protocol
#
# which reads like a router built without TCP, or the wrong `libzenohc` on the
# loader path (issue 0774). That misreading cost a measurement its runtime
# check. A zenoh locator is `<protocol>/<address>`, and a protocol is a lower-case
# name (`tcp`, `udp`, `serial`, `unixsock-stream`), so anything else is refused
# here with what was probably meant.
nros_router_check_locator() {
    local locator="$1" proto
    proto="${locator%%/*}"
    if [ "$proto" = "$locator" ] || ! [[ "$proto" =~ ^[a-z][a-z0-9-]*$ ]]; then
        echo "error: '$locator' is not a zenoh locator (<protocol>/<address>, e.g. tcp/127.0.0.1:7447)" >&2
        if [[ "$proto" == *=* ]]; then
            echo "       \`just\` parameters are positional: write \`just zenohd ${locator#*=}\`," >&2
            echo "       not \`just zenohd ${locator}\`." >&2
        fi
        return 1
    fi
}

# phase-516 W1b (RFC-0074 enforcement point 1) -- an optional second argument
# names a resolved SystemModel; the router then also runs the `downsampling`
# rule `nros configure` wrote beside it (`nros router config`), so a declared
# ingress is enforced before the device decodes anything. Empty: no rule.
nros_router_exec() {
    local locator="${1:?nros_router_exec: a locator is required}"
    local model="${2:-}"
    nros_router_check_locator "$locator" || return 2
    local bin
    bin="$(nros_zenohd_bin)" || return 1
    nros_zenohd_warn_if_unpaired "$bin"
    local extra
    extra="$(nros_router_overrides)" || return 1
    local override="listen/endpoints=[\"${locator}\"];scouting/multicast/enabled=false;${extra}"
    if [ -n "$model" ]; then
        local rule
        if ! rule="$(nros router config --model "$model")"; then
            return 1
        fi
        override="${override};${rule}"
        echo "router: running the downsampling rule for $model" >&2
    fi
    ZENOH_CONFIG_OVERRIDE="$override" nros_router_env_exec "$bin"
}

# Issue 2973 -- is a router STILL RUNNING <secs> after it starts?
#
#   nros_router_alive_after <secs> <command>...
#
# Exit 0 only when BOTH hold: the process is present and not a zombie at
# <secs>, and the status it then exits with, on our SIGTERM, is a clean one
# (0 or 143, or 137 from the SIGKILL 3 s later if it ignores the TERM). The
# stop is scripts/lib/deadline.sh's `nros_stop_pid` (issue 3105): it never
# SIGKILLs a process that is still writing its core dump, so a 137 here comes
# only from a router that ignored the TERM, and a crash reports its own signal
# (134 for SIGABRT) instead of reading as alive. `timeout`'s 124 answers neither: it means "the timer fired",
# which it also does over a process that crashed and is still dumping core
# (issue 2973 measured a 6 s dump against a 3 s deadline). `--preserve-status`
# alone does not separate them either: measured with ROS humble's
# rmw_zenohd, a live router exits 0 on SIGTERM, the same status as a router
# that exited cleanly on its own before the deadline. The command must exec
# the router (`nros_router_exec` does), so the pid probed is the router's.
nros_router_alive_after() {
    local secs="${1:?nros_router_alive_after: seconds}"
    shift
    # deadline.sh sits beside this file in the runner image (both are copied
    # into /opt/nros-ros) and under scripts/lib/ in a checkout.
    if ! declare -F nros_stop_pid >/dev/null; then
        local here
        here="$(dirname "${BASH_SOURCE[0]}")"
        if [ -f "$here/deadline.sh" ]; then
            # shellcheck source=scripts/lib/deadline.sh
            . "$here/deadline.sh"
        else
            # shellcheck source=scripts/lib/deadline.sh
            . "$here/../lib/deadline.sh"
        fi
    fi
    "$@" &
    local pid=$! state rc=0
    sleep "$secs"
    state="$(ps -o stat= -p "$pid" 2>/dev/null | tr -d ' ')"
    # TERM, then SIGKILL at the shared grace -- but never mid-core-dump.
    nros_stop_pid "$pid" || rc=$?
    echo "router after ${secs} s: state=${state:-gone}, exit on SIGTERM rc=$rc" >&2
    case "$state" in
        '' | Z*) return 1 ;;
    esac
    case "$rc" in
        0 | 143 | 137) return 0 ;;
    esac
    return 1
}
