#!/usr/bin/env bash
# Run one Zephyr fixture leaf from a structured TSV record.
#
# This script is intentionally Zephyr-owned: it only runs `west build` for
# configure/build or `ninja -C` for an already-current Zephyr build directory.
set -euo pipefail

usage() {
    cat >&2 <<'EOF'
usage: scripts/build/zephyr-fixture-run-one.sh RECORD.tsv
       scripts/build/zephyr-fixture-run-one.sh -

Runs one Zephyr fixture record. The record must contain these tab-separated
fields:
  kind id target board lang lang_tag role rmw src src_dir build_name build_dir
  log xrce_agent_port zenoh_locator dds_domain conf_files extra_cmake_defs
  sig sig_file best_effort eff_pristine ws_dir nros_image

`ws_dir` and `nros_image` are EMPTY on an unmigrated leaf and the build runs
`west build` directly. When both are set (phase-383 W9.b) the build runs
`nros build <bringup>:<image>` from the workspace instead, which resolves the
application and the image's overlays and execs the same `west build` — the
build dir, the pristine mode and the row's cmake defines ride across as native
args.

Required environment prepared by the caller:
  NROS_ZEPHYR_WORKSPACE

Optional environment:
  NROS_ZEPHYR_TOOL_PATH
  NROS_ZEPHYR_MAKE_BIN
  NROS_ZEPHYR_NINJA_JOBS
  NROS_ZEPHYR_SCCACHE_DISABLE
  NROS_ZEPHYR_CCACHE_DIR
  NROS_ZEPHYR_CCACHE_TEMPDIR
  NROS_ZEPHYR_JOBSERVER
EOF
}

die() {
    echo "zephyr-fixture-run-one: $*" >&2
    exit 2
}

unescape_field() {
    local value="$1"
    value="${value//\\t/$'\t'}"
    value="${value//\\n/$'\n'}"
    printf '%s' "$value"
}

record_path="${1:-}"
if [ -z "$record_path" ] || [ "$record_path" = "-h" ] || [ "$record_path" = "--help" ]; then
    usage
    if [ -z "$record_path" ]; then
        exit 2
    fi
    exit 0
fi
[ "$#" -eq 1 ] || { usage; exit 2; }

if [ "$record_path" = "-" ]; then
    IFS= read -r record || die "no record on stdin"
else
    [ -f "$record_path" ] || die "record file not found: $record_path"
    IFS= read -r record < "$record_path" || die "empty record file: $record_path"
fi

record_us="${record//$'\t'/$'\x1f'}"
IFS=$'\x1f' read -r \
    kind id target board lang lang_tag role rmw src src_dir build_name build_dir \
    log xrce_agent_port zenoh_locator dds_domain conf_files extra_cmake_defs \
    sig sig_file best_effort eff_pristine ws_dir nros_image extra_field <<< "$record_us"

[ -z "${extra_field:-}" ] || die "record has extra fields: $id"

for field_name in kind id target board lang lang_tag role rmw src src_dir build_name build_dir \
    log xrce_agent_port zenoh_locator dds_domain conf_files extra_cmake_defs \
    sig sig_file best_effort eff_pristine ws_dir nros_image; do
    printf -v "$field_name" '%s' "$(unescape_field "${!field_name}")"
done

[ "$kind" = "fixture" ] || die "unsupported record kind '$kind' for $id"
[ -n "$id" ] || die "record id is empty"
[ -n "$board" ] || die "record board is empty: $id"
[ -n "$src_dir" ] || die "record src_dir is empty: $id"
[ -n "$build_dir" ] || die "record build_dir is empty: $id"
[ -n "$log" ] || die "record log is empty: $id"
[ -n "$sig_file" ] || die "record sig_file is empty: $id"
# Issue 2251 — a record emitted without `--isolation-table` is an inventory
# record: its allocator values were never looked up. Building it would bake the
# word into an image, so refuse here, before any west or cmake line exists.
case "$xrce_agent_port $zenoh_locator $dds_domain" in
    *UNRESOLVED*)
        die "record $id has no isolation values (emitted without --isolation-table); emit build records with zephyr-fixture-leaves.sh --isolation-table \"\$(nros_cell_isolation_file)\"" ;;
esac
case "$best_effort" in
    0|1) ;;
    *) die "invalid best_effort=$best_effort for $id" ;;
