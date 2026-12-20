#!/usr/bin/env bash
# Emit Zephyr fixture leaf records without building them.
#
# Prototype for Phase 226 fixture scheduling: keep just/zephyr-ci.just as the
# build owner for now, but centralize the matrix identity and derived settings.
set -euo pipefail

usage() {
    cat >&2 <<'EOF'
usage: scripts/build/zephyr-fixture-leaves.sh --emit records [OPTIONS]

Emits one tab-separated Zephyr fixture leaf record per selected matrix row.
This diagnostic mode does not run west, ninja, cargo, cmake, or just.

Options:
  --emit records            required; emit fixture leaf records
  --zephyr-version VERSION  Zephyr line selector (default: $NROS_ZEPHYR_VERSION or 3.7)
  --nros-root DIR           nano-ros checkout root (default: current repo)
  --build-root DIR          Zephyr build root (default: `zephyr-workspace.sh
                            build-root` — $NROS_ZEPHYR_BUILD_ROOT scoped to this
                            checkout, else this checkout's
                            build/zephyr-workspace-builds/<version>)
  --codegen-tool PATH       host codegen tool used in signatures
                            (default: resolved nros CLI, or build/host-codegen/nros-codegen
                            when nros is unavailable)
  --make-bin PATH           make path used in signatures (default: nros_pinned_make, else PATH's make
                            when executable, else command -v make)
  --toolchain-cache-dir DIR Zephyr toolchain capability cache dir
                            (default: build/zephyr-cache/ToolchainCapabilityDatabase)
  --sccache-disable 0|1     match NROS_ZEPHYR_SCCACHE_DISABLE (default: env or 0)
  --pristine auto|always|never
                            record desired pristine mode (default: env or auto)
  --filter REGEX            select a leaf when REGEX matches ANY ONE of its
                            board, build_dir, src, conf file (each entry,
                            repo-relative) or id — per field, never a joined
                            line (issue 1325). No default: the Zephyr lane
                            passes $NROS_ZEPHYR_FIXTURE_FILTER here, which
                            also narrows the west [[compile_check_fixture]]
                            rows in west-fixtures.sh (issue 1536). Selecting no
                            leaf exits 3.
  --fixture-id ID           select only the west leaf of fixture row ID (the
                            lane passes $NROS_FIXTURE_ID here). An
                            id with no west leaf selects none, which exits 3.
  --isolation-table FILE    the allocator's baked isolation values, as printed
                            by `cell-isolation` (nros-tests; issue 2251). A
                            leaf whose router port / Agent port / domain is
                            the allocator's takes it from here. Without it the
                            emit is READ-ONLY: those fields read UNRESOLVED,
                            and zephyr-fixture-run-one.sh refuses to build
                            such a record.
  --include-workspace-entry also emit the Zephyr workspace-Entry leaf
  -h, --help                show this help

Record fields:
  kind id target board lang lang_tag role rmw src src_dir build_name build_dir
  log xrce_agent_port zenoh_locator dds_domain conf_files extra_cmake_defs
  sig sig_file best_effort eff_pristine ws_dir nros_image
EOF
}

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
default_nros_root="$(cd "$script_dir/../.." && pwd)"

emit=""
zephyr_version="${NROS_ZEPHYR_VERSION:-3.7}"
nros_root="$default_nros_root"
build_root=""
codegen_tool=""
make_bin=""
toolchain_cache_dir=""
sccache_disable="${NROS_ZEPHYR_SCCACHE_DISABLE:-0}"
pristine="${NROS_ZEPHYR_PRISTINE:-auto}"
# Issue 2987 -- the narrowings are FLAGS, never inherited environment. This
# emitter is also the whole-manifest inventory that gates read
# (fixture-filter-fields, kconfig-overridden-values, zephyr-fixture-id, the
# fixtures-manifest checks), and it used to default `--filter` from
# NROS_ZEPHYR_FIXTURE_FILTER and narrow on NROS_FIXTURE_ID by itself. So
# `NROS_FIXTURE_ID=<id> just build-test-fixtures` -- the documented narrowing --
# reached those gates through the environment, each saw one leaf or none, and
# the build could not pass its own check-fast edge ("no records matched"). The
# Zephyr lane, the one caller that means to narrow, reads both variables and
# passes them as `--filter` / `--fixture-id`.
fixture_filter=""
fixture_id=""
include_workspace_entry=0
isolation_table=""

while [ "$#" -gt 0 ]; do
    case "$1" in
        --emit)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            emit="$1"
            ;;
        --zephyr-version)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            zephyr_version="$1"
            ;;
        --nros-root)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            nros_root="$1"
            ;;
        --build-root)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            build_root="$1"
            ;;
        --codegen-tool)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            codegen_tool="$1"
            ;;
        --make-bin)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            make_bin="$1"
            ;;
        --toolchain-cache-dir)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            toolchain_cache_dir="$1"
            ;;
        --sccache-disable)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            sccache_disable="$1"
            ;;
        --pristine)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            pristine="$1"
            ;;
        --filter)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            fixture_filter="$1"
            ;;
        --fixture-id)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            fixture_id="$1"
            ;;
        --include-workspace-entry)
            include_workspace_entry=1
            ;;
        --isolation-table)
            shift
            [ "$#" -gt 0 ] || { usage; exit 2; }
            isolation_table="$1"
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            usage
            exit 2
            ;;
    esac
    shift
