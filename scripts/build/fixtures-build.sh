#!/usr/bin/env bash
# Build all <platform> [<lang>] fixtures from the SSOT manifest
# (examples/fixtures.toml). Phase 181.
#
# Per-fixture options come from the manifest; per-PLATFORM env is the caller's
# responsibility (already exported):
#   rust  — toolchain/+nightly/SDK dirs; codegen (`nros dev codegen rust`) run by
#           the recipe before this. Manifest record: <dir>\x1f<env>\x1f<cargo-args>.
#   c/cpp — toolchain/SDK cache vars + the codegen tool / idlc paths via
#           $NROS_CMAKE_EXTRA_DEFS (appended to every cmake configure; C/C++
#           message codegen runs inside cmake). Record:
#           <dir>\x1f<build-subdir>\x1f<cmake -D defs>\x1f<target>.
#
# Usage (from repo root):
#   scripts/build/fixtures-build.sh <platform> [<lang>] [<rmw>] [--id <id>]
#     lang default: rust. rmw (optional) restricts to one RMW — recipes use it
#     to gate optional backends (e.g. cyclonedds only when set up). --id
#     restricts to one manifest row with a stable id.
#
# Honors NROS_JOBSERVER=1 (serial; tools inherit fifo tokens) and otherwise
# runs manifest rows through a temporary makefile. No GNU parallel dependency.
#
# Honors NROS_FIXTURE_COORDS (issue 0393): a `lane-coords` file restricting the
# build to one CI lane's `platform,lang,rmw` coordinates. Unset = build every
# matching row.
set -euo pipefail

# Issue 2608 -- a fixture is evidence its image was built as declared, so a
# failed metadata probe (a component left on default sizes) is a red here,
# whatever the caller set.
export NROS_PROBE_FAILURE=refuse

usage="usage: fixtures-build.sh <platform> [lang] [rmw] [--id <id>] [--core-only]"
if [ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ]; then
    echo "$usage"
    exit 0
fi
platform="${1:?$usage}"
shift

lang="rust"
rmw=""
fixture_id=""
core_only=""

if [ $# -gt 0 ] && [ "$1" != "--id" ] && [[ "$1" != --id=* ]]; then
    lang="$1"
    shift
fi

while [ $# -gt 0 ]; do
    case "$1" in
        --id)
            [ $# -ge 2 ] || {
                echo "$usage" >&2
                exit 2
            }
            fixture_id="$2"
            shift 2
            ;;
        --id=*)
            fixture_id="${1#--id=}"
            shift
            ;;
        --core-only)
            # Issue 0029 — restrict to default-config rows (no isolated
            # target_dir); skips the RMW/feature variant rebuilds that
            # duplicate the dep graph + overrun the host-integration disk.
            core_only="1"
            shift
            ;;
        --*)
            echo "fixtures-build.sh: unknown option: $1" >&2
            echo "$usage" >&2
            exit 2
            ;;
        *)
            if [ -z "$rmw" ]; then
                rmw="$1"
                shift
            else
                echo "fixtures-build.sh: unexpected argument: $1" >&2
                echo "$usage" >&2
                exit 2
            fi
            ;;
    esac
done

# Issue 0406 — reject a typo'd platform before sweeping zero rows successfully.
# shellcheck source=scripts/build/fixture-id-guard.sh
source scripts/build/fixture-id-guard.sh
# Issue 1671 — every row goes through `nros_fixture_row`, so a lane that sets
# NROS_FIXTURE_FAILED_ROWS builds the rest past a failed one. Exported because
# `run_with_make` runs rows in fresh make-leaf bashes.
# shellcheck source=scripts/build/fixture-row-ledger.sh
source scripts/build/fixture-row-ledger.sh
export -f nros_fixture_row

# issue 0522 — a BUILD LANE does not want the metadata probe's cmake cache.
# Measured on `examples/workspaces/c` (sidecars deleted before each run): the
# cache buys ~17 s per re-probe (6.0 s warm vs 23.2 s cold) and costs 4.8 GiB
# per workspace — 50.26 GiB across the 14 of them — and it is only consulted
# when a sidecar is MISSING, which no lane causes. Good deal for a developer
# iterating on a component's metadata, bad one here.
#
# The CLI keeps the tree by default and discards it only on FULL SUCCESS, so a
# failing probe still leaves its evidence behind for whoever reads the log.
export NROS_METADATA_PROBE_CACHE="${NROS_METADATA_PROBE_CACHE:-0}"

nros_fixture_require_known_platform "$platform"

# shellcheck source=/dev/null
source scripts/build/cargo.sh