esac
case "$eff_pristine" in
    auto|always|never) ;;
    *) die "invalid eff_pristine=$eff_pristine for $id" ;;
esac

nros_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
workspace="${NROS_ZEPHYR_WORKSPACE:-}"
[ -n "$workspace" ] || die "NROS_ZEPHYR_WORKSPACE is required"
[ -d "$workspace" ] || die "NROS_ZEPHYR_WORKSPACE does not exist: $workspace"

tool_path="${NROS_ZEPHYR_TOOL_PATH:-$PATH}"
make_bin="${NROS_ZEPHYR_MAKE_BIN:-}"
ninja_jobs="${NROS_ZEPHYR_NINJA_JOBS:-1}"
sccache_disable="${NROS_ZEPHYR_SCCACHE_DISABLE:-0}"
ccache_dir="${NROS_ZEPHYR_CCACHE_DIR:-$nros_root/build/zephyr-ccache}"
ccache_tmpdir="${NROS_ZEPHYR_CCACHE_TEMPDIR:-$nros_root/build/zephyr-ccache-tmp}"
jobserver="${NROS_ZEPHYR_JOBSERVER:-0}"

case "$ninja_jobs" in
    ''|*[!0-9]*) die "invalid NROS_ZEPHYR_NINJA_JOBS=$ninja_jobs" ;;
    *) [ "$ninja_jobs" -ge 1 ] || die "invalid NROS_ZEPHYR_NINJA_JOBS=$ninja_jobs" ;;
esac
case "$sccache_disable" in
    0|1) ;;
    *) die "invalid NROS_ZEPHYR_SCCACHE_DISABLE=$sccache_disable" ;;
esac
case "$jobserver" in
    0|1) ;;
    *) die "invalid NROS_ZEPHYR_JOBSERVER=$jobserver" ;;
esac

if [ -n "$make_bin" ] && [ -f "$build_dir/CMakeCache.txt" ]; then
    cache_make="MAKE:FILEPATH=$make_bin"
else
    cache_make=""
fi

extra_args=()
if [ -n "$extra_cmake_defs" ]; then
    # The generator emits CMake -D tokens without spaces. Split them into argv
    # elements, then normalize the fields whose values are also carried in the
    # structured record so quoted display strings are not required for execution.
    read -r -a extra_args <<< "$extra_cmake_defs"
fi

replace_or_append_arg() {
    local key="$1"
    local value="$2"
    local arg="${key}=${value}"
    local i
    for i in "${!extra_args[@]}"; do
        case "${extra_args[$i]}" in
            "$key="*)
                extra_args[$i]="$arg"
                return
                ;;
        esac
    done
    extra_args+=("$arg")
}

if [ -n "$make_bin" ]; then
    replace_or_append_arg "-DMAKE" "$make_bin"
fi
if [ -n "$xrce_agent_port" ]; then
    # phase-581 W9 -- a system.toml image takes the port as an override (the
    # knob is prompt-less there); the record's defines already say which.
    case " ${extra_args[*]} " in
        *" -DNROS_OVERRIDE_XRCE_AGENT_PORT="*)
            replace_or_append_arg "-DNROS_OVERRIDE_XRCE_AGENT_PORT" "$xrce_agent_port" ;;
        *) replace_or_append_arg "-DCONFIG_NROS_XRCE_AGENT_PORT" "$xrce_agent_port" ;;
    esac
fi
if [ -n "$zenoh_locator" ]; then
    replace_or_append_arg "-DCONFIG_NROS_LOCATOR" "\"$zenoh_locator\""
fi
if [ -n "$dds_domain" ]; then
    replace_or_append_arg "-DCONFIG_NROS_DOMAIN_ID" "$dds_domain"
fi
if [ -n "$conf_files" ]; then
    replace_or_append_arg "-DCONF_FILE" "$conf_files"
fi

# issue 1258 / phase-449 W1 — this build names its OWN nros module.
#
# The workspace's manifest project used to be a symlink to whichever checkout
# provisioned it, so every build in a shared store workspace silently compiled
# that tree's `zephyr/` module. It is a manifest-only directory now, so the
# module has to come from here.
#
# issue 1379 — the flag has ONE spelling (`scripts/lib/zephyr-module.sh`),
# because phase-449 W1 taught three builders to pass it and four others were
# left without it. `replace_or_append_arg` takes the value, so the helper's
# `root` mode is what this site wants.
# shellcheck source=scripts/lib/zephyr-module.sh
. "$nros_root/scripts/lib/zephyr-module.sh"
replace_or_append_arg "-DZEPHYR_EXTRA_MODULES" "$(nros_zephyr_module_root "$nros_root")"