done

if [ "$emit" != "records" ]; then
    usage
    exit 2
fi

case "$zephyr_version" in
    3.7|4.4) ;;
    *)
        echo "zephyr-fixture-leaves: unsupported --zephyr-version=$zephyr_version" >&2
        exit 2
        ;;
esac
case "$sccache_disable" in
    0|1) ;;
    *)
        echo "zephyr-fixture-leaves: invalid --sccache-disable=$sccache_disable; expected 0 or 1" >&2
        exit 2
        ;;
esac
case "$pristine" in
    auto|always|never) ;;
    *)
        echo "zephyr-fixture-leaves: invalid --pristine=$pristine; expected auto, always, or never" >&2
        exit 2
        ;;
esac

nros_root="$(cd "$nros_root" && pwd)"
# shellcheck source=scripts/build/fixture-matrix.sh
source "$nros_root/scripts/build/fixture-matrix.sh"
# shellcheck source=scripts/build/cargo.sh
source "$nros_root/scripts/build/cargo.sh"
# shellcheck source=scripts/lib/fixture-filter.sh
source "$nros_root/scripts/lib/fixture-filter.sh"

if [ -z "$build_root" ]; then
    # issue 1596 — this checkout's build root, the one derivation. This used to
    # be a FOURTH workspace ladder that put build dirs inside whichever
    # workspace it found, i.e. the shared one.
    build_root="$("$nros_root/scripts/lib/zephyr-workspace.sh" --version "$zephyr_version" \
        --root "$nros_root" build-root)"
fi
if [ -z "$codegen_tool" ]; then
    codegen_tool="$(nros_cargo_codegen_c_bin 2>/dev/null || true)"
    if [ -z "$codegen_tool" ]; then
        codegen_tool="$nros_root/build/host-codegen/nros-codegen"
    fi
fi
if [ -z "$toolchain_cache_dir" ]; then
    toolchain_cache_dir="$nros_root/build/zephyr-cache/ToolchainCapabilityDatabase"
fi
if [ -z "$make_bin" ]; then
    # `nros` is NOT on PATH in every lane that emits records, and this mode is a
    # pure emitter that never runs make -- it only names it in the signature.
    # `gate.yml` builds the CLI only on pull_request/merge_group/schedule/
    # dispatch, so on a `push` there is no `nros`, and an unguarded call exits
    # 127 under `set -e` and takes the whole gate with it. That is what
    # `check-fixtures-manifest` and `check-kconfig-overridden-values` did on
    # EVERY push to main, from 2026-08-31 (321642a20, which introduced this
    # resolution) until 2026-09-05 -- a uniformly red lane, which is the one
    # state that cannot report a regression.
    #
    # The guarded shape is not new: `check-tier-preconditions.sh` resolves the
    # same tool the same way and already carries the `command -v` test. This is
    # its unguarded sibling.
    _sdk_make=""
    # Issue 1880 — the ONE CLI ladder (`nros_cli_bin`, sourced above), not
    # PATH: in a linked worktree PATH names the parent checkout's binary.
    # shellcheck source=scripts/build/jobserver-pool.sh
    source "$(dirname "${BASH_SOURCE[0]}")/jobserver-pool.sh"
    make_bin="$(nros_configure_make)" || make_bin=""
fi

log_dir="$nros_root/build/zephyr-fixtures"
build_root="$(realpath -m "$build_root")"
codegen_tool="$(realpath -m "$codegen_tool")"
toolchain_cache_dir="$(realpath -m "$toolchain_cache_dir")"
if [ -n "$make_bin" ]; then
    make_bin="$(realpath -m "$make_bin")"
fi

# Cyclone leaves whose configure would have no host idlc — reported at the end
# (issue 1777), never dropped silently.
#
# Issue 2187 — on BOTH lines. 4.4 used to keep `zenoh` alone here, "pending
# cyclonedds-on-4.4" (180.A, 2026-05-26); phase-180 then proved Cyclone on 4.4
# and the gate stayed, so every 4.4 run DROPPED the Cyclone rows without a
# word while the test resolver still counted them in-lane: 23 MISSING reds.
fixture_rmws=(zenoh xrce)
idlc_missing_ids=()
# issue 1777 — the ONE host-idlc probe, in the Cyclone configure's own
# search order. This used to be a private spelling that enumerated
# `<store>/cyclonedds/*/bin` (a sibling checkout's pin could answer — issue
# 1546) and ignored IDLC_EXECUTABLE, which the configure reads first.
# shellcheck source=scripts/lib/host-idlc.sh
source "$nros_root/scripts/lib/host-idlc.sh"
if nros_host_idlc "$nros_root" >/dev/null; then
    fixture_rmws+=(cyclonedds)
fi

escape_field() {
    local value="$1"
    value="${value//$'\t'/\\t}"
    value="${value//$'\n'/\\n}"
    printf '%s' "$value"
}

