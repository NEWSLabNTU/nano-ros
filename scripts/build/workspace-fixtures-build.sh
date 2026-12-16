#!/usr/bin/env bash
# Build workspace fixtures from examples/fixtures.toml.
#
# Workspace fixtures differ from single-node fixtures: each row is a complete
# workspace with Node packages, a Bringup package, and an Entry package. The
# build must follow the documented user workflow:
#
#   nros configure
#   nros dev codegen system --bringup <bringup> --out <codegen_out>
#   cargo build -p <entry> ... OR cmake --build ... --target <entry>
#
# Usage, from anywhere in the repo checkout:
#   scripts/build/workspace-fixtures-build.sh <platform> [lang] [--id <id>] [--plan]
#
# `--plan` prints how the matched rows partition into build units (see
# "Parallel fan-out" below and `workspace-fixture-units.py`) and builds nothing.
#
# Two ways to narrow to ONE manifest row, and they do NOT mean the same thing
# (issue 0406):
#
#   NROS_FIXTURE_ID=<id>   a sweep-wide narrowing. It crosses builders — the
#                          compile-check lane reads it too, and a platform
#                          recipe runs several stages — so a stage that matches
#                          nothing says so and passes.
#   --id <id>              this invocation targets THIS builder. Nothing else
#                          will run, so matching nothing is an error.
#
# Either way, an id that exists in no table at all is fatal: no stage in any
# sweep could ever build it.
set -euo pipefail

# Issue 2608 -- a fixture is evidence its image was built as declared, so a
# failed metadata probe (a component left on default sizes) is a red here,
# whatever the caller set.
export NROS_PROBE_FAILURE=refuse

platform="${1:?usage: workspace-fixtures-build.sh <platform> [lang] [--id <id>]}"
shift
lang_filter=""
if [ $# -gt 0 ] && [[ "$1" != --* ]]; then
    lang_filter="$1"
    shift
fi

id_filter="${NROS_FIXTURE_ID:-}"
id_filter_source="env"
plan_only=0
while [ $# -gt 0 ]; do
    case "$1" in
        --id)
            [ $# -ge 2 ] || {
                echo "workspace-fixtures-build.sh: --id needs a value" >&2
                exit 2
            }
            id_filter="$2"
            id_filter_source="flag"
            shift 2
            ;;
        --id=*)
            id_filter="${1#--id=}"
            id_filter_source="flag"
            shift
            ;;
        --plan)
            plan_only=1
            shift
            ;;
        *)
            echo "workspace-fixtures-build.sh: unknown option: $1" >&2
            echo "usage: workspace-fixtures-build.sh <platform> [lang] [--id <id>] [--plan]" >&2
            exit 2
            ;;
    esac
done

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/../.." && pwd)"

# shellcheck source=scripts/build/cargo.sh
# shellcheck source=scripts/build/build-root.sh
source "$repo_root/scripts/build/build-root.sh"
source "$repo_root/scripts/build/cargo.sh"

# Issue 2840 (c2) — ONE class root for the lane. Every cargo image whose
# configuration matches another's (RFC-0100 D13's content-keyed class) shares
# one cargo build dir with it ACROSS leaves; artifacts stay in each leaf's own
# target dir, so no resolver moves. Derived from `nros_build_root`, never
# inherited, so a linked worktree cannot land in its parent's classes (issue
# 1280). The premise is `just check shared-class-premise`.
NROS_BUILD_CLASS_ROOT="$(nros_build_root)/fixture-classes"
export NROS_BUILD_CLASS_ROOT

# shellcheck source=scripts/build/leaf-cache.sh
source "$repo_root/scripts/build/leaf-cache.sh"
# shellcheck source=scripts/lib/fixture-road.sh
source "$repo_root/scripts/lib/fixture-road.sh"
# shellcheck source=scripts/build/cmake-incremental.sh
source "$repo_root/scripts/build/cmake-incremental.sh"
# shellcheck source=scripts/build/unignored-writes.sh
source "$repo_root/scripts/build/unignored-writes.sh"

cd "$repo_root"

# Issue 0406 — reject a typo'd platform before the lane guards below let it
# through to a zero-row "success".
# shellcheck source=scripts/build/fixture-id-guard.sh
source "$repo_root/scripts/build/fixture-id-guard.sh"
nros_fixture_require_known_platform "$platform"

# Lane-env guards (the 2026-07-23 "broken rust lanes" were missing-env
# invocations, not repo breakage): the platform just recipes wrap this
# script with required env — direct calls must fail LOUD, not deep-panic.
case "$platform" in
    # phase-484 W2c — no freertos guard: every input the lane needs is located
    # by its own resolver (`nros locate`, the board descriptor), not read from
    # an export a direct invocation might lack.
    nuttx|nuttx-riscv)
        if [ "${lang_filter:-}" = "rust" ] && [ -z "${NUTTX_DIR:-}" ]; then
            echo "[ERROR] NUTTX_DIR not set — the NuttX rust workspace entry links" >&2
            echo "        the kernel export libs (-lboard/-lopenamp). Run via" >&2
            echo "        \`just nuttx build-fixtures\` (exports NUTTX_DIR +" >&2
            echo "        NUTTX_APPS_DIR) instead of invoking this script directly." >&2
            exit 2
        fi
        ;;
    zephyr)
        # GitHub #6915 -- EVERY Zephyr workspace row is a west row, in every
        # language, so this script builds none of them: it would pass cargo's
        # `--profile` to west's CMake configure, which refuses it deep in the
        # build. The guard used to refuse only `lang=rust`, so a call with no
        # language, or one narrowed by NROS_FIXTURE_ID, got past it.
        # `tests/workspace-fixtures-zephyr-guard-tests.sh` holds the premise
        # (no Zephyr row without west_* fields) and the refusal.
        echo "[ERROR] the Zephyr workspace rows are west applications (every one" >&2
        echo "        states west_* fields), which this script does not build." >&2
        echo "        Build them via \`just zephyr build-fixtures\`" >&2
        echo "        (scripts/build/zephyr-fixture-leaves.sh); narrow one row with" >&2
        echo "        NROS_FIXTURE_ID=<row> just zephyr build-fixtures." >&2
        exit 2
        ;;
esac

nros_cli="$(nros_cli_bin)"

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

nros_require_sync "$nros_cli"