west_extra=()
if [ "${#extra_args[@]}" -gt 0 ]; then
    west_extra=(-- "${extra_args[@]}")
fi

needs_west=0
if [ "$eff_pristine" = "always" ]; then
    needs_west=1
fi
if [ ! -f "$build_dir/build.ninja" ]; then
    needs_west=1
fi
if [ -n "$cache_make" ] && ! grep -qxF "$cache_make" "$build_dir/CMakeCache.txt"; then
    needs_west=1
fi
# A retargeted row's stored signature also carries its planned west line
# (phase-481 W3, below), so it is compared there, once the plan is known --
# comparing the bare record signature here would never match and would send
# every retargeted row down the west path.
if [ -z "$nros_image" ] && { [ ! -f "$sig_file" ] || [ "$(cat "$sig_file")" != "$sig" ]; }; then
    needs_west=1
fi

actual_pristine="$eff_pristine"
case "$build_dir" in
    *cyclonedds*)
        if [ -f "$build_dir/zephyr/zephyr.exe" ] && [ -n "$(find \
                "$nros_root/packages/rmw/cyclonedds/nros-rmw-cyclonedds/src" \
                \( -name '*.cpp' -o -name '*.hpp' \) \
                -newer "$build_dir/zephyr/zephyr.exe" -print -quit 2>/dev/null)" ]; then
            needs_west=1
            actual_pristine=always
        fi
        ;;
esac

cmake_build_env=()
if [ "$jobserver" = "1" ]; then
    unset CMAKE_BUILD_PARALLEL_LEVEL
else
    cmake_build_env=(CMAKE_BUILD_PARALLEL_LEVEL="$ninja_jobs")
fi

# issues 0087 + 0698 — which toolchain this board builds with. native_sim uses
# host gcc and needs no SDK; every other board names `zephyr` rather than
# leaving the variant unset, because unset is what CMake 4 rejects. One rule for
# all three callers, with the reasoning, in scripts/build/zephyr-toolchain.sh.
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/zephyr-toolchain.sh"
toolchain_env=(ZEPHYR_TOOLCHAIN_VARIANT="$(nros_zephyr_toolchain_variant "$board")")
# issue 1811 — and WHICH SDK: the one this Zephyr tree pins, never the highest
# the CMake registry happens to hold.
if ! _sdk_env="$(nros_zephyr_sdk_env "$board" "$workspace/zephyr")"; then
    die "no pinned Zephyr SDK for $(nros_zephyr_board_label "$board") ($id); see the error above"
fi
[ -n "$_sdk_env" ] && toolchain_env+=("$_sdk_env")

# issue 0698 follow-up — the Zephyr venv is this lane's, not the session's.
source "$nros_root/scripts/build/zephyr-python.sh"
nros_zephyr_activate
# A RETARGETED row (phase-383 W9.b): `nros build <bringup>:<image>` owns the
# application. Resolved once here because BOTH paths below need it.
nros_bin=""
if [ -n "$nros_image" ]; then
    [ -n "$ws_dir" ] || die "record has nros_image but no ws_dir: $id"
    [ -d "$ws_dir" ] || die "record ws_dir does not exist: $ws_dir ($id)"
    # THE nros CLI this lane already chose — the emitter resolved it once and
    # published it as the codegen tool. Re-resolving here (PATH, or a second
    # search) is how a lane ends up building with a different binary than the
    # one its signature names.
    for _arg in "${extra_args[@]}"; do
        case "$_arg" in
            -D_NANO_ROS_CODEGEN_TOOL=*) nros_bin="${_arg#-D_NANO_ROS_CODEGEN_TOOL=}" ;;
        esac
    done
    [ -n "$nros_bin" ] && [ -x "$nros_bin" ] \
        || die "no usable nros CLI in the record's -D_NANO_ROS_CODEGEN_TOOL: $id"
fi

