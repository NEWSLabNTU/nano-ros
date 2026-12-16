setup *ARGS:
    #!/usr/bin/env bash
    set -e
    WORKSPACE="{{ZEPHYR_WORKSPACE}}"
    ARGS="{{ARGS}}"
    # Issue 2902 — refuse a missing line precondition (the 4.4 line's Python
    # 3.12 venv) in seconds, before any source, tool or Zephyr fetch below.
    # `NROS_ZEPHYR_CREATE_VENV=1` makes the venv instead of refusing.
    bash scripts/zephyr/line-preflight.sh "{{ZEPHYR_MANIFEST}}" "$WORKSPACE"
    # Phase 197.1 — provision the in-tree sources the Zephyr build needs the way a
    # user/CI does (`nros setup --source`, index-driven), NOT a hand
    # `git submodule update`: zenoh-pico (zenoh examples), the cyclonedds fork (the
    # patches below operate on the in-tree submodule), and px4-rs (the root
    # workspace's cargo load path-deps px4-sitl-tests). Mirrors the CI workflow so
    # local == CI. nros resolved from $NROS_CLI / PATH / ~/.nros (install.sh).
    # Issue 2917 -- and the vendored rosidl (~3 MB): a Cyclone image's msg->IDL
    # step needs `rosidl_adapter` importable by the build's interpreter, and on
    # the 4.4 line (Python >=3.12) a humble host's ROS copy (3.10) never is.
    source scripts/build/cargo.sh
    nros_bin="$(nros_cli_bin)"
    echo "[zephyr setup] provisioning sources via nros ($nros_bin)..."
    "$nros_bin" setup --source zenoh-pico --source cyclonedds-src --source px4-rs \
        --source rosidl \
        --index "$(pwd)/nros-sdk-index.toml"
    # The HOST tools of every backend this lane builds, the way the freertos
    # and threadx setups already get theirs (`nros_setup_board_rmws`). Zephyr's
    # had none, so the first Zephyr Cyclone row any lane configured — live-peer's
    # `west_bringup_zephyr_cyclone_user_config` — died at configure on
    # `host Cyclone idlc not found`: `[rmw.cyclonedds]` declares the store's
    # idlc and nothing here requested it. The backend list is derived from
    # `examples/fixtures.toml`, like the other lanes'.
    #
    # Through the `linux` board, not `zephyr`: these are host tools, and
    # `nros setup zephyr` would also complete the store's Zephyr SDK, which a
    # CI image bakes and `--skip-sdk` exists to leave alone.
    echo "[zephyr setup] provisioning host tools for this lane's backends..."
    source scripts/build/platform-rmws.sh
    # phase-500 W5 retired the `native` alias, and `nros setup` now refuses it.
    nros_setup_board_rmws linux zephyr
    # phase-524 W4c -- the Nucleo-F767ZI's Renode twin is a platform of this
    # scope (`PlatformId::ZephyrNucleoF767zi`, `just_module = "zephyr"`), so
    # the emulator its cell boots is this scope's to provision, the way
    # `qemu` provisions QEMU for the Cortex-M witness. ONE producer: the store,
    # at the pinned `[tool.renode]`, which `nros locate tool renode` answers.
    # No root and no system package (the index's `[tool.renode]` has no
    # `system` rows), so a CI runner gets it here, into its store volume, and
    # not from an image layer.
    echo "[zephyr setup] provisioning Renode (the Nucleo-F767ZI twin)..."
    "$nros_bin" setup --tool renode --index "$(pwd)/nros-sdk-index.toml"
    if [ -d "$WORKSPACE/zephyr" ] && [[ "$ARGS" != *--force* ]]; then
        echo "Zephyr workspace already present at $WORKSPACE"
        echo "To reinstall, run: just zephyr setup --force"
        # issue 1279 / phase-449 W8 — this skip is about the WORKSPACE, and it
        # was skipping steps that are not about the workspace at all.
        #
        # `scripts/zephyr/setup.sh` also runs the SDK's own registration, which
        # writes `~/.cmake/packages/Zephyr-sdk/` — per-USER state. So a host
        # whose workspace is present and whose registry is not was one this verb
        # could not repair: it printed "already present", returned 0, and the
        # failure appeared later inside `FindZephyr-sdk.cmake`.
        #
        # Not exotic: `~/.cmake` gets cleared, or the workspace lives in a
        # persistent store while `~/.cmake` sits in a container layer that
        # `--ephemeral` destroys after one job — so every container started with
        # a complete, unpacked, unusable SDK.
        #
        # Registration is milliseconds and safe to repeat, so it is gated on
        # ITSELF rather than on this condition.
        #
        # The VERSION comes from `zephyr/SDK_VERSION` — Zephyr's own statement
        # of what this line needs, which the doctor block below already reads —
        # not from a literal. In this branch the workspace exists by
        # construction, so it is always readable here.
        #
        # NOT `|| true`. The whole complaint in 1279 is that this failure is
        # invisible until a build dies inside `FindZephyr-sdk.cmake`; swallowing
        # it here would rebuild that exact defect one line lower. The script
        # already exits 0 when there is nothing to do.
        #
        # issue 1254 — the SDK dir is ASKED of the ladder, never constructed.
        # This used to name `$(pwd)/scripts/zephyr/sdk/zephyr-sdk-<v>`, the
        # legacy in-checkout copy, so on a host provisioned into the store (or in
        # any fresh worktree) the path did not exist, the script exited 0 on
        # "nothing to do", and the store SDK was never registered — 1279's
        # failure, reached through the arm 1254 moved. No arm holding the SDK is
        # not an error here, for the same reason the script's own absent-dir
        # case is not one: `--skip-sdk` reaches this branch too.
        sdk_want="$(cat "$WORKSPACE/zephyr/SDK_VERSION" 2>/dev/null || echo "")"
        # issue 2497 — the SAME skip one step earlier: the SDK FETCH. Moving
        # the SDK pin (a Zephyr point release asks for a new SDK in
        # `zephyr/SDK_VERSION`) left every existing workspace on a host that
        # held only the old SDK, and this branch resolved, found nothing, and
        # said nothing. The self-hosted runner's doctor then refused its labels
        # and its supervision loop stopped, so the lane queued with no runner
        # and no red. Fetching is `nros setup --tool` — idempotent and
        # store-keyed — so this costs nothing when the SDK is present.
        # `--skip-sdk` still means "leave the SDK alone". The line is passed
        # explicitly: `zephyr-sdk.sh tool` reads it from the environment, and a
        # just variable is not exported.
        export NROS_ZEPHYR_VERSION="{{NROS_ZEPHYR_VERSION}}"
        if [ -n "$sdk_want" ] && [[ "$ARGS" != *--skip-sdk* ]] \
            && ! bash scripts/lib/zephyr-sdk.sh --version "$sdk_want" resolve >/dev/null; then
            sdk_tool="$(bash scripts/lib/zephyr-sdk.sh tool)"
            echo "[zephyr setup] Zephyr SDK $sdk_want absent — provisioning [tool.$sdk_tool]..."
            "$nros_bin" setup --tool "$sdk_tool" --index "$(pwd)/nros-sdk-index.toml"
            if ! bash scripts/lib/zephyr-sdk.sh --version "$sdk_want" resolve >/dev/null; then
                echo "[zephyr setup] ERROR: this workspace asks for Zephyr SDK $sdk_want, but" >&2
                echo "  [tool.$sdk_tool] in nros-sdk-index.toml provisions" \
                    "$(bash scripts/lib/zephyr-sdk.sh version)." >&2
                echo "  Move that index entry to $sdk_want, or re-create the workspace on the" \
                    "line the index names: just zephyr setup --force" >&2
                exit 1
            fi
        fi
        if [ -n "$sdk_want" ] \
            && sdk_dir="$(bash scripts/lib/zephyr-sdk.sh --version "$sdk_want" resolve)"; then
            bash scripts/zephyr/ensure-sdk-registered.sh "$sdk_dir"
        fi
        # issue 1387 / 1253 / phase-449 W2 — the SAME gap one rung over, and it
        # cost the tier-2 lane every run from 2026-09-17 to -20.
        #
        # W1 stopped `scripts/zephyr/setup.sh` binding the manifest project to
        # the checkout that provisions it, and made that script unbind. But this
        # branch does not call that script. A workspace provisioned BEFORE W1 —
        # which every existing one is — stays bound forever, and `--force` (a
        # full reprovision) was the only repair. On the self-hosted runner that
        # meant `~/.nros/workspaces/zephyr/3.7/` kept pointing at the runner's
        # own `<home>/src/nano-ros` while jobs build from `_work/...`, so cmake
        # resolved `NanoRosEntityInventory.cmake` out of one checkout and
        # `NanoRosVerbs.cmake` out of the other:
        #
        #   CMake Error at <home>/src/nano-ros/cmake/NanoRosEntityInventory.cmake:360
        #     states entity-inventory schema version 6; this reader understands 3.
        #
        # Two checkouts, one image — the `3` is simply what the OLD tree's
        # module says. A build that passes `-DZEPHYR_EXTRA_MODULES=<checkout>`
        # is NOT mixed, though: measured on the 3.7 line (issue 1867), with the
        # manifest project bound to another checkout, `zephyr_modules.txt`
        # names the extra module as `nros` and `NROS_REPO_DIR` follows it — the
        # extra module wins. So the bound project bites only a `west build`
        # that names no module (a hand-typed one, or a builder that forgot),
        # and unbinding is what makes that build fail loudly instead of mixing.
        #
        # `--from-config` because the project name is the basename of whichever
        # checkout ran `west init -l`, which for a SHARED store workspace is not
        # ours to assume. The script is idempotent and exits 0 when there is
        # nothing to unbind, so this is gated on itself, exactly as the SDK
        # registration above is.
        bash scripts/zephyr/unbind-manifest-project.sh --from-config "$WORKSPACE"
        # issue 1387 — unbinding stops NEW mixed images; it does not repair the
        # ones already built. The module root is a CONFIGURE-time identity, so
        # `cmake <build-dir>` cannot correct a cached `_NROS_*` entry naming
        # another checkout and no rebuild inside the directory can either. The
        # only remedy is a pristine build, and removing the directory is how
        # you get one.
        #
        # This is why the tier-2 lane stayed red after the manifest repair
        # landed: `check-zephyr-workspace-foreign-checkout` correctly reported
        # 122+ cached entries under `~/.nros/workspaces/zephyr/3.7/` still
        # naming the runner's provisioning checkout. A refusal there is a lane
        # nobody can turn green from a pull request.
        #
        # Ordered AFTER the unbind on purpose: repair the cause, then the
        # residue, so a build started in between cannot recreate it. Honours
        # `NROS_ALLOW_FOREIGN_BUILD_ARTIFACTS=1`, which is somebody choosing to
        # keep them.
        #
        # issue 1596 — it now acts on THIS checkout's build root
        # (`zephyr-workspace.sh build-root`), never on the shared workspace: the
        # build dirs moved out of it, and deleting dirs there would destroy a
        # directory another live session's old-layout build is using.
        python3 scripts/check-zephyr-workspace-foreign-checkout.py \
            --retire-foreign-build-dirs --workspace "$WORKSPACE"
        # issue 2249 — "already present" is about the WORKSPACE, and it skipped
        # the MANIFEST too. The workspace reads its own copy of `west.yml`, which
        # nothing refreshed, and no `west update` ran here, so phase-524 W2's
        # `hal_stm32` never reached the tier-2 runner's store workspace. Gated on
        # itself like the two repairs above: an unchanged manifest is a byte
        # compare and no network.
        bash scripts/zephyr/sync-workspace-manifest.sh "$WORKSPACE" "$(pwd)"
    else
        NROS_ZEPHYR_MANIFEST="{{ZEPHYR_MANIFEST}}" NROS_ZEPHYR_WORKSPACE="$WORKSPACE" ./scripts/zephyr/setup.sh $ARGS
    fi
    # Phase 160.B — ensure the Cortex-A9 (qemu_cortex_a9) toolchain
    #   1. `armv7a-none-eabi` rust target (no_std core / compiler_builtins)
    #   2. `cortex-a9-rust-patch.sh`: patches Zephyr's Rust module to
    #      register the Cortex-A9 target + adds the SLCR MMU entry the
    #      Zynq-7000 eth_xlnx_gem driver needs.
    # Both are idempotent — safe to run on every `just zephyr setup`.
    echo "[zephyr setup] ensuring armv7a-none-eabi Rust target..."
    rustup target add armv7a-none-eabi
    # Phase 199.3 — version-dispatched patch set. The per-line patch sequences
    # (formerly an inline `if NROS_ZEPHYR_VERSION = 4.4 … else …` here) live in
    # scripts/zephyr/patches/<version>.sh. Adding a Zephyr line = drop a new
    # sibling there; no edit to this recipe.
    PATCHSET="./scripts/zephyr/patches/{{NROS_ZEPHYR_VERSION}}.sh"
    if [ ! -f "$PATCHSET" ]; then
        echo "[zephyr setup] ERROR: no patch set for Zephyr {{NROS_ZEPHYR_VERSION}} ($PATCHSET)." >&2
        echo "  Supported lines: $(ls ./scripts/zephyr/patches/*.sh | xargs -n1 basename | sed 's/\.sh$//' | tr '\n' ' ')" >&2
        echo "  Add scripts/zephyr/patches/{{NROS_ZEPHYR_VERSION}}.sh (see patches/README.md)." >&2
        exit 1
    fi
    echo "[zephyr setup] applying {{NROS_ZEPHYR_VERSION}} patch set ($PATCHSET)..."
    bash "$PATCHSET" "$WORKSPACE"
    # The Micro-XRCE-DDS Agent is only needed for XRCE *runtime* tests. Builds
    # that use a different RMW (e.g. the zenoh dual-line CI) can skip the heavy
    # Fast-DDS superbuild via NROS_ZEPHYR_SKIP_XRCE_AGENT.
    if [ -n "${NROS_ZEPHYR_SKIP_XRCE_AGENT:-}" ]; then
        echo "[zephyr setup] skipping Micro XRCE-DDS Agent (NROS_ZEPHYR_SKIP_XRCE_AGENT set)"
    else
        echo "[zephyr setup] ensuring Micro XRCE-DDS Agent for Zephyr XRCE tests..."
        just xrce setup
    fi