emit_record() {
    local kind="$1"
    local id="$2"
    local target="$3"
    local board="$4"
    local lang="$5"
    local lang_tag="$6"
    local role="$7"
    local rmw="$8"
    local src="$9"
    local src_dir="${10}"
    local build_name="${11}"
    local build_dir="${12}"
    local log="${13}"
    local xrce_agent_port="${14}"
    local zenoh_locator="${15}"
    local dds_domain="${16}"
    local conf_files="${17}"
    local extra_cmake_defs="${18}"
    local sig="${19}"
    local sig_file="${20}"
    local best_effort="${21}"
    local eff_pristine="${22}"
    # phase-383 W9.b — the retarget pair. EMPTY on an unmigrated leaf, which is
    # how the runner tells `west build` from `nros build <bringup>:<image>`.
    local ws_dir="${23:-}"
    local nros_image="${24:-}"

    local fields=(
        "$kind" "$id" "$target" "$board" "$lang" "$lang_tag" "$role" "$rmw"
        "$src" "$src_dir" "$build_name" "$build_dir" "$log" "$xrce_agent_port"
        "$zenoh_locator" "$dds_domain" "$conf_files" "$extra_cmake_defs"
        "$sig" "$sig_file" "$best_effort" "$eff_pristine" "$ws_dir" "$nros_image"
    )
    local i
    for i in "${!fields[@]}"; do
        if [ "$i" -gt 0 ]; then
            printf '\t'
        fi
        escape_field "${fields[$i]}"
    done
    printf '\n'
}

# Issue 2251 — the allocator's isolation values come from `nros_tests::alloc`,
# printed by the `cell-isolation` bin, never recomputed here. This script used
# to carry the formulas a second time (`2400 + lang_offset + variant_offset`,
# `22 + variant_idx * 3 + lang_idx`, and issue 2221's `+ 9`), and nothing
# compared the two: a formula edit in Rust would have left every image baking
# the old numbers while the injectivity gate went on proving the new ones.
#
# What stays here is VOCABULARY, not arithmetic: which matrix workload a west
# role is an image of. A role this does not name has no allocator cell.
# The west leaves that open NO session, so no router, Agent or domain
# isolates them and they state none: an image of no allocator cell that is
# still a complete fixture. Named, not inferred: a new leaf that forgot its
# isolation values must still fail.
#   logging-smoke                 nros-log severities to the console
#   log-sink-small-stack(-legacy) a small-stack thread logs (issue 2738)
#   log-dead-holder               a thread dies holding the log dispatcher (2738)
#   log-stress                    many threads and an interrupt log at once (2762)
#   stack-overflow-sentinel/-mpu  a thread overflows its stack on purpose (#6484;
#                                 -sentinel-deferred under deferred logging, GitHub #6829)
#   board-import                  the FVP board-import smoke prints and exits (#6499)
nros_leaf_opens_no_session() {
    case "$1" in
        logging-smoke | log-sink-small-stack | log-sink-small-stack-legacy | log-dead-holder | log-stress | stack-overflow-sentinel | stack-overflow-sentinel-deferred | stack-overflow-mpu | board-import) return 0 ;;
        *) return 1 ;;
    esac
}

workload_for_role() {
    case "$1" in
        talker|listener) printf '%s\n' Pubsub ;;
        service-server|service-client) printf '%s\n' Service ;;
        action-server|action-client) printf '%s\n' Action ;;
        idle-wake) printf '%s\n' IdleWake ;;
        *) return 1 ;;
    esac
}

# Phase-535 W2 (RFC-0122 D7) — a workspace west row (role `entry`) is the
# image of a pair cell when it is an image of a behaviour bringup. The bringup
# names the workload and the image id must carry one of its two role tokens:
# the vocabulary of `nros_tests::fixtures::workspace_image` (`bringup_of`,
# `PairRole::token`), whose unit tests hold every pair cell to it. Argument:
# the row's qualified `<bringup>:<image>`. Any other workspace row (a
# `demo_bringup` entry, a feature image) has no allocator cell and returns 1;
# a pair bringup image with no role token is a misspelt id and exits.
workload_for_image() {
    local bringup="${1%%:*}" image="${1#*:}" workload roles
    case "$bringup" in
        pubsub_bringup) workload=Pubsub roles="talker listener" ;;
        service_bringup) workload=Service roles="service_server service_client" ;;
        action_bringup) workload=Action roles="action_server action_client" ;;
        *) return 1 ;;
    esac
    local r
    for r in $roles; do
        case "_${image}_" in
            *"_${r}_"*) printf '%s\n' "$workload"; return 0 ;;
        esac
    done
    echo "zephyr-fixture-leaves: image $1 is in $bringup but names neither of its roles ($roles)" >&2
    exit 2
}

# Key: `<platform token>,<lang>,<rmw>,<Workload>` — the row's coordinate (the
# manifest's own `row_coord`) plus the workload. Value: `<router> <agent> <domain>`,
# `-` where the cell's RMW dials no such thing.
declare -A isolation=()
if [ -n "$isolation_table" ]; then
    if [ ! -s "$isolation_table" ]; then
        echo "zephyr-fixture-leaves: --isolation-table $isolation_table is missing or empty" >&2
        exit 2
    fi
    while IFS=$'\t' read -r iso_tok iso_lang iso_rmw iso_wl iso_router iso_agent iso_domain; do
        [ -n "$iso_tok" ] || continue
        isolation["$iso_tok,$iso_lang,$iso_rmw,$iso_wl"]="$iso_router $iso_agent $iso_domain"
    done < "$isolation_table"