# Issue 0393 — `NROS_FIXTURE_COORDS` narrows the build to one CI lane's
# coordinates, the SAME file `check-fixtures-stale.sh` gates on and
# `fixtures-manifest.py --coords-from` already knew how to filter by. Read from
# the env rather than an argument because every per-platform `build-fixtures`
# recipe calls this script with its own positional args; an env var is one edit
# here instead of ten in just/*.just, and it matches how the gate consumes it.
# Unset (the default) = no filtering, i.e. pre-0393 behavior.
coords_args=()
if [ -n "${NROS_FIXTURE_COORDS:-}" ]; then
    if [ ! -s "${NROS_FIXTURE_COORDS}" ]; then
        echo "fixtures-build.sh: NROS_FIXTURE_COORDS=${NROS_FIXTURE_COORDS} is empty or absent" >&2
        echo "                   (a silent fallthrough would build everything and look like a lane)" >&2
        exit 2
    fi
    coords_args=(--coords-from "$NROS_FIXTURE_COORDS")
fi


# The LANE is chosen by each row's BUILDER — the fact the manifest declares
# (`row_builder()` in fixtures-manifest.py) — and `lang` only NARROWS which rows
# are asked for. Both lanes run for whatever language the caller named.
#
# This used to be `case "$lang" in c | cpp) ;; *) --builder cargo ;; esac`,
# i.e. "C and C++ build with cmake, everything else with cargo", and it was
# wrong in BOTH directions:
#
#   * phase-344 W2 follow-up — the rv-virt-threadx `rust/*` rows are rust leaves
#     driven through cmake (just/threadx-riscv64.just). Routed to the cargo lane
#     they made the driver export their cmake-only `build_subdir` as a shell
#     variable name: `export: 'build-cyclonedds': not a valid identifier`. The
#     fix then was `--builder cargo` for the non-C languages, which repaired
#     that direction and kept the proxy for the other.
#   * issue 1512 — `examples/mps2-an385-baremetal/c/talker` was a C leaf whose
#     link root was CARGO (until phase-553 W5), because on a board with no RTOS the startup, clock and
#     network bring-up are Rust (the leaf's README has the table). Under the
#     proxy a `lang = "c"` row with `builder = "cargo"` went to the CMAKE lane,
#     whose record reader takes `dir`/`build_subdir`/defs/target out of a cargo
#     record (`dir`/env/args) — so the first such row could not get one without
#     either lying about its builder or being built wrong.
#
# W2 made the MANIFEST predicate builder-aware and this caller kept the proxy —
# the same mistake one level down, which is why it only ever surfaced in a lane
# build and never in a gate. `check-fixtures-stale.sh` partitions its probe the
# same way, so a row is built and probed under one predicate.
manifest() {
    local builder="$1"
    python3 scripts/build/fixtures-manifest.py list \
        --platform "$platform" --lang "$lang" ${rmw:+--rmw "$rmw"} \
        --builder "$builder" \
        ${fixture_id:+--id "$fixture_id"} ${core_only:+--core-only} \
        "${coords_args[@]}"
}

# issue 0439 — the SAME query with the lane filter removed. Used only to tell
# "this id does not exist" from "this id exists but is not in this lane", which
# the narrowed query cannot distinguish and which #0406's guard would otherwise
# report as the caller's mistake. Deliberately a sibling of `manifest()` rather
# than a parameter on it. It names no builder: with none, the manifest returns
# every cargo AND cmake row (west rows are opt-in), which is exactly the union
# the two lanes below build.
manifest_unnarrowed() {
    python3 scripts/build/fixtures-manifest.py list \
        --platform "$platform" --lang "$lang" ${rmw:+--rmw "$rmw"} \
        ${fixture_id:+--id "$fixture_id"} ${core_only:+--core-only}
}

# Issue 1671 — what a failed row is called in the ledger: the platform, the
# language and the row's first manifest field (its directory).
nros_fixture_row_label() {
    printf 'fixtures-build %s %s%s: %s' "$platform" "$lang" "${rmw:+ $rmw}" "${1%%$'\x1f'*}"
}
# Exported with the wrapper: the export-f closure gate holds every helper a
# make leaf could reach to the export list.
export -f nros_fixture_row_label