# issue 1707 — on the ninja path, bring the GENERATED west application up to
# date with the declaration BEFORE ninja reads it.
#
# The application (`build/<coord>/<image>_entry/CMakeLists.txt`) is the carrier
# of the image's capability Kconfig and `NROS_FEATURES`, and only stage 4 of
# a `plan_builds` writes it. The west path below runs one; the ninja path did
# not, and the signature above does not cover `system.toml`. So a declaration
# change reached the image only when SOMETHING ELSE regenerated the file — and
# the something else was the `nros dev image facts` query a sibling's (or this
# leaf's own) configure runs, mid-configure, after cmake had read the old one.
# The build system is written after that, newer than its input, so no ninja ever
# reconfigured: museum Kconfig and features until the signature next moved.
#
# `--dry-run` runs stages 1-4 and stops: it writes the application and execs
# nothing. Every write is write-if-changed, so an unchanged declaration leaves
# the file's mtime alone and ninja does NOT reconfigure (the negative control
# in `zephyr_fixture_app_regen.sh`); a changed one makes it newer than
# `build.ninja`, and ninja's RERUN_CMAKE edge re-runs cmake from the new file,
# whose `CONFIG_*` assignments Zephyr merges into a fresh `.config`.
#
# phase-481 W3 — and the ninja path can only be taken when the configure it
# would reuse was made by the SAME west command the image now plans. The plan
# is the dry run's printed `west build …` line, whose cmake zone carries the
# image's resolved `conf` overlays (`-DEXTRA_CONF_FILE=…`, cache values west
# never re-reads on a ninja rebuild). The signature above covers none of them,
# so an image that dropped a fragment kept naming it in CMakeCache.txt and the
# reconfigure died on `File not found` — measured on `zephyr_derived` when its
# `prj-lowered-band.conf` became an `env` row. The plan joins the signature
# (only for a retargeted row, so no other leaf's signature moves), and a moved
# plan re-runs west. The dry run IS the regen above, so it runs once.
regen_argv=()
if [ -n "$nros_image" ]; then
    plan_out=""
    plan_err="$(mktemp)"
    if ! plan_out="$(cd "$workspace" && env PATH="$tool_path" \
            "$nros_bin" build "$nros_image" --workspace "$ws_dir" --offline --dry-run 2>"$plan_err")"; then
        tail -40 "$plan_err" >&2
        rm -f "$plan_err"
        die "nros build --dry-run failed for $nros_image ($id)"
    fi
    # The plan is the dry run's STDOUT (its progress goes to stderr).
    # GitHub #6770 -- when `nros build`'s own build dir is already configured,
    # the dry run plans `cmake --build` and prints the west command it stands
    # in for as `# configured by: <command>`. Strip that prefix, so the plan
    # (and the signature it joins) does not depend on the state of a dir this
    # lane does not build into.
    west_plan="$(printf '%s\n' "$plan_out" | grep -m1 'west build ' | sed 's/^# configured by: //' || true)"
    if [ -z "$west_plan" ]; then
        printf '%s\n' "$plan_out" | tail -20 >&2
        tail -20 "$plan_err" >&2
        rm -f "$plan_err"
        die "nros build --dry-run printed no west command for $nros_image ($id)"
    fi
    rm -f "$plan_err"
    sig="$(printf '%s\n%s' "$sig" "west_plan=$west_plan")"
    if [ ! -f "$sig_file" ] || [ "$(cat "$sig_file")" != "$sig" ]; then
        needs_west=1
    fi
fi