# GitHub #6837 -- a private FULL copy of this line's workspace, for a branch
# whose Zephyr patch set is not main's: the shared store workspace carries
# main's set only, and the patch scripts refuse it any other. `cp -a`, never
# `cp -al`: the scripts write files in place, and a hardlink would carry the
# edit back into the shared tree. The copy is gitignored build output of this
# checkout; delete it when the branch is done.
private-workspace:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/lib/zephyr-patchset.sh
    src="$(realpath -m "{{ZEPHYR_WORKSPACE}}")"
    if ! nros_zephyr_ws_is_shared "$src"; then
        echo "zephyr private-workspace: $src is not the shared workspace; it is already yours." >&2
        echo "  export NROS_ZEPHYR_WORKSPACE=$src"
        exit 0
    fi
    if [ ! -d "$src/zephyr" ] || [ ! -d "$src/.west" ]; then
        echo "zephyr private-workspace: $src is not a provisioned workspace (just zephyr setup)" >&2
        exit 1
    fi
    source scripts/build/build-root.sh
    dst="$(NROS_REPO_ROOT="$(pwd)" nros_build_root)/zephyr-private/{{NROS_ZEPHYR_VERSION}}"
    if [ -d "$dst/zephyr" ]; then
        echo "zephyr private-workspace: $dst exists; reusing it."
    else
        mkdir -p "$(dirname "$dst")"
        echo "zephyr private-workspace: copying $src -> $dst (a full copy, not hardlinks)"
        cp -a "$src" "$dst.partial"
        mv "$dst.partial" "$dst"
    fi
    echo "Run with:"
    echo "  export NROS_ZEPHYR_WORKSPACE=$dst"