# Issue 1840 — a SET value is not a trusted one: an inherited root naming
# another checkout is re-rooted here by the one rule (`checkout-paths.sh`,
# loaded by `cmake-incremental.sh` above); an out-of-tree root is kept.
NROS_REPO_DIR="$(nros_reroot_checkout_path "${NROS_REPO_DIR:-$repo_root}" "$repo_root")"
NROS_REPO_ROOT="$(nros_reroot_checkout_path "${NROS_REPO_ROOT:-$repo_root}" "$repo_root")"
export NROS_REPO_DIR NROS_REPO_ROOT
export NROS_CLI="$nros_cli"
export NROS_CLI_BIN="$nros_cli"

# shellcheck source=scripts/build/jobserver-pool.sh
source "$repo_root/scripts/build/jobserver-pool.sh"

if [ "${NROS_JOBSERVER:-}" = "1" ] || [ -n "${NROS_WS_RECORDS_FILE:-}" ] \
    || nros_inherited_jobserver; then
    # Jobserver-fed paths (the phase-176 outer pool, a group worker under
    # this script's own fifo fan-out below, or a stage that joins an inherited
    # pool — phase-535 W3): leave CMAKE_BUILD_PARALLEL_LEVEL
    # unset so ninja runs bare and JOINS the token pool — an explicit -j would
    # opt it out and multiply the load by the group count.
    unset CMAKE_BUILD_PARALLEL_LEVEL
else
    export CMAKE_BUILD_PARALLEL_LEVEL="${CMAKE_BUILD_PARALLEL_LEVEL:-${NROS_BUILD_JOBS:-8}}"
fi

# Issue 0393 — same lane narrowing as scripts/build/fixtures-build.sh. Workspace
# fixtures are 79 of the manifest's 337 rows, so leaving them unfiltered would
# have made a "lane" build most of the expensive half anyway. `list-workspaces`
# already accepts `--coords-from` (check-fixtures-stale.sh:140 gates on it).
coords_args=()
if [ -n "${NROS_FIXTURE_COORDS:-}" ]; then
    if [ ! -s "${NROS_FIXTURE_COORDS}" ]; then
        echo "workspace-fixtures-build.sh: NROS_FIXTURE_COORDS=${NROS_FIXTURE_COORDS} is empty or absent" >&2
        exit 2
    fi
    coords_args=(--coords-from "$NROS_FIXTURE_COORDS")
fi

# Issue 2837 -- a stock-template scaffold row's project is written by `nros
# new` into its ignored dir before the rows are listed, so a C/C++ row's build
# dir can be asked of the CLI and its sources are the template's current ones.
# A scaffold that `nros new` refuses fails the lane here, naming the row.
python3 "$repo_root/scripts/build/scaffold-fixtures.py" --platform "$platform" \
    --nros "$nros_cli" ${lang_filter:+--lang "$lang_filter"} ${id_filter:+--id "$id_filter"} \
    "${coords_args[@]}" || {
    rc=$?
    echo "workspace-fixtures-build.sh: a stock-template scaffold could not be written (rc=$rc)" >&2
    exit "$rc"
}

# Issue 2702 -- the fixture lane prunes a linked C/C++ image's cargo
# intermediates, unless its row keeps them (`keep_cargo_intermediates`).
# shellcheck source=scripts/build/prune-cargo-intermediates.sh
source "$repo_root/scripts/build/prune-cargo-intermediates.sh"

# The row's `keep_cargo_intermediates` reason, or nothing.
nros_row_keep_cargo() { # <row id>
    set -- "$repo_root/scripts/build/fixtures-manifest.py" "$repo_root/examples/fixtures.toml" "$1"
    python3 - "$@" <<'PYROW'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("_nros_fm", sys.argv[1])
fm = importlib.util.module_from_spec(spec); spec.loader.exec_module(fm)
print(next((r.get("keep_cargo_intermediates", "") for r in fm.load_workspace_fixtures(sys.argv[2])
            if r.get("id") == sys.argv[3]), ""))
PYROW
}

manifest() {
    python3 "$repo_root/scripts/build/fixtures-manifest.py" list-workspaces \
        --platform "$platform" ${lang_filter:+--lang "$lang_filter"} \
        ${id_filter:+--id "$id_filter"} "${coords_args[@]}"
}

# issue 0439 — the SAME query with the lane filter removed, used only to tell
# "this id does not exist" from "this id is not in this lane". Sibling of
# `manifest()` rather than a parameter on it: they differ in exactly one
# argument and a reader should see that at a glance.
manifest_unnarrowed() {
    python3 "$repo_root/scripts/build/fixtures-manifest.py" list-workspaces \
        --platform "$platform" ${lang_filter:+--lang "$lang_filter"} \
        ${id_filter:+--id "$id_filter"}
}

profile_dir="$(nros_cargo_target_profile_dir)"
mapfile -t cargo_profile_args < <(nros_cargo_profile_args)

# Issue 1671 — one row through `nros_fixture_row`, so a lane that sets
# NROS_FIXTURE_FAILED_ROWS goes on to the next workspace row past a failed one.
# shellcheck source=scripts/build/fixture-row-ledger.sh
source "$repo_root/scripts/build/fixture-row-ledger.sh"
# The ledger name of a workspace row: its manifest id, language and directory.
nros_ws_row() {
    local record="$1" id lang dir
    IFS=$'\x1f' read -r id lang dir _ <<< "$record"
    nros_fixture_row "workspace-fixtures-build $platform $lang: $id ($dir)" build_workspace "$record"
}