# Issue 1780's ninja-path gap — the AMENT inputs, by content. The configure
# compares each package's ament witness with its generated record
# (`nros_codegen_ament_stale`, RFC-0104 D5), but nothing makes ninja configure
# when they move: an apt upgrade installs files with the `.deb`'s mtime and an
# overlay moves no file, so no CMAKE_CONFIGURE_DEPENDS edge fires and the
# ninja path below rebuilt museum generated code. Recompute each witness into a
# temp file with the tool THIS build dir cached and compare; a moved one takes
# the west path, whose configure regenerates. Read-only: the real witness is
# left for the configure to rewrite.
ament_witness_moved() {
    local dir="$1" tool w args lang tmp search
    tool="$(sed -n 's/^_NROS_ZEPHYR_CODEGEN_TOOL:INTERNAL=//p' "$dir/CMakeCache.txt" 2>/dev/null)"
    [ -n "$tool" ] && [ -x "$tool" ] || return 1
    tmp="$(mktemp -d)"
    while IFS= read -r -d '' w; do
        args="${w%.ament.toml}.json"
        [ -f "$args" ] || continue
        case "$w" in
            *_cpp_args__*) lang=cpp ;;
            *) lang=c ;;
        esac
        # A witness that cannot be recomputed is treated as moved: the
        # configure that follows runs the same command and fails loudly,
        # where reusing the old configure would hide it.
        # The interface search path the configure computed this witness under
        # (`nros_codegen_ament_stale` records it): a workspace may set it as a
        # cmake variable, which this shell never sees.
        search=""
        [ -f "${w%.toml}.search-path" ] && search="$(cat "${w%.toml}.search-path")"
        if ! env NROS_INTERFACE_SEARCH_PATH="$search" "$tool" dev codegen --args-file "$args" \
                --language "$lang" --ament-witness "$tmp/now.toml" >/dev/null 2>&1; then
            echo "  ament witness could not be recomputed: $(basename "$args" .json) — reconfiguring"
            rm -rf "$tmp"
            return 0
        fi
        if ! cmp -s "$tmp/now.toml" "$w"; then
            echo "  ament inputs moved: $(basename "$args" .json) — reconfiguring"
            rm -rf "$tmp"
            return 0
        fi
        rm -f "$tmp/now.toml"
    done < <(find "$dir" -maxdepth 3 -name '*_args__*.ament.toml' -print0 2>/dev/null)
    rm -rf "$tmp"
    return 1
}
if [ "$needs_west" = "0" ] && ament_witness_moved "$build_dir"; then
    needs_west=1
fi
# The witness above re-hashes the interface files the last configure RESOLVED,
# so it sees an in-place change and never a prefix that newly shadows a package
# (an overlay sourced since): only a configure re-resolves. So the prefix list
# the build dir was configured under is recorded beside it, and a different one
# takes the west path. A build dir with no record yet is a first sight: it is
# recorded, not forced, so landing this does not reconfigure every leaf at once.
ament_prefix_file="$build_dir/nros-ament-prefix.txt"
if [ "$needs_west" = "0" ] && [ -f "$ament_prefix_file" ] \
        && [ "$(cat "$ament_prefix_file")" != "${AMENT_PREFIX_PATH:-}" ]; then
    echo "  AMENT_PREFIX_PATH differs from the one $build_name was configured under — reconfiguring"
    needs_west=1
fi

use_west=0
if [ "$needs_west" = "0" ]; then
    if [ "$jobserver" = "1" ]; then
        build_argv=(ninja -C "$build_dir")
    else
        build_argv=(ninja -C "$build_dir" -j "$ninja_jobs")
    fi
else
    use_west=1
    if [ -n "$nros_image" ]; then
        # phase-383 W9.b — a RETARGETED row. `nros build` resolves the
        # application from `[image.<id>] entry` and applies the image's `conf`
        # overlays (RFC-0085 D4/D5), then execs the same `west build`. It is
        # addressed from the WORKSPACE and never named the application, which is
        # the whole point: the row stops spelling a fact the image declares.
        #
        # The three harness fields stay ROW facts and ride across as native
        # args, because they are this fixture's ISOLATION and not properties of
        # the program: `-d <build_dir>` (a private build dir) and `-p` route to
        # west's own zone, the `-D` defines — the locator among them — to
        # cmake's. `nros build`'s `route_native_arg` does that split; `-b` is
        # deliberately NOT passed, because the image declares the board and a
        # second spelling is refused.
        #
        # `--offline`: this lane must not reach the network mid-sweep, matching
        # `workspace-fixtures-build.sh`'s migrated arms.
        bash "$nros_root/scripts/build/warm-offline-cargo.sh"  # root + std deps for an offline build (issue 2560)
        # The image's own graphs (a Rust image's west app among them), through
        # the ONE warm entry every offline driver calls.
        # shellcheck source=scripts/build/leaf-cache.sh
        source "$nros_root/scripts/build/leaf-cache.sh"
        (cd "$workspace" && PATH="$tool_path" NROS_CLI_BIN="$nros_bin" repo_root="$nros_root" \
            nros_warm_leaf_cache "$(cd "$ws_dir" && pwd)" "$nros_image" "$plan_out")
        build_argv=("$nros_bin" build "$nros_image" --workspace "$ws_dir" --offline \
            -- -d "$build_dir" -p "$actual_pristine" "${extra_args[@]}")
    else
        build_argv=(west build -b "$board" -d "$build_dir" -p "$actual_pristine" "$src_dir" "${west_extra[@]}")
    fi