fi

# phase-350 W1 — the leaf table is `examples/fixtures.toml`, read through
# `fixtures-manifest.py west-leaves`.
#
# This used to be a nested `lang × rmw × role` loop over `nros_fixture_langs` /
# `nros_fixture_roles` / `fixture_rmws`, plus a separate block for the mps2
# witness leaves and another for logging-smoke. That was a SECOND spelling of a
# matrix the manifest is supposed to own (issue 0535): the leaves had no
# `row_coord()`, so no lane could select a coordinate inside the zephyr module
# and the run side had to treat every artifact as unattributable.
#
# What stayed here, deliberately: the ISOLATION FORMULA. A role leaf's zenoh
# port / xrce port / cyclone domain is `alloc::port_of(...)` arithmetic over
# (lang, role), mirrored in `nros_tests::alloc` — exporting the computed value
# from the manifest would make the manifest a second spelling of the ALLOCATOR,
# trading one duplication for another. So the row carries identity and this
# script keeps the formula, except where the row authored a literal the formula
# cannot produce (the mps2 witness leaves sit on a different board's slots at
# the SLIRP host address, and logging-smoke has none at all).
# phase-350 W1.b — `NROS_FIXTURE_COORDS` narrows this lane to one CI lane's
# coordinates, the same env var and the same `--coords-from` filter every other
# fixture builder already goes through (`fixtures-build.sh`,
# `workspace-fixtures-build.sh`). Read from the env for the same reason they do:
# the callers are `just` recipes with their own positional args.
#
# Before the rows existed this lane had no coordinate to filter ON, so it could
# only be taken or left wholesale — which is why `lane=tier2`, needing two
# zephyr coordinates, built all 70 leaves and serial-added ~40 min to every
# sweep (issue 0509). Measured after: tier2 selects 7 of 70, nightly 38 of 70.
#
# An empty-or-absent file is FATAL, not a silent fallthrough: falling through
# would build everything while the log says "lane", which is the failure mode
# issue 0482 is about.
coords_args=()
if [ -n "${NROS_FIXTURE_COORDS:-}" ]; then
    if [ ! -s "${NROS_FIXTURE_COORDS}" ]; then
        echo "zephyr-fixture-leaves: NROS_FIXTURE_COORDS=${NROS_FIXTURE_COORDS} is empty or absent" >&2
        echo "                       (a silent fallthrough would emit every leaf and look like a lane)" >&2
        exit 2
    fi
    coords_args=(--coords-from "$NROS_FIXTURE_COORDS")
fi

# phase-484 W5b — each row's transient knob values (`west_overrides`), passed
# as `-DNROS_OVERRIDE_<ID>=<v>`: a knob is prompt-less in a project with a
# `system.toml`, so a conf line or `-DCONFIG_<knob>` is a configure error there.
#
# Issue 2363 -- read into a variable FIRST, so a failing listing stops the
# emitter. Through a process substitution its status was discarded, and a
# `west-overrides` that crashed (an `UnboundLocalError` from 2865cc77c5) passed
# no override at all while every row still built.
declare -A row_overrides=()
if ! ov_list="$(python3 "$nros_root/scripts/build/fixtures-manifest.py" west-overrides)"; then
    echo "zephyr-fixture-leaves: \`fixtures-manifest.py west-overrides\` failed; no row's" >&2
    echo "                       west_overrides could be read (issue 2363)" >&2
    exit 2
fi
while IFS=$'\x1f' read -r ov_id ov_kv; do
    [ -n "$ov_id" ] || continue
    row_overrides["$ov_id"]="${row_overrides[$ov_id]:-} -DNROS_OVERRIDE_${ov_kv}"
done <<<"$ov_list"

# Issue 2835 — `NROS_FIXTURE_ID=<row id>` narrows to that row's ONE leaf. A
# record carries the leaf id (`west_id`), so the row id is resolved once,
# through the manifest. An id with no west leaf selects none (exit 3 below),
# which the lane treats as "only the compile-check half can match it".
want_leaf=""
if [ -n "$fixture_id" ]; then
    want_leaf="$(python3 "$nros_root/scripts/build/fixtures-manifest.py" west-leaf-id --id "$fixture_id")" || want_leaf=""
fi