# Issue 0651. Two shallow clones, NOT a west workspace: Kconfig lives in the
# `zephyr` repo plus the modules west pins, and of those only `zephyr-lang-rust`
# defines a symbol this repo references (`RUST`). A full 4.4 west workspace is
# ~20 modules and filled a CI disk once (issue 0078). Revisions are read from
# `west-4.4.yml`, never restated. Idempotent; `--force` refetches.
#
# Fetch the Zephyr 4.4 source `check::zephyr-kconfig-symbols` needs (~600 MB).
[group("setup")]
kconfig-trees *ARGS:
    @bash scripts/zephyr/fetch-kconfig-trees.sh {{ARGS}}

# Diagnose Zephyr install status (read-only).
[group("setup")]
doctor:
    #!/usr/bin/env bash
    bash scripts/dev/deprecated-scope-alias.sh zephyr doctor "just doctor zephyr"
    set +e
    fail=0
    WORKSPACE="{{ZEPHYR_WORKSPACE}}"
    # issue 0698 follow-up — the Zephyr venv is this lane's, not the session's.
    source scripts/build/zephyr-python.sh
    nros_zephyr_activate
    if command -v west &>/dev/null; then
        echo "  [OK] west"
    else
        echo "  [MISSING] west (run: just zephyr setup)"
        fail=1
    fi
    # Issue 1758 — the interpreter `west build` will run under must import what
    # Zephyr's build scripts import. The host block only WARNS about this (it is
    # every scope's block); for THIS scope it is a prerequisite, and a doctor
    # that said OK over it answered for a build that then failed. Same
    # interpreter the lane resolves, same check `scripts/zephyr/setup.sh` runs.
    zpy="$(nros_zephyr_python)"
    [ -n "$zpy" ] || zpy="$(command -v python3 || true)"
    if [ -z "$zpy" ]; then
        echo "  [MISSING] python3 for west (run: just zephyr setup)"
        fail=1
    elif zpy_report="$(python3 scripts/check-python-deps.py --python "$zpy" west zephyr-build 2>&1)"; then
        echo "  [OK] python: $("$zpy" -V 2>&1) ($zpy) — west + zephyr-build deps"
    else
        echo "  [MISSING] python deps for west build ($zpy):"
        printf '%s\n' "$zpy_report" | sed 's/^/            /'
        fail=1
    fi
    # Issue 1870 -- the size reports' one extra module. WARN, not MISSING:
    # `west build` works without it; `-t ram_report` / `-t rom_report` do not.
    if [ -n "$zpy" ] && ! python3 scripts/check-python-deps.py --python "$zpy" --quiet zephyr-size-report >/dev/null 2>&1; then
        echo "  [WARN] no anytree in $zpy: west build -t ram_report / -t rom_report will fail (pip install anytree)"
    fi
    if [ -d "$WORKSPACE/zephyr" ]; then
        echo "  [OK] Zephyr workspace: $WORKSPACE"
    else
        echo "  [MISSING] Zephyr workspace at $WORKSPACE (run: just zephyr setup)"
        fail=1
    fi
    # Issue 2607 -- every module this checkout's manifest lists, as WEST reports
    # them for the workspace. A workspace provisioned before a module joined the
    # manifest builds every other board and fails the one that needs it as a
    # devicetree "No such file", naming nothing. Exit 78 = nothing to check
    # (no workspace / no west), already reported above.
    if [ -d "$WORKSPACE/zephyr" ]; then
        mods_rc=0
        mods_report="$(python3 scripts/zephyr/check-workspace-modules.py "$WORKSPACE" 2>&1)" || mods_rc=$?
        if [ "$mods_rc" -eq 0 ]; then
            echo "  [OK] $mods_report"
        elif [ "$mods_rc" -ne 78 ]; then
            echo "  [MISSING] Zephyr workspace modules:"
            printf '%s\n' "$mods_report" | sed 's/^/            /'
            fail=1
        fi
    fi
    # The SDK is a per-LINE requirement and a mismatch is otherwise invisible
    # until the first build fails inside FindZephyr-sdk.cmake with an error
    # naming neither the version nor the setup step that chose it.
    # `zephyr/SDK_VERSION` is Zephyr's own statement of what this tree needs.
    if [ -f "$WORKSPACE/zephyr/SDK_VERSION" ]; then
        want="$(cat "$WORKSPACE/zephyr/SDK_VERSION")"
        have=""
        for reg in "$HOME"/.cmake/packages/Zephyr-sdk/*; do
            [ -f "$reg" ] || continue
            case "$(cat "$reg")" in *"zephyr-sdk-$want"*) have="$(cat "$reg")";; esac
        done
        if [ -n "$have" ]; then
            echo "  [OK] Zephyr SDK $want registered ($have)"
        else
            echo "  [MISSING] Zephyr SDK $want — this line's zephyr/SDK_VERSION demands it."
            echo "            Registered instead:"
            for reg in "$HOME"/.cmake/packages/Zephyr-sdk/*; do
                [ -f "$reg" ] && echo "              $(cat "$reg")"
            done
            echo "            Run: just zephyr setup (the SDK is line-dispatched)"
            fail=1
        fi
    fi
    installed_targets="$(rustup target list --installed 2>/dev/null || true)"
    if grep -qx 'armv7a-none-eabi' <<<"$installed_targets"; then
        echo "  [OK] armv7a-none-eabi rust target (qemu_cortex_a9 DDS)"
    else
        echo "  [MISSING] armv7a-none-eabi rust target (run: just zephyr setup)"
        fail=1
    fi
    if just xrce doctor; then
        :
    else
        fail=1
    fi
    # native_sim uses NSOS (host loopback) — no TAP bridge required.
    exit $fail

# phase-350 W3 (issue 0537) — this used to also build
# `build-fvp-aemv8r-cyclonedds{,-rust}`. Those two, their `run-` siblings and
# the two `examples/zephyr/{cpp,rust}/talker-aemv8r` apps were RETIRED: their
# runners (`fvp_runtime.rs` / `fvp_runtime_rust.rs`) were deleted by phase-298
# W4, so for months they built an artifact nothing ran, and the justfile still
# read as a complete lane.
#
# FVP support is wanted LATER, and what that needs is kept — the
# `fvp-aemv8r-smp` board crate, `nano_ros_use_board()`, the board-import
# surface and the workspace-Entry runtime, all of which still have consumers.
# What went is only the part with none. (The historical `build-fvp-aemv8r` base
# lane went the same way in #217: unbuildable since phase-221 dropped its west
# source arg, its app long gone.)
#
# Issue 0216 — aggregate FVP build sweep. The FVP lanes are manual-only (no CI
# consumer; each skips cleanly when west / the Zephyr workspace / the aarch64
# SDK is missing), which is exactly how the rust lane rotted silently to E0463
# for weeks. One verb for a periodic local sweep.
[group("examples")]
build-fvp-all: build-fvp-ws-entry

# phase-292 W1.a — the FVP WORKSPACE C++ RT-sched-tasks image
# (`demo_bringup:fvp` of examples/workspaces/realtime-cpp). Since issue 1288
# its west application is GENERATED by `nros build`, which takes the board
# from `[image.fvp] board` and hands the application the board package's own
# Kconfig + devicetree overlay — what the deleted hand-written
# `src/fvp_entry` got from `nano_ros_use_board(fvp-aemv8r-smp)`. Skips
# identically to the other FVP lanes.
[group("examples")]
build-fvp-ws-entry:
    #!/usr/bin/env bash
    # shellcheck source=scripts/build/lane-skip.sh
    source scripts/build/lane-skip.sh
    # phase-477 — NAMED, this lane must work. The model is user-provided (issue
    # 2802): a missing one has a remedy, installing it from Arm and setting
    # ARMFVP_BIN_PATH (or ARM_FVP_DIR).
    nros_lane_platform zephyr
    set -e
    # issue 0698 follow-up — the Zephyr venv is this lane's, not the session's.
    source scripts/build/zephyr-python.sh
    nros_zephyr_activate
    if ! command -v west >/dev/null 2>&1; then
        nros_lane_skip "west not found"
    fi
    workspace="$(realpath {{ZEPHYR_WORKSPACE}} 2>/dev/null || echo "")"
    if [ -z "$workspace" ] || [ ! -d "$workspace/zephyr" ]; then
        nros_lane_skip "{{ZEPHYR_WORKSPACE}} not set up"
    fi
    # issue 1596 — THIS checkout's build root, not the shared workspace.
    fvp_build="$(bash scripts/lib/zephyr-workspace.sh --version "{{NROS_ZEPHYR_VERSION}}" build-root)/build-fvp-ws-entry"
    # issue 1254 — ASK the resolver. This literal was one of four copies of a
    # path the store now owns, and of a version `setup.sh` already chooses.
    sdk="$(bash scripts/lib/zephyr-sdk.sh resolve)"
    # issue 2913 — asked of the one rule `nros build` applies, which reads the
    # board's arch and the SDK's own table and knows both SDK layouts (1.0.x
    # keeps each toolchain under `gnu/`, where this probe used to not look).
    if ! _tc_err="$(nros dev zephyr-toolchain --board fvp_baser_aemv8r/fvp_aemv8r_aarch64/smp \
            --zephyr-base "$workspace/zephyr" --sdk "$sdk" 2>&1 >/dev/null)"; then
        nros_lane_skip "Zephyr/FVP-ws-entry skip: $_tc_err"
    fi
    # issue 1777 — the FVP board crate defaults `NROS_RMW` to cyclonedds, so
    # this image's configure needs a host idlc. Asked here, before configuring,
    # through the one probe (scripts/lib/host-idlc.sh); NAMED, a miss fails.
    source scripts/lib/host-idlc.sh
    if ! nros_host_idlc "$(pwd)" >/dev/null; then
        nros_lane_skip "$(nros_host_idlc_missing_reason native "FVP Cyclone images")"
    fi
    nros_root="$(pwd)"
    # issue 1379 — resolved BEFORE the `cd "$workspace"` below, like the SDK
    # prefixes: the root handed to the helper is this checkout.
    source scripts/lib/zephyr-module.sh
    nros_module_arg="$(nros_zephyr_module_cmake_arg "$nros_root")"
    echo "  → host nros-codegen (cargo)"
    source scripts/build/cargo.sh
    nros_cargo_ensure_codegen_c
    codegen_tool="$(nros_cargo_codegen_c_bin)"
    source "$nros_root/scripts/build/jobserver-pool.sh"
    make_bin="$(nros_configure_make)"
    # The SDK prefixes are resolved BEFORE `cd "$workspace"`: `nros dev sdk path`
    # locates `nros-sdk-index.toml` relative to the CWD, and a Zephyr
    # workspace has none. Resolving after the cd printed two `failed to read
    # SDK index` errors and silently fell back to whatever `make`/`ninja`
    # the host had — a fallback that works until it does not.
    # Issue 1134's shape, one layer out: the model's path is searched at
    # CONFIGURE and cached, so the build exports it too (best-effort; #6549).
    source "$nros_root/scripts/zephyr/armfvp-env.sh"
    nros_armfvp_export "$nros_root"
    source "$nros_root/scripts/lib/sdk-tool-path.sh"
    _sdk_tools="$(nros_sdk_tool_path_prefix make ninja)"
    cd "$workspace"
    export PATH="${_sdk_tools:+$_sdk_tools:}$PATH"
    # issue 0698 — name the toolchain variant: Zephyr 3.7 expands it UNQUOTED,
    # and CMake 4 refuses the configure when it is unset (phase-511 found these
    # four FVP recipes were the callers that rule never reached).
    source "$nros_root/scripts/build/zephyr-toolchain.sh"
    export ZEPHYR_TOOLCHAIN_VARIANT="$(nros_zephyr_toolchain_variant fvp_baser_aemv8r)"
    export ZEPHYR_SDK_INSTALL_DIR="$sdk"
    export NROS_REPO_DIR="$nros_root"
    # phase-298 W3 — bake the fast-sim flag into the configure-time
    # run_armfvp target (Zephyr armfvp.cmake reads ARMFVP_EXTRA_FLAGS at
    # configure; last -C wins over the board default =1). AEMv8-R only.
    export ARMFVP_EXTRA_FLAGS="-C cache_state_modelled=0"
    ws="$nros_root/examples/workspaces/realtime-cpp"
    # The image's SystemModel is a build artifact (phase-330 W4.a): resolve it
    # before the configure that reads it, as `west-fixtures.sh` does.
    (cd "$ws" && "$codegen_tool" configure)
    echo "Building examples/workspaces/realtime-cpp demo_bringup:fvp (generated west application)..."
    # issue 1379 — name our OWN nros module. `-p auto` makes this recipe the
    # quieter half of the same defect: west pristines a build dir whose cached
    # application belongs to another checkout instead of refusing, so a shared
    # store workspace hands this one a module from whichever tree provisioned it
    # with no mismatch to notice. See scripts/lib/zephyr-module.sh.
    #
    # `-d`/`-p` route to west's own argument zone and the `-D`s to cmake's
    # (`nros build`'s native-arg split), as in `zephyr-fixture-run-one.sh`.
    "$codegen_tool" build demo_bringup:fvp --workspace "$ws" \
        --zephyr-workspace "$workspace" --offline \
        -- -d "$fvp_build" -p auto \
        -D_NANO_ROS_CODEGEN_TOOL="$codegen_tool" -DMAKE="$make_bin" \
        "$nros_module_arg"
    echo "phase-292 W1.a FVP AEMv8-R workspace image (cpp/cyclonedds) build smoke OK"

# phase-298 W3.1 (issue 0232) — run the realtime-cpp workspace image
# (`demo_bringup:fvp`: board package config + MODEL + run_sched_tasks) on the FVP
# via stock `west build -t run`. The publish-success markers are
# `[ctrl] tick=` / `[telem] tick=` (printed only on publish().ok());
# `fvp_runtime_ws.rs` greps them. NROS_REPO_DIR is exported because
# `west build -t run` may reconfigure, and the nano-ros cmake it re-runs
# locates the checkout through it. Runs until killed — callers
# bound it (the test uses its own timeout).
[group("examples")]
run-fvp-ws-entry:
    #!/usr/bin/env bash
    # shellcheck source=scripts/build/lane-skip.sh
    source scripts/build/lane-skip.sh
    # phase-477 — NAMED, this lane must work. The model is user-provided (issue
    # 2802): a missing one has a remedy, installing it from Arm and setting
    # ARMFVP_BIN_PATH (or ARM_FVP_DIR).
    nros_lane_platform zephyr
    set -e
    # phase-477 — the model has a remedy: it is user-provided (issue 2802), so
    # the user installs the AEMv8-R FVP from Arm and sets ARMFVP_BIN_PATH (or
    # ARM_FVP_DIR). Named, this recipe FAILS with that remedy; reached through
    # a fan-out it skips and is reported.
    #
    # RFC-0064 R5 D4 / phase-215.K.4 — the resolver's output is now EXPORTED and
    # the launch is stock `west build -t run`. It used to be `west fvp run`, a
    # 117-line west extension whose entire body was: read NROS_BOARD_RUNNER from
    # CMakeCache, run this same resolver, export ARMFVP_BIN_PATH, and then
    # `os.execvpe('west', ['west','build','-t','run'])`. Two of those four steps
    # are below; the other two were the verb's whole reason to exist.
    if ! _fvp_bin="$(bash scripts/zephyr/resolve-fvp-bin.sh 2>/dev/null)"; then
        nros_lane_skip "ARM FVP model not resolvable — the FVP is user-provided: install the AEMv8-R FVP from Arm (https://developer.arm.com/Tools%20and%20Software/Fixed%20Virtual%20Platforms/Arm%20Architecture%20FVPs), then set ARMFVP_BIN_PATH (or ARM_FVP_DIR); the model needs libatomic1"
    fi
    # issue 0698 follow-up — the Zephyr venv is this lane's, not the session's.
    source scripts/build/zephyr-python.sh
    nros_zephyr_activate
    if ! command -v west >/dev/null 2>&1; then
        nros_lane_skip "west not found"
    fi
    workspace="$(realpath {{ZEPHYR_WORKSPACE}} 2>/dev/null || echo "")"
    if [ -z "$workspace" ] || [ ! -d "$workspace/zephyr" ]; then
        nros_lane_skip "{{ZEPHYR_WORKSPACE}} not set up"
    fi
    # issue 1596 — THIS checkout's build root, not the shared workspace.
    fvp_build="$(bash scripts/lib/zephyr-workspace.sh --version "{{NROS_ZEPHYR_VERSION}}" build-root)/build-fvp-ws-entry"
    if [ ! -f "$fvp_build/zephyr/zephyr.elf" ]; then
        nros_lane_skip "Zephyr/FVP-ws-entry run skip: build-fvp-ws-entry/zephyr/zephyr.elf missing — run \`just zephyr build-fvp-ws-entry\` first"
    fi
    nros_root="$(pwd)"
    # The SDK prefixes are resolved BEFORE `cd "$workspace"`: `nros dev sdk path`
    # locates `nros-sdk-index.toml` relative to the CWD, and a Zephyr
    # workspace has none. Resolving after the cd printed two `failed to read
    # SDK index` errors and silently fell back to whatever `make`/`ninja`
    # the host had — a fallback that works until it does not.
    # Issue 1134's shape, one layer out: the model's path is searched at
    # CONFIGURE and cached, so the build exports it too (best-effort; #6549).
    source "$nros_root/scripts/zephyr/armfvp-env.sh"
    nros_armfvp_export "$nros_root"
    source "$nros_root/scripts/lib/sdk-tool-path.sh"
    _sdk_tools="$(nros_sdk_tool_path_prefix make ninja)"
    cd "$workspace"
    export PATH="${_sdk_tools:+$_sdk_tools:}$PATH"
    # issue 1254 — the resolver, not a fifth spelling of the path.
    # issue 0698 — name the toolchain variant: Zephyr 3.7 expands it UNQUOTED,
    # and CMake 4 refuses the configure when it is unset (phase-511 found these
    # four FVP recipes were the callers that rule never reached).
    source "$nros_root/scripts/build/zephyr-toolchain.sh"
    export ZEPHYR_TOOLCHAIN_VARIANT="$(nros_zephyr_toolchain_variant fvp_baser_aemv8r)"
    export ZEPHYR_SDK_INSTALL_DIR="$(bash "$nros_root/scripts/lib/zephyr-sdk.sh" --root "$nros_root" resolve)"
    export NROS_REPO_DIR="$nros_root"
    export ARMFVP_EXTRA_FLAGS="-C cache_state_modelled=0"
    # #6549 -- a dir configured without the model is reconfigured, not run.
    nros_armfvp_cache_refresh "$fvp_build"
    west build -d "$fvp_build" -t run

# phase-298 W3.3 (issue 0232) — the maintainer pre-release gate: build the
# ws-entry image, then run the `fvp_runtime_ws` assertion test. One command
# a maintainer (with the FVP installed from Arm, ARMFVP_BIN_PATH set) runs
# before an ASI pin bump or release. FAILS when the model is absent: it is
# user-provided (issue 2802), so a missing one has a remedy.
[group("examples")]
verify-fvp-runtime:
    #!/usr/bin/env bash
    set -e
    # The comment above once promised this "skips cleanly (never false-fails)
    # when the model is absent", and under a bare `set -e` it did the opposite:
    # `build-fvp-ws-entry` reports an absent model through the LANE-SKIP
    # PROTOCOL (rc 78), which only `justfile`'s fixture-lane driver interprets.
    # Everywhere else 78 is a plain failure — the same defect that stalled the
    # merge queue from `native.just`'s `setup`. 78 is interpreted here; any
    # other non-zero is a real error and still fails.
    source scripts/build/lane-skip.sh
    # phase-477 — NAMED, this lane must work. The model is user-provided (issue
    # 2802): a missing one has a remedy, installing it from Arm and setting
    # ARMFVP_BIN_PATH (or ARM_FVP_DIR).
    nros_lane_platform zephyr
    rc=0
    just zephyr build-fvp-ws-entry || rc=$?
    if [ "$rc" -eq 78 ]; then
        # PROPAGATE, do not swallow. `exit 0` here was the first version and
        # `check-lane-skip-protocol` refused it, correctly: this recipe ran no
        # runtime check, so reporting success is issue 0650's false OK. The
        # skip travels up until something interprets it or a person reads it.
        nros_lane_skip "FVP model absent — the ws-entry build skipped, so the runtime check did not run"
    elif [ "$rc" -ne 0 ]; then
        exit "$rc"
    fi
    # Through the tolerant runner: `fvp_runtime_ws` reaches `lane_skip!`
    # through its lane check, and a bare `cargo nextest` counts that as a
    # FAILURE (phase-472 W2).
    just _nextest-tolerant -p nros-tests --test fvp_runtime_ws --no-capture
    # phase-510 W2 — `fvp_smoke` (the board-import surface) ran in NO lane: it is
    # excluded from `test-all` and its nextest group from `test`, and nothing
    # named it. It belongs here, beside its sibling, on the same model.
    just zephyr build-fvp-board-import
    just _nextest-tolerant -p nros-tests --test fvp_smoke --no-capture

# Phase 215.G.1 — build the minimal ASI-shaped board-import fixture
# (`packages/testing/nros-tests/fixtures/board_import_fvp`) for the FVP
# AEMv8-R target THROUGH the Phase 215.B import surface: the fixture's
# CMakeLists carries ONLY `nano_ros_use_board(fvp-aemv8r-smp)` +
# `find_package(Zephyr)` + a trivial `printk` app — no hand-rolled
# BOARD / EXTRA_CONF_FILE / DTC_OVERLAY_FILE / -DNROS_RMW. This is
# the canonical "is the board crate import surface healthy?" build.
# `nano_ros_use_board()` sets `BOARD` from `board.cmake`, so no `-b`.
# Skips cleanly when west / Zephyr workspace / aarch64 SDK are absent.
[group("examples")]
build-fvp-board-import:
    #!/usr/bin/env bash
    # shellcheck source=scripts/build/lane-skip.sh
    source scripts/build/lane-skip.sh
    # phase-477 — NAMED, this lane must work. The model is user-provided (issue
    # 2802): a missing one has a remedy, installing it from Arm and setting
    # ARMFVP_BIN_PATH (or ARM_FVP_DIR).
    nros_lane_platform zephyr
    set -e
    # issue 0698 follow-up — the Zephyr venv is this lane's, not the session's.
    source scripts/build/zephyr-python.sh
    nros_zephyr_activate
    if ! command -v west >/dev/null 2>&1; then
        nros_lane_skip "west not found"
    fi
    workspace="$(realpath {{ZEPHYR_WORKSPACE}} 2>/dev/null || echo "")"
    if [ -z "$workspace" ] || [ ! -d "$workspace/zephyr" ]; then
        nros_lane_skip "{{ZEPHYR_WORKSPACE}} not set up"
    fi
    # issue 1596 — THIS checkout's build root, not the shared workspace.
    fvp_build="$(bash scripts/lib/zephyr-workspace.sh --version "{{NROS_ZEPHYR_VERSION}}" build-root)/build-fvp-board-import"
    # issue 1254 — ASK the resolver. This literal was one of four copies of a
    # path the store now owns, and of a version `setup.sh` already chooses.
    sdk="$(bash scripts/lib/zephyr-sdk.sh resolve)"
    # issue 2913 — asked of the one rule `nros build` applies, which reads the
    # board's arch and the SDK's own table and knows both SDK layouts (1.0.x
    # keeps each toolchain under `gnu/`, where this probe used to not look).
    if ! _tc_err="$(nros dev zephyr-toolchain --board fvp_baser_aemv8r/fvp_aemv8r_aarch64/smp \
            --zephyr-base "$workspace/zephyr" --sdk "$sdk" 2>&1 >/dev/null)"; then
        nros_lane_skip "Zephyr/FVP board-import skip: $_tc_err"
    fi
    # issue 1777 — the FVP board crate defaults `NROS_RMW` to cyclonedds, so
    # this image's configure needs a host idlc. Asked here, before configuring,
    # through the one probe (scripts/lib/host-idlc.sh); NAMED, a miss fails.
    source scripts/lib/host-idlc.sh
    if ! nros_host_idlc "$(pwd)" >/dev/null; then
        nros_lane_skip "$(nros_host_idlc_missing_reason native "FVP Cyclone images")"
    fi
    # GitHub #6837 -- never this branch's patches on the shared workspace.
    source scripts/lib/zephyr-patchset.sh
    nros_zephyr_patch_target_ok "$(pwd)" "$workspace" "just/zephyr-setup.just" || exit 1
    bash ./scripts/zephyr/cortex-a9-rust-patch.sh "$workspace"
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
    nros_root="$(pwd)"
    # issue 1379 — resolved BEFORE the `cd "$workspace"` below, like the SDK
    # prefixes: the root handed to the helper is this checkout.
    source scripts/lib/zephyr-module.sh
    nros_module_arg="$(nros_zephyr_module_cmake_arg "$nros_root")"
    echo "  → host nros-codegen (cargo)"
    source scripts/build/cargo.sh
    nros_cargo_ensure_codegen_c
    codegen_tool="$(nros_cargo_codegen_c_bin)"
    source "$nros_root/scripts/build/jobserver-pool.sh"
    make_bin="$(nros_configure_make)"
    src="$nros_root/packages/testing/nros-tests/fixtures/board_import_fvp"
    # The SDK prefixes are resolved BEFORE `cd "$workspace"`: `nros dev sdk path`
    # locates `nros-sdk-index.toml` relative to the CWD, and a Zephyr
    # workspace has none. Resolving after the cd printed two `failed to read
    # SDK index` errors and silently fell back to whatever `make`/`ninja`
    # the host had — a fallback that works until it does not.
    # Issue 1134's shape, one layer out: the model's path is searched at
    # CONFIGURE and cached, so the build exports it too (best-effort; #6549).
    source "$nros_root/scripts/zephyr/armfvp-env.sh"
    nros_armfvp_export "$nros_root"
    source "$nros_root/scripts/lib/sdk-tool-path.sh"
    _sdk_tools="$(nros_sdk_tool_path_prefix make ninja)"
    cd "$workspace"
    export PATH="${_sdk_tools:+$_sdk_tools:}$PATH"
    # issue 0698 — name the toolchain variant: Zephyr 3.7 expands it UNQUOTED,
    # and CMake 4 refuses the configure when it is unset (phase-511 found these
    # four FVP recipes were the callers that rule never reached).
    source "$nros_root/scripts/build/zephyr-toolchain.sh"
    export ZEPHYR_TOOLCHAIN_VARIANT="$(nros_zephyr_toolchain_variant fvp_baser_aemv8r)"
    export ZEPHYR_SDK_INSTALL_DIR="$sdk"
    # Phase 215.B — the fixture's CMakeLists includes
    # `${NROS_REPO_DIR}/zephyr/cmake/nano_ros_use_board.cmake` BEFORE
    # `find_package(Zephyr)`. It reads no environment (RFC-0103 D6, amended
    # 2026-10-12), so the root is passed explicitly below.
    echo "Building board-import fixture via nano_ros_use_board(fvp-aemv8r-smp)..."
    # issue 1379 — name our OWN nros module (see the sibling recipe above).
    west build \
        -d "$fvp_build" -p auto \
        "$src" \
        -- -D_NANO_ROS_CODEGEN_TOOL="$codegen_tool" -DMAKE="$make_bin" \
        -DNROS_REPO_DIR="$nros_root" \
        "$nros_module_arg"
    echo "Phase 215.G.1 FVP board-import fixture build OK"

# Phase 215.G.1 — run the board-import fixture on the FVP THROUGH the
# import surface (the board's `[board.run] emulator` reaches `NROS_BOARD_RUNNER` in
# the CMakeCache that `nano_ros_use_board()` cached). Same resolver +
# west delegation as the other `run-fvp-*` recipes; different build dir.
# The Phase 215.G integration test (`phase215_g_fvp_smoke`) drives this
# recipe and scrapes the `nros: smoke ok` UART line.
[group("examples")]
run-fvp-board-import:
    #!/usr/bin/env bash
    # shellcheck source=scripts/build/lane-skip.sh
    source scripts/build/lane-skip.sh
    # phase-477 — NAMED, this lane must work. The model is user-provided (issue
    # 2802): a missing one has a remedy, installing it from Arm and setting
    # ARMFVP_BIN_PATH (or ARM_FVP_DIR).
    nros_lane_platform zephyr
    set -e
    # phase-477 — the model has a remedy: it is user-provided (issue 2802), so
    # the user installs the AEMv8-R FVP from Arm and sets ARMFVP_BIN_PATH (or
    # ARM_FVP_DIR). Named, this recipe FAILS with that remedy; reached through
    # a fan-out it skips and is reported.
    #
    # RFC-0064 R5 D4 / phase-215.K.4 — the resolver's output is now EXPORTED and
    # the launch is stock `west build -t run`. It used to be `west fvp run`, a
    # 117-line west extension whose entire body was: read NROS_BOARD_RUNNER from
    # CMakeCache, run this same resolver, export ARMFVP_BIN_PATH, and then
    # `os.execvpe('west', ['west','build','-t','run'])`. Two of those four steps
    # are below; the other two were the verb's whole reason to exist.
    if ! _fvp_bin="$(bash scripts/zephyr/resolve-fvp-bin.sh 2>/dev/null)"; then
        nros_lane_skip "ARM FVP model not resolvable — the FVP is user-provided: install the AEMv8-R FVP from Arm (https://developer.arm.com/Tools%20and%20Software/Fixed%20Virtual%20Platforms/Arm%20Architecture%20FVPs), then set ARMFVP_BIN_PATH (or ARM_FVP_DIR); the model needs libatomic1"
    fi
    # issue 0698 follow-up — the Zephyr venv is this lane's, not the session's.
    source scripts/build/zephyr-python.sh
    nros_zephyr_activate
    if ! command -v west >/dev/null 2>&1; then
        nros_lane_skip "west not found"
    fi
    workspace="$(realpath {{ZEPHYR_WORKSPACE}} 2>/dev/null || echo "")"
    if [ -z "$workspace" ] || [ ! -d "$workspace/zephyr" ]; then
        nros_lane_skip "{{ZEPHYR_WORKSPACE}} not set up"
    fi
    # issue 1596 — THIS checkout's build root, not the shared workspace.
    fvp_build="$(bash scripts/lib/zephyr-workspace.sh --version "{{NROS_ZEPHYR_VERSION}}" build-root)/build-fvp-board-import"
    if [ ! -f "$fvp_build/zephyr/zephyr.elf" ]; then
        nros_lane_skip "Zephyr/FVP board-import run skip: build-fvp-board-import/zephyr/zephyr.elf missing — run \`just zephyr build-fvp-board-import\` first"
    fi
    nros_root="$(pwd)"
    # The SDK prefixes are resolved BEFORE `cd "$workspace"`: `nros dev sdk path`
    # locates `nros-sdk-index.toml` relative to the CWD, and a Zephyr
    # workspace has none. Resolving after the cd printed two `failed to read
    # SDK index` errors and silently fell back to whatever `make`/`ninja`
    # the host had — a fallback that works until it does not.
    # Issue 1134's shape, one layer out: the model's path is searched at
    # CONFIGURE and cached, so the build exports it too (best-effort; #6549).
    source "$nros_root/scripts/zephyr/armfvp-env.sh"
    nros_armfvp_export "$nros_root"
    source "$nros_root/scripts/lib/sdk-tool-path.sh"
    _sdk_tools="$(nros_sdk_tool_path_prefix make ninja)"
    cd "$workspace"
    export PATH="${_sdk_tools:+$_sdk_tools:}$PATH"
    # issue 1254 — the resolver, not a fifth spelling of the path.
    # issue 0698 — name the toolchain variant: Zephyr 3.7 expands it UNQUOTED,
    # and CMake 4 refuses the configure when it is unset (phase-511 found these
    # four FVP recipes were the callers that rule never reached).
    source "$nros_root/scripts/build/zephyr-toolchain.sh"
    export ZEPHYR_TOOLCHAIN_VARIANT="$(nros_zephyr_toolchain_variant fvp_baser_aemv8r)"
    export ZEPHYR_SDK_INSTALL_DIR="$(bash "$nros_root/scripts/lib/zephyr-sdk.sh" --root "$nros_root" resolve)"
    # #6549 -- a dir configured without the model is reconfigured, not run.
    nros_armfvp_cache_refresh "$fvp_build"
    west build -d "$fvp_build" -t run

# phase-337 W7.b — the S32Z270-DC RTU0 board left the tree with the other
# scaffolds: `nros-board-s32z270dc2-r52` had ZERO cargo consumers, its
# `build-s32z-board-import` recipe had NO caller, and its `board_import_s32z`
# fixture was never registered in WEST_FIXTURES — so nothing ever built it.
# The board's reference consumer (ASI `zephyr-s32z`) is out-of-tree and
# C++-only; per RFC-0064 a Zephyr board is a conf bundle its integrator owns,
# not a crate here. `build-fvp-board-import` above is the surviving
# `nano_ros_use_board()` import proof.