fi

# issue 1937 — a Rust leaf is its own cargo root, and zephyr-lang-rust runs a
# plain `cargo` in it, so its lock starts from the pin set (and is held to it
# after the build) like every other lane's. A RETARGETED row goes through
# `nros build`, which seeds and checks its own roots.
if [ -z "$nros_image" ] && [ -f "$src_dir/Cargo.toml" ]; then
    # shellcheck source=scripts/build/cargo.sh
    source "$nros_root/scripts/build/cargo.sh"
    nros_seed_leaf_lock "$src_dir"
fi

mkdir -p "$(dirname "$log")" "$(dirname "$sig_file")" "$ccache_dir" "$ccache_tmpdir"

# Issue 2421 — a build dir configured before the pinned make came first on
# PATH keeps the make its cache recorded (Zephyr native_sim's
# `find_program(MAKE)`); under a FIFO pool a make 4.3 stops on
# `invalid --jobserver-auth`. Asked on the PATH the build runs with.
# shellcheck source=scripts/build/cmake-cache-guard.sh
source "$nros_root/scripts/build/cmake-cache-guard.sh"
PATH="$tool_path" nros_cmake_guard_stale_make "$build_dir"

# #6549 -- an FVP image's model path is searched at configure and cached, so
# this road exports it as the `just zephyr build-fvp-*` recipes do.
case "$board" in
    fvp_*)
        # shellcheck source=scripts/zephyr/armfvp-env.sh
        source "$nros_root/scripts/zephyr/armfvp-env.sh"
        nros_armfvp_export "$nros_root"
        ;;
esac

set +e
(
    cd "$workspace"
    if [ "${#regen_argv[@]}" -gt 0 ]; then
        env PATH="$tool_path" "${regen_argv[@]}" || exit $?
    fi
    env PATH="$tool_path" SCCACHE_DISABLE="$sccache_disable" \
        CCACHE_DIR="$ccache_dir" CCACHE_TEMPDIR="$ccache_tmpdir" \
        "${toolchain_env[@]}" \
        "${cmake_build_env[@]}" \
        "${build_argv[@]}"
    rc=$?
    # Issue 2664 — a native-simulator image is a host executable, and one
    # linked with no unwind search table aborts at a thread exit by layout
    # (ld only warns). Refuse it here, BEFORE the signature below, so a
    # refused leaf never reads as fresh.
    if [ "$rc" -eq 0 ] && [ -f "$build_dir/zephyr/zephyr.exe" ]; then
        python3 "$nros_root/scripts/build/check-unwind-table.py" \
            --log "$log" "$build_dir/zephyr/zephyr.exe" || rc=1
    fi
    # Issue 2724 — the same class one step earlier: the native simulator's
    # relocatable prelink (`zephyr.elf`, beside its `NSI/` dir) must keep its
    # `.eh_frame` relocations in offset order, or the executable's link cannot
    # parse it. Checked whether or not that link succeeded, because on
    # aarch64 it FAILED on undefined symbols and the check above never ran.
    if [ -d "$build_dir/zephyr/NSI" ] && [ -f "$build_dir/zephyr/zephyr.elf" ]; then
        python3 "$nros_root/scripts/build/check-unwind-table.py" \
            --prelink "$build_dir/zephyr/zephyr.elf" || rc=1
    fi
    if [ "$rc" -eq 0 ] && [ "$use_west" = "1" ]; then
        printf '%s\n' "$sig" > "$sig_file"
    fi
    if [ "$rc" -eq 0 ]; then
        printf '%s\n' "${AMENT_PREFIX_PATH:-}" > "$ament_prefix_file"
    fi
    exit "$rc"
) > "$log" 2>&1
rc=$?
set -e

if [ "$rc" -eq 0 ]; then
    exit 0
fi

if [ "$best_effort" = "1" ]; then
    echo "zephyr-fixture-run-one: best-effort failed: $id (log: $log)" >&2
    tail -80 "$log" >&2 || true
    exit 0
fi

echo "zephyr-fixture-run-one: failed: $id (log: $log)" >&2
tail -80 "$log" >&2 || true
exit "$rc"
