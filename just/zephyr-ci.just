# Build all example binaries used as test fixtures (Rust + C + C++).
#
# `west build` is ~3 s of pure overhead per example even on a no-op
# rebuild (python startup + cmake reconfigure walk), but broad parallel
# fan-out against one Zephyr workspace has proven racy in practice
# (hung ninja children and follow-up rebuild cascades). Default to one
# west build at a time (NROS_ZEPHYR_BUILD_JOBS=1) — that's the racy
# axis — but each build's ninja runs parallel (NROS_ZEPHYR_NINJA_JOBS
# defaults to nproc/4; intra-build ninja parallelism is standard,
# non-racy Zephyr usage). Raise NROS_ZEPHYR_BUILD_JOBS only when the
# workspace is known to tolerate concurrent west builds.
#
# Phase 165.perf — sccache is now ENABLED by default (it routes the
# C/C++ compiler through sccache via CMAKE_*_COMPILER_LAUNCHER below).
# The repeated cost here is picolibc (~1300 objects) + the Zephyr
# kernel rebuilt fresh per example; same-RMW examples share an
# identical prj overlay → identical autoconf.h → those objects become
# cache hits. sccache falls back to a direct compile on anything
# uncacheable, so it's safe even at the serial default. Set
# `NROS_ZEPHYR_SCCACHE_DISABLE=1` to opt back out.
[group("full-matrix")]
build-fixtures:
    #!/usr/bin/env bash
    bash scripts/dev/deprecated-scope-alias.sh zephyr build-fixtures "just build zephyr"
    set -e
    # issue 1395 — WHICH CHECKOUT'S WORKSPACE IS THIS, asked before the first
    # west build rather than fifteen minutes into one.
    #
    # A module cannot depend on a root recipe, so this is a call rather than a
    # dependency — but it is the SAME `_require-owned-provisioned-roots`
    # `build-test-fixtures` and `build-test-fixtures-leaves` depend on, running
    # the same script. It is here as well as there because `just build zephyr`
    # (the platform arm of `_build-scope`, and what `live-peer.yml` runs)
    # reaches this lane through NEITHER of those, as do the filtered
    # `just/zephyr-dev.just` convenience recipes.
    #
    # FIRST in the body, ahead of `nros_ensure_central_patch` — measured: that
    # line invokes `nros`, so on a foreign workspace the lane died at the
    # phase-431 ownership guard instead, reporting `this nros does not belong to
    # the checkout` and naming a BINARY. That is issue 1253's original complaint
    # verbatim, and a guard that runs after it replaces nothing.
    #
    # Before `nros_lane_platform`, therefore, which costs nothing: an
    # unprovisioned host resolves no root here, exits 0, and still reaches its
    # own SKIPPED verdict below (issue 0599). A FOREIGN workspace is not a skip
    # — exit 1 takes the lane down whether it was NAMED or INCLUDED, because an
    # image built against it is not a fact about this tree.
    just _require-owned-provisioned-roots
    source scripts/build/cargo.sh
    # issue 1038 — the central `nros-patch.toml` this lane's Rust leaves
    # `include`, made EXPLICIT. This lane already got the file, but only as a
    # side effect of `workspace-fixtures-build.sh` running `nros configure` somewhere
    # earlier; `threadx-riscv64` had no such neighbour and died at manifest
    # parse. An inherited artifact is a working lane, not a declared dependency.
    # Idempotent — a process spawn when the file is already current.
    nros_ensure_central_patch
    # issue 0599 — SKIPPED is its own verdict. These two used to `exit 0`, so a
    # host with no Zephyr workspace got `== zephyr == OK` for a lane that built
    # nothing, and the four west-owned compile-check fixtures went missing
    # twenty minutes downstream instead of being reported here.
    source scripts/build/lane-skip.sh
    # phase-411 W2 — this recipe IS the zephyr platform lane, so `just zephyr
    # build-fixtures` on an unprovisioned host FAILS with the remedy below
    # instead of reporting SKIPPED. Reached through the fixture fan-out
    # (`NROS_LANE_INCLUDED` set) it still skips, and is still reported.
    nros_lane_platform zephyr
    trap 'for pid in $(jobs -pr); do kill "$pid" 2>/dev/null || true; done; wait; exit 130' INT TERM
    # issue 0698 follow-up — the Zephyr venv is this lane's, not the session's.
    source scripts/build/zephyr-python.sh
    nros_zephyr_activate
    if ! command -v west >/dev/null 2>&1; then
        nros_lane_skip "west not found — install it, or provision with \`just zephyr setup\`"
    fi
    workspace="$(realpath {{ZEPHYR_WORKSPACE}} 2>/dev/null || echo "")"
    if [ -z "$workspace" ] || [ ! -d "$workspace/zephyr" ]; then
        nros_lane_skip "{{ZEPHYR_WORKSPACE}} not set up, run \`just zephyr setup\`"
    fi
    # Phase 180.B — examples read the ROS interface package dirs from env
    # (no more hardcoded /opt/ros/humble/share/* PKG_DIR). Default to the
    # stock Humble install; override per package if your ROS lives elsewhere.
    # phase-327 / issue 0368 — one ladder for EVERY interface dir (fix the
    # class, not the first symptom: std_msgs was fixed alone and the next
    # fixture died on example_interfaces): prefer the ROS install, fall back
    # to the BUNDLED share tree so the cyclone zephyr cells configure on a
    # ROS-less host (the /opt/ros defaults used to bake dead .msg paths into
    # build.ninja).
    _nros_iface_dir() {
        # $1 = env var name, $2 = package name
        if [ -z "$(eval echo "\${$1:-}")" ]; then
            if [ -d "/opt/ros/humble/share/$2" ]; then
                export "$1=/opt/ros/humble/share/$2"
            else
                export "$1=$PWD/packages/cli/interfaces/$2"
            fi
        fi
    }
    _nros_iface_dir NROS_STD_MSGS_DIR std_msgs
    _nros_iface_dir NROS_EXAMPLE_INTERFACES_DIR example_interfaces
    _nros_iface_dir NROS_BUILTIN_INTERFACES_DIR builtin_interfaces
    _nros_iface_dir NROS_UNIQUE_IDENTIFIER_MSGS_DIR unique_identifier_msgs
    _nros_iface_dir NROS_ACTION_MSGS_DIR action_msgs
    # Phase 180.A — 4.4 line: run west via the Python 3.12 venv (find_package
    # Python3>=3.12) and skip the 3.7-only patch set. The proven 4.4 fixture
    # subset is zenoh native_sim, which needs none of these patches (NSOS
    # multicast/recvmsg re-anchors are Tasks 5-6, only the cyclonedds path).
    # issue 0087 — the host-toolchain export used to live here (version-keyed,
    # so only 4.4). It is now set per-leaf in zephyr-fixture-run-one.sh, keyed
    # on the native_sim BOARD, so 3.7's native_sim subset is SDK-free too while
    # real embedded boards stay SDK-gated.
    # Issue 2821 — the 4.4 venv used to be prepended here from a just variable
    # keyed on the version string. `nros_zephyr_activate` above now resolves
    # the line's interpreter against the floor its own tree states, so it
    # already put the 4.4 venv first.
    if [ "{{NROS_ZEPHYR_VERSION}}" != "4.4" ]; then
    # Apply Cortex-A9 patches (idempotent; required for the
    # build-dds-a9-{talker,listener} entries below).
    # GitHub #6881 -- one writer at a time on the workspace, released before
    # the build below so a long build does not hold other configures back.
    source scripts/lib/zephyr-patchset.sh
    nros_zephyr_ws_lock "$workspace" || exit 1
    # GitHub #6837 -- never this branch's patches on the shared workspace.
    nros_zephyr_patch_target_ok "$(pwd)" "$workspace" "just/zephyr-ci.just" || exit 1
    bash ./scripts/zephyr/cortex-a9-rust-patch.sh "$workspace"
    # Phase 117.10/13 — add AArch64 Cortex-A/R support to
    # zephyr-lang-rust so the FVP Base_RevC AEMv8-R SMP target
    # (Phase-117 Cyclone DDS reference) builds.
    bash ./scripts/zephyr/aarch64-rust-patch.sh "$workspace"
    # issue 0432 — the gpio pair, without which the `zephyr` crate does not
    # compile for any board with gpio nodes in its devicetree.
    bash ./scripts/zephyr/zephyr-lang-rust-gpio-patch.sh "$workspace"
    # issue 2203 — keep the compiler's builtin include dir out of bindgen.
    bash ./scripts/zephyr/zephyr-lang-rust-bindgen-include-patch.sh "$workspace"
    # GitHub #6757 -- the `zephyr` crate's build script watches `.config`.
    bash ./scripts/zephyr/zephyr-lang-rust-rerun-dotconfig-patch.sh "$workspace"
    # GitHub #6829 -- a stack-sentinel overflow under deferred logging prints.
    bash ./scripts/zephyr/sentinel-log-panic-patch.sh "$workspace"
    # Phase 117.11/13 — add Cortex-R AArch32 (ARMv7-R / ARMv8-R)
    # support to zephyr-lang-rust for the NXP S32Z R52 target.
    bash ./scripts/zephyr/cortex-r-rust-patch.sh "$workspace"
    # Forward each example's per-RMW `EXTRA_CARGO_ARGS` (set by its
    # CMakeLists from the Kconfig RMW overlay) into the cargo build, so a
    # non-default RMW (xrce / cyclonedds) compiles only its own backend
    # instead of the crate's default `rmw-zenoh`. Idempotent.
    bash ./scripts/zephyr/cargo-features-patch.sh "$workspace"
    # Phase 97.4.zephyr-native_sim — patch upstream Zephyr's NSOS
    # to forward `IPPROTO_IP` setsockopt (incl. `IP_ADD_MEMBERSHIP`).
    # Without this the listener can't join `239.255.0.1` host-side
    # and DDS SPDP discovery never closes on `native_sim`.
    bash ./scripts/zephyr/native-sim-ipproto-ip-patch.sh "$workspace"
    # Phase 168.X.fvp — backport upstream Zephyr 4.x's CONFIG_LLEXT_EDK
    # gate as a 3.7-LTS-compatible `if(CONFIG_LLEXT)` wrap. Lets the
    # cyclonedds compile-options closure live alongside host-gcc's
    # minimal toolchain `compiler` property set without tripping the
    # llext-edk gen-expr evaluator.
    bash ./scripts/zephyr/llext-edk-conditional-patch.sh "$workspace"
    nros_zephyr_ws_unlock
    fi
    echo "Building Zephyr test fixtures..."
    # Phase 140 — Zephyr examples consume nano-ros via the Phase 139
    # integration shell (`zephyr/`) under `west build`.
    # No CMAKE_PREFIX_PATH override / install-local pre-step needed;
    # `add_subdirectory(<repo-root>)` invokes Corrosion in-tree.
    nros_root="$(pwd)"
    log_dir="$nros_root/build/zephyr-fixtures"
    mkdir -p "$log_dir"
    # issue 1596 — THIS checkout's build root, never the shared workspace: the
    # build dirs were named by leaf alone inside the workspace, so every worktree
    # configured every other worktree's. One derivation, shared with the test
    # resolvers and the foreign-checkout gate.
    build_root="$(scripts/lib/zephyr-workspace.sh --version "{{NROS_ZEPHYR_VERSION}}" build-root)"
    echo "  build root: $build_root"
    mkdir -p "$build_root"
    toolchain_cache_dir="${NROS_ZEPHYR_TOOLCHAIN_CACHE_DIR:-$nros_root/build/zephyr-cache/ToolchainCapabilityDatabase}"
    mkdir -p "$toolchain_cache_dir"
    ccache_dir="${NROS_ZEPHYR_CCACHE_DIR:-$nros_root/build/zephyr-cache/ccache}"
    ccache_tmpdir="${NROS_ZEPHYR_CCACHE_TEMPDIR:-$nros_root/build/zephyr-cache/ccache-tmp}"
    mkdir -p "$ccache_dir" "$ccache_tmpdir"
    source "$nros_root/scripts/build/jobserver-pool.sh"
    make_bin="$(nros_configure_make)"
    # issue 1638 — only store dirs that EXIST go first, and a missing pin is
    # said out loud with the binary PATH resolves instead. The unconditional
    # prepend was a silent no-op on a host with no store ninja, so the leaf
    # cached whatever `ninja` PATH named (once, another checkout's).
    source scripts/lib/sdk-tool-path.sh
    sdk_tool_prefix="$(nros_sdk_tool_path_prefix make ninja)"
    tool_path="${sdk_tool_prefix:+$sdk_tool_prefix:}$PATH"
    # Phase 178.J — fail/regenerate Zephyr Rust generated crates before
    # scheduling expensive west builds. Direct `just zephyr build-fixtures`
    # is allowed, so do not rely solely on the root `generate-bindings`
    # prerequisite.
    # Phase 214.J.2 — also force regen when the in-tree trait surface
    # (RosAction etc.) drifts since the cached `generated/`, which the
    # mtime-only check above can miss.
    source scripts/build/codegen-stamp.sh
    echo "  → zephyr Rust generated-dir preflight"
    nros_cli="$(nros_cli_bin)"
    # Phase 214.I.2 — fail-loud prereq guard: the preflight loop below
    # invokes `nros configure`, absent from the shipped 0.3.7 release.
    # Probe once; emit `[PREREQ]` + exit 0 if missing.
    nros_require_sync "$nros_cli"
    while IFS= read -r pkg; do
        dir="$(dirname "$pkg")"
        stamp="$dir/build/.nros-ws-sync.stamp"
        # Wipe `generated/` if the trait-surface hash has drifted.
        NROS_REPO_DIR="$(pwd)" nros_codegen_stamp_check_or_wipe "$dir"
        # phase-363 — CONTENT, not mtime. `[ "$pkg" -nt "$stamp" ]` re-armed a
        # sync for every leaf after any rebase, stash or branch switch, because
        # those rewrite tracked files with identical bytes. Same input set
        # (the package.xml), same fail-safe direction; only "changed" now means
        # changed.
        if [ "${NROS_ZEPHYR_GENERATE_RUST_FORCE:-0}" = "1" ] || ! nros_pkg_sync_stamp_fresh "$pkg" "$stamp" || [ ! -d "$dir/generated" ]; then
            echo "    sync: $dir"
            mkdir -p "$dir/build"
            # Issue 2133 -- WITH the source-metadata probe. Issue 0318 passed
            # `--no-metadata` here because the probe then compiled the leaf
            # itself and dragged in the `zephyr` crate. Issue 1603 moved each
            # component into a host-buildable `<leaf>/node/` package, and a
            # zephyr entry's own component is skipped as deploy-bound (the
            # `build-one` branch in zephyr-dev.just dropped the flag for that
            # reason). The flag outlived its cause and cost the probe
            # sidecars `nros dev image west-leaf-sizing` composes from, so every leaf
            # this lane built sized its pools from crate defaults -- the XRCE
            # talker's session allocation then exceeded the heap at boot.
            "$nros_cli" configure "$dir"
            NROS_REPO_DIR="$(pwd)" nros_codegen_stamp_write "$dir"
            # Record the CONTENT the sync was run against, so an identical
            # package.xml reads as fresh however its mtime moved.
            nros_pkg_sync_stamp_current "$pkg" > "$stamp"
        else
            # Issue 2133 -- the stamp covers the package.xml only, so a node
            # SOURCE edit would leave the probe sidecars describing old code.
            # The probe keeps its own freshness ("N already current", ~0.1 s,
            # no file rewritten), so asking it every time is cheap and is the
            # only reader that knows the source moved.
            "$nros_cli" configure "$dir" >/dev/null
        fi
    # `git ls-files`, not `find` — a package.xml is tracked, so this is an index
    # lookup. See scripts/regenerate-bindings.sh for the measurement that motivated
    # the rule (a pruned scan of examples/ cost 7m36s for what git returns in 0.8s).
    # Issue 2133 -- `:(glob)` so `*` stops at a `/`: LEAVES only. A plain
    # pathspec `*` crosses directories and also matched each leaf's
    # `node/package.xml`, and a sync run IN the node rewrites its tracked
    # `Cargo.toml` (`../generated/<pkg>` -> `generated/<pkg>`) until the leaf's
    # own sync, sorted after it, writes it back. The leaf's sync already
    # covers the node: it codegens the `generated/` the node path-deps and
    # writes the node's probe sidecar.
    done < <(git ls-files ':(glob)examples/zephyr/rust/*/package.xml' | sort)
    # Phase 140 — Zephyr C/C++ DDS examples call nros_generate_interfaces()
    # which needs nros-codegen on the host. Cross builds (every Zephyr
    # board target) can't build it with the cross toolchain, so build
    # once with host cargo and pass the absolute path via west -D.
    echo "  → host nros-codegen (cargo)"
    cargo_profile_args="$(nros_cargo_profile_arg_string)"
    nros_cargo_ensure_codegen_c
    codegen_tool="$(nros_cargo_codegen_c_bin)"
    # Phase 165.perf — split the NROS_BUILD_JOBS budget into parallel
    # example builds (BUILD_JOBS) × ninja-per-build. Each example uses
    # an isolated `-d <build_dir>`, so concurrent west builds are safe
    # (the historical raciness was a shared default build dir, since
    # fixed). Default BUILD_JOBS = budget/8 so each concurrent build
    # still gets ~8 ninja jobs for picolibc's parallel compile. Override
    # with NROS_ZEPHYR_BUILD_JOBS (set =1 to fall back to serial).
    zephyr_budget="${NROS_BUILD_JOBS:-8}"
    default_build_jobs=$(( zephyr_budget / 8 )); [ "$default_build_jobs" -lt 1 ] && default_build_jobs=1
    # Remember whether the USER pinned the west-build concurrency: an explicit
    # NROS_ZEPHYR_BUILD_JOBS (e.g. =1, the serial escape hatch) must bound the
    # fifo-jobserver token pool too, while the computed budget/8 split is a
    # FALLBACK-model artifact that must NOT shrink the pool (it throttled the
    # whole family to budget/8 compile processes — 3 of 24 cores here).
    user_build_jobs="${NROS_ZEPHYR_BUILD_JOBS:-}"
    jobs="${NROS_ZEPHYR_BUILD_JOBS:-$default_build_jobs}"
    if ! [[ "$jobs" =~ ^[0-9]+$ ]] || [ "$jobs" -lt 1 ]; then
        echo "Invalid NROS_ZEPHYR_BUILD_JOBS=$jobs; expected positive integer" >&2
        exit 2
    fi
    # Phase 174.A — default `auto`, not `always`. Each build dir is
    # variant-unique (`build-<lang>-<ex>-<rmw>`, fixed board + fixed
    # prj overlay), so its cmake config never changes — `auto` only
    # re-pristines when the cmake inputs actually change, otherwise it
    # rebuilds incrementally. `always` wiped + full-rebuilt every
    # example on every `just zephyr build-fixtures`, so repeated runs
    # (dev inner-loop, warm-dir CI) never went incremental. Set
    # NROS_ZEPHYR_PRISTINE=always to force a clean rebuild.
    pristine="${NROS_ZEPHYR_PRISTINE:-auto}"
    case "$pristine" in
        auto|always|never) ;;
        *)
            echo "Invalid NROS_ZEPHYR_PRISTINE=$pristine; expected auto, always, or never" >&2
            exit 2
            ;;
    esac
    # Phase 165.perf — ninja parallelism WITHIN a single west build is
    # safe (standard Zephyr usage); the documented raciness was only
    # ever about multiple simultaneous west builds (BUILD_JOBS>1) on the
    # shared workspace. Default to the global NROS_BUILD_JOBS budget so
    # picolibc's ~1300 objects compile in parallel. Under
    # `build-test-fixtures` the budget is already pre-divided across the
    # concurrent platforms, so this is the per-platform share; run
    # standalone it's the full budget. NROS_ZEPHYR_NINJA_JOBS overrides.
    default_ninja_jobs=$(( zephyr_budget / jobs )); [ "$default_ninja_jobs" -lt 1 ] && default_ninja_jobs=1
    ninja_jobs="${NROS_ZEPHYR_NINJA_JOBS:-$default_ninja_jobs}"
    if ! [[ "$ninja_jobs" =~ ^[0-9]+$ ]] || [ "$ninja_jobs" -lt 1 ]; then
        echo "Invalid NROS_ZEPHYR_NINJA_JOBS=$ninja_jobs; expected positive integer" >&2
        exit 2
    fi
    # Phase 226.G — the Zephyr one-leaf runner owns nested job behavior:
    # fifo jobserver leaves omit `ninja -j` / CMAKE_BUILD_PARALLEL_LEVEL,
    # while ordinary make fallback uses NROS_ZEPHYR_NINJA_JOBS.
    sccache_disable="${NROS_ZEPHYR_SCCACHE_DISABLE:-0}"
    case "$sccache_disable" in
        0|1) ;;
        *)
            echo "Invalid NROS_ZEPHYR_SCCACHE_DISABLE=$sccache_disable; expected 0 or 1" >&2
            exit 2
            ;;
    esac
    fixture_filter="${NROS_ZEPHYR_FIXTURE_FILTER:-}"
    echo "  concurrency: $jobs; ninja-jobs: $ninja_jobs; pristine: $pristine; sccache-disable: $sccache_disable (logs: $log_dir)"
    if [ -n "$fixture_filter" ]; then
        echo "  fixture-filter: $fixture_filter"
    fi
    if [ -n "${NROS_FIXTURE_ID:-}" ]; then
        echo "  fixture-id: $NROS_FIXTURE_ID (one row; issue 2835)"
    fi

    # Issue 0086 — under the parallel west fan-out (jobs > 1), concurrent
    # cargo → rustup component-ensure calls collide on the shared
    # `~/.rustup/downloads/<hash>.partial` staging file ("could not rename …
    # No such file"), which fails even ALREADY-installed targets' re-verification.
    # Pre-add the rust-std targets the Zephyr fixtures span SERIALLY here, so no
    # concurrent rustup fetch happens during the parallel stage. Idempotent
    # (already-installed → no-op exit 0). A CI image that pre-bakes the targets
    # never downloads; a fresh host downloads once, serially. Serial builds
    # (jobs=1) don't race, so skip.
    if [ "$jobs" -gt 1 ]; then
        # The pinned nightly (the zephyr no_std builds' toolchain) — same source
        # as the root justfile's NIGHTLY (not in this module's var scope).
        _nightly="$(awk '/^channel/ {gsub(/"/,"",$3); print $3; exit}' "$nros_root/tools/rust-toolchain.toml")"
        echo "  → pre-adding rust-std targets serially (issue 0086 rustup race guard, +$_nightly)"
        for _tgt in x86_64-unknown-none armv7a-none-eabi armv7a-none-eabihf; do
            rustup target add --toolchain "$_nightly" "$_tgt" \
                || { echo "rustup target add $_tgt (+$_nightly) failed" >&2; exit 1; }
        done
    fi

    # Phase 225.P.6 — workspace-Entry (Approach A) prep. Provision the
    # workspace message bindings + system bringup glue from the workspace
    # ROOT (not the per-package `examples/zephyr/rust/*` loop above),
    # mirroring the native lane in scripts/build/workspace-fixtures-build.sh.
    # `nros configure` is the platform-agnostic codegen step; `codegen-system`
    # materializes the demo_bringup glue. The west build of the Entry leaf
    # (emitted below via --include-workspace-entry) consumes these.
    # phase-470 W5.a (issue 1288) — guarded on the WORKSPACE, not on the entry
    # package. `examples/workspaces/rust`'s `[image.zephyr]` application is
    # GENERATED now, so `src/zephyr_entry` is gone and a guard naming it would
    # silently stop preparing a workspace that still has two Zephyr images.
    if [ -d examples/workspaces/rust ]; then
        echo "  → workspace-entry prep (nros configure + codegen-system)"
        ( cd examples/workspaces/rust
          "$nros_cli" configure >/dev/null
          "$nros_cli" dev codegen system --bringup src/demo_bringup --out build-fixtures/demo_bringup >/dev/null )
    fi
    # phase-276 W1/W3/W5 (#128) — the capability workspace's three Zephyr
    # Entries (params, lifecycle, qos). Pure-cargo `nros::main!` path: `nros
    # sync` provisions generated/ + the patch table; NO codegen-system (the
    # proc-macro bakes the system + the launch `<param>` initials, same as the
    # native lanes).
    #
    # phase-470 W5.b1 (issue 1288) — guarded on the WORKSPACE, not on an entry
    # package, for the reason W5.a's correction above gives: all three
    # applications are GENERATED now, so `src/zephyr_rust_*_entry` is gone and a
    # guard naming one would silently stop preparing a workspace that still has
    # three Zephyr images. ONE block, because the three it replaces ran the
    # byte-identical `nros configure` on the byte-identical workspace three times.
    if [ -d examples/workspaces/features ]; then
        echo "  → features workspace-entry prep (nros configure)"
        ( cd examples/workspaces/features
          "$nros_cli" configure >/dev/null )
    fi
    # phase-276 W4 — the E2E-safety (CRC) workspace's Zephyr Entry (nros configure only).
    # phase-470 W5.b2 — keyed on the WORKSPACE, not on `src/zephyr_rust_safety_entry`:
    # that package is GONE (its west application is generated), and a guard on a
    # deleted package drops its prep silently. W5.a's note 2.
    if [ -d examples/workspaces/safety ]; then
        echo "  → safety workspace-entry prep (nros configure)"
        ( cd examples/workspaces/safety
          "$nros_cli" configure >/dev/null )
    fi
    # phase-276 W2 / #128 half 2 — the RT-sched-tasks workspace's Zephyr Entry (nros configure only).
    # phase-470 W5.b2 — same correction, same reason: `src/zephyr_entry` is gone here too.
    if [ -d examples/workspaces/realtime-rust ]; then
        echo "  → ws-realtime workspace-entry prep (nros configure)"
        ( cd examples/workspaces/realtime-rust
          "$nros_cli" configure >/dev/null )
    fi
    # issue 1575 — the derived-sched-task C++ workspace's Zephyr Entry. Its sched task table
    # is DERIVED from the SystemModel only `nros configure` writes; no native row
    # syncs this workspace as a side effect, and an unsynced configure refuses.
    if [ -d examples/workspaces/derived-sched-tasks-cpp ]; then
        echo "  → derived-sched-tasks-cpp workspace-entry prep (nros configure)"
        ( cd examples/workspaces/derived-sched-tasks-cpp
          "$nros_cli" configure >/dev/null )
    fi
    # phase-509 P9 -- the three-level workspace, derived the same way.
    if [ -d examples/workspaces/levels-cpp ]; then
        echo "  → levels-cpp workspace-entry prep (nros configure)"
        ( cd examples/workspaces/levels-cpp
          "$nros_cli" configure >/dev/null )
    fi
    # phase-531 W6 — the single-node witnesses migrated in place
    # (`examples/zephyr/<lang>/talker`, the mps2 idle-wake bin) are workspaces
    # too, and `nros build --dry-run` refuses one that was never configured
    # ("this workspace has never been synced"). DERIVED from the manifest's
    # west workspace rows, so a batch that migrates another witness needs no
    # new block here.
    while IFS= read -r ws; do
        [ -d "$ws" ] || continue
        echo "  → witness workspace prep (nros configure): $ws"
        ( cd "$ws" && "$nros_cli" configure >/dev/null )
    done < <(python3 scripts/build/fixtures-manifest.py west-witness-dirs)
    wait $! || { echo "zephyr-ci.just: \`fixtures-manifest.py west-witness-dirs\` failed (issue 2424)" >&2; exit 1; }

    # Issue 1419 -- the census each contracted workspace image's configure will
    # check, taken here, SERIALLY, before the leaves fan out: two leaves of one
    # workspace (`cpp` has `zephyr` and `zephyr_cyclonedds`) would otherwise
    # each build its native image into one tree at once. A no-op under
    # `build-test-fixtures`, which took every census before any stage started.
    bash scripts/build/census-prepass.sh --platform zephyr

    # Issue 2837 -- a stock-template scaffold row's workspace is written by `nros
    # new` into its ignored dir before the leaves are emitted and built. The
    # emitter only PRINTS records (fast gates run it with no CLI), so the step
    # is here, beside the other workspace prep: every Zephyr west platform
    # (`--west`), narrowed by the lane's coordinates and row id like the leaves.
    if ! python3 scripts/build/scaffold-fixtures.py --west --nros "$nros_cli" \
        ${NROS_FIXTURE_ID:+--id "$NROS_FIXTURE_ID"} \
        ${NROS_FIXTURE_COORDS:+--coords-from "$NROS_FIXTURE_COORDS"}; then
        echo "  ✗ a stock-template scaffold could not be written" >&2
        exit 1
    fi

    # Issue 2251 — the allocator's isolation values (router port, Agent port,
    # DDS domain) come from `nros_tests::alloc` through `cell-isolation`; the
    # leaves script no longer computes them. `if !` rather than a bare
    # assignment: under `set -e` a failing `$(…)` assignment dies before any
    # message (issue 1249).
    source scripts/build/fixture-lane.sh
    if ! isolation_table="$(nros_cell_isolation_file)"; then
        echo "  ✗ could not produce the allocator's isolation table (cell-isolation)" >&2
        exit 1
    fi
    zephyr_leaf_args=(
        --zephyr-version "{{NROS_ZEPHYR_VERSION}}"
        --nros-root "$nros_root"
        --build-root "$build_root"
        --codegen-tool "$codegen_tool"
        --make-bin "$make_bin"
        --toolchain-cache-dir "$toolchain_cache_dir"
        --sccache-disable "$sccache_disable"
        --pristine "$pristine"
        --isolation-table "$isolation_table"
    )
    # Same correction, and this one was the expensive half: a guard on
    # `src/zephyr_entry` decides `--include-workspace-entry` for EVERY
    # workspace-entry leaf in the lane — realtime-rust, features x3, safety,
    # robot1 — so deleting one migrated package would have dropped six leaves
    # from the sweep with no message.
    if [ -d examples/workspaces/rust ]; then
        zephyr_leaf_args+=(--include-workspace-entry)
    fi
    if [ -n "$fixture_filter" ]; then
        zephyr_leaf_args+=(--filter "$fixture_filter")
    fi
    # Issue 2987 -- the emitter reads no narrowing from the environment (it is
    # also the inventory whole-manifest gates read), so the lane hands the row
    # id over as a flag, as it does the filter.
    if [ -n "${NROS_FIXTURE_ID:-}" ]; then
        zephyr_leaf_args+=(--fixture-id "$NROS_FIXTURE_ID")
    fi
    normal_records=0
    # Kept until the end: the sched-task-priority check below judges exactly the
    # images THESE records build (field 12 is each leaf's build dir).
    probe_records="$log_dir/records-$$.tsv"
    # A probe that FAILED is not a probe that found nothing. This was
    # `2>/dev/null` with the status read only as a truth value, so a failing
    # leaves script and a filter selecting nothing printed the same line — "no
    # Zephyr fixtures matched" — and live-peer run 34497290149's board job died
    # on it with no way to tell which. Locally the same filter emits its record;
    # whatever failed in CI now says so here, in its own words.
    probe_err="$log_dir/records-$$.err"
    probe_rc=0
    scripts/build/zephyr-fixture-leaves.sh --emit records "${zephyr_leaf_args[@]}" \
        >"$probe_records" 2>"$probe_err" || probe_rc=$?
    # issue 1536 — exit 3 is "the filter selected no LEAF", which is not a
    # failure on its own: the same filter also narrows the compile-check west
    # rows below, and a filter naming one of those (`zephyr_self_pkg_sibling`)
    # legitimately matches no leaf. Whether the filter matched NOTHING AT ALL is
    # decided after both halves have answered.
    if [ "$probe_rc" -eq 3 ] && { [ -n "$fixture_filter" ] || [ -n "${NROS_FIXTURE_ID:-}" ]; }; then
        echo "  (no Zephyr leaf matched the filter — only the west compile-check rows can)"
        : >"$probe_records"
        probe_rc=0
    fi
    if [ "$probe_rc" -ne 0 ]; then
        echo "  ✗ the Zephyr records probe FAILED (exit $probe_rc) — NOT 'no fixtures" >&2
        echo "    matched'. Its stderr:" >&2
        sed 's/^/      /' "$probe_err" | head -30 >&2
        exit 1
    fi
    # issue 1777 — Cyclone leaves this run SELECTED but the emitter could not
    # emit, because no host idlc exists for their configure. They used to be
    # dropped silently. A missing prerequisite of a selected row: a FAILURE when
    # zephyr was named or coordinate-scoped (issue 1758), a reported skip in the
    # unscoped sweep — `nros_lane_skip_note` decides, as on every other lane.
    if _idlc_line="$(grep -m1 '^NROS_ZEPHYR_IDLC_MISSING:' "$probe_err")"; then
        source scripts/lib/host-idlc.sh
        nros_lane_skip_note zephyr "${_idlc_line#NROS_ZEPHYR_IDLC_MISSING: } — $(nros_host_idlc_missing_reason native "they")"
    fi
    if [ -s "$probe_records" ]; then
        normal_records=1
    fi
    # issue 2607 -- every module this checkout's manifest lists, as WEST
    # reports them for the workspace, asked before the first configure. A
    # workspace provisioned before a module joined the manifest fails the board
    # that needs it as a devicetree "No such file", naming nothing. REFUSES
    # only when a board these records build needs the module (the index's
    # `needed_by`); otherwise it warns and the lane stays green, because every
    # board it already built still builds. Field 4 of a record is its board.
    # Exit 78 = nothing to check.
    _boards="$(cut -f4 "$probe_records" | sort -u | paste -sd, -)"
    _mods_rc=0
    python3 scripts/zephyr/check-workspace-modules.py "$workspace" --quiet \
        --boards "$_boards" || _mods_rc=$?
    if [ "$_mods_rc" -ne 0 ] && [ "$_mods_rc" -ne 78 ]; then
        exit 1
    fi

    failures=()
    # issue 1583 — the driver's status is INSPECTED, not fatal here: the
    # sched-task-priority gate at the end of this recipe must still report when a
    # leaf fails, over the leaves that did build. Before, a red leaf ended the
    # recipe first, so on the tier-2 nightly (red at an unrelated leaf every
    # night of 2026-09-27/28) the gate was placed and never produced a verdict
    # — the derived-sched-task red below sat behind it unseen.
    driver_rc=0
    leaf_joblog="$log_dir/sched-task-priority-joblog-$$.tsv"
    if [ "$normal_records" = "1" ]; then
        echo "  → Zephyr fixture make scheduler"
        NROS_ZEPHYR_WORKSPACE="$workspace" \
        NROS_ZEPHYR_TOOL_PATH="$tool_path" \
        NROS_ZEPHYR_MAKE_BIN="$make_bin" \
        NROS_ZEPHYR_BUILD_JOBS="$jobs" \
        NROS_ZEPHYR_JOBSERVER_TOKENS="${user_build_jobs:-$zephyr_budget}" \
        NROS_ZEPHYR_NINJA_JOBS="$ninja_jobs" \
        NROS_ZEPHYR_SCCACHE_DISABLE="$sccache_disable" \
        NROS_ZEPHYR_CCACHE_DIR="$ccache_dir" \
        NROS_ZEPHYR_CCACHE_TEMPDIR="$ccache_tmpdir" \
            scripts/build/zephyr-fixture-make-driver.sh --joblog "$leaf_joblog" \
                "${zephyr_leaf_args[@]}" || driver_rc=$?
    fi
    # issue 0549 — the logging-smoke leaf used to be built HERE by a second
    # recipe, because "it lives under packages/testing/.../bins, not examples/,
    # so it's outside the entries loop above". phase-350 W1 made it a manifest
    # row, which ended that: the leaf goes through the same driver as every
    # other one, honours the same filter, and writes the same
    # `build-logging-smoke` dir the test reads. The second builder is gone.
    if [ ${#failures[@]} -gt 0 ]; then
        printf '  ✗ failed: %s\n' "${failures[@]}"
        exit 1
    fi
    # RFC-0079 §4.1 / issue 0766 — now that `.config` files exist, finish the
    # check `check::sched-task-priority-plan` DEFERS. Zephyr's reserved transport band
    # is derived per image, so this is the only place it CAN be judged, and a
    # deferral nobody discharges is just an unchecked pin with better wording.
    #
    # It judges the images THIS invocation built, named by the records above,
    # never every `build-*/` the workspace happens to hold. Discovery read a
    # SHARED workspace: on the tier-2 runner 40 images, some from before issue
    # 0852 moved the zenoh band to 0-255 (`.config` still saying
    # `READ_PRIORITY=16` -> transport [14, 14]), so pins that pass against every
    # image this run produced failed against images no run of this tree made —
    # three runs red (two on 2026-09-08, one on -10) at a gate the build had
    # already passed. "A gate may only resolve artifacts the job itself builds."
    # (issue 1253)
    #
    # issue 1583 — and it runs RIGHT AFTER the leaves, whatever happens next.
    # It reads only the leaves' `.config`s, yet sat at the END of the recipe,
    # behind west-fixtures (red there on `west_bringup_zephyr_cyclone_user_config`;
    # issue 1536 first blamed `zephyr_self_pkg_sibling`, which was counted ok)
    # and behind any failing leaf, so on the tier-2 nightly it was placed and
    # never produced a verdict. When a leaf failed it judges the leaves that DID
    # build (joblog status `ok`, joined to the records on the leaf id): only
    # images built this run are listed, so `--images-from`'s strict rules still
    # hold for every image it reads. Every status is collected and the recipe
    # fails with the first non-zero one, so no red hides another.
    images_list="$log_dir/sched-task-priority-images-$$.txt"
    if [ "$driver_rc" -ne 0 ]; then
        awk -F '\t' 'NR == FNR { if (FNR > 1 && $3 == "ok") ok[$2] = 1; next }
                      NF >= 12 && $12 != "" && ($2 in ok) { print $12 }' \
            "$leaf_joblog" "$probe_records" >"$images_list"
        n_all="$(awk -F '\t' 'NF >= 12 && $12 != ""' "$probe_records" | wc -l)"
        n_ok="$(wc -l <"$images_list")"
        echo "  ✗ Zephyr fixture build FAILED (exit $driver_rc) — judging the sched-task-priority"
        echo "    plan over the $n_ok of $n_all image(s) that DID build, so that gate still reports:"
    else
        awk -F '\t' 'NF >= 12 && $12 != "" { print $12 }' "$probe_records" >"$images_list"
    fi
    gate_rc=0
    # phase-466 — the verdict is printed here AND repeated where the recipe
    # fails, below. west-fixtures runs in between and prints hundreds of
    # configure lines, so a failing lane's `tail -40` showed only "see its
    # verdict above" and the verdict itself was in a log no job uploads
    # (tier-1 nightly 38213993313: stopped in the build, no reason given).
    gate_out="$log_dir/sched-task-priority-verdict-$$.txt"
    if [ -s "$images_list" ]; then
        python3 scripts/check-sched-task-priority-plan-image.py --images-from "$images_list" \
            >"$gate_out" 2>&1 || gate_rc=$?
        cat "$gate_out"
    else
        echo "    (no leaf built — sched-task-priority-plan-image has no image to judge this run)"
    fi
    rm -f "$images_list" "$probe_records" "$leaf_joblog"
    if [ "$driver_rc" -ne 0 ]; then
        exit "$driver_rc"
    fi
    # zephyr west build-fixtures (issue 0041): build the west bringup fixtures the
    # cli_bringup_zephyr / board_import tests consume, so they don't run west at
    # test time. Self-gates on west/ZEPHYR_BASE; non-fatal (a failed build — e.g.
    # board_import without the FVP SDK — leaves no stamp, and the test deselects/skips).
    # Pass the recipe's resolved workspace through as ZEPHYR_BASE so the script
    # uses the SAME tree these CI builds did (it also self-discovers, but this
    # keeps them in lockstep when NROS_ZEPHYR_WORKSPACE picked a non-default tree).
    # issue 0700 — NO `|| true`, same reasoning as `just/esp32.just`: the
    # builder distinguishes "unprovisioned host, nothing to build" (exit 0) from
    # "attempted and produced nothing" (non-zero), so discarding it here would
    # re-hide exactly the failures that distinction exists to surface. Its
    # status is collected, not discarded: it still fails the recipe below.
    west_rc=0
    ZEPHYR_BASE="$workspace/zephyr" bash scripts/build/west-fixtures.sh || west_rc=$?
    # issue 1536 — the filter narrows BOTH halves, so "matched nothing" is a
    # verdict over both: west-fixtures' exit 3 is "no compile-check row
    # matched", benign when a leaf did and fatal when nothing did (issue 0406).
    if [ "$west_rc" -eq 3 ]; then
        if [ "$normal_records" = "0" ]; then
            echo "  ✗ no Zephyr fixtures matched $(source scripts/lib/fixture-filter.sh && nros_fixture_narrowing)"
            echo "    (neither a [[fixture]] west leaf nor a west [[compile_check_fixture]] row)"
            exit 1
        fi
        west_rc=0
    fi
    if [ "$gate_rc" -ne 0 ]; then
        echo "  ✗ sched-task-priority-plan-image FAILED (exit $gate_rc). Its verdict, less the [ok] images:"
        { grep -v '^  \[ok\]' "$gate_out" || true; } | sed 's/^/    /'
        exit "$gate_rc"
    fi
    if [ "$west_rc" -ne 0 ]; then
        exit "$west_rc"
    fi
    echo "Zephyr test fixtures built successfully."

# Issue 2811 -- build the west compile-check rows that need a Zephyr module the
# west allowlist leaves out (`zephyr_modules = [...]` in examples/fixtures.toml;
# `[zephyr_module.<name>] lines = []` in nros-sdk-index.toml). The row
# `west_s32z270_rtu0_zephyr` needs `hal_nxp` (1.3 GB in a workspace), which is
# why no fresh workspace fetches it. This recipe fetches each module THE ROWS
# name, at the revision the row's board's downstream west fragment
# (`west-downstream.yml`) states, which must be the one this Zephyr tree pins,
# into this checkout's own build root (`scripts/zephyr/fetch-job-module.sh`:
# shallow and sparse, ~60 MB for hal_nxp), names it to the rows' configure, and builds them through
# `west-fixtures.sh`, the west lane's builder. The store workspace is never
# touched. On CI the whole tree is the job's, so the module is the job's too.
#
#   just zephyr build-module-fixtures                 # every such row
#   just zephyr build-module-fixtures west_s32z270_rtu0_zephyr
[group("full-matrix")]
build-module-fixtures id="":
    #!/usr/bin/env bash
    set -euo pipefail
    just _require-owned-provisioned-roots
    source scripts/build/lane-skip.sh
    nros_lane_platform zephyr
    source scripts/build/zephyr-python.sh
    nros_zephyr_activate
    workspace="$(realpath {{ZEPHYR_WORKSPACE}} 2>/dev/null || echo "")"
    if [ -z "$workspace" ] || [ ! -d "$workspace/zephyr" ]; then
        nros_lane_skip "{{ZEPHYR_WORKSPACE}} not set up, run \`just zephyr setup\`"
    fi
    rows="$(python3 scripts/build/fixtures-manifest.py compile-check-modules)"
    if [ -n "{{id}}" ]; then
        rows="$(awk -F'\t' -v id="{{id}}" '$1 == id' <<< "$rows")"
        [ -n "$rows" ] || { echo "build-module-fixtures: no compile-check row \`{{id}}\` names zephyr_modules" >&2; exit 1; }
    fi
    [ -n "$rows" ] || { echo "build-module-fixtures: no compile-check row names zephyr_modules"; exit 0; }
    mod_root="$(bash scripts/lib/zephyr-workspace.sh --version "{{NROS_ZEPHYR_VERSION}}" build-root)/job-modules"
    ids=()
    supplied=""
    while IFS=$'\t' read -r id mods frag; do
        ids+=("$id")
        # The revisions come from the board's downstream west fragment, the
        # file a consumer imports, so this lane builds with what it ships.
        [ -n "$frag" ] || { echo "build-module-fixtures: $id's board ships no west-downstream.yml" >&2; exit 1; }
        for m in ${mods//,/ }; do
            case " $supplied " in *" $m="*) continue ;; esac
            dir="$(bash scripts/zephyr/fetch-job-module.sh "$m" "$mod_root/$m" \
                --zephyr-base "$workspace/zephyr" --manifest "$frag")"
            supplied+="${supplied:+ }$m=$(realpath "$dir")"
        done
    done <<< "$rows"
    filter="^($(IFS='|'; echo "${ids[*]}"))$"
    # The rows build with `nros build --offline`, whose configure probes the
    # workspace's source metadata with an offline cargo. Configure each row's
    # workspace ONLINE first, as the workspace fixture lane does, so the probe
    # finds its git dependencies (a tagged `ros-launch-manifest-model`) in the
    # cargo cache. Measured on the first CI run: offline, every probe failed
    # on `refs/remotes/origin/tags/v0.3.27 not found`.
    source scripts/build/cargo.sh
    cli="$(nros_cli_bin --checkout-only)"
    for id in "${ids[@]}"; do
        dir="$(NROS_ZEPHYR_JOB_MODULES="$supplied" python3 scripts/build/fixtures-manifest.py \
            list-compile-checks --id "$id" | cut -d$'\x1f' -f3)"
        [ -n "$dir" ] || { echo "build-module-fixtures: no dir for $id" >&2; exit 1; }
        echo "build-module-fixtures: nros configure $dir"
        (cd "$dir" && "$cli" configure)
    done
    echo "build-module-fixtures: rows ${ids[*]}; modules $supplied"
    export ZEPHYR_BASE="$workspace/zephyr"
    NROS_ZEPHYR_JOB_MODULES="$supplied" NROS_ZEPHYR_FIXTURE_FILTER="$filter" \
        bash scripts/build/west-fixtures.sh
