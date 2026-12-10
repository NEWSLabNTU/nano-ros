build:
    @echo "Zephyr has no separate core build; use 'just zephyr build-examples' for the matrix, or 'just zephyr build-one <example> <rmw>' for one."

# Build ONE Zephyr example for the selected line (NROS_ZEPHYR_VERSION).
# Reproduces the Phase 180.A orchestration: host nros-codegen + (4.4) the
# Python 3.12 venv on PATH + host toolchain. Assumes `just zephyr setup`
# already ran (it applies the 3.7 patch set / provisions the 4.4 venv).
#   just zephyr build-one c/talker zenoh
#   NROS_ZEPHYR_VERSION=4.4 just zephyr build-one c/talker zenoh
[group("examples")]
build-one example rmw="zenoh" board="native_sim/native/64":
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    # phase-400 W5 — `nros_build_dir` and the KIND constants come from here, and
    # this must happen BEFORE the recipe changes into the west workspace: the
    # path is relative to the repo root.
    source scripts/build/build-root.sh
    # issue 1379 — this build names its OWN nros module, and it is resolved
    # BEFORE the `cd "$workspace"` below because the root it is given is the
    # current directory.
    #
    # phase-449 W1 taught three builders to do this and left this one — the
    # exact command issue 1379 reports — still compiling whatever module the
    # workspace happened to be bound to. On the host that filed it that was
    # another clone entirely, so `build-one` linked half of one tree and half
    # of another with nothing warning. Measurement: scripts/lib/zephyr-module.sh.
    source scripts/lib/zephyr-module.sh
    nros_module_arg="$(nros_zephyr_module_cmake_arg "$(pwd)")"
    # Phase 180.B — examples read the ROS interface package dirs from env
    # (no more hardcoded /opt/ros/humble/share/* PKG_DIR). Default to the
    # stock Humble install; override per package if your ROS lives elsewhere.
    export NROS_STD_MSGS_DIR="${NROS_STD_MSGS_DIR:-/opt/ros/humble/share/std_msgs}"
    export NROS_EXAMPLE_INTERFACES_DIR="${NROS_EXAMPLE_INTERFACES_DIR:-/opt/ros/humble/share/example_interfaces}"
    export NROS_BUILTIN_INTERFACES_DIR="${NROS_BUILTIN_INTERFACES_DIR:-/opt/ros/humble/share/builtin_interfaces}"
    export NROS_UNIQUE_IDENTIFIER_MSGS_DIR="${NROS_UNIQUE_IDENTIFIER_MSGS_DIR:-/opt/ros/humble/share/unique_identifier_msgs}"
    export NROS_ACTION_MSGS_DIR="${NROS_ACTION_MSGS_DIR:-/opt/ros/humble/share/action_msgs}"
    workspace="$(realpath {{ZEPHYR_WORKSPACE}} 2>/dev/null || echo "")"
    if [ -z "$workspace" ] || [ ! -d "$workspace/zephyr" ]; then
        echo "Zephyr {{NROS_ZEPHYR_VERSION}} workspace not set up — run:"
        echo "  NROS_ZEPHYR_VERSION={{NROS_ZEPHYR_VERSION}} just zephyr setup"
        exit 1
    fi
    # 4.4 line: run west through the Python 3.12 venv (Task 2b) + host
    # toolchain (native_sim = host gcc). Invoke west via the venv interpreter
    # EXPLICITLY rather than prepending the venv to PATH — a PATH prepend also
    # shadows `python3` for build subprocesses, which breaks the cyclonedds
    # descriptor codegen (ROS msg2idl needs catkin_pkg/rosidl_adapter from the
    # system ROS python 3.10, not the venv 3.12). west passes WEST_PYTHON to
    # cmake so find_package(Python3>=3.12) is still satisfied.
    # issue 0698 follow-up — the Zephyr venv is this lane's, not the session's.
    # Issue 2821 — the line's interpreter comes from the one resolver, which
    # reads the floor from this workspace's own tree; it used to be a just
    # variable keyed on the version string.
    source scripts/build/zephyr-python.sh
    zpy="$(nros_zephyr_python "$workspace")"
    west_cmd=(west)
    [ -z "$zpy" ] || west_cmd=("$zpy" -m west)
    # issues 0087 + 0698 — host gcc toolchain for native_sim on ANY line
    # (board-keyed, not version-keyed); real boards name `zephyr` rather than
    # leaving the variant unset, which is what CMake 4 rejects. Shared rule:
    # scripts/build/zephyr-toolchain.sh. The venv python switch above stays
    # 4.4-specific (find_package Python3>=3.12).
    source scripts/build/zephyr-toolchain.sh
    export ZEPHYR_TOOLCHAIN_VARIANT="$(nros_zephyr_toolchain_variant "{{board}}")"
    # issue 1811 — the SDK this Zephyr tree pins, not the registry's highest.
    if ! _sdk_env="$(nros_zephyr_sdk_env "{{board}}" "$workspace/zephyr")"; then
        exit 1
    fi
    [ -n "$_sdk_env" ] && export "$_sdk_env"
    # Host codegen tool — nros_generate_interfaces() needs it (version-independent).
    nros_cargo_ensure_codegen_c
    codegen_tool="$(nros_cargo_codegen_c_bin)"
    src="$(pwd)/examples/zephyr/{{example}}"
    [ -d "$src" ] || { echo "no example at $src"; exit 1; }
    # phase-531 W6 — a migrated witness is a single-node WORKSPACE
    # (`src/<node>` + `src/<node>_bringup`), whose west application `nros build`
    # generates. The image declares its board, so `-b` is not passed: the board
    # picks the image instead (`zephyr_<rmw>` on native_sim, `mps2_<rmw>` on
    # mps2/an385, the bringup's names).
    if [ -f "$src/.colcon_workspace" ]; then
        bringups=("$src"/src/*_bringup)
        [ "${#bringups[@]}" = 1 ] && [ -f "${bringups[0]}/system.toml" ] \
            || { echo "zephyr/{{example}}: expected ONE src/*_bringup, found ${bringups[*]}"; exit 1; }
        case "{{board}}" in
        native_sim*) image="zephyr_{{rmw}}" ;;
        mps2*) image="mps2_{{rmw}}" ;;
        *) echo "zephyr/{{example}}: no image for board {{board}} (the bringup names native_sim and mps2/an385 images)"; exit 1 ;;
        esac
        build_root="$(scripts/lib/zephyr-workspace.sh --version "{{NROS_ZEPHYR_VERSION}}" build-root)"
        mkdir -p "$build_root"
        bd="$build_root/build-one-$(echo '{{example}}' | tr '/' '-')-{{rmw}}-$(echo '{{board}}' | tr '/' '-')"
        target="$(basename "${bringups[0]}"):$image"
        echo "Zephyr {{NROS_ZEPHYR_VERSION}}: nros build $target (zephyr/{{example}}) -> $bd"
        path="$PATH"
        [ -z "$zpy" ] || path="$(dirname "$zpy"):$PATH"
        (cd "$workspace" && PATH="$path" "$codegen_tool" build "$target" --workspace "$src" -- -d "$bd")
        echo "Built: $bd/zephyr/zephyr.elf"
        exit 0
    fi
    # Rust examples consume the generated interface crates (std_msgs +
    # transitively builtin_interfaces, …) as cargo path-deps via
    # .cargo/config.toml's [patch.crates-io] — those crates must exist before the
    # cargo-driven west build. The C/C++ paths codegen in cmake via
    # nros_generate_interfaces(); the Rust path has no cmake equivalent, so run
    # `nros dev codegen rust` here. Needs ROS sourced (AMENT_PREFIX_PATH resolves
    # the .msg defs — CI sources it; locally `source /opt/ros/<distro>/setup.bash`).
    case "{{example}}" in
    rust/*)
        echo "Zephyr: generating Rust interface crates for {{example}}"
        # Phase 214.I.2 — fail-loud prereq guard: `nros configure` is absent
        # from the shipped 0.3.7 release. Probe; emit `[PREREQ]` + exit 0
        # if missing rather than cascading into clap noise.
        nros_require_sync "$codegen_tool"
        # Phase 214.J.2 — wipe `generated/` on trait-surface drift before sync.
        source "$(pwd)/scripts/build/codegen-stamp.sh"
        NROS_REPO_DIR="$(pwd)" nros_codegen_stamp_check_or_wipe "$src"
        # issue 0318 — no `--no-metadata` needed. A zephyr entry is claimed by
        # an image (its own `system.toml`, or the bringup's — issue 1289; the
        # `[package.metadata.nros.entry]` marker and `deploy.zephyr` table it
        # replaced are retired), which `nros` reads as deploy-bound, so
        # it skips the host probe for that component by itself
        # (the probe cannot compile it: the `zephyr` crate's build script wants
        # `DOTCONFIG` from a cmake configure this sync is the prerequisite for).
        # The flag was a blunter version of the same thing — it suppressed
        # probing for EVERY component in the workspace.
        "$codegen_tool" configure "$src"
        NROS_REPO_DIR="$(pwd)" nros_codegen_stamp_write "$src"
        ;;
    esac
    # phase-481 W3 — the leaf builds ONE of its `system.toml` images, one per
    # RMW (`zephyr_<rmw>`), selected with -DNROS_IMAGE. The image's RMW, API,
    # agent endpoint and knobs reach Kconfig through the nano-ros module's
    # rendering, and the module adds the image's own `conf` fragment (the
    # Zephyr-native `prj-<rmw>.conf`) AHEAD of the caller's EXTRA_CONF_FILE.
    # So CONF_FILE is just `prj.conf` (explicit, which keeps Zephyr from
    # auto-merging the per-leaf `boards/*.conf`), and the board tail rides
    # EXTRA_CONF_FILE so it still merges AFTER the image's fragment, exactly
    # where it sat in the old `prj.conf;prj-<rmw>.conf;<tail>` CONF_FILE.
    #
    # native_sim has no tail (issue 2157): its NSOS network is the board
    # package's `nros-nsos` snippet, which the module hook adds to SNIPPET on
    # every Zephyr line.
    conf="prj.conf"
    tail=""
    case "{{board}}" in
    qemu_cortex_m3*|mps2*)
        # No entropy device on these boards; the net stack needs sys_rand_get.
        # Overlays live here rather than in a per-example `boards/*.conf`
        # because Zephyr only auto-merges those when CONF_FILE is UNSET
        # (cmake/modules/configuration_files.cmake:39) and every build here
        # sets it explicitly — so a `boards/` fragment is silently inert.
        # phase-391 W3 — `mps2*` added: `build-one c/talker zenoh mps2/an385`
        # failed on `z_impl_sys_rand_get` for exactly this reason, while the
        # fixture lane's mps2 images (which get the fragment) link fine. The
        # conf's content is board-agnostic (TEST/TIMER_RANDOM_GENERATOR).
        # NOTE `qemu_cortex_m3` itself is the TI LM3S6965 (256K flash / 64K
        # RAM) — far too small for a zenoh image; mps2/an385 is the Cortex-M
        # board this repo actually targets.
        tail="$(pwd)/cmake/zephyr/qemu-cortex-m3.conf"
        ;;
    esac
    # issues 1166 + 1399 — the build dir is THIS checkout's, and its name holds
    # the board. It used to be `$workspace/build-<example>-<rmw>`: the workspace
    # is shared by every checkout on the host (RFC-0095 D1), and the name was
    # the same for every board. So two checkouts, or two boards, configured one
    # directory: west refused the sequential case with an error about the
    # developer's own command, and nothing caught the concurrent one.
    #
    # The root is issue 1596's per-checkout build root, the one the fixture
    # lane already uses. The `build-one-` prefix keeps these dirs apart from
    # the fixture leaves there (`build-<leaf>`, routed by NAME, issue 1016),
    # and keeps them under `just zephyr clean` and `gc-zephyr-builds.py`, which
    # both take `build-*`. No test reads this path.
    build_root="$(scripts/lib/zephyr-workspace.sh --version "{{NROS_ZEPHYR_VERSION}}" build-root)"
    mkdir -p "$build_root"
    bd="$build_root/build-one-$(echo '{{example}}' | tr '/' '-')-{{rmw}}-$(echo '{{board}}' | tr '/' '-')"
    echo "Zephyr {{NROS_ZEPHYR_VERSION}}: building zephyr/{{example}} ({{rmw}}, {{board}}) -> $bd"
    cd "$workspace"
    # phase-400 W5 — share the cargo dependency mass across images.
    #
    # Zephyr was the one platform building every image against its own cargo
    # target dir: 191 of them across 89 west build trees, each recompiling the
    # same ~86 host crates. The six other platforms have passed a shared root
    # since issue 0805; this is the same call they make.
    #
    # Safe here only because the generated headers no longer come from inside
    # that directory (W5.c): they are placed from `$OUT_DIR`, which cargo reports
    # even on a cache hit. Before that, sharing left every image after the first
    # without its headers.
    shared_cargo_root="$(nros_build_dir "$NROS_KIND_CORROSION_CARGO" zephyr)"
    "${west_cmd[@]}" build -b "{{board}}" -d "$bd" "$src" -- \
        -DCONF_FILE="$conf" ${tail:+-DEXTRA_CONF_FILE="$tail"} \
        -DNROS_IMAGE="zephyr_{{rmw}}" -D_NANO_ROS_CODEGEN_TOOL="$codegen_tool" \
        -DNROS_SHARED_CARGO_ROOT="$shared_cargo_root" "$nros_module_arg"
    echo "Built: $bd/zephyr/zephyr.elf"

# Phase 180.B item 5 — copy-out CI check. Copies an example OUT of the
# repo tree and builds it against the nano-ros Zephyr module on the 4.4
# line, proving the module-only consumption contract (no repo-tree
# walk-up). PASS iff it reaches zephyr.elf. Idempotent; cleans its temp
# dir. Args: <example> <rmw> <board> (defaults c/talker zenoh native_sim).
#   just zephyr check-copy-out
#   just zephyr check-copy-out c/listener zenoh
[group("examples")]
check-copy-out example="c/talker" rmw="zenoh" board="native_sim/native/64":
    ./scripts/zephyr/check-copy-out.sh "{{example}}" "{{rmw}}" "{{board}}"

# issue 0805 — these four recipes DELEGATE to the fixture driver instead of
# looping `build-one` per example, which is what they used to do.
#
# The loops were 24 serial `just zephyr build-one` invocations. They resemble the
# serial-dispatch defect fixed on threadx_riscv64, but that fix does NOT transfer
# — fanning these out would be wrong for reasons already written down here:
#
#   * `build-one` passes no `-j` to `west build`, so each leaf's ninja already
#     takes full `nproc`. N-wide dispatch is N x nproc; the fixture driver bounds
#     total concurrency with a shared fifo jobserver and says outright that the
#     naive form "would oversubscribe to N x ninja_jobs".
#   * The issue-0086 rustup race: `zephyr-ci.just` pre-adds the rust-std targets
#     SERIALLY before its fan-out because concurrent cargo collides on
#     `~/.rustup/downloads/<hash>.partial`. `build-one` has no such guard.
#   * `build-one` pins no toolchain-capability cache dir and takes no repo-level
#     flock; the fixture path does both.
#
# So the answer is not a fan-out but the driver, which is correctly parallel and
# already owns every leaf these loops built. Coverage verified as SETS, not
# counts: each filter below selects exactly the six examples its loop named, and
# `build-fixtures` also applies the same cortex-a9 patch and workspace check the
# loops did.
#
# This delegation was written once, REVERTED because the fixture path could not
# build anything (issue 0845 — a de-duplicated `-include` plus a shim that was
# not inert inside picolibc's own build), and re-landed after that was fixed.
# Same shape as issue 0549 below: a second builder for fixtures the manifest
# already owns is a divergence waiting to happen — and it happened, with only the
# CI-facing one broken.
# Build Zephyr Rust examples (all Rust examples for native_sim)
[group("examples")]
build-rust-examples:
    #!/usr/bin/env bash
    set -e
    # Coverage verified as a SET against the loop this replaced.
    NROS_ZEPHYR_FIXTURE_FILTER='build-rust-.*-zenoh' just zephyr build-fixtures

# Build Zephyr C examples
[group("examples")]
build-c:
    #!/usr/bin/env bash
    set -e
    # Coverage verified as a SET against the loop this replaced.
    NROS_ZEPHYR_FIXTURE_FILTER='build-c-.*-zenoh' just zephyr build-fixtures

# issue 0549 — the `build-logging-smoke` recipe lived here and is GONE. It was
# a SECOND builder for a fixture the manifest already declares: it wrote
# `<workspace>/build-logging-smoke/` (which the test reads) while the manifest
# leaf wrote a different dir nothing read, behind a flag no lane passed. The
# leaf builds with `just zephyr build-fixtures` now, into the same dir.

# Build Zephyr C++ examples
[group("examples")]
build-cpp:
    #!/usr/bin/env bash
    set -e
    # Coverage verified as a SET against the loop this replaced.
    NROS_ZEPHYR_FIXTURE_FILTER='build-cpp-.*-zenoh' just zephyr build-fixtures

# Build Zephyr C + C++ examples against the XRCE-DDS backend
[group("examples")]
build-xrce:
    #!/usr/bin/env bash
    set -e
    # Coverage verified as a SET against the loop this replaced.
    NROS_ZEPHYR_FIXTURE_FILTER='build-(c|cpp)-.*-xrce' just zephyr build-fixtures

# Build all Zephyr examples (Rust + C + C++ + XRCE)
[group("main")]
build-examples: build-rust-examples build-c build-cpp build-xrce
    @echo "All Zephyr examples built!"

# Build every Zephyr tier: core artifacts, examples, and test fixtures.
[group("full-matrix")]
build-all: build build-examples build-fixtures
    @echo "Zephyr build-all completed."

# Run Zephyr E2E tests (requires pre-built Zephyr examples; native_sim uses NSOS on host loopback)
#
# Phase 214.Q: `build-fixtures` is sequenced as a prereq so the nextest
# harness never explodes with "Zephyr fixture binary is stale" — recipes
# own the build-then-test sequencing.
[group("main")]
test verbose="": build-fixtures
    #!/usr/bin/env bash
    bash scripts/dev/deprecated-scope-alias.sh zephyr test "just test zephyr"
    set -e
    # Issue 2997 -- every consumer of the Zephyr boards' Runtime cells
    # (`matrix::consumer_of`), DERIVED, not `--test zephyr` alone, which left
    # eleven of twelve consumers to other lanes. Through `_nextest-platform`,
    # so the run gets the junit rewrite and the skip budget the other modules
    # have, and is scoped to the board's coordinates: a sibling board's cell
    # lane-skips. Gate: `check platform-lane-cells`.
    if ! bins="$(bash scripts/test/module-consumers.sh zephyr)"; then exit 1; fi
    just _nextest-platform "$bins" '{{verbose}}' '' ''

# Run all Zephyr tests (zenoh + XRCE + C)
[group("full-matrix")]
test-all verbose="":
    #!/usr/bin/env bash
    set +e
    failed=0
    just zephyr test {{verbose}} || failed=1
    just zephyr test-xrce {{verbose}} || failed=1
    just zephyr test-c || failed=1
    if [ $failed -ne 0 ]; then
        echo "FAIL: Some Zephyr tests failed."
        exit 1
    fi

# Phase 121.6 — build the Zephyr native_sim smoke test for
# nros-platform-zephyr. Pulls platform.c + timer.c (not net.c)
# directly into a minimal Zephyr application and links via west.
[group("examples")]
build-c-port:
    #!/usr/bin/env bash
    set -e
    # Phase 220.D — derive workspace from the same {{ZEPHYR_WORKSPACE}}
    # used by every other zephyr recipe; the old hardcoded
    # `zephyr-workspace/env.sh` only worked under the legacy in-tree
    # layout and silently broke under the canonical
    # `../nano-ros-workspace` sibling layout produced by Phase 218 setup.
    WORKSPACE="{{ZEPHYR_WORKSPACE}}"
    if [ ! -f "$WORKSPACE/env.sh" ]; then
        echo "$WORKSPACE/env.sh missing — run: just zephyr setup" >&2
        exit 2
    fi
    source scripts/build/jobserver-pool.sh
    make_bin="$(nros_configure_make)"
    # issue 1638 — existing store dirs only; a missing pin is reported.
    source scripts/lib/sdk-tool-path.sh
    sdk_tool_prefix="$(nros_sdk_tool_path_prefix make ninja)"
    export PATH="${sdk_tool_prefix:+$sdk_tool_prefix:}$PATH"
    source "$WORKSPACE/env.sh"
    # issue 0698 follow-up — the Zephyr venv is this lane's, not the session's.
    # Issue 2821 — west runs UNDER the line's interpreter (it passes its own
    # sys.executable to cmake as WEST_PYTHON), resolved against this line's
    # floor; a bare `west` here configured 4.4 under the system 3.10.
    source scripts/build/zephyr-python.sh
    zpy="$(nros_zephyr_python "$WORKSPACE")"
    west_cmd=(west)
    [ -z "$zpy" ] || west_cmd=("$zpy" -m west)
    # issue 0698 — native_sim builds with the host toolchain, named rather than
    # left unset (CMake 4 refuses Zephyr 3.7's unquoted expansion of it).
    source scripts/build/zephyr-toolchain.sh
    export ZEPHYR_TOOLCHAIN_VARIANT="$(nros_zephyr_toolchain_variant native_sim/native/64)"
    # Issue 2821 — a build dir is one tree's. The dir is per line now, and a
    # cache that still names ANOTHER Zephyr tree (a moved workspace, or a dir
    # from before the split) is rebuilt pristine, saying so, never reconfigured
    # across trees.
    bd="{{ZEPHYR_C_PORT_DIR}}"
    mkdir -p "$(dirname "$bd")"
    pristine=()
    if [ -f "$bd/CMakeCache.txt" ]; then
        cached="$(sed -n 's/^ZEPHYR_BASE:[A-Z]*=//p' "$bd/CMakeCache.txt" | head -n 1)"
        want="$(realpath "$WORKSPACE/zephyr")"
        if [ -n "$cached" ] && [ "$(realpath "$cached" 2>/dev/null || echo "$cached")" != "$want" ]; then
            echo "build-c-port: $bd was configured for $cached, not $want; rebuilding it pristine" >&2
            pristine=(-p always)
        fi
    fi
    "${west_cmd[@]}" build -b native_sim/native/64 "${pristine[@]}" \
        -d "$bd" tests/zephyr-c-smoke \
        -- -DMAKE="$make_bin"

# Phase 121.6 — run the Zephyr native_sim smoke test on the host.
#
# Issue 1720 — runs in the nightly Zephyr cron (nightly.yml
# `zephyr-dual-line-summary`, 3.7 line). A missing west workspace is a
# REPORTED skip (`nros_check_unverified`), never a silent pass, and a lane that
# provisions one sets NROS_CHECK_SKIP_STRICT=1.
[group("debug")]
test-c-port:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ ! -f "{{ZEPHYR_WORKSPACE}}/env.sh" ]; then
        source scripts/build/check-skip.sh
        nros_check_unverified zephyr-c-port-smoke "no Zephyr west workspace at {{ZEPHYR_WORKSPACE}} (env.sh absent) — just setup zephyr" || exit 1
        exit 0
    fi
    "{{just_executable()}}" zephyr build-c-port
    # issue 1741 — an image is bounded by a deadline that ESCALATES.
    . scripts/lib/deadline.sh
    "${NROS_DEADLINE[@]}" 15 "{{ZEPHYR_C_PORT_DIR}}/zephyr/zephyr.exe"

# Issue 2878 -- an image selects a tracing backend it registers itself.
# Builds `tests/zephyr-tracing-custom-backend` (a plain native_sim app whose
# own backend is picked by CONFIG_TRACING_BACKEND_CUSTOM(_NAME)) against this
# line's workspace, runs it, and finds its CTF `app_marker` event, id and
# payload, in the stream that backend recorded. A workspace without the edit
# is refused by name (the patch script's check mode), not built: re-run
# `nros setup board` or `just zephyr setup` to apply the patch set. A missing
# workspace is a REPORTED skip, as `test-c-port`'s.
[group("debug")]
test-tracing-custom-backend:
    #!/usr/bin/env bash
    set -euo pipefail
    WORKSPACE="{{ZEPHYR_WORKSPACE}}"
    if [ ! -f "$WORKSPACE/env.sh" ]; then
        source scripts/build/check-skip.sh
        nros_check_unverified zephyr-tracing-custom-backend "no Zephyr west workspace at $WORKSPACE (env.sh absent) -- just setup zephyr" || exit 1
        exit 0
    fi
    NROS_PATCH_CHECK=1 bash scripts/zephyr/tracing-custom-backend-patch.sh "$WORKSPACE"
    source scripts/lib/zephyr-patchset.sh
    line="$(nros_zephyr_workspace_line "$WORKSPACE")"
    source scripts/build/jobserver-pool.sh
    make_bin="$(nros_configure_make)"
    source scripts/lib/sdk-tool-path.sh
    sdk_tool_prefix="$(nros_sdk_tool_path_prefix make ninja)"
    export PATH="${sdk_tool_prefix:+$sdk_tool_prefix:}$PATH"
    source "$WORKSPACE/env.sh"
    source scripts/build/zephyr-python.sh
    zpy="$(nros_zephyr_python "$WORKSPACE")"
    west_cmd=(west)
    [ -z "$zpy" ] || west_cmd=("$zpy" -m west)
    source scripts/build/zephyr-toolchain.sh
    export ZEPHYR_TOOLCHAIN_VARIANT="$(nros_zephyr_toolchain_variant native_sim/native/64)"
    # One build dir per line, always pristine: the test is about the tree.
    bd="$(scripts/lib/zephyr-workspace.sh --version "$line" build-root)/tracing-custom-backend"
    mkdir -p "$(dirname "$bd")"
    "${west_cmd[@]}" build -b native_sim/native/64 -p always \
        -d "$bd" tests/zephyr-tracing-custom-backend \
        -- -DMAKE="$make_bin"
    . scripts/lib/deadline.sh
    out="$bd/run.log"
    # -stop_at: main() returns, native_sim does not exit on its own.
    "${NROS_DEADLINE[@]}" 15 "$bd/zephyr/zephyr.exe" -stop_at=1 > "$out" 2>&1 || true
    python3 tests/zephyr-tracing-custom-backend/check-output.py "$out" "$line"

# Phase 180.A Task 10 — dual-line CI. Build a representative example
# (default c/talker zenoh) on BOTH the 3.7 LTS line and the 4.4 rolling
# line via `build-one`, reporting per-line pass/fail. A line whose
# workspace is not set up SKIPS with a message (never a silent pass);
# a line whose workspace IS set up but fails to build is a hard FAIL.
# Exit non-zero iff any present line failed.
#   just zephyr ci-both
#   just zephyr ci-both cpp/listener zenoh
[group("full-matrix")]
ci-both example="c/talker" rmw="zenoh":
    #!/usr/bin/env bash
    set -uo pipefail
    declare -A WS=( [3.7]="${NROS_ZEPHYR_WORKSPACE_37:-../nano-ros-workspace}"
                    [4.4]="${NROS_ZEPHYR_WORKSPACE_44:-../nano-ros-workspace-4.4}" )
    overall=0
    declare -A RESULT
    for line in 3.7 4.4; do
        ws="${WS[$line]}"
        ws_abs="$(realpath "$ws" 2>/dev/null || echo "")"
        if [ -z "$ws_abs" ] || [ ! -d "$ws_abs/zephyr" ]; then
            echo "=== Zephyr $line: SKIP (workspace not set up at $ws — run: NROS_ZEPHYR_VERSION=$line just zephyr setup)"
            RESULT[$line]="SKIP"
            continue
        fi
        echo "=== Zephyr $line: building zephyr/{{example}} ({{rmw}}) via build-one ==="
        if NROS_ZEPHYR_VERSION="$line" NROS_ZEPHYR_WORKSPACE="$ws_abs" \
            just zephyr build-one "{{example}}" "{{rmw}}"; then
            echo "=== Zephyr $line: PASS ==="
            RESULT[$line]="PASS"
        else
            echo "=== Zephyr $line: FAIL ==="
            RESULT[$line]="FAIL"
            overall=1
        fi
    done
    echo
    echo "================ dual-line summary ================"
    for line in 3.7 4.4; do
        printf "  Zephyr %-4s : %s\n" "$line" "${RESULT[$line]}"
    done
    echo "==================================================="
    if [ "$overall" -ne 0 ]; then
        echo "FAIL: at least one present Zephyr line failed."
        exit 1
    fi
    echo "OK: all present Zephyr lines built (skips reported above)."

# Issue 0651 direction 3 — the 4.4 cell tier 3 runs. `ci-both` is the wrong
# vehicle for a TIER: it SKIPS a line whose workspace is absent, by design, and
# a skip that reports the same colour as a pass is the exact failure this issue
# was filed about. Tier 3 is pre-release and on demand, so it can afford to
# REQUIRE what it claims to cover.
#
# So this asserts the workspace before building, and fails with the remedy when
# it is missing. There is deliberately NO escape hatch: an opt-out here would
# reintroduce "ci-full says tier 3 passed" over a line nobody built. A host that
# cannot provision 4.4 runs tier 2 (`just ci-matrix`), which never claimed to.
#
# One representative example, matching what the nightly's `ci-both` job builds —
# the point is that a Kconfig or API change fails HERE rather than a day later
# attributed to whatever else moved that night.
[group("full-matrix")]
tier3-cell example="c/talker" rmw="zenoh":
    #!/usr/bin/env bash
    set -euo pipefail
    ws="${NROS_ZEPHYR_WORKSPACE_44:-../nano-ros-workspace-4.4}"
    ws_abs="$(realpath "$ws" 2>/dev/null || echo "")"
    if [ -z "$ws_abs" ] || [ ! -d "$ws_abs/zephyr" ]; then
        echo "error: tier 3 covers the Zephyr 4.4 line and its workspace is absent." >&2
        echo "  looked for: $ws/zephyr" >&2
        echo >&2
        echo "  Provision it:  NROS_ZEPHYR_VERSION=4.4 just zephyr setup" >&2
        echo >&2
        echo "  NOT skipped on purpose (issue 0651): a lane that skips when" >&2
        echo "  unprovisioned reports the same colour as one that passed, which is" >&2
        echo "  what let 4.4 breakage reach the nightly unattributed. If this host" >&2
        echo "  cannot provision 4.4, run tier 2 (just ci-matrix) instead — it does" >&2
        echo "  not claim to cover this line." >&2
        exit 1
    fi
    bash scripts/ci/lane-cells-started.sh  # #5258: past this cell's own preflight
    echo "=== tier 3: Zephyr 4.4 — building zephyr/{{example}} ({{rmw}}) ==="
    NROS_ZEPHYR_VERSION=4.4 NROS_ZEPHYR_WORKSPACE="$ws_abs" \
        just zephyr build-one "{{example}}" "{{rmw}}"
    echo "=== tier 3: Zephyr 4.4 OK ==="

# CI: doctor + test
[group("full-matrix")]
ci: doctor test

# Run Zephyr tests with full rebuild
[group("debug")]
test-full verbose="": build-examples
    just zephyr test {{verbose}}

# Run Zephyr XRCE E2E tests
[group("debug")]
test-xrce verbose="":
    #!/usr/bin/env bash
    set -e
    source scripts/build/cargo.sh
    cargo_nextest_args=($(nros_cargo_nextest_args))
    args=(-p nros-tests --test zephyr --no-fail-fast -E 'test(xrce)')
    if [ -z "{{verbose}}" ]; then
        args+=(--failure-output never)
    else
        args+=(--success-output immediate --failure-output immediate)
    fi
    # #6381: through gate-nextest.sh, so the flake quarantine reaches it.
    bash scripts/test/gate-nextest.sh zephyr-xrce "${cargo_nextest_args[@]}" "${args[@]}"

# An nros zenoh-pico publisher in a Zephyr NATIVE_SIM image reaches a stock
# `ros2 topic echo`
# subscriber (issue 0141) — the only `interop::CELLS` cell built through the
# west leaves rather than native fixtures, so it has TWO build channels and
# fails on either missing (phase-433 / issue 1127; a skip before issue 1758).
#
# Deliberately NOT sequenced after `build-fixtures` the way `just zephyr test`
# is: this is an aimable unit, and running the whole west lane to reach one
# cell is not something anyone would type. Build the fixture, then aim.
#
# Its baked router port is shared with `entry_e2e`'s zephyr_rust_qos cell, so
# nextest serializes the two in `matrix-consumers-serial`.
# The west-built qos entry comes from `just zephyr build-fixtures`.
# Runs `qos_zephyr_ros2_interop_e2e`; needs ROS 2 + `rmw_zenoh_cpp` + that entry.
[group("debug")]
test-ros2-qos verbose="":
    @just _test-focused 'binary(=qos_zephyr_ros2_interop_e2e)' {{verbose}}

# phase-441 W1 — the same crossing, one BOARD over: an nros zenoh-pico publisher
# on a 32-bit Cortex-M3 (`mps2_an385`, Zephyr's IN-KERNEL IP stack over
# `eth_smsc911x`, QEMU SLIRP) reaches a stock `ros2 topic echo` subscriber.
#
# Its sibling `test-ros2-qos` runs the same shape on `native_sim/native/64`,
# where the sockets are the HOST's — so that cell says nothing about an RTOS
# network stack and this one is the first live-peer cell that does.
#
# Same aiming contract as `test-ros2-qos`: deliberately NOT sequenced after
# `build-fixtures`, because running the whole west lane to reach one cell is not
# something anyone would type. Build the leaf
# (`just zephyr build-fixtures`, `build-cortex-m-c-talker-zenoh`), then aim.
#
# Needs ROS 2 + `rmw_zenoh_cpp` + `qemu-system-arm`; a missing one is an `unmet!` red (issue 1758).
[group("debug")]
test-ros2-cortex-m verbose="":
    @just _test-focused 'binary(=pubsub_zephyr_cortex_m_ros2_interop_e2e)' {{verbose}}

# Every ACCEPTED action goal returns a RESULT from a `native_sim` IMAGE, and the
# image's zenoh reply-slot table refused nothing — issue 0902 / phase-455 W4.
#
# The same two questions `just linux test-action-completion` asks of a host
# process, asked of a Zephyr build with its own allocator and thread model. The
# pair is the west-built `rust/action-server` leaf (the SERVER, so the queryable
# and its reply-slot table are INSIDE the image) and the native
# `action-client-multigoal` probe, both on one ephemeral `rmw_zenohd`.
#
# A RUNNER, not a sweep, for the reason the phase states: an unmet precondition
# inside a sweep was a `skip!` rendered `<skipped>`, which nobody could tell
# from a pass (an `unmet!` red since issue 1758). `_test-focused` carries the shared skip accounting.
#
# Two build channels, so it fails on either: the west leaf
# (`just zephyr build-one rust/action-server zenoh`) and the native fixture
# (`just linux build-fixture-rust`). Deliberately NOT sequenced after either —
# running a whole lane to reach one cell is not something anyone would type.
#
# NOT a witness for a device: NSOS puts the sockets in the HOST kernel, so no
# RTOS network stack is in the path (the `interop.rs:330-335` correction).
# Runs one `zephyr` case; needs the west action-server leaf + `rmw_zenohd` + the native probe fixture.
[group("debug")]
test-action-completion verbose="":
    @just _test-focused 'binary(=zephyr) and test(action_goal_completion_rate)' {{verbose}}

# Run Zephyr C examples test
[group("debug")]
test-c:
    ./tests/zephyr/run-c.sh

# Clean Zephyr build directories
[group("main")]
clean:
    #!/usr/bin/env bash
    # issue 1596 — THIS checkout's build dirs, which no longer live in the
    # shared workspace (the list that stood here named 20 leaf spellings the
    # manifest retired long ago, in a directory every worktree shares).
    build_root="$(scripts/lib/zephyr-workspace.sh --version "{{NROS_ZEPHYR_VERSION}}" build-root)"
    rm -rf "$build_root"/build-*
    echo "Zephyr build directories cleaned under $build_root"

# Force rebuild Zephyr examples
rebuild: clean build-examples

# Show Zephyr help
help:
    @echo "Zephyr Examples"
    @echo "==============="
    @echo ""
    @echo "Prerequisites:"
    @echo "  Set up Zephyr workspace: ./scripts/zephyr/setup.sh"
    @echo "  (native_sim uses NSOS; no TAP bridge/sudo required.)"
    @echo ""
    @echo "Build examples:"
    @echo "  just zephyr build          # Build Zephyr core artifacts"
    @echo "  just zephyr build-examples # Build all Zephyr examples"
    @echo "  just zephyr build-rust-examples # Build Rust zenoh Zephyr examples"
    @echo "  just zephyr build-c        # Build C zenoh Zephyr examples"
    @echo "  just zephyr build-cpp      # Build C++ zenoh Zephyr examples"
    @echo "  just zephyr build-xrce     # Build XRCE Zephyr examples (Rust + C)"
    @echo "  just zephyr build-all      # Build Zephyr core, examples, and fixtures"
    @echo "  just zephyr rebuild        # Clean and rebuild"
    @echo "  just zephyr clean          # Remove all build directories"
    @echo ""
    @echo "Run tests:"
    @echo "  just zephyr test           # Run zenoh Zephyr E2E tests"
    @echo "  just zephyr test-xrce      # Run XRCE Zephyr E2E tests"
    @echo "  just zephyr test-full      # Rebuild and run zenoh Zephyr tests"
    @echo "  just zephyr test-c         # Run Zephyr C examples test"
    @echo ""
    @echo "Manual build (from Zephyr workspace):"

# =============================================================================
# Run examples (build + launch native_sim binary)
#
# Each recipe passes --seed=$RANDOM so that multiple native_sim instances
# get different Zenoh session IDs. Without unique seeds, deterministic
# entropy produces identical ZIDs and the router rejects the second
# session with Close(MAX_LINKS). On real SoCs this isn't needed — the
# hardware RNG provides unique entropy.
# =============================================================================

# Run Zephyr talker
talker:
    #!/usr/bin/env bash
    set -e
    NROS="$(basename "$(pwd)")"
    WORKSPACE="{{ZEPHYR_WORKSPACE}}"
    cd "$WORKSPACE"
    ./build-talker/zephyr/zephyr.exe --seed=$RANDOM

# Run Zephyr listener
listener:
    #!/usr/bin/env bash
    set -e
    NROS="$(basename "$(pwd)")"
    WORKSPACE="{{ZEPHYR_WORKSPACE}}"
    cd "$WORKSPACE"
    ./build-listener/zephyr/zephyr.exe --seed=$RANDOM

# Run Zephyr service server
service-server:
    #!/usr/bin/env bash
    set -e
    NROS="$(basename "$(pwd)")"
    WORKSPACE="{{ZEPHYR_WORKSPACE}}"
    cd "$WORKSPACE"
    ./build-service-server/zephyr/zephyr.exe --seed=$RANDOM

# Run Zephyr service client
service-client:
    #!/usr/bin/env bash
    set -e
    NROS="$(basename "$(pwd)")"
    WORKSPACE="{{ZEPHYR_WORKSPACE}}"
    cd "$WORKSPACE"
    ./build-service-client/zephyr/zephyr.exe --seed=$RANDOM

# Run Zephyr action server
action-server:
    #!/usr/bin/env bash
    set -e
    NROS="$(basename "$(pwd)")"
    WORKSPACE="{{ZEPHYR_WORKSPACE}}"
    cd "$WORKSPACE"
    ./build-action-server/zephyr/zephyr.exe --seed=$RANDOM

# Run Zephyr action client
action-client:
    #!/usr/bin/env bash
    set -e
    NROS="$(basename "$(pwd)")"
    WORKSPACE="{{ZEPHYR_WORKSPACE}}"
    cd "$WORKSPACE"
    ./build-action-client/zephyr/zephyr.exe --seed=$RANDOM

# Run Zephyr async service client
async-service-client:
    #!/usr/bin/env bash
    set -e
    NROS="$(basename "$(pwd)")"
    WORKSPACE="{{ZEPHYR_WORKSPACE}}"
    cd "$WORKSPACE"
    ./build-async-service-client/zephyr/zephyr.exe

# Start zenohd router for Zephyr examples (allocator rust-pubsub port 7400, all interfaces)
zenohd model="":
    #!/usr/bin/env bash
    set -e
    source scripts/dev/zenohd.sh
    nros_router_exec tcp/0.0.0.0:7400 "{{model}}"

# issue 2400 W6 -- the stack-floor twin lane. Every measured row in
# config/stack-floors.toml whose board has a Renode or QEMU twin: make the
# row's project under build/stack-floor-twin (`nros new` for a template key,
# a copy of the workspace for a bringup key, issue 2963), build it with the
# thread analyzer, run it in the twin with the row's `twin_peers`, and compare
# the peak of the role's thread with the build's own static walk. Fails when
# the peak is above the floor, or when the row is stale, and prints the
# re-measured row. Needs Renode (`nros setup --tool renode`) or QEMU, and
# ROS's `rmw_zenohd`; source ./activate.sh first. ~2 min per row warm.
# ARGS: --only <key>, --seconds N.
# Re-measure every stack-floor row on its twin; fails on a stale row.
[group("debug")]
stack-floor-twin *ARGS:
    python3 scripts/stack-floor-twin.py {{ARGS}}

# phase-557 W8 -- the stack-floor drift check. Every [[observed]] and
# [[drift]] row in config/stack-floors.toml: build the row's image as a user would (a fresh
# `nros new` under build/stack-floor-drift for a template key, `nros build
# <bringup>:<image>` of the in-tree example for a bringup key) and hold the
# walk to the row's `static`: a rise of more than `drift_rise_pct` over the
# row's recorded max fails, naming the row and the re-measure commands; a
# smaller rise, and a fall within `drift_fall_pct`, is a note; a deeper fall
# goes to the job summary as a row to re-measure, never a failure (issue
# 3028). Runs nightly
# (`stack-floor-drift` in nightly.yml). Needs the Zephyr SDK for the nucleo
# rows; source ./activate.sh first. ARGS: --only <key>, --out <dir>.
# Re-walk every observed and drift stack-floor row; fails when a recorded static drifted.
[group("debug")]
stack-floor-drift *ARGS:
    python3 scripts/stack-floor-drift.py {{ARGS}}

# phase-557 W9b -- measure a toolchain archive's builtins (libgcc.a, a
# compiler_builtins rlib) into config/stack-builtins.toml, keyed by the
# archive's code key, and rewrite its json twin. A walk that reaches a
# builtin with no frame names the archive and this recipe; nothing in that
# table is typed by hand. ARGS: --toolchain "<compiler --version line>".
# Measure a toolchain archive's builtin stack frames into config/stack-builtins.toml.
[group("debug")]
stack-builtins ARCHIVE *ARGS:
    python3 scripts/nros-stack-floor.py --measure-builtins {{ARCHIVE}} --into config/stack-builtins.toml {{ARGS}}