selected=0
# `row_coord` (the manifest's `row_coord()`, `platform,lang,rmw`) is the
# leaf's coordinate. The narrowing already happened in `--coords-from` above;
# here it keys the allocator lookup (issue 2251). It is also the LAST field, and
# `read` puts the remainder in the last variable, so an unnamed column would
# silently corrupt the one before it.
# The record layout is `scripts/lib/west_leaf_fields.py`; this `read` names
# the same columns in the same order, and is checked against it here, before
# the first record, so a column added there cannot shift these silently.
west_leaf_vars="board lang lang_tag rmw role src build_name id row_zenoh_locator row_xrce_port row_cyclone_domain row_conf_files row_west_image row_ws_dir row_nros_image row_coord row_build_only"
west_leaf_layout="$(python3 "$nros_root/scripts/build/fixtures-manifest.py" west-leaf-fields)" || {
    echo "zephyr-fixture-leaves.sh: \`fixtures-manifest.py west-leaf-fields\` failed" >&2
    exit 2
}
if [ "$(wc -w <<<"$west_leaf_vars")" != "$(wc -l <<<"$west_leaf_layout")" ]; then
    echo "zephyr-fixture-leaves.sh: this script reads $(wc -w <<<"$west_leaf_vars") west-leaves columns, scripts/lib/west_leaf_fields.py defines $(wc -l <<<"$west_leaf_layout")" >&2
    exit 2