build_workspace() {
    local record="$1"
    local id lang dir bringup entry build_subdir target_dir codegen_out defs envstr cargo_extra board conf_files image builder
    IFS=$'\x1f' read -r id lang dir bringup entry build_subdir target_dir codegen_out defs envstr cargo_extra board conf_files image builder <<< "$record"
    # phase-535 W6 — the road. The record carries a `builder` only when the row
    # authors one (`workspace_record`): a C/C++ row whose image's OWNED entry is
    # a cargo package takes the cargo branch below although its language is
    # `c`/`cpp`. Otherwise the language decides, as it always has.
    # Issue 2463 — one spelling, `nros_ws_row_road` (scripts/lib/fixture-road.sh),
    # held to its Python twin by `check-workspace-fixture-road`.
    local road
    road="$(nros_ws_row_road "$lang" "$builder")"

    [ -n "$id" ] || return 0
    [ -n "$dir" ] && [ -n "$bringup" ] && [ -n "$entry" ] || {
        echo "workspace fixture '$id' is missing dir/bringup/entry" >&2
        return 2
    }
    [ -d "$repo_root/$dir" ] || {
        echo "workspace fixture '$id' dir does not exist: $dir" >&2
        return 2
    }

    # Dependency gate (issue 0120): a cyclonedds workspace fixture vendors C++
    # CycloneDDS from `third-party/dds/cyclonedds`. When that submodule is absent the
    # build otherwise fails DEEP and cryptically — e.g. the bridge's
    # `nros::main!(launch=...)` finds no `nros configure`-generated `nros-bridge.toml`,
    # falls back to a normal-launch entry, and errors `E0433: cannot find
    # nros_board_linux`. Fail LOUD + actionable here instead. Scoped to the host:
    # the embedded cyclonedds lanes (freertos/threadx/zephyr) have their own
    # graceful idlc/submodule skips and must not be turned into hard failures.
    # ONE gate over every vendoring backend, not one arm per backend. The
    # cyclonedds arm was written alone (issue 0120) and the reason it gives —
    # "the build otherwise fails DEEP and cryptically" — is a property of
    # VENDORING, not of cyclonedds. XRCE vendors the same way and had no arm,
    # so on 2026-09-10 the live-peer lane died in a `build.rs` panic four frames
    # down:
    #
    #   thread 'main' panicked at nros-rmw-xrce-cffi/build.rs:129:13:
    #   vendored `micro-xrce-dds-client` source root .../src/c is missing or
    #   has no .c files
    #
    # which is exactly the failure this gate exists to replace with a sentence
    # naming the fix. Issue-0196's shape: the gate's REACH was narrower than the
    # rule it enforces.
    #
    # Scoped to the host: the embedded lanes (freertos/threadx/zephyr) have
    # their own graceful idlc/submodule skips and must not become hard failures.
    if [ "$platform" = "linux" ]; then
        _wf_rmw=""
        case "$defs" in
            *NROS_RMW=cyclonedds*) _wf_rmw=cyclonedds ;;
            *NROS_RMW=xrce*)       _wf_rmw=xrce ;;
            *NROS_RMW=zenoh*)      _wf_rmw=zenoh ;;
        esac
        case "$_wf_rmw" in
            # phase-484 W3c (RFC-0103 D5) — the `[source.*]` row, LOCATED
            # (store copy, local edit or checkout), never the checkout path.
            cyclonedds) _wf_row=cyclonedds-src ;;
            xrce)       _wf_row=micro-xrce-dds-client ;;
            zenoh)      _wf_row=zenoh-pico ;;
            *)          _wf_row="" ;;
        esac
        if [ -n "$_wf_row" ] \
            && ! python3 "$repo_root/scripts/lib/source_locate.py" "$_wf_row" CMakeLists.txt >/dev/null; then
            echo "ERROR: workspace fixture '$id' requires the $_wf_rmw source tree" >&2
            echo "       ([source.$_wf_row]), which is provisioned nowhere this build looks." >&2
            echo "       This fixture vendors $_wf_rmw by design and cannot build" >&2
            echo "       without it. Run:" >&2
            echo "         nros setup --source $_wf_row" >&2
            return 2
        fi
    fi

    # `codegen_out` is required for the BAKE path (`nros dev codegen system`). A
    # pure-cargo `nros::main!` entry bakes the system at proc-macro expansion
    # time, so it has no codegen_out — skip the codegen-system step for those.

    echo "  -> $id ($lang) $dir"
    # issue 1500 — per-row wall clock. This build is ~53 of `host-tests`'s
    # minutes and wrote 47 000 lines with no time in any of them, so which
    # rows cost what was unanswerable from the log it already uploads.
    local row_t0=$SECONDS
    # Issue 1862 -- what this dir held unignored BEFORE the row, so that only
    # a file the build itself writes is refused below.
    local unignored_before
    unignored_before="$(mktemp)"
    nros_unignored_snapshot "$repo_root" "$dir" > "$unignored_before"
    local row_rc=0
    # Issue 1961 — the row runs with errexit ON. It used to be
    # `( ... ) || row_rc=$?`, and bash switches `set -e` off for EVERYTHING
    # inside a command on the left of `||`, subshells included: a failed
    # `nros build` / `cmake` was ignored, the row went on to `built:` over the
    # previous build's binary, and the lane read green over a configure that
    # never ran. An asynchronous subshell is not part of that list, so it keeps
    # the `set -e` it states; `wait` hands its status back. (Measured both ways
    # in the issue. It does NOT survive a caller that runs this function from
    # an `if`/`||` itself — no idiom does — which is why the commands that
    # produce the artifact also check their own status below.)
    (
        set -e
        cd "$repo_root/$dir"
        if [ "$road" != "cargo" ] && [ -n "$build_subdir" ] && \
           [ -f "$build_subdir/CMakeCache.txt" ] && \
           [ ! -f "$build_subdir/build.ninja" ] && \
           [ ! -f "$build_subdir/Makefile" ]; then
            case "$build_subdir" in
                ""|"."|"/")
                    echo "refusing to clean unsafe CMake build dir: '$build_subdir'" >&2
                    return 2
                    ;;
            esac
            echo "     removing incomplete CMake build dir: $build_subdir"
            rm -rf "$build_subdir"
        fi
        # phase-484 W8 — `nros build` reconfigures this dir itself, so the
        # retired-name residue rule (cmake-cache-guard.sh rule 4) runs here.
        if [ "$road" != "cargo" ] && [ -n "$build_subdir" ]; then
            nros_cmake_guard_retired_names "$build_subdir"
            # Issue 2421 — and the stale-make rule (rule 5): under the
            # sweep's FIFO pool, `nros build` joins that pool instead of
            # choosing its own style, so a make 4.3 its cache recorded stops.
            nros_cmake_guard_stale_make "$build_subdir"
        fi
        [ -n "$codegen_out" ] && mkdir -p "$(dirname "$codegen_out")"

        # issue 0649 — the `nros configure` that used to be HERE is a pre-pass over
        # `group_dirs` now. It ran per ROW while sync is per-WORKSPACE, and the
        # large workspaces carry many rows: measured over one `lane=linux`
        # build, `examples/workspaces/features` was synced 22 times for its 24
        # manifest rows.
        #
        # Safe to hoist because the row's own `env` cannot reach it: `export
        # $envstr` is BELOW, deliberately (the comment there records that env
        # reaching `codegen-system` was the fix for issue 0257 — sync was never
        # in that scope). Concurrent same-dir syncs were measured safe too, so
        # this removes waste rather than a race.

        # phase-351 W3 — the Phase 225.O re-append of the board's
        # `[patch.crates-io] libc` is GONE: sync no longer strips that row, it
        # DELIVERS it (`# nros-managed`, leaf-relative). Two lanes carried the
        # same workaround; both are retired together.

        # The manifest's `env = { … }` applies to the WHOLE row: codegen AND the
        # compile, in every language. It used to be exported only inside the
        # `lang = rust` branch, and only AFTER `codegen-system` — so a C/C++
        # row's `env` was silently ignored, and even a rust row's could not
        # reach codegen. `NROS_EXECUTOR_MAX_CBS` is read by codegen-system
        # (issue 0257), so the ignored env surfaced as a hard "table holds 4"
        # failure on a row that declares 8.
        if [ -n "$envstr" ]; then
            export $envstr
        fi

        # BAKE path only: a pure-cargo `nros::main!` entry (no codegen_out)
        # bakes the system in the proc-macro, so it skips codegen-system.
        #
        # phase-535 W3 — under a lock on the output dir. Rows of one bringup
        # share `codegen_out` and may now run in different build units at once
        # (`workspace-fixture-units.py` deliberately does not join on it: no
        # build reads it, and joining would chain every image of a bringup).
        # The lock is the one step that writes it; it lives under the build
        # root, never in the workspace, so it is no unignored write.
        if [ -n "$codegen_out" ]; then
            echo "     nros dev codegen system --bringup $bringup --out $codegen_out"
            local cg_lock_dir cg_lock
            cg_lock_dir="$(nros_build_root)/workspace-fixtures-locks"
            mkdir -p "$cg_lock_dir"
            cg_lock="$cg_lock_dir/$(printf '%s' "$repo_root/$dir/$codegen_out" | sha1sum | cut -c1-16).lock"
            (
                flock 9
                "$nros_cli" dev codegen system --bringup "$bringup" --out "$codegen_out" >/dev/null
            ) 9>"$cg_lock"
        fi

        if [ "$road" = "cargo" ]; then
            local profile_args=("${cargo_profile_args[@]}")
            local row_profile_dir="$profile_dir"
            # A platform with a profile CARVE-OUT is built at it, whoever calls
            # this builder: NuttX (its flat image miscompiles at any
            # `lto = "off"` profile, phase-285 W5, riscv too) and FreeRTOS QEMU
            # (an M3 under emulation misses zenoh-pico's handshake window at a
            # light optimisation). ONE mapping, `nros_cargo_platform_profile`,
            # which reads the table the test-side resolvers read
            # (`nros_cargo_profile::platform_profile`), so the build and the
            # lookup cannot disagree (#156).
            #
            # This was a NuttX-only branch. FreeRTOS reached its carve-out only
            # through the caller's `NROS_CARGO_PROFILE`, which the old leaf
            # fixture recipe set. When the Rust examples became workspace rows
            # (phase-535 W3, phase-531 W6), `build-workspace-fixtures` called
            # this without it, so the FreeRTOS Rust entries were built at the
            # ambient profile while every test looked under `nros-minsizerel`:
            # nightly 43679672304's FreertosMps2 Rust cells were all MISSING.
            local plat_profile
            plat_profile="$(nros_cargo_platform_profile "$platform")"
            if [ "$plat_profile" != "$(nros_cargo_profile_name)" ]; then
                # `nros_cargo_profile_args_for`, NOT the raw `_nros_profile_query`:
                # the table stores the flags as one string, so mapfiling the raw
                # query yields a single argv element `--profile nros-minsizerel`
                # and cargo rejects it. Every other path here goes through an
                # accessor that splits.
                mapfile -t profile_args < <(nros_cargo_profile_args_for "$plat_profile")
                row_profile_dir="$(_nros_profile_query dir "$plat_profile")"
            fi
            local extra_args=()
            if [ -n "$cargo_extra" ]; then
                read -r -a extra_args <<< "$cargo_extra"
            fi
            if [ -n "$image" ]; then
                # phase-383 W9.b — a MIGRATED row. The entry package is
                # generated, so the row names the image and `nros build` does
                # discovery, the generated root, the entry and the handoff. The
                # native args after `--` reach cargo verbatim, which is how the
                # fixture keeps its own profile and target-dir: the image
                # deliberately declares no `profile`, so there is exactly one
                # `--profile` on the command line.
                # QUALIFIED — see the note in the cargo branch below: an image
                # id can be declared by more than one bringup in a workspace.
                local qual_image="$(basename "$bringup"):$image"
                nros_warm_leaf_cache "$(pwd)" "$qual_image"
                local nros_args=(build "$qual_image" --workspace . --offline --)
                nros_args+=("${profile_args[@]}")
                if [ -n "$target_dir" ]; then
                    nros_args+=(--target-dir "$target_dir")
                fi
                nros_args+=("${extra_args[@]}")
                echo "     nros ${nros_args[*]}"
                "$nros_cli" "${nros_args[@]}" || {
                    rc=$?
                    echo "  !! $id: nros build failed (rc=$rc); the row's artifact is NOT current (issue 1961)" >&2
                    return "$rc"
                }
            else
                # phase-445 W4/W5 (RFC-0098 D1/D9) — a cargo workspace row MUST
                # name its `image`. This branch used to `cargo build -p <entry>`
                # inside a GENERATED `<ws>/Cargo.toml`, exporting the image's
                # `NROS_DECLARED_*` facts for that one invocation. A workspace has
                # no root build file now, so there is nothing to `-p` into, and
                # the facts live in the image's `build/<coord>/<entry>/
                # nros-cargo.toml` — one carrier, which `nros build` writes and
                # hands cargo with `--config`, hand-written entry or generated.
                echo "  !! $id: a cargo workspace row must name its \`image\` (fixtures.toml)." >&2
                echo "     \`entry = \"$entry\"\` with no image asks for \`cargo build -p\` inside a" >&2
                echo "     workspace root, and a workspace has none (RFC-0098 D9). Name the image" >&2
                echo "     whose \`<image>_entry\` this is; a hand-written \`src/$entry\` still builds." >&2
                return 2
            fi

            local out_root="${target_dir:-target}"
            echo "     built: $dir/$out_root/$row_profile_dir/$entry"

            # phase-413 W2 — the stack floor, on the lane that never had it.
            #
            # `check-stack-floor.py` has run over `[[fixture]]` rows since
            # phase-392 (`fixtures-build.sh`); this script contained the string
            # "stack" zero times. So the esp32 WORKSPACE entry linked with
            # 18,444 B of stack against a 32,768 B floor — 128 B below the size
            # at which issue 1052's talker faulted — and the nightly cell died
            # with `Exception 'Instruction access fault'`, `ra` holding keyexpr
            # bytes: a saved return address overwritten, which is exactly the
            # documented esp32 mode (`.stack` is the linker leftover after
            # `.bss`, no runtime overflow guard). Three sibling images WERE
            # gated. Issue-0196: the gate's coverage was narrower than its rule.
            #
            # `--board-for-row` because the row's path spells the PLATFORM and
            # the gate's path sniff looks for the BOARD; an unmapped platform
            # RAISES rather than passing, so a new one is a decision.
            #
            # `-print -quit`, NOT `| head -1`, and ROOTED AT THE REPO ROOT.
            # `$dir` is repo-root-relative (`examples/workspaces/rust`) while
            # this function runs with the WORKSPACE as CWD, so the original
            # line handed `find` a DOUBLED path
            # (`examples/workspaces/rust/examples/workspaces/rust/...`) that has
            # never existed on any host. `find` exits 1, `2>/dev/null` discards
            # the reason, and `set -euo pipefail` takes the script down with no
            # message of its own -- `error: recipe build-workspace-fixtures
            # failed on line 234` and nothing else.
            #
            # The earlier fix here read that fingerprint as SIGPIPE (a `find`
            # still writing when `head` exits) and swapped in `-print -quit`.
            # MEASURED 2026-09-09, that cause never existed: with the doubled
            # path `find` exits 1 before writing a byte, so `head` never leaves
            # early and there is no SIGPIPE to take -- and `pipefail` fails the
            # pipeline on find's own 1 regardless. Running the pre-`-quit` form
            # under `set -euo pipefail` against the doubled path dies
            # identically. `-quit` stays because it is the better shape, not
            # because it fixed anything.
            #
            # So this gate had NEVER RUN, and this build had never got past
            # here, from the day the block landed (2026-09-07) -- which is why
            # the live-peer lane could not reach a single cell.
            #
            # `|| true` because an ABSENT elf is a legitimate state that the
            # `[ -n ... ]` below already handles; it must not be a silent abort.
            local _sf_elf
            _sf_elf="$(find "$NROS_REPO_ROOT/$dir/$out_root" -type f -name "$entry" \
                -path "*/$row_profile_dir/*" -print -quit 2>/dev/null || true)"
            if [ -n "$_sf_elf" ]; then
                python3 "$NROS_REPO_ROOT/scripts/check-stack-floor.py" \
                    --board-for-row "$platform" "$_sf_elf"
            fi
        else
            [ -n "$build_subdir" ] || {
                echo "workspace fixture '$id' is missing build_subdir for CMake build" >&2
                return 2
            }
            local cmake_args=()
            if [ -n "$defs" ]; then
                read -r -a cmake_args <<< "$defs"
            fi
            cmake_args+=(
                "-DNROS_CLI_BIN=$nros_cli"
                "-D_NANO_ROS_CODEGEN_TOOL=$nros_cli"
            )

            if [ -n "$image" ]; then
                # phase-383 W10.a — a MIGRATED cmake row. `nros build` writes
                # the root (with the entry EMITTED into it, W4.b), configures
                # and builds. The row's `build_subdir` names where that lands,
                # `build/<coord>/cmake`, so the artifact locator below and the
                # test-side resolver keep reading one manifest fact.
                # The row's `cmake_defs` reach the generated configure as
                # native args. They carry facts no image declares and no board
                # knows — `NROS_ENTRY_LOCATOR = "tcp/10.0.2.2:8330"` is the QEMU
                # host address this fixture's peer listens on, which is a
                # property of the TEST, not of the program.
                # QUALIFIED `<bringup>:<image>`. A workspace may declare the
                # same image id in more than one bringup — `realtime-c` has
                # `demo_bringup:linux` and `smp_bringup:linux` — and an
                # unqualified name is then ambiguous and refused. The row
                # already names its bringup, so qualifying costs nothing and is
                # unambiguous everywhere, including single-bringup workspaces.
                local qual_image="$(basename "$bringup"):$image"
                nros_warm_leaf_cache "$(pwd)" "$qual_image"
                local nros_args=(build "$qual_image" --workspace . --offline)
                if [ -n "$defs" ]; then
                    local def_args=()
                    read -r -a def_args <<< "$defs"
                    nros_args+=(-- "${def_args[@]}")
                fi
                echo "     nros ${nros_args[*]}"
                "$nros_cli" "${nros_args[@]}" || {
                    rc=$?
                    echo "  !! $id: nros build failed (rc=$rc); the row's artifact is NOT current (issue 1961)" >&2
                    return "$rc"
                }
                # RFC-0071 D19 — an image naming an OWNED entry builds that
                # package as a subdirectory of the root (`pkg/<name>`), and
                # its executables are its own CMakeLists.txt's.
                local generated_entry
                generated_entry="$(printf '%s' "$image" | tr -- '-./' '___')_entry"
                if [ "$entry" != "$generated_entry" ] && [ -d "$build_subdir/pkg/$entry" ]; then
                    echo "     built: $dir/$build_subdir/pkg/$entry (owned entry)"
                    nros_prune_cargo_intermediates "$build_subdir" "$(nros_row_keep_cargo "$id")"
                elif [ -x "$build_subdir/$entry" ]; then
                    echo "     built: $dir/$build_subdir/$entry"
                    nros_prune_cargo_intermediates "$build_subdir" "$(nros_row_keep_cargo "$id")"
                else
                    # A generated entry lands at the TOP of the cmake binary
                    # dir, not under `src/<entry>/` — it is emitted by the root
                    # rather than being a subdirectory package. Missing means
                    # the emit did not happen, which is silent otherwise: the
                    # node libraries still build and the lane still goes green
                    # over a fixture with no executable (W4.b was checked off in
                    # exactly that state).
                    echo "  !! $id: nros build produced no '$entry' in $dir/$build_subdir" >&2
                    return 2
                fi
            else

            echo "     cmake -S . -B $build_subdir ${cmake_args[*]}"
            nros_cmake_configure_if_needed . "$build_subdir" "${cmake_args[@]}" || {
                rc=$?
                echo "  !! $id: cmake configure failed (rc=$rc) (issue 1961)" >&2
                return "$rc"
            }

            # phase-263 C2b — on NuttX the entry's real artifact is the NuttX KERNEL ELF
            # produced by the cargo `<entry>_build` custom target (cross arm-none-eabi-gcc link),
            # NOT the cmake `add_executable(<entry>)` — which `nros_board_link_app` marks
            # EXCLUDE_FROM_ALL but whose explicit `--target <entry>` link would still fire on the
            # HOST toolchain and fail (the generated C++ entry TU + component archives reference
            # the cargo-only nros_cpp_* / backend symbols). Target `<entry>_build` so only the
            # cargo path runs (steps that emit + copy the kernel ELF), mirroring the standalone
            # NuttX `all`-build which skips the EXCLUDE_FROM_ALL host exe.
            local build_target="$entry"
            if [ "$platform" = "nuttx" ] || [ "$platform" = "nuttx-riscv" ]; then
                build_target="${entry}_build"
            fi
            echo "     cmake --build $build_subdir --target $build_target"
            cmake --build "$build_subdir" --target "$build_target" || {
                rc=$?
                echo "  !! $id: cmake --build failed (rc=$rc) (issue 1961)" >&2
                return "$rc"
            }
            # The entry executable lands at the canonical
            # `<build>/src/<entry>/<entry>` for every cmake-built workspace, so
            # ask for it directly instead of searching. The old unpruned
            # `find "$build_subdir"` walked the whole build tree once per
            # fixture row — 22.8k of 24.4k files in a cpp workspace are the
            # cargo target dir — and `sort | head -1` picked the
            # lexicographically first match, where `cargo/` sorts BEFORE `src/`:
            # a cargo artifact of the same name would have won over the cmake
            # entry. The fallback (NuttX copies its kernel ELF elsewhere) prunes
            # the three big generated subtrees.
            local built_path
            if [ -x "$build_subdir/src/$entry/$entry" ]; then
                built_path="$build_subdir/src/$entry/$entry"
            else
                built_path="$(find "$build_subdir" \
                    \( -name cargo -o -name _deps -o -name CMakeFiles \) -prune -o \
                    -type f -name "$entry" -perm -111 -print | sort | head -n 1 || true)"
            fi
            if [ -n "$built_path" ]; then
                echo "     built: $dir/$built_path"
            elif [ "$platform" = "nuttx" ] || [ "$platform" = "nuttx-riscv" ]; then
                # "No silent caps": on NuttX the real artifact is the kernel ELF that
                # `${entry}_build`'s cargo cross-link emits and its POST_BUILD step copies
                # to a `$entry`-named executable under $build_subdir (nros-nuttx.cmake).
                # That link can fail WITHOUT `cmake --build` returning non-zero (the failure
                # is not always propagated out of the custom-command/kernel-make layer), so an
                # empty find here means the link silently failed — fail loudly instead of
                # writing an inputsig stamp for a fixture with no bootable image.
                echo "  !! $id: NuttX build produced no '$entry' kernel ELF under $dir/$build_subdir" >&2
                echo "     — the cross-link failed silently (cmake --build returned 0 with no artifact)." >&2
                return 2
            else
                echo "     built target: $entry under $dir/$build_subdir"
            fi
            fi
        fi

        # Issue 3163 -- one spelling, shared with workspace-fixture-stale.sh.
        local stamp_dir
        stamp_dir="$(nros_ws_row_stamp_dir "$lang" "$builder" "$build_subdir" "$target_dir")"
        # Issue 1862 -- a file the build left here unignored is a signature
        # input, so it would re-stale every row built from this dir before
        # this one. Refuse the row rather than stamp it.
        nros_refuse_unignored_writes "$repo_root" "$dir" "$unignored_before" "workspace fixture '$id'" \
            || return 2
        mkdir -p "$stamp_dir"
        bash "$repo_root/scripts/build/workspace-fixture-signature.sh" "$record" \
            > "$stamp_dir/.nros-workspace-fixture.$id.inputsig"
    ) &
    wait "$!" || row_rc=$?
    rm -f "$unignored_before"
    echo "     row-time: $id $((SECONDS - row_t0))s"
    return "$row_rc"
}

# Unit-worker re-entry (parallel fan-out below): when NROS_WS_RECORDS_FILE is
# set, this invocation IS one build-unit worker — build the file's records
# serially (they write a common build tree or generated entry, which is what
# put them in one unit — see `workspace-fixture-units.py`) and exit.
if [ -n "${NROS_WS_RECORDS_FILE:-}" ]; then
    while IFS= read -r record; do
        [ -n "$record" ] || continue
        nros_ws_row "$record"
    done < "$NROS_WS_RECORDS_FILE"
    exit 0
fi

mapfile -t all_records < <(manifest)
live_records=()
for record in "${all_records[@]}"; do
    [ -n "$record" ] && live_records+=("$record")
done

if [ "${#live_records[@]}" -eq 0 ]; then
    # Issue 0406 — this used to print one line and exit 0 for every reason at
    # once, including a typo'd id that nothing could ever build. The guard
    # keeps the benign sweep miss quiet-ish and fails the invocation errors.
    if [ -n "$id_filter" ]; then
        # shellcheck source=scripts/build/fixture-id-guard.sh
        source "$repo_root/scripts/build/fixture-id-guard.sh"
        # Issue 0439 — same reconciliation as `fixtures-build.sh`, via the same
        # helper. This builder has the identical shape (`--id` can set
        # `id_filter_source=flag`, and it honours `--coords-from`), so it carried
        # the identical latent bug; it simply had no lane-narrowed `--id` caller
        # yet. Fixed with the reported site rather than after it reappears here.
        if nros_fixture_id_out_of_lane "$id_filter" \
            "$([ "${#coords_args[@]}" -gt 0 ] && echo 1 || echo 0)" \
            "$(manifest_unnarrowed)" "${platform}${lang_filter:+/$lang_filter}"; then
            exit 0
        fi
        nros_fixture_id_no_match \
            "$id_filter" "${id_filter_source:-env}" workspace_fixture \
            "$platform" "$lang_filter"
        exit 0
    fi
    echo "No workspace fixtures matched platform=$platform${lang_filter:+ lang=$lang_filter}."
    exit 0
fi

if [ "$plan_only" = "1" ]; then
    printf '%s\n' "${live_records[@]}" | python3 "$repo_root/scripts/build/workspace-fixture-units.py" plan
    exit 0
fi

# Distinct workspace dirs, order-preserving (field 3 of the \x1f record).
group_dirs=()
for record in "${live_records[@]}"; do
    IFS=$'\x1f' read -r _ _ dir _ <<< "$record"
    seen=0
    for g in "${group_dirs[@]:-}"; do [ "$g" = "$dir" ] && seen=1 && break; done
    [ "$seen" = "1" ] || group_dirs+=("$dir")
done

# issue 0649 — one `nros configure` per workspace DIRECTORY, before the rows fan out.
#
# `group_dirs` already exists for the shared cargo group, and it is exactly the
# right set: sync's outputs (generated msg crates, the patch config, resolved
# models) are per-workspace and do not vary by the row coordinate. Running it
# per row asked the same question up to 22 times for one directory.
#
# Serial and in the parent, mirroring the pre-pass in `fixtures-build.sh`: a
# user runs `nros configure` once and then builds, which is what this lane is
# supposed to be simulating.
#
# B16 -- and only the IMAGES these rows build, in a workspace. A bare
# `nros configure` configures every image the workspace declares (RFC-0120 D2),
# and an image that cannot configure on this host is left UNSTAMPED so the next
# configure retries it (`cmd/configure.rs`, Ruling R22). On a host with no
# Zephyr SDK the rust workspace's Zephyr images never stamp, so a caller running
# this script once per row (live-peer's host job) re-ran the whole workspace's
# configure for every row: 91-133 s a language-workspace row, 106-121 min of
# run 44456527279's 226-min loop, for rows whose own build took 3-45 s.
# Naming the image (`--image <bringup>:<id>`) scopes the currency check and
# stages 2-4 to it; C1 (the workspace's sync) still runs. `--image` takes ONE
# image, so only an invocation building exactly one image of a workspace names
# it -- which is the per-row caller this cost; a run over many rows of one
# workspace configures once anyway. A single-package LEAF (1-2 s) keeps the
# bare form, as does a workspace row that names no image.
nros_dir_is_leaf() {
    [ -f "$1/system.toml" ] && { [ -f "$1/Cargo.toml" ] || [ -f "$1/CMakeLists.txt" ]; }
}
configure_images_for() {
    local want="$1" record id lang dir bringup entry build_subdir target_dir codegen_out
    local defs envstr cargo_extra board conf_files image builder out=()
    for record in "${live_records[@]}"; do
        IFS=$'\x1f' read -r id lang dir bringup entry build_subdir target_dir codegen_out defs envstr cargo_extra board conf_files image builder <<< "$record"
        [ "$dir" = "$want" ] || continue
        [ -n "$image" ] || return 1
        out+=("$(basename "$bringup"):$image")
    done
    [ "${#out[@]}" -gt 0 ] || return 1
    printf '%s\n' "${out[@]}" | sort -u
}
for dir in "${group_dirs[@]:-}"; do
    [ -n "$dir" ] || continue
    [ -d "$repo_root/$dir" ] || continue
    configure_named=()
    if ! nros_dir_is_leaf "$repo_root/$dir" \
        && images="$(configure_images_for "$dir")" \
        && [ "$(printf '%s\n' "$images" | wc -l)" -eq 1 ]; then
        configure_named=(--image "$images")
    fi
    echo "  -> nros configure $dir${configure_named[*]:+ ${configure_named[*]}}"
# phase-367 W5 — `--no-provider-index`: this driver never READS
# `<ws>/build/nros/providers.json`. cmake keeps its own index at
# `${CMAKE_BINARY_DIR}/nros-providers.json` and reads it THROUGH the CLI, and
# no caller points `nano_ros_load_providers(INDEX …)` at the sync-written one.
# Writing it costs the underlay scan — 28 %% of a warm sync after W1/W2
# (0.095 s -> 0.068 s), across ~101 syncs a build.
    ( cd "$repo_root/$dir" && "$nros_cli" configure --no-provider-index "${configure_named[@]}" >/dev/null )
done

# Issue 1419 -- every census this platform's cross configures will check,
# taken BEFORE the rows fan out (serial, in the parent, after the sync above).
# A no-op under `build-test-fixtures`, which took them all before any platform
# stage started -- `scripts/build/census-prepass.sh` says why that order is the
# race-free one.
bash "$repo_root/scripts/build/census-prepass.sh" --only images --platform "$platform" \
    ${lang_filter:+--lang "$lang_filter"} ${id_filter:+--id "$id_filter"}

# phase-535 W3 — the BUILD UNITS: rows joined when they write a common build
# tree or generated entry (`workspace-fixture-units.py` states the rule and
# tests it). Units are independent of each other; rows inside one stay serial.
# This used to be one group per workspace DIRECTORY, which serialised every row
# of a workspace — fine at 2-3 rows, and 63 % slower than the leaves it replaced
# once the phase-535 pilot put 9-11 images in one workspace.
mapfile -t unit_lines < <(printf '%s\n' "${live_records[@]}" \
    | python3 "$repo_root/scripts/build/workspace-fixture-units.py" group)
[ "${#unit_lines[@]}" -eq "${#live_records[@]}" ] || {
    echo "workspace-fixtures-build.sh: unit partition returned ${#unit_lines[@]} of ${#live_records[@]} rows" >&2
    exit 2
}
# Issue 2840 (c2) — the class ORDER: a unit holding the first row of a build
# class leads it, and every other unit with a row of that class waits for its
# leader, so the leaves of one class do not each hold a pool slot while they
# queue on cargo's lock of their shared build dir. `workspace-fixture-units.py`
# states the rule and its self-test keeps it.
declare -A unit_after=()
while IFS=$'\t' read -r au aleaders; do
    [ -n "$au" ] || continue
    unit_after[$au]="$aleaders"
done < <(printf '%s\n' "${live_records[@]}" \
    | python3 "$repo_root/scripts/build/workspace-fixture-units.py" after)
unit_count=0
for line in "${unit_lines[@]}"; do
    u="${line%%$'\t'*}"
    if [ "$((u + 1))" -gt "$unit_count" ]; then unit_count=$((u + 1)); fi
done

# shellcheck source=scripts/build/jobserver-pool.sh
source "$(dirname "${BASH_SOURCE[0]}")/jobserver-pool.sh"
pinned_make="$(nros_pinned_make)" || pinned_make=""
use_pool=0
if [ "${NROS_JOBSERVER:-}" != "1" ] && [ "$unit_count" -gt 1 ] && [ -n "$pinned_make" ]; then
    use_pool=1
fi

if [ "$use_pool" != "1" ]; then
    # Serial walk: under an inherited jobserver (NROS_JOBSERVER=1) the child
    # tools already share the outer token pool; without pinned make 4.4 the
    # exported CMAKE_BUILD_PARALLEL_LEVEL gives each build its width.
    for record in "${live_records[@]}"; do
        nros_ws_row "$record"
    done
    exit 0
fi

# Issue 1638 — the pool's CHILDREN must find the same make by NAME. A cmake
# "Unix Makefiles" leaf caches whatever `gmake`/`make` PATH resolves at its
# first configure as `CMAKE_MAKE_PROGRAM`, and the build tool it then runs is
# a CLIENT of this pool's fifo jobserver. The system make 4.3 cannot parse
# `--jobserver-auth=fifo:` and every group dies with `gmake[1]: *** internal
# error: invalid --jobserver-auth string`. It worked only while an inherited
# PATH happened to put a make 4.4 first — on this host, the MAIN checkout's
# `third-party/make`, which the re-rooting rule now drops from a worktree's
# PATH. `fixture-make-driver.sh` and `build-all-jobserver.sh` already prepend
# the pinned tools; this is the third driver of the same pool, and it did not.
export PATH="$(nros_pinned_tool_path_prefix "$pinned_make"):$PATH"

# Parallel fan-out — one make target per BUILD UNIT (rows within a unit stay
# serial inside their worker), scheduled by pinned make 4.4's fifo jobserver
# with the full NROS_BUILD_JOBS budget as the token pool. The
# recipes run bare `cmake --build`/`cargo build` (CMAKE_BUILD_PARALLEL_LEVEL
# is unset for the pool path), so every ninja/cargo joins the pool and total
# concurrency stays at the budget no matter how many groups run at once.
pool_jobs="${NROS_BUILD_JOBS:-$(nproc 2>/dev/null || echo 8)}"
# phase-334 W2.b step 2 — the make-scratch root comes from the ONE derivation
# (RFC-0070 R3). NROS_BUILD_LOG_DIR still wins when set, because a caller that
# redirected its logs meant the scratch to follow them; what changes is that the
# FALLBACK is derived rather than a second spelling of "$repo_root/build".
work_root="${NROS_BUILD_LOG_DIR:-$(nros_build_root)}/workspace-fixtures-make"
mkdir -p "$work_root"
stamp="$(date +%Y%m%d-%H%M%S)-$$"
makefile="$work_root/ws-$platform-$stamp.mk"
group_targets=()
for ((gi = 0; gi < unit_count; gi++)); do
    group_file="$work_root/ws-$platform-$stamp-group-$gi.records"
    : > "$group_file"
    gdesc=""
    for line in "${unit_lines[@]}"; do
        [ "${line%%$'\t'*}" = "$gi" ] || continue
        record="${line#*$'\t'}"
        printf '%s\n' "$record" >> "$group_file"
        IFS=$'\x1f' read -r rid _ rdir _ <<< "$record"
        if [ -z "$gdesc" ]; then gdesc="$rdir: $rid"; else gdesc="$gdesc $rid"; fi
    done
    group_targets+=("ws-group-$gi|$group_file|$gdesc")
done

{
    printf '# Generated by workspace-fixtures-build.sh (%s build units)\n' "$unit_count"
    printf 'SHELL := /bin/bash\n'
    printf '.SHELLFLAGS := -eu -o pipefail -c\n'
    printf '.DELETE_ON_ERROR:\n'
    printf '.PHONY: all'
    for spec in "${group_targets[@]}"; do
        printf ' %s' "${spec%%|*}"
    done
    printf '\n\nall:'
    for spec in "${group_targets[@]}"; do
        printf ' %s' "${spec%%|*}"
    done
    printf '\n\n'
    for spec in "${group_targets[@]}"; do
        tgt="${spec%%|*}"
        rest="${spec#*|}"
        gfile="${rest%%|*}"
        gdir="${rest#*|}"
        gi="${tgt#ws-group-}"
        printf '%s:' "$tgt"
        for lu in ${unit_after[$gi]:-}; do printf ' ws-group-%s' "$lu"; done
        printf '\n'
        # Only pass filters that are actually SET. This used to interpolate
        # `%q %q` unconditionally, sending two EMPTY positional arguments on the
        # common path (no lang, no id). Harmless while the callee read
        # `lang_filter="${2:-}"`; fatal the moment the parser got strict
        # (cf3a362d6 / issue 0406): the empty string is not `--*`, so it was
        # consumed as the lang filter, and the second empty string fell through
        # to `*)` — "unknown option: " with nothing after the colon.
        # `just linux build-workspace-fixtures` failed outright on main.
        #
        # A stricter parser meeting a caller that always passed placeholders is
        # the entire bug, and the fix belongs on the caller: it should never
        # have been sending arguments it did not have.
        printf '\t+@echo "== workspace unit: %s =="; env -u CMAKE_BUILD_PARALLEL_LEVEL NROS_WS_RECORDS_FILE=%q bash %q %q' \
            "$gdir" "$gfile" "$0" "$platform"
        # Explicit `if`, not `[ … ] && printf`: under `set -e` a failing test
        # in an AND-list is a non-zero status that aborts the script, and the
        # common path is exactly the one where both tests fail.
        if [ -n "${lang_filter:-}" ]; then printf ' %q' "$lang_filter"; fi
        if [ -n "${id_filter:-}" ]; then printf ' --id %q' "$id_filter"; fi
        printf '\n\n'
    done
} > "$makefile"

# phase-535 W3 — a stage running beside another under one outer pool joins it
# (`nros_inherited_jobserver`) rather than opening a second scheduler.
mapfile -t pool_make_args < <(nros_pool_make_args "$pool_jobs")
pool_env_unset=()
if nros_inherited_jobserver; then
    pool_desc="joined the inherited fifo pool"
else
    pool_desc="pool=$pool_jobs (fifo)"
    pool_env_unset=(-u MAKEFLAGS -u CARGO_MAKEFLAGS)
fi
echo "workspace-fixtures-build: ${#live_records[@]} row(s) in $unit_count build unit(s) over ${#group_dirs[@]} workspace(s), $pool_desc"
# issue 0762 — THIS is the make that outlived its launcher on 2026-08-23,
# still building for ten minutes after the top-level `just` was killed. Under
# the guard it shares the outermost launcher's process group (passthrough), and
# when invoked directly it becomes that group itself.
source "$repo_root/scripts/build/subtree-guard.sh"
# issue 1403 — the stall watchdog sits INSIDE the guard, so the guard's group
# still reaches make and the watchdog kills only make's own descendants.
nros_guard_exec workspace-fixtures \
    python3 "$repo_root/scripts/build/make-stall-watchdog.py" \
    --label "workspace-fixtures $platform" --diag-dir "$work_root" -- \
    env "${pool_env_unset[@]}" "$pinned_make" "${pool_make_args[@]}" -f "$makefile"
rm -f "$makefile" "$work_root/ws-$platform-$stamp"-group-*.records