run_with_make() {
    local fn="$1"
    local work_root makefile target quoted make_quoted line idx jobs make_bin
    work_root="${NROS_BUILD_LOG_DIR:-build}/fixtures-build-make"
    mkdir -p "$work_root"
    makefile="$work_root/${platform}-${lang}-${fixture_lane}${rmw:+-$rmw}-${fixture_id:-all}-$$-$RANDOM.mk"

    {
        printf '# Generated by scripts/build/fixtures-build.sh\n'
        printf 'SHELL := /bin/bash\n'
        printf '.SHELLFLAGS := -eu -o pipefail -c\n'
        printf '.DELETE_ON_ERROR:\n'
        printf '.PHONY: all'
        idx=0
        for line in "${fixture_records[@]}"; do
            printf ' fixture-%04d' "$idx"
            idx=$((idx + 1))
        done
        printf '\n\nall:'
        idx=0
        for line in "${fixture_records[@]}"; do
            printf ' fixture-%04d' "$idx"
            idx=$((idx + 1))
        done
        printf '\n\n'

        idx=0
        for line in "${fixture_records[@]}"; do
            printf -v target 'fixture-%04d' "$idx"
            printf -v quoted '%q' "$line"
            make_quoted="${quoted//\$/\$\$}"
            printf -v label_quoted '%q' "$(nros_fixture_row_label "$line")"
            label_quoted="${label_quoted//\$/\$\$}"
            printf '%s:\n' "$target"
            printf '\t+@nros_fixture_row %s %s %s\n\n' "$label_quoted" "$fn" "$make_quoted"
            idx=$((idx + 1))
        done
    } >"$makefile"

    jobs="$(nros_cargo_frontend_jobs)"
    local -a make_jobs_args=("-j$jobs")
    make_bin="make"
    # shellcheck source=scripts/build/jobserver-pool.sh
    source scripts/build/jobserver-pool.sh
    if _pinned_make="$(nros_pinned_make)"; then
        make_bin="$_pinned_make"
        # issue 2119 — the rows find their make by NAME: a cargo row whose
        # build script configures cmake "Unix Makefiles" (`cyclonedds-sys`)
        # caches PATH's `gmake` and joins THIS make's fifo jobserver, which the
        # system make 4.3 cannot parse. Pool and children share one make.
        export PATH="$(nros_pinned_tool_path_prefix "$make_bin"):$PATH"
        # phase-535 W3 — a stage running beside another under one outer pool
        # joins it rather than opening a second scheduler; an explicit `-j`
        # would reset the jobserver and give this make a pool of its own.
        if nros_inherited_jobserver; then
            make_jobs_args=()
        fi
    fi

    # issue 1403 — THIS make is the one observed stalled (`threadx_linux
    # build-examples`, 14 rows, zero children). The watchdog turns a repeat
    # into a diagnostic + NO VERDICT (rc 75) instead of a hang.
    python3 scripts/build/make-stall-watchdog.py \
        --label "fixtures-build $platform $lang${rmw:+ $rmw}" --diag-dir "$work_root" -- \
        "$make_bin" "${make_jobs_args[@]}" -f "$makefile"
    rm -f "$makefile"
}

run() {
    local fn="$1"
    local line
    if [ "${NROS_JOBSERVER:-}" = "1" ] || [ "${#fixture_records[@]}" -le 1 ]; then
        for line in "${fixture_records[@]}"; do
            nros_fixture_row "$(nros_fixture_row_label "$line")" "$fn" "$line"
        done
    else
        run_with_make "$fn"
    fi
}