fi
# shellcheck disable=SC2086 # word-split on purpose: one variable name a word
while IFS=$'\x1f' read -r $west_leaf_vars; do
    [ -n "$board" ] || continue

    # Host gating, unchanged: cyclonedds leaves need an idlc. The manifest lists
    # them unconditionally (a row is an identity, not a host capability), so the
    # skip moves here — which is also what lets `check-zephyr-fixture-rows.py`
    # compare the two sides per-RMW instead of demanding raw set equality.
    #
    # issue 1777 — and a dropped leaf the run SELECTED is no longer silent: its
    # id is collected AFTER the filter below and reported as a
    # `NROS_ZEPHYR_IDLC_MISSING:` line on stderr, which `just/zephyr-ci.just`
    # turns into the lane's verdict (a failure when the lane was named or
    # coordinate-scoped — issue 1758). The emitter itself stays exit 0: the
    # gates that run it read-only on an idlc-less host must keep working.
    idlc_drop=0
    if [ "$rmw" = "cyclonedds" ] && ! grep -qx cyclonedds <<<"$(printf '%s\n' "${fixture_rmws[@]}")"; then
        idlc_drop=1
    fi

    # issue 0549 — logging-smoke is an ORDINARY leaf now. It used to be gated
    # behind `--include-logging-smoke`, a flag no build lane ever passed, so the
    # leaf was emitted for inventory and never produced while a separate
    # `just zephyr build-logging-smoke` recipe built the image the test reads.
    # One builder, one dir, built with the lane.
    if [ "$role" = "entry" ] && [ "$include_workspace_entry" != "1" ]; then
        continue
    fi

    build_dir="$build_root/$build_name"
    # `src` is repo-relative in the manifest; the example leaves all sit under
    # `examples/`, and logging-smoke does not.
    case "$src" in
        examples/*) src_rel="${src#examples/}"; src_dir="$nros_root/$src" ;;
        *) src_rel="$src"; src_dir="$nros_root/$src" ;;
    esac
    # phase-383 W9.b — `nros build` is addressed from the WORKSPACE, which is
    # not `src_dir` (that is the application). Repo-relative in the record, so
    # absolute here, like every other path this script hands the runner.
    ws_dir=""
    [ -z "$row_ws_dir" ] || ws_dir="$nros_root/$row_ws_dir"
    best_effort=0
    xrce_agent_port=""
    zenoh_locator=""
    dds_domain=""
    extra_cmake_defs="-D_NANO_ROS_CODEGEN_TOOL=$codegen_tool -DZEPHYR_TOOLCHAIN_CAPABILITY_CACHE_DIR=$toolchain_cache_dir -DMAKE=$make_bin -DUSE_CCACHE=0"


    # Conf overlays: the row carries the RELATIVE list, this script appends the
    # absolute board/NSOS tail (a host path, not a fact about the fixture).
    conf_files=""
    if [ -n "$row_conf_files" ]; then
        # issue 0260 — the default used to be the native_sim NSOS overlay, i.e.
        # "any board that is not mps2 is native_sim". That held while those were
        # the only two zephyr boards, and it silently applied
        # CONFIG_NET_SOCKETS_OFFLOAD to the first board that was neither: the
        # a53 SMP fixture then took a Data Abort in
        # `socket_offload_getaddrinfo` with a NULL vtable, 12 ms in, because
        # nothing registers an offload provider on a real board.
        #
        # A real board gets NO host-simulator overlay. Listing native_sim
        # explicitly means the next new board gets nothing rather than something
        # wrong — a default that assumes is how this cost an afternoon.
        case "$board" in
            mps2/an385) conf_tail="$nros_root/packages/boards/nros-board-mps2-an385-zephyr/prj.conf" ;;
            # Issue 2157 -- native_sim's NSOS is the board package's
            # `nros-nsos` snippet, which the module hook adds for every
            # `system.toml` image on every road; no tail to append.
            *) conf_tail="" ;;
        esac
        # Issue 2078 -- a row that LISTS the board tail places it itself, so a
        # delta that must merge after it (`mps2-an385-serial.conf`, which turns
        # the tail's networking off) can follow it. Appending it again would
        # merge it last and switch the stack back on.
        if [ -n "$conf_tail" ] && [[ ";$row_conf_files;" == *"/${conf_tail#"$nros_root"/};"* ]]; then
            conf_files="$row_conf_files"
        elif [ -n "$conf_tail" ]; then
            conf_files="$row_conf_files;$conf_tail"
        else
            conf_files="$row_conf_files"
        fi
    fi

    # Issue 2251 — this leaf's allocator cell, when it is the image of one.
    iso_key=""
    iso_entry=""
    if iso_wl="$(workload_for_role "$role")"; then
        iso_key="$row_coord,$iso_wl"
        iso_entry="${isolation[$iso_key]:-}"
    elif [ "$role" = "entry" ] && [ -n "$row_nros_image" ]; then
        # `workload_for_image` exits on a misspelt pair image; in a `$(...)`
        # that is only the subshell, so the status is checked, not assumed.
        iso_rc=0
        iso_wl="$(workload_for_image "$row_nros_image")" || iso_rc=$?
        if [ "$iso_rc" = 0 ]; then
            iso_key="$row_coord,$iso_wl"
            iso_entry="${isolation[$iso_key]:-}"
        elif [ "$iso_rc" != 1 ]; then
            exit 2
        fi
    fi

    if [ "$row_build_only" = "1" ]; then
        # A build-only leaf (a derived board example) takes NO isolation
        # values: it bakes the image's own default, which is what a user who
        # copies the example builds. No test may run it -- the run side refuses
        # one (`nros_tests::fixtures::lane`) -- so its default router can never
        # be dialled by a runtime cell.
        :
    elif [ -n "$row_zenoh_locator$row_xrce_port$row_cyclone_domain" ]; then
        # The row authored its isolation values (the mps2 leaves: their SLIRP
        # host is 10.0.2.2, and several are not the image of any cell). When
        # the row IS a cell's image, every value it states must be the
        # allocator's — the test starts its router/Agent and joins its domain
        # from the allocator, so a row that disagrees builds an image no test
        # can reach.
        zenoh_locator="$row_zenoh_locator"
        xrce_agent_port="$row_xrce_port"
        dds_domain="$row_cyclone_domain"
        if [ -n "$iso_entry" ]; then
            read -r iso_router iso_agent iso_domain <<< "$iso_entry"
            iso_bad=""
            case "$row_zenoh_locator" in
                tcp/*:*) [ "${row_zenoh_locator##*:}" = "$iso_router" ] ||
                    iso_bad="$iso_bad west_zenoh_locator=$row_zenoh_locator (router port $iso_router);" ;;
            esac
            if [ -n "$row_xrce_port" ] && [ "$row_xrce_port" != "$iso_agent" ]; then
                iso_bad="$iso_bad west_xrce_agent_port=$row_xrce_port (agent port $iso_agent);"
            fi
            if [ -n "$row_cyclone_domain" ] && [ "$row_cyclone_domain" != "$iso_domain" ]; then
                iso_bad="$iso_bad west_cyclone_domain=$row_cyclone_domain (domain $iso_domain);"
            fi
            if [ -n "$iso_bad" ]; then
                echo "zephyr-fixture-leaves: row $id is the image of allocator cell $iso_key, and states values the allocator does not give it:$iso_bad fix the row in examples/fixtures.toml (issue 2251)" >&2
                exit 2
            fi
        fi
    elif ! nros_leaf_opens_no_session "$role"; then
        # The six role leaves take the allocator's values whole.
        if [ -z "$iso_key" ]; then
            echo "zephyr-fixture-leaves: row $id: role '$role' is the image of no allocator cell, and the row states no isolation values" >&2
            exit 2
        fi
        if [ -z "$isolation_table" ]; then
            # Read-only emit (the inventory gates): no values, and a record
            # that says so rather than one that looks buildable.
            iso_router=UNRESOLVED
            iso_agent=UNRESOLVED
            iso_domain=UNRESOLVED
        elif [ -n "$iso_entry" ]; then
            read -r iso_router iso_agent iso_domain <<< "$iso_entry"
        else
            echo "zephyr-fixture-leaves: row $id: no baked allocator cell $iso_key in $isolation_table — add the cell to matrix::CELLS, or give the row its values" >&2
            exit 2
        fi
        # Issue 2221 — XRCE bakes a domain too: its Agent joins the domain the
        # CLIENT names, so the Agent port isolates only the client<->Agent hop.
        case "$rmw" in
            xrce)
                xrce_agent_port="$iso_agent"
                dds_domain="$iso_domain"
                ;;
            zenoh) zenoh_locator="tcp/127.0.0.1:$iso_router" ;;
            cyclonedds) dds_domain="$iso_domain" ;;
        esac
    fi

    # phase-581 W9 -- the agent port is a registry knob: prompt-less in a
    # system.toml image, whose one command-line channel is the override; a
    # guest (no system.toml) keeps the prompt and takes the Kconfig symbol.
    if [ -n "$xrce_agent_port" ]; then
        if [ -n "$row_nros_image" ] || [ -n "$row_west_image" ] || [ -f "$src_dir/system.toml" ]; then
            extra_cmake_defs="$extra_cmake_defs -DNROS_OVERRIDE_XRCE_AGENT_PORT=$xrce_agent_port"
        else
            extra_cmake_defs="$extra_cmake_defs -DCONFIG_NROS_XRCE_AGENT_PORT=$xrce_agent_port"
        fi
    fi
    # The define that carries the locator, spelled ONCE: the build gets it and
    # the signature below records it. A rename of the Kconfig symbol (phase-581
    # W6 moved CONFIG_NROS_ZENOH_LOCATOR here) must send every leaf that carries
    # it back through west. Recording only the VALUE left the signature
    # unchanged, the ninja path re-configured from a cache holding only the old
    # spelling, that retired entry was dropped, and the image baked Kconfig's
    # default 7447 instead of the cell's router.
    zenoh_locator_def=""
    [ -z "$zenoh_locator" ] || zenoh_locator_def="-DCONFIG_NROS_LOCATOR=\"$zenoh_locator\""
    [ -z "$zenoh_locator_def" ] || extra_cmake_defs="$extra_cmake_defs $zenoh_locator_def"
    [ -z "$dds_domain" ] || extra_cmake_defs="$extra_cmake_defs -DCONFIG_NROS_DOMAIN_ID=$dds_domain"
    [ -z "$conf_files" ] || extra_cmake_defs="$extra_cmake_defs -DCONF_FILE=$conf_files"
    # phase-481 W3 — a single-package leaf builds ONE of its `system.toml`
    # images (one per RMW). The row selects it; the image's `rmw`, API, agent
    # endpoint and `env` knobs reach Kconfig through the nano-ros module's
    # rendering, and its `conf` fragment is already in `$conf_files` above (the
    # manifest appended it, in the order the old per-RMW CONF_FILE had).
    [ -z "$row_west_image" ] || extra_cmake_defs="$extra_cmake_defs -DNROS_IMAGE=$row_west_image"
    row_override_defs="${row_overrides[$id]:-}"
    extra_cmake_defs="$extra_cmake_defs$row_override_defs"

    sccache_launcher=0
    # issue 3133 — the justfile's one answer (pinned store copy, else a host
    # install, never a store copy off the pin), not a PATH lookup of its own:
    # a stranded copy on PATH would get the launcher RUSTC_WRAPPER refused.
    # Outside just, the same helper answers.
    # Resolved once per run, at the first leaf: the answer cannot change
    # between leaves, and asking it was a subshell sourcing sdk-pin.sh for
    # each of ~140 leaves.
    if [ -z "${_sccache_resolved:-}" ]; then
        _sccache_real="${NROS_SCCACHE_REAL-$(. "$script_dir/../lib/sdk-pin.sh" && nros_sdk_tool_bin_or_path sccache 2>/dev/null)}"
        _sccache_resolved=1
    fi
    if [ "$sccache_disable" = "0" ] && [ -n "$_sccache_real" ]; then
        sccache_launcher=1
        # issue 2284 — the launcher drops the jobserver, so a server this compile
        # starts never joins (and drains) the fixture make's token pool.
        extra_cmake_defs="$extra_cmake_defs -DCMAKE_C_COMPILER_LAUNCHER=$script_dir/../bin/sccache-no-jobserver -DCMAKE_CXX_COMPILER_LAUNCHER=$script_dir/../bin/sccache-no-jobserver"
    else
        # No sccache: say so to cmake, never stay silent. A `-D` launcher is
        # CACHED, so a build dir an earlier run configured with sccache keeps
        # it when this run passes nothing, and every compile then fails with
        # rc 127 once that sccache is gone (main's run-matrix, 2026-12-07:
        # the pin moved to a version the runner had not provisioned, and every
        # incremental Zephyr leaf died on `env: 'sccache': No such file`).
        extra_cmake_defs="$extra_cmake_defs -DCMAKE_C_COMPILER_LAUNCHER= -DCMAKE_CXX_COMPILER_LAUNCHER="
    fi

    target="fixture/$id"
    # issue 1325 — per FIELD, repo-relative; never one joined string.
    if [ -n "$fixture_filter" ] &&
        ! nros_fixture_filter_selects "$fixture_filter" "$nros_root" \
            "$board" "$build_name" "$src_rel" "$conf_files" "$id"; then
        continue
    fi
    if [ -n "$fixture_id" ] && [ "$id" != "$want_leaf" ]; then
        continue
    fi
    if [ "$idlc_drop" = "1" ]; then
        idlc_missing_ids+=("$id")
        continue
    fi
    selected=$((selected + 1))
    sig_file="$build_dir/.nros-zephyr-fixture.sig"
    sig="$(printf '%s\n' \
        "board=$board" \
        "src=$src_rel" \
        "xrce_port=$xrce_agent_port" \
        "conf_files=$conf_files" \
        "zenoh_locator=${zenoh_locator_def:-}" \
        "codegen_tool=$codegen_tool" \
        "toolchain_cache_dir=$toolchain_cache_dir" \
        "make=$make_bin" \
        "sccache_launcher=$sccache_launcher")"
    # phase-383 W9.b — the retarget pair joins the signature ONLY when the row
    # is migrated. Appending an always-present (usually empty) line would change
    # the signature of all ~70 leaves at once and re-run west on every one, at
    # roughly 20 minutes each: a schema addition must not be a rebuild event for
    # rows it does not describe.
    if [ -n "$row_nros_image" ]; then
        sig="$(printf '%s\n%s\n%s' "$sig" "ws_dir=$ws_dir" "nros_image=$row_nros_image")"
    fi
    # phase-481 W3 — same rule for the selected leaf image: only rows that name
    # one carry the line, so no other leaf's signature moves.
    if [ -n "$row_west_image" ]; then
        sig="$(printf '%s\n%s' "$sig" "west_image=$row_west_image")"
    fi
    # Issue 2221 -- the baked domain is an input of the image, and it was in
    # no signature: a changed domain left the old image standing, since nothing
    # else here sends a built leaf back through west. Same rule as above, so a
    # leaf that bakes no domain keeps its signature.
    if [ -n "$dds_domain" ]; then
        sig="$(printf '%s\n%s' "$sig" "dds_domain=$dds_domain")"
    fi
    # phase-484 W5b — same rule for the override line.
    if [ -n "$row_override_defs" ]; then
        sig="$(printf '%s\n%s' "$sig" "overrides=$row_override_defs")"
    fi
    emit_record fixture "$id" "$target" "$board" "$lang" "$lang_tag" "$role" "$rmw" \
        "$src_rel" "$src_dir" "$build_name" "$build_dir" "$log_dir/${build_name}.log" \
        "$xrce_agent_port" "$zenoh_locator" "$dds_domain" "$conf_files" \
        "$extra_cmake_defs" "$sig" "$sig_file" "$best_effort" "$pristine" \
        "$ws_dir" "$row_nros_image"
# Issue 2804 — `--line`: a leaf whose board does not state this Zephyr line
# (`[board.zephyr] lines`) is not attempted here; the test lane deselects it.
done < <(python3 "$nros_root/scripts/build/fixtures-manifest.py" west-leaves "${coords_args[@]}" --line "$zephyr_version")
wait $! || { echo "zephyr-fixture-leaves.sh: \`fixtures-manifest.py west-leaves\` failed (issue 2424)" >&2; exit 1; }

# phase-350 W1 — the mps2 witness leaves and the logging-smoke leaf used to sit
# in two more hand-written blocks here. They are manifest rows now, emitted by
# the loop above like every other leaf: `west_build_name` carries the
# `build-cortex-m-*` naming, `west_zenoh_locator` the mps2 allocator slots
# (`alloc::port_of(ZephyrQemuCortexM, ...)` = 10600/10700/10800 at the SLIRP
# host 10.0.2.2, not 127.0.0.1), and `west_role` the logging-smoke role that is
# not a directory name. issue 0549 then retired the `--include-logging-smoke`
# flag with the duplicate builder it existed for: the leaf is ordinary now.

# Phase 225.P.6 — workspace-Entry leaf (Approach A). Constructed directly,
# bypassing the role-to-cell lookup (role="entry" is unknown to it). The
# proven zephyr-fixture-run-one.sh west path builds it unchanged — through
# `nros build demo_bringup:zephyr` since phase-383 W9.b, and since phase-470
# W5.a (issue 1288) over an application `nros build` GENERATES under
# examples/workspaces/rust/build/<coord>/ rather than a hand-written one. The
# Entry is the (zephyr, rust, EntryPubsub) workspace cell: since the
# phase-295 W4 re-bake it bakes the allocator's EntryPubsub slot (port
# 7430 = alloc::port_of(ZephyrNativeSim, Rust, EntryPubsub)) — DISTINCT
# from the single-node rust pubsub talker's 7400, so the two no longer
# share a router. (The e2e test dials an ephemeral router via the
# phase-286 --nros-locator override anyway; the bake is the fallback.)
# phase-350 W1 — the twelve workspace-Entry leaves used to sit here as twelve
# near-identical 48-line blocks (~570 lines). They are `[[workspace_fixture]]`
# rows now — Workspace cells, per `fixture_rows_all_modeled_by_matrix` — and
# the loop above emits them like any other leaf, gated by
# `--include-workspace-entry`. Each block's per-cell rationale moved WITH it,
# onto its row in examples/fixtures.toml, because the manifest is where the
# question "why does this cell exist?" should be answerable.

# issue 1536 — exit 3, not 1: "the filter selected no leaf" is a distinct
# answer from "this script failed". The filter also narrows the
# `[[compile_check_fixture]]` west rows (`west-fixtures.sh`, same exit code), so
# `just zephyr build-fixtures` fails only when NEITHER half matched.
if [ "${#idlc_missing_ids[@]}" -gt 0 ]; then
    echo "NROS_ZEPHYR_IDLC_MISSING: ${#idlc_missing_ids[@]} selected cyclonedds leaf(s) not emitted: ${idlc_missing_ids[*]}" >&2
fi
if [ "$selected" -eq 0 ] && [ "${#idlc_missing_ids[@]}" -eq 0 ]; then
    echo "zephyr-fixture-leaves: no records matched: $(NROS_ZEPHYR_FIXTURE_FILTER="$fixture_filter" NROS_FIXTURE_ID="$fixture_id" nros_fixture_narrowing)" >&2
    exit 3
fi