mapfile -t cmake_records < <(manifest cmake)
mapfile -t cargo_records < <(manifest cargo)
if [ $(( ${#cmake_records[@]} + ${#cargo_records[@]} )) -eq 0 ]; then
    # Issue 0406 — an explicit `--id` that matched nothing is a wrong
    # invocation, not an empty sweep coordinate. Diagnose it instead of
    # exiting 0 with no output.
    if [ -n "$fixture_id" ]; then
        # shellcheck source=scripts/build/fixture-id-guard.sh
        source scripts/build/fixture-id-guard.sh
        # Issue 0439 — FIRST rule out the one way an empty result is not the
        # caller's fault. `--coords-from` (issue 0393) drops rows for a lane
        # reason the recipe has no say in: `just/threadx-riscv64.just` hard-codes
        # `--id threadx-riscv64-logging-smoke` (a `rust` row) and tier 2's
        # coordinate for that platform is `c,cyclonedds`, so the row vanishes and
        # 0406's guard blamed a perfectly correct invocation — with a diagnostic
        # that printed requested and declared coordinates that MATCHED, because
        # the lane appears in neither.
        if nros_fixture_id_out_of_lane "$fixture_id" \
            "$([ "${#coords_args[@]}" -gt 0 ] && echo 1 || echo 0)" \
            "$(manifest_unnarrowed)" "${platform}/${lang}"; then
            exit 0
        fi
        nros_fixture_id_no_match "$fixture_id" flag fixture "$platform" "$lang" "$rmw"
    fi
    # No id filter: an empty (platform, lang, rmw) is routine — the recipes
    # iterate all four languages and not every platform has rows for each.
    exit 0
fi

# Issue 3070 -- every OTHER platform's cmake defs (its toolchain file, SDK
# paths, codegen tool) come only from its `just` recipe, which exports
# NROS_CMAKE_EXTRA_DEFS before calling this script; a host board's recipe
# states it EMPTY. Unset therefore means a bare call, and configuring
# without them is a native build of a cross target: it fails wherever the
# host first disagrees (it named Cyclone, not the toolchain). Refuse
# before any configure, naming the recipe that supplies them -- derived
# from the justfile that calls this script for the platform, since the
# `just` module is not always named after it.
if [ "${#cmake_records[@]}" -gt 0 ] && [ "$platform" != "linux" ] \
        && [ -z "${NROS_CMAKE_EXTRA_DEFS+x}" ]; then
    recipe_mod=""
    # shellcheck source=scripts/lib/grep-q.sh
    source scripts/lib/grep-q.sh
    recipe_files=""
    nros_git_grep recipe_files -lE "fixtures-build\.sh ${platform}( |\$)" -- 'just/*.just'
    recipe_file="${recipe_files%%$'\n'*}"
    if [ -n "$recipe_file" ]; then
        recipe_mod="$(sed -nE "s|^mod ([a-z0-9_-]+) '${recipe_file}'.*|\1|p" justfile | head -1)"
    fi
    echo "fixtures: ${platform} has ${#cmake_records[@]} cmake row(s), and NROS_CMAKE_EXTRA_DEFS is not set." >&2
    echo "  Its toolchain file and SDK paths come only from its just recipe; configuring" >&2
    echo "  without them would build these rows for this host instead of for ${platform}." >&2
    if [ -n "$recipe_mod" ]; then
        echo "  Build them through: just ${recipe_mod} build-fixtures" >&2
    else
        echo "  Build them through the platform's build-fixtures recipe (just --list)." >&2
    fi
    echo "  For a host board, set NROS_CMAKE_EXTRA_DEFS= (empty) to configure natively." >&2
    exit 2
fi

# Issue 1556 -- every leaf census this platform's cmake rows will read, taken
# BEFORE the rows fan out (serial, here). A leaf that states `entities =
# "census"` refuses to configure without a fresh one. A no-op under
# `build-test-fixtures`, which took them all before any stage started
# (`NROS_CENSUS_PREPASS=done`). It runs after the rows are listed (only
# function definitions sat between the two), so a call with no rows, or one
# refused above, takes no census.
bash scripts/build/census-prepass.sh --only leaves --platform "$platform" --lang "$lang" \
    ${fixture_id:+--id "$fixture_id"}

# This builder narrows with `--id`, NOT with NROS_FIXTURE_ID (which the
# workspace and compile-check builders read). Say so rather than ignoring it
# in silence: a run narrowed by the env var still builds every row here, and
# the surprise otherwise lands as an unexplained rebuild.
if [ -n "${NROS_FIXTURE_ID:-}" ] && [ -z "$fixture_id" ]; then
    echo "fixtures: NROS_FIXTURE_ID='${NROS_FIXTURE_ID}' does not narrow single-node fixtures" \
         "(this stage takes --id); building all $(( ${#cmake_records[@]} + ${#cargo_records[@]} )) ${platform}/${lang} row(s)."
fi

# Two lanes, each over the rows whose BUILDER it is (see `manifest()` above).
# `fixture_records` is what `run` / `run_with_make` and the cargo presync read;
# `fixture_lane` keeps the two lanes' generated makefiles apart.
if [ "${#cmake_records[@]}" -gt 0 ]; then
    fixture_records=("${cmake_records[@]}")
    fixture_lane=cmake
    # cmake cells — configure once (Ninja via the helper) + cmake --build.
    # shellcheck source=/dev/null
    source scripts/build/cmake-incremental.sh
    # issue 1846 — a linux caller that states no defs gets the ones `just
    # native` uses, from the one function both read. A direct call used to
    # configure with NONE, so every leaf built its own cargo directory (no
    # `NROS_SHARED_CARGO_ROOT`) and a 110 GB runner ran out of disk. A caller's
    # own value still wins, as before.
    if [ "$platform" = "linux" ] && [ -z "${NROS_CMAKE_EXTRA_DEFS+x}" ]; then
        # shellcheck source=scripts/build/build-root.sh
        source scripts/build/build-root.sh
        # shellcheck source=scripts/build/native-cmake-defs.sh
        source scripts/build/native-cmake-defs.sh
        nros_cargo_ensure_codegen_c
        if ! NROS_CMAKE_EXTRA_DEFS="$(nros_native_cmake_extra_defs \
                "$(nros_cargo_codegen_c_bin)" "$PWD")"; then
            echo "fixtures: could not derive the native cmake defs" >&2
            exit 1
        fi
        echo "fixtures: linux cmake defs (nros_native_cmake_extra_defs): $NROS_CMAKE_EXTRA_DEFS"
    fi
    export NROS_CMAKE_EXTRA_DEFS="${NROS_CMAKE_EXTRA_DEFS:-}"
    nros_fixture_build_cmake() {
        local dir sub defs target
        IFS=$'\x1f' read -r dir sub defs target <<< "$1"
        [ -n "$dir" ] && [ -n "$sub" ] || return 0
        echo "  → $dir/$sub ${defs}${target:+ (target $target)}"
        # shellcheck disable=SC2086
        nros_cmake_configure_if_needed "$dir" "$dir/$sub" $defs $NROS_CMAKE_EXTRA_DEFS
        local ba=(--build "$dir/$sub")
        [ -n "$target" ] && ba+=(--target "$target")
        cmake "${ba[@]}"
    }
    # 0400's cache guard is CALLED BY nros_cmake_configure_if_needed; the
    # exported-function fan-out must carry it (and its helpers) too, or the
    # make workers die "nros_cmake_guard_build_dir: command not found".
    # 0706 added two helpers that `nros_cmake_guard_build_dir` calls — the
    # toolchain-RESOLUTION probe and the build dir's recorded compiler — and a
    # make leaf is a fresh bash with only what `export -f` gave it, so they have
    # to ship too. Without them the leaf dies
    # "nros_cmake_toolchain_resolved_cc: command not found", which is where the
    # NuttX C rows failed the whole tier-2 fixture build.
    # Issue 1840 added the root resolver and the foreign-checkout cache rule;
    # the two `checkout-paths.sh` helpers they call ship from that file's own
    # `export -f`.
    # phase-484 W8 added the retired-name cache rule (its table path is an
    # exported variable, set when the guard file was sourced).
    # Issue 2421 added the stale-make rule; #5672 the launcher -D's.
    export -f nros_fixture_build_cmake nros_cmake_configure_if_needed \
        nros_cmake_guard_build_dir nros_cmake_guard_retired_names \
        nros_cmake_guard_stale_make nros_cmake_launcher_defs \
        nros_cmake_toolchain_resolved_cc nros_cmake_dir_cc \
        nros_cmake_resolve_nano_ros_root nros_cmake_guard_foreign_checkout
    run nros_fixture_build_cmake
fi

if [ "${#cargo_records[@]}" -gt 0 ]; then
    fixture_records=("${cargo_records[@]}")
    fixture_lane=cargo
    # cargo cells — cargo build with the manifest's exact features/target-dir/env.
    # Mostly rust leaves; a C/C++ leaf lands here when its link root is cargo
    # (issue 1512's bare-metal leaves, which compile their C/C++ in `build.rs`).
    cargo_profile_args="$(nros_cargo_profile_arg_string)"
    # A platform with a profile CARVE-OUT is built at it whoever calls this
    # (`nros_cargo_platform_profile`, the table the test-side resolvers read).
    # It was the CALLER's job (`NROS_CARGO_PROFILE=…`), and a caller that forgot
    # built at the ambient profile while every test looked under the carve-out:
    # the shape `workspace-fixtures-build.sh` shipped for FreeRTOS's Rust rows.
    _plat_profile="$(nros_cargo_platform_profile "$platform")"
    if [ "$_plat_profile" != "$(nros_cargo_profile_name)" ]; then
        cargo_profile_args="$(_nros_profile_query args "$_plat_profile")"
    fi
    export cargo_profile_args
    # Codegen here (centralized) rather than per-recipe: examples that path-dep
    # generated message crates (std_msgs/builtin_interfaces/example_interfaces via
    # [patch.crates-io] -> generated/ in .cargo/config.toml) need `nros generate-
    # rust` before cargo can resolve the patch path, and the gitignored generated/
    # dirs don't exist on a fresh checkout. Only examples have a package.xml (bins
    # skip). --force is idempotent so recipes that also codegen (freertos) are fine.
    NROS_CLI="$(nros_cli_bin)"; export NROS_CLI
    NROS_REPO_ROOT="${NROS_REPO_ROOT:-$PWD}"; export NROS_REPO_ROOT
    # Phase 226.D — shared fixture-only --target-dir resolver. Eligible
    # default-config rows for a migrated platform (baremetal,
    # examples) share one `build/cargo-fixtures/<group>` so nano-ros
    # crates compile once for the group, not once per example dir. The
    # stale probe sources the SAME helper (rust-fixture-stale.sh).
    # shellcheck source=scripts/build/fixtures-target-dir.sh
    source scripts/build/fixtures-target-dir.sh
    export platform
    # `nros_build_{root,dir}` come along: the resolver calls them, and a leaf
    # never sources build-root.sh (phase-334 W2.b — the step-1 regression).
    # `nros_fixture_platform_is_shared` is in the list because
    # `nros_fixture_group` CALLS it (phase-340 B2 split the eligibility test out
    # of it so the batch driver could ask without forking). A leaf is a fresh
    # bash that has only what `export -f` gave it, so an un-exported callee is
    # an unbound command: `nros_fixture_group` would emit nothing, the row would
    # look ineligible, and the build would write the example-local `target/`
    # while the probe and the test resolver looked in the group dir. Caught by
    # `build_root_derivation.sh`'s make-leaf scenario, which reads THIS list.
    export -f nros_fixture_target_dir_flag nros_fixture_group nros_fixture_group_slug \
              nros_fixture_platform_is_shared \
              nros_fixture_strip_authored_target_dir _nros_fixture_variant_sig \
              nros_fixture_row_artifact_dir \
              nros_build_root nros_build_dir
    # phase-445 W4b — the settings-file invocation, shared with the staleness
    # probe so the two cannot build a row two ways.
    # shellcheck source=scripts/build/leaf-settings.sh
    source scripts/build/leaf-settings.sh
    # shellcheck source=scripts/build/board-facts.sh
    source scripts/build/board-facts.sh
    export -f nros_board_facts
    export -f nros_leaf_settings_path nros_leaf_settings_prepare nros_leaf_settings_cwd nros_leaf_settings_args \
              nros_leaf_settings_target_dir_flag nros_leaf_row_image \
              nros_leaf_strip_row_image nros_leaf_lock
    # Phase 214.I.2 — fail-loud prereq guard: `nros_fixture_build_one`
    # below invokes `nros configure`, absent from the shipped 0.3.7 release.
    # Probe once here in the parent before make fans out workers; pre-probe
    # avoids N copies of the `[PREREQ]` line.
    nros_require_sync "$NROS_CLI"
    # shellcheck source=scripts/build/codegen-stamp.sh
    source scripts/build/codegen-stamp.sh
    # `nros_codegen_fingerprint` (issue 1018) is reached only THROUGH
    # `nros_codegen_stamp_compute`, which is the 0400/0706 shape a make leaf
    # turns into an unbound command after a long build. `check-export-f-closure`
    # walks the call graph for exactly this. `nros_cli_bin` (issue 1850) finds
    # its checkout in a leaf through `_NROS_CLI_BIN_ROOT` (cargo.sh).
    export -f nros_codegen_stamp_compute nros_codegen_stamp_check_or_wipe \
              nros_codegen_stamp_write _codegen_stamp_repo_root _codegen_stamp_sources \
              nros_codegen_fingerprint nros_cli_bin
    nros_fixture_build_one() {
        local dir envstr args
        IFS=$'\x1f' read -r dir envstr args <<< "$1"
        [ -n "$dir" ] || return 0
        echo "  → $dir ${args}"
        # issue 1500 — per-row wall clock, so a fixture log says which rows
        # cost what (the `host-tests` rust-core stage was 13 minutes of
        # `--quiet` cargo with no time anywhere in it).
        local row_t0=$SECONDS
        # Phase 210.E.3.d.native — pre-cargo `nros configure` writes the
        # auto-managed [patch.crates-io] block + materialises generated
        # msg crates under <dir>/build/. Replaces the legacy
        # `nros dev codegen rust --force` + per-example .cargo/config.toml
        # [patch.crates-io] chunks. Native rust adopters only — embedded
        # rust fixtures still pre-codegen separately until E.3.d.embedded.
        # issue 0649 — the `nros configure` that used to live HERE is now a pre-pass
        # in the parent (`nros_presync_row_dirs`, below). It ran per ROW, and a
        # workspace has many rows: measured over one `lane=linux` build, 185
        # invocations for 69 distinct targets, `examples/workspaces/features`
        # synced 22 times for its 24 manifest rows. Sync is per-WORKSPACE and
        # idempotent — its outputs (generated msg crates, the patch config,
        # resolved models) do not vary by the platform/rmw coordinate that
        # distinguishes one row from another — so the loop asked the same
        # question 22 times.
        # Phase 226.D — append the shared fixture-only --target-dir for
        # eligible rows (no-op for rows whose platform isn't migrated yet).
        #
        # phase-340 W2 — when the group governs, the row's OWN `--target-dir`
        # is stripped first: an authored dir now names a group instead of
        # opting the row out, and passing both would hand cargo two flags.
        # The strip must happen on the same side as the append, or the probe
        # (rust-fixture-stale.sh) and the build would differ by one flag.
        #
        # `if`, not `[ -n … ] && args=…`: the make leaves run under
        # `.SHELLFLAGS := -eu`, where an and-list whose left side is false is
        # itself a failing command and aborts the recipe.
        local tdir_flag row_args="$args"
        tdir_flag="$(nros_fixture_target_dir_flag "$platform" "$args" "$envstr")"
        if [ -n "$tdir_flag" ]; then
            args="$(nros_fixture_strip_authored_target_dir "$args")"
        fi
        # phase-351 W5/W6 — deliver the board rung + site config from HERE, the
        # invoker, instead of from a leaf `[env]` row. Same values, one
        # mechanism across every lane; a leaf that resolves no board (a host
        # bin, a fixture with no deploy metadata) simply gets nothing, which is
        # why a failure here is not fatal.
        #
        # phase-445 W4b — a single-package leaf that states its board in
        # `system.toml` builds through `build/<image>/nros-cargo.toml`, the
        # file the presync above wrote and `nros build` uses. That file carries
        # the triple (so `fixtures-manifest.py` no longer adds `--target`), the
        # board facts (so they are not exported here), the entity facts and the
        # derived pools. What the row itself says — `envstr` — is still exported:
        # a lane's value outranks the file's (RFC-0049: board < app < lane).
        # The group `--target-dir` still wins over the file's per-image one, so
        # no artifact path moves. See scripts/build/leaf-settings.sh.
        #
        # Issue 1305 — the row's IMAGE (`--nros-image=<id>` in its args, already
        # part of `$tdir_flag`'s group key above) is written into the leaf's ONE
        # selection package and settings file, and cargo builds against them,
        # all inside the leaf's lock (`nros_leaf_lock`): two rows of a leaf
        # naming different images must not interleave, or one compiles against
        # the other's backend.
        if [ -f "$NROS_REPO_ROOT/$dir/system.toml" ] && [ -f "$NROS_REPO_ROOT/$dir/Cargo.toml" ]; then
            local image
            image="$(nros_leaf_row_image "$args")"
            args="$(nros_leaf_strip_row_image "$args")"
            if [ -z "$tdir_flag" ]; then
                tdir_flag="$(nros_leaf_settings_target_dir_flag "$dir" "$args")"
                args="$(nros_fixture_strip_authored_target_dir "$args")"
            fi
            nros_leaf_lock "$dir" nros_fixture_build_leaf_row \
                "$dir" "$image" "$envstr" "$args" "$tdir_flag" || return 1
        else
            # Issue 1844 — the one spelling every shell lane shares. OPTIONAL:
            # this arm also builds host bins that resolve no board.
            local facts=""
            facts="$(nros_board_facts "$dir" optional)"
            # shellcheck disable=SC2086
            # `if`, not an and-list: the comment above records that a false
            # and-list is itself a failing command under `.SHELLFLAGS := -eu`.
            ( cd "$dir"
              if [ -n "$envstr" ]; then export $envstr; fi
              if [ -n "$facts" ]; then export $facts; fi
              cargo build $cargo_profile_args $args $tdir_flag --quiet )
        fi
        # Issue 1052 — a board whose stack is the LINKER LEFTOVER after `.bss`
        # has its stack floor asserted HERE, on the row that was just linked,
        # because this is the only place the artifact's directory is known
        # correctly: `$tdir_flag` comes from the row's own `$args` and
        # `$envstr`, so it names where cargo actually wrote. On such a board
        # there is no runtime overflow guard: a static that grows takes the
        # stack directly and the image dies later as a wild jump. The retired
        # ESP32 platform was the one such board, so no row calls
        # `nros_fixture_check_stack_floor "$platform" "$row_args" "$envstr"`
        # today; a new one calls it here, for its platform.
        echo "     row-time: $dir $((SECONDS - row_t0))s"
    }
    # Issue 1305 — one single-package leaf row, run under `nros_leaf_lock`:
    # write the row's image's selection + settings, then build against them.
    nros_fixture_build_leaf_row() {
        local dir="$1" image="$2" envstr="$3" args="$4" tdir_flag="$5"
        # phase-489 W6 — NROS_LEAF_BUILD_ARGS puts this row's sizing class in
        # its own cargo build dir (see nros_leaf_settings_prepare).
        nros_leaf_settings_prepare "$dir" "$image" "$tdir_flag" || return 1
        local settings="$NROS_LEAF_SETTINGS_OUT" bargs="$NROS_LEAF_BUILD_ARGS"
        # shellcheck disable=SC2086
        ( cd "$(nros_leaf_settings_cwd "$dir")"
          if [ -n "$envstr" ]; then export $envstr; fi
          cargo build $cargo_profile_args $(nros_leaf_settings_args "$dir" "$settings") \
              $bargs $args $tdir_flag --quiet )
    }
    # Locate every ELF the row just produced and put it through the floor
    # check. A row that resolves no artifact directory, or whose directory
    # holds no executable, FAILS: this runs only for boards that were named
    # above, so "nothing to check" means the lookup broke, not that the row is
    # exempt. Silence is the failure mode this whole gate exists to end.
    nros_fixture_check_stack_floor() {
        local platform="$1" args="$2" envstr="$3"
        local adir
        adir="$(nros_fixture_row_artifact_dir "$dir" "$platform" "$args" "$envstr")"
        if [ -z "$adir" ] || [ ! -d "$adir" ]; then
            echo "ERROR: $dir — no artifact dir resolved for the stack-floor check" >&2
            echo "       (platform=$platform). Refusing to skip it silently." >&2
            return 1
        fi
        # `--row`: the script resolves THIS leaf's binary names from its own
        # Cargo.toml and checks only those. phase-340 group dirs are SHARED —
        # several rows build into one dir, and it also keeps binaries from
        # earlier env combinations that no row produces any more. A glob would
        # check other rows' artifacts: during development it failed the
        # listener's build over a stale talker ELF from before the fix under
        # test.
        python3 "$NROS_REPO_ROOT/scripts/check-stack-floor.py" --row "$dir" "$adir"
    }
    # issue 1620 — `nros_fixture_row_artifact_dir` (fixtures-target-dir.sh) is
    # this function's callee, so it rides in the resolver's `export -f` list
    # above. It was missing, and every esp32 row died in its make leaf with
    # "nros_fixture_row_artifact_dir: command not found" — invisible to
    # `check-export-f-closure`, which read only column-0 definitions and so
    # never walked this indented one.
    export -f nros_fixture_check_stack_floor
    export -f nros_fixture_build_leaf_row
    export -f nros_fixture_build_one

    # issue 0649 — sync each row DIRECTORY once, in the parent, before the rows
    # fan out.
    #
    # This is the same move as the Node-pkg pre-pass below and for the same
    # reason, applied to the rows themselves. The per-row sync it replaces was
    # not simulating a user procedure: a user runs `nros configure` once and then
    # builds, where the loop ran it once per manifest ROW — 22 times for
    # `examples/workspaces/features`, whose 24 rows share one directory. 185
    # invocations for 69 distinct targets in one `lane=linux` build, 63 % of
    # them repeats.
    #
    # Safe to hoist on both axes that could have made it unsafe, and both were
    # checked rather than assumed:
    #
    #   * nothing row-specific reaches sync — the call passed only
    #     `NROS_REPO_DIR`, which is constant for the run, never the row's
    #     `envstr` or `args`;
    #   * concurrent same-directory syncs were already SAFE (8 parallel syncs of
    #     one workspace, warm and cold: 8/8 exit 0, byte-identical output), so
    #     this removes waste rather than a race. Hoisting makes it serial
    #     anyway, which is strictly better than relying on that.
    #
    # Dirs the Node-pkg pre-pass already handled are skipped, so the two passes
    # cannot re-sync the same tree.
    nros_presync_row_dirs() {
        local line dir seen=""
        for line in "${fixture_records[@]}"; do
            IFS=$'\x1f' read -r dir _ _ <<< "$line"
            [ -n "$dir" ] || continue
            [ -f "$dir/package.xml" ] || continue
            case " $seen " in *" $dir "*) continue ;; esac
            seen="$seen $dir"
            echo "  → (row codegen) $dir"
            # Phase 214.J.2 — wipe `<dir>/generated/` if the hash of the trait
            # surface(s) tied to codegen shape (e.g. `RosAction`) has drifted
            # since the previous `nros configure`. Prevents the stale-3-type-action
            # shape that Phase 214.J first surfaced.
            NROS_REPO_DIR="$NROS_REPO_ROOT" nros_codegen_stamp_check_or_wipe "$dir"
# phase-367 W5 — `--no-provider-index`: this driver never READS
# `<ws>/build/nros/providers.json`. cmake keeps its own index at
# `${CMAKE_BINARY_DIR}/nros-providers.json` and reads it THROUGH the CLI, and
# no caller points `nano_ros_load_providers(INDEX …)` at the sync-written one.
# Writing it costs the underlay scan — 28 %% of a warm sync after W1/W2
# (0.095 s -> 0.068 s), across ~101 syncs a build.
            NROS_REPO_DIR="$NROS_REPO_ROOT" "$NROS_CLI" configure --no-provider-index "$dir" >/dev/null
            NROS_REPO_DIR="$NROS_REPO_ROOT" nros_codegen_stamp_write "$dir"
        done
    }

    # Phase 244.D1/C5 — Node+Entry split codegen pre-pass. The manifest builds
    # the Entry pkg (`nros::main!()`, NO package.xml), whose [patch.crates-io]
    # resolves the generated msg crates from a sibling Node pkg's gitignored
    # `generated/`. The Node pkg (has package.xml + `[package.metadata.nros.node]`)
    # is NOT a manifest build row, so the per-row codegen in
    # `nros_fixture_build_one` (gated on `$dir/package.xml`) never reaches it —
    # leaving `generated/` absent on a fresh checkout and the Entry build failing
    # to resolve the patch path. Pre-sync every Node pkg in this platform's
    # example tree, once, in the parent before the build fans out. Idempotent;
    # nros configure only materialises crates (no compile), so syncing a Node pkg whose
    # Entry is filtered out (--id / --core-only / rmw) is harmless.
    while IFS= read -r pkgxml; do
        pkgdir="$(dirname "$pkgxml")"
        [ -f "$pkgdir/Cargo.toml" ] || continue
        grep -q '^\[package\.metadata\.nros\.node\]' "$pkgdir/Cargo.toml" || continue
        echo "  → (node-pkg codegen) $pkgdir"
        NROS_REPO_DIR="$NROS_REPO_ROOT" nros_codegen_stamp_check_or_wipe "$pkgdir"
        NROS_REPO_DIR="$NROS_REPO_ROOT" "$NROS_CLI" configure "$pkgdir" >/dev/null
        NROS_REPO_DIR="$NROS_REPO_ROOT" nros_codegen_stamp_write "$pkgdir"
    # phase-300 W1.2 — tracked package.xml only, via the git index (the
    # unpruned find descended every build tree AND could pick up a
    # package.xml staged inside build-*/ -> spurious nros configure).
    done < <(git ls-files "examples/$platform/**/package.xml" "examples/$platform/package.xml")
    nros_presync_row_dirs
    # phase-485 W2 (RFC-0104 D3) — a row whose cargo root has no lock yet starts
    # from the registry pin set, as `nros build` does: `ws seed-lock` copies the
    # pins in (it leaves an existing lock, and a workspace MEMBER, alone), and
    # the row's own `cargo build` then prunes the copy to its graph. Once per
    # distinct dir, in the parent, so make's workers never race on a seed.
    nros_seed_row_locks() {
        local line dir seen=""
        for line in "${fixture_records[@]}"; do
            IFS=$'\x1f' read -r dir _ _ <<< "$line"
            [ -n "$dir" ] && [ -f "$dir/Cargo.toml" ] || continue
            case " $seen " in *" $dir "*) continue ;; esac
            seen="$seen $dir"
            nros_seed_leaf_lock "$dir"
        done
    }
    nros_seed_row_locks
    run nros_fixture_build_one
fi
