# nano-ros gates: cmake
#
# The cmake layer and the formatters -- configure-time behaviour,
# template hygiene, and clang-format/rustfmt agreement.
#
# One of the topic files `just/check.just` imports. The names stay FLAT -- a
# gate is still `just check <name>` -- because `import` merges definitions
# rather than namespacing them, and ~350 references across docs, scripts and
# workflows spell them that way.
#
# Adding a gate here does not touch any other file, which is the point: for
# most of this repo's life every new gate appended to ONE file, and
# `just/check.just` became the worst conflict surface in the tree at 48 of
# 300 commits.

# Check C formatting only (clang-format) — BUILDLESS, source-free → push lane.
[private]
[metadata("topic", "cmake-build")]
[metadata("family", "fmt")]
c-fmt:
    #!/usr/bin/env bash
    set -e
    source scripts/dev/clang-format.sh
    CF="$(nros_clang_format)"
    echo "Checking C formatting... ($CF)"
    echo "  - clang-format (nros-c headers)"
    find packages/api/nros-c/include -name '*.h' -not -name 'nros_generated.h' -print0 | xargs -0 "$CF" --dry-run --Werror
    echo "  - clang-format (zpico C)"
    "$CF" --dry-run --Werror packages/rmw/zenoh/zpico-zephyr/src/*.c packages/rmw/zenoh/zpico-zephyr/include/*.h
    echo "  - clang-format (C examples, ALL platforms)"
    git ls-files -z 'examples/*/c/**/*.c' 'examples/*/c/**/*.h' ':!examples/px4/**' | xargs -0 "$CF" --dry-run --Werror
    echo "C formatting OK."

# #310 — gate the in-tree cli sub-workspace's rustfmt-cleanliness (it is outside
# the root workspace that `check-workspace`'s `cargo fmt --check` covers).
#
# issue 0337 — `rustfmt` DIRECTLY, not `cargo fmt`, for the same reason as
# `check-example-fmt`: `cargo fmt` runs `cargo metadata`, which has to resolve
# `ros-launch-manifest-model` (historically through a nested launch submodule;
# since phase-332 a git-tag dep that needs a network fetch). This gate is in
# `check-fast`, which is source-free — inits no submodules, fetches nothing —
# so on CI's push lane resolution failed and the gate died before formatting
# anything. Formatting needs no dependency graph.
#
# Scope matches what `cargo fmt` covered: the workspace MEMBERS only. Test
# fixture crates under `tests/fixtures/` are separate packages, not members,
# and were never formatted by this gate — several are deliberately on older
# editions. Issue 2464: the set and the call are `scripts/build/rustfmt-tracked.sh`,
# shared with `just format`.
[private]
[metadata("topic", "cmake-build")]
[metadata("family", "fmt")]
[metadata("issue", "docs-0310")]
cli-fmt:
    NIGHTLY="{{NIGHTLY}}" bash scripts/build/rustfmt-tracked.sh cli --check

# #5390 -- the crates the root workspace EXCLUDES (cross-only boards,
# bench and smoke bins, bare-metal ports, the Verus crate, ...). Root
# `cargo fmt --check` (`workspace-fmt`) reaches members only, and the two
# gates above own `examples/` and `packages/cli`, so before this one the only
# rustfmt pass over these crates was `check-feature-sweep.py`'s per-leaf step,
# which runs on `host-tests` (schedule and dispatch). A one-line diff in
# `nros-board-mps2-an385-freertos/build.rs` rode the queue and turned that
# lane red. The set is read from the root manifest's `exclude` list, so a
# crate added there is covered without an edit here.
[private]
[metadata("topic", "cmake-build")]
[metadata("family", "fmt")]
[metadata("issue", "#5390")]
[metadata("guideline", "GL-0059")]
excluded-fmt:
    NIGHTLY="{{NIGHTLY}}" bash scripts/build/rustfmt-tracked.sh excluded --check

# Issue 2200 — a configure reads the `nros` CLI's stdout line by line, never as
# a cmake list. `string(REPLACE "\n" ";")` split a `;`-joined row value
# (`NROS_LEAF_CONF=<board>/prj.conf;<leaf>/x.conf`) and dropped the tail, so a
# board package with its own `prj.conf` cost a Zephyr leaf its `os_config`
# fragment -- an image with no zenoh link, configured without a word. Pins
# `nros_cli_rows`, the hook's reader against the in-tree mps2-an385-zephyr +
# cpp-port-minimal-publisher pair, and the sweep. Buildless (`cmake -P`).
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-2200")]
cmake-cli-rows:
    @bash packages/testing/nros-tests/tests/cmake_cli_rows.sh

# Issue 3088 -- a path with a `/../` segment fed to CMAKE_CONFIGURE_DEPENDS or
# to a custom command's OUTPUT/DEPENDS is refused: ninja canonicalises it, and
# beside another spelling of the same file the build cannot LOAD ("defined as
# an output multiple times"), the class of issue 0882. Static over every
# tracked cmake file; `--self-test` holds the rule to the shape 3088 shipped.
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-3088")]
[metadata("guideline", "none", "ninja's load-time output identity (issue 0882's class); no guideline states it yet")]
cmake-normalized-dep-paths:
    @python3 scripts/check/check-cmake-normalized-dep-paths.py

# Issue 2276 -- a configure-time FATAL's re-configure remedy asks whether west
# drove the configure (`WEST_PYTHON`) and whether this is a sysbuild image
# (`SYSBUILD`, dir `<build>/<image>`), instead of reading "Zephyr" as "west"
# and `CMAKE_BINARY_DIR` as the dir the user named. Drives the production
# `nros_reconfigure_remedy` over all five shapes. Buildless (`cmake -P`).
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-2276")]
cmake-reconfigure-remedy:
    @bash packages/testing/nros-tests/tests/cmake_reconfigure_remedy.sh

# Issue 2952 -- the cmake road exports the image's resolved `log.max_level` as
# `NROS_LOG_MAX_LEVEL` (cache + compile definition on the umbrella), from the
# board facts and the image row, and an edited board descriptor re-exports on
# an incremental build (issue 1018's edge). A real configure of a language-less
# project against a stub resolver: no compiler, no cargo, no CLI build.
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-2952")]
cmake-log-level-export:
    @bash scripts/check/check-cmake-log-level-export.sh

# Issue 0726 — `find_program(VAR ...)` is a NO-OP when VAR is already defined,
# so the "initialise then search" spelling never searches. All three sites in
# this tree paired it with a quiet fallback (FetchContent clone, "no SDK
# libstdc++", host-idlc), so none failed loudly.
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-0726")]
[metadata("guideline", "GL-0074")]
cmake-find-program-shadowed:
    @python3 scripts/check-cmake-find-program-shadowed.py

# issue 1033 — a RETIRED cmake API keyword must survive in no caller.
#
# Our verbs retire a keyword by keeping it PARSED and raising a FATAL_ERROR
# naming the replacement, so an old caller fails loudly instead of having the
# keyword fall into UNPARSED_ARGUMENTS and become source files nobody can find.
# Right shape, but it only fires when somebody CONFIGURES the caller — and the
# six standalone `examples/zephyr/cpp` leaves are configured by no lane a pull
# request runs. phase-412 retired `ENTITIES`, migrated the six workspace
# packages and missed those six, so all of them (and the 19 fixture rows over
# them, across all three RMWs, since the error precedes the RMW) could not
# configure on main and nothing said so. The retirement is a good mechanism
# reporting to nobody; this is the reader.
#
# The retired set is DISCOVERED from the cmake sources, so the next retirement
# arms this gate by itself — and a retirement whose wording it cannot attribute
# is now a FAILURE (issue 1554: moving the ENTITIES refusal to `${_call}: …`
# silently dropped that keyword while HOST/MODEL kept the gate green).
# Issue 1554 also moved the exemption from `cmake/` WHOLESALE to the tombstone
# FUNCTION: three message() remedies in cmake/ told readers to write ENTITIES
# for 24 days, and a tombstone's remedy may name only keywords its verb accepts.
[metadata("topic", "spellings")]
[metadata("family", "retired-spellings")]
[metadata("issue", "docs-1033")]
retired-cmake-keywords:
    @python3 scripts/check-retired-cmake-keywords.py

# issue 1136 — the same question from the GENERATOR's end. The sibling above
# scans tracked cmake for a caller still passing a retired keyword; a generated
# root lives under `build/<coord>/` and is tracked by nothing, so the one caller
# that runs in CI is the one it cannot see. phase-405 W1 dropped `LAUNCH_ARGS`
# from `nano_ros_entry` on a survey that excluded generated CMakeLists, and
# every workspace-fixture configure died on `Cannot find source file:
# LAUNCH_ARGS` — for six days, because host-tests runs on no gating event.
#
# Both sides are literals, so the comparison is static: what `cmake_root.rs`
# emits, against the keyword lists of every cmake frame the call traverses.
[private]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1136")]
generated-cmake-keywords:
    @python3 scripts/check-generated-cmake-keywords.py

# Issue 1311 — a file written by an `add_custom_command` may be a source of ONE
# target. Under the Makefile generators the rule is copied into every consuming
# target's `build.make` and each target's sub-make runs it, so a parallel build
# runs the generator N times AT ONCE into the same file. Measured: 11 concurrent
# `idlc AddTwoInts.idl`, and a descriptor `.c` compiled against a header caught
# mid-write (`uint32_t` / `NULL` / `DDS_OP_*` undeclared). Invisible in a warm
# tree, invisible under Ninja, and the lane that would have caught it
# (`check-build`) runs in CI on schedule/dispatch only — so it read as a
# property of freshly provisioned worktrees for months. Buildless, milliseconds,
# self-testing.
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1311")]
cmake-generated-source-owners:
    @python3 scripts/check-cmake-generated-source-owners.py

# issue 0719 — the C/C++ half of the same question. `check-image-panic-policy`
# reads what a RUST image declares (`nros::main!(panic = …)`) and says outright
# that it cannot see "the C/C++ side, where the policy is a cargo feature on the
# staticlib". This is that side: every cmake path that links `NanoRos::NanoRos*`
# into an executable must apply an ending, directly or through the entry verbs.
# issue 1735 — the ONE gate for the rule: `image-paths-apply-policy` (a second
# gate, a second population — W5's carrier fix landed on only one of them) is
# retired into it, with its function/macro-scope reading and its
# `idf_component_register` image shape; images reached through a generated
# `<msg>__nano_ros_c(pp)` library count too.
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-0719")]
cmake-image-policy:
    @python3 scripts/check-cmake-image-policy.py

# RFC-0054 (phase-299 W3) — the committed bindgen output must match a fresh
# regeneration from the C-header SSoT packages. Loud skip when bindgen-cli
# (pinned; maintainer/CI-only dep) is absent — embedded consumers never
# need it.
# phase-383 W7.e/W7.f (RFC-0065 D12) — `nano_ros_support_library()` must emit the
# force-link flag AND the `LINK_DEPENDS` that gives it a rebuild edge (issue
# 0475), and must route `.ld` fragments to whichever seam the platform has. The
# test configures throwaway projects against the HOST compiler only — no
# nano-ros build, no SDK, seconds — so it belongs on the fast line where every
# task runs it. Loud skip when the host has no cmake/ninja/compiler: `check-fast`
# is documented to run green on a pristine worktree.
[group('needs:cmake')]
[group('needs:cc')]
[metadata("topic", "cmake-build")]
cmake-support-library:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in cmake ninja nm ar "${CC:-cc}"; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cmake-support-library \
            "missing host tool(s):$_missing"
        exit 0
    fi
    ./tests/cmake-support-library-tests.sh

# Issue 3058 -- a walked image's C/C++ compiles bypass the compiler cache. A
# sccache hit restores the object and not its `-fstack-usage` `.su`, so the
# stack walk found no frame for those files and refused the image (re-cut 6's
# aarch64 Zephyr red: one commit passed in one job and failed in the next,
# depending on the cache). A three-library project, one per way a launcher
# reaches a compile (the `-D` cache variable, a subdirectory's own variable as
# CycloneDDS sets it, RULE_LAUNCH_COMPILE as Zephyr's ccache does), built into
# fresh dirs against a private sccache: a walk-off control that HITS and loses
# every `.su` (the negative control), then the walked build, which must keep
# every `.su` and take no hit. Plus the FreeRTOS cargo env emptying
# RUSTC_WRAPPER. Host compiler, ~10 s.
#
# Issue 3063 -- sccache is opt-in, so it is a declared capability: a lane that
# does not claim it lists this gate as not run, instead of the gate's own skip
# turning red under the harness. The binary is the pinned one the index
# resolves (the store's, else a PATH copy passing the pin's smoke), not
# whatever PATH holds, so a shell that never sourced activate.sh still finds it.
[group('needs:cmake')]
[group('needs:cc')]
[group('needs:sccache')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-3058")]
stack-floor-compiler-cache:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! sccache="$(python3 scripts/lib/index_tool.py resolve sccache sccache)"; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip stack-floor-compiler-cache \
            "the pinned sccache is not installed (nros setup --tool sccache)"
        exit 0
    fi
    NROS_TEST_SCCACHE="$sccache" ./tests/stack-floor-compiler-cache-tests.sh

# Issue 2092 -- a SECOND Rust staticlib in one image (the Zephyr C++ message-FFI
# archive, whole-archived beside `libnros_cpp.a`) must keep its own surface strong
# and weaken every other global, or the compiler-rt intrinsics both archives
# carry are defined twice and every Zephyr C++ image fails to link. Synthetic
# archives against the HOST compiler plus a source scan for the class -- no
# nano-ros build, ~1 s -- so it belongs on the fast line beside
# `cmake-support-library`. Loud skip when the host lacks a tool.
[group('needs:cmake')]
[group('needs:cc')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-2092")]
cmake-second-staticlib:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in cmake ar nm objcopy "${CC:-cc}"; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cmake-second-staticlib \
            "missing host tool(s):$_missing"
        exit 0
    fi
    ./tests/cmake-second-staticlib-tests.sh

# GitHub #6168 -- after `nros pin`, a reused build dir must load the NEW SDK's
# `nano_rosConfig.cmake`: find_package caches `nano_ros_DIR` and reads
# `nano_ros_ROOT` only while that is unset, so every configure site names both.
# Two fake SDK roots configured twice (with a root-only negative control), plus
# a sweep that refuses the next site naming the root alone. cmake only, ~1 s.
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "#6168")]
[metadata("guideline", "none", "a CMake package-cache rule of find_package; no guideline states it yet")]
pinned-root-reconfigure:
    ./tests/pinned-root-reconfigure-tests.sh

# Check C++ formatting only (clang-format) — BUILDLESS, source-free → push lane.
[private]
[metadata("topic", "cmake-build")]
[metadata("family", "fmt")]
cpp-fmt:
    #!/usr/bin/env bash
    set -e
    source scripts/dev/clang-format.sh
    CF="$(nros_clang_format)"
    echo "Checking C++ formatting... ($CF)"
    echo "  - clang-format (nros-cpp headers)"
    git ls-files -z 'packages/api/nros-cpp/include/*.hpp' | xargs -0 "$CF" --dry-run --Werror
    echo "  - clang-format (C++ examples, ALL platforms)"
    git ls-files -z 'examples/*/cpp/**/*.cpp' 'examples/*/cpp/**/*.hpp' ':!examples/px4/**' | xargs -0 "$CF" --dry-run --Werror
    echo "C++ formatting OK."

# Issue 0332 — nros-cpp public headers must not include a hosted STL header
# (`<string>`/`<vector>`/…) outside an `#ifdef NROS_CPP_STD` region. Source-level
# gate: the `-ffreestanding` compile probe runs against the host's full
# libstdc++ and cannot see the 0112 class.
[private]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-0332")]
[metadata("guideline", "GL-0012")]
cpp-freestanding-includes:
    @bash scripts/check-cpp-freestanding-includes.sh

# Issue 1432 — the COMPILE twin of the text gate above, in the one quadrant no
# C++ fixture occupies: a HOSTED compiler (`__STDC_HOSTED__` == 1) run
# `-nostdinc++` against Zephyr's minimal libcpp (`zephyr/cxx-compat/`), which is
# how a real Zephyr board builds and where issue 1431's `<map>` lived. Every
# public nros-cpp header, `-fsyntax-only`, with probe-only forwarders to the
# COMMITTED NuttX config snapshots standing in for the per-build headers.
# Buildless, ~1.4 s, so the fast line — `check cpp` is `build-serial`, which no
# merge-gating event runs (issue 1225's reason).
[private]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1432")]
cpp-hosted-minimal-libcpp:
    @bash scripts/check-cpp-hosted-minimal-libcpp.sh

# A `cxx-compat/` shim IS the C++ library of the target it serves (ThreadX
# RISC-V: every C++ TU, `-nostdinc++`), so a `std::` C-library name a served
# source uses and the shim does not export compiles on the host and fails only
# on that cross build — the nightly `threadx_riscv64` lane stopped on
# `std::memchr` in the Cyclone backend while `check cpp`'s `-nostdinc++` probe,
# which parses only nros-cpp HEADERS, stayed green (issue 0196's shape).
# Harvested, not restated: uses are read from the sources, exports from the shim.
[private]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-0196")]
cxx-compat-shim-coverage:
    @python3 scripts/check-cxx-compat-shim-coverage.py

# phase-442 W4 — the other half of the shim question. `cxx-compat-shim-coverage`
# asks whether every `std::` C-library name a served SOURCE spells is exported;
# this asks whether the shim supplies what the LANGUAGE guarantees freestanding,
# whether or not a source spells it today. The two fail differently: a missing
# `memchr` stops the line that wants it, while a missing placement `operator new`
# stops code written months later against a header that looked complete, on a
# cross build nobody runs per-push. Neither shim had the placement forms, and
# `<type_traits>` had no `is_same` and no `decay`. MEASURED by compiling a probe,
# not by scanning text: a trait can be present and wrong, and `decay` written as
# `remove_cv_t<remove_reference_t<T>>` is right for scalars and wrong for exactly
# the function and array types a callback signature uses.
[private]
[group('needs:zephyr-tree')]
[metadata("topic", "cmake-build")]
cxx-compat-shim-facilities:
    @python3 scripts/check-cxx-compat-shim-facilities.py

# phase-442 W3 — RFC-0096's claim is that one API can be freestanding AND be the
# rclcpp API, and it rests on two mechanisms: a copyable non-owning handle behind
# `X::SharedPtr`, and a fixed-capacity inplace callable behind a capturing-lambda
# callback. A claim like that is worth the compile that backs it. Three arms,
# each removing something different, and the 32-bit one is not redundant: the
# capacity default and the storage alignment are expressed in POINTERS precisely
# because a byte count is right on one word size and wrong on the other, and only
# that arm catches a regression to a literal. The negative control is the design,
# not a formality — an over-budget capture must be a compile error NAMING the
# knob, and the diagnostic text is checked, because a probe that merely fails
# passes on a typo. Fast line, not `check cpp`, for issue 1225's reason: that
# lane is `build-serial` and no merge-gating event reaches it.
# phase-489 W9 — the buildless half of `check cpp`'s refusal probes: every
# needle its expected-failure greps look for must be in an
# NROS_RCLCPP_REFUSE_* refusal STRING, not merely in a header (comments kept
# the old ids). That lane is ~9 min and on no pull request, so on 2026-11-14 a
# message edit left three needles stale and `ci gate` red on main ~3 h; this
# reports the same thing on the PR, in under a second.
[private]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1225")]
refusal-needles:
    @python3 scripts/check/check-refusal-needles.py

[private]
[metadata("topic", "cmake-build")]
cpp-freestanding-mechanisms:
    @python3 scripts/check-cpp-freestanding-mechanisms.py

# The public hosted-C++ opt-in (`nano_ros_hosted_cxx()`, the book's "Bring your
# own C++ library" page): under the real FreeRTOS toolchain file, a directory
# that calls it compiles Eigen's standard-library set and one that does not is
# refused by libstdc++; `-nostdinc++` (ThreadX's shim) is refused; POSIX flags
# are left alone. One configure and two object compiles, ~2 s. It needs the
# PINNED arm g++ (the toolchain file finds it in the SDK store), which only the
# `build` lane claims, and that lane runs the build tier alone — so the gate is
# build tier. As a fast gate it was in the `build` lane's scope and filtered out
# of its run, which is how it ran nowhere (GitHub #7180).
[private]
[metadata("tier", "build")]
[metadata("cpu-basis", "light", "one cmake configure and two object compiles, ~2 s; no parallel build")]
[group('needs:arm-gcc')]
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "#7180")]
hosted-cxx-opt-in:
    @python3 scripts/check/check-hosted-cxx-opt-in.py

# phase-456 W7 / issue 1319 — every C++ subscription registration states its
# receive bound. A site that omits it takes the `c_raw_no_hint` row, priced at
# the executor's closure buffer rather than at the message, and the sizing
# descriptor CANNOT see the difference: it credits every C/C++ entry with a
# supplied hint, because which row a call site takes is a property of the site
# and not of the image. So one silent omission makes the credit untrue for the
# whole entry, in the UNDER direction. Five such sites existed before W7, every
# one of them with `M` in scope. `nros::rx_bound_unknown` is the row said out
# loud, and it is legal only where no message type is in scope — a structural
# rule rather than an allowlist, so the one legitimate site
# (`bind_subscription_raw`) is admitted by its shape.
[private]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1319")]
cpp-subscription-bound-supplied:
    @python3 scripts/check-cpp-subscription-bound-supplied.py

# Issue 1376 — the C half. An `rclc_executor_add_subscription*` entry point
# that takes an `rcl_subscription_t` holds the type descriptor, so it holds the
# receive bound; a literal `0` hint from there takes the `unbounded` row while
# the sizing descriptor credits the entry with the typed one. Shape-decided:
# the names-only `_raw_with_info` has no descriptor, and its `0` is honest.
[private]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1376")]
c-subscription-bound-supplied:
    @python3 scripts/check/check-c-subscription-bound-supplied.py

# phase-417 / issue 1225 — a capability probe may gate a METHOD, never `sizeof`.
# MEASURED, not grepped: one `sizeof` probe TU per capability configuration over
# every public type the umbrella exports, DERIVED from a clang AST rather than
# from an authored list of three names that missed three real violators.
#
# WHY THE FAST LANE. It used to run inside `check-cpp`, which is `build-serial`,
# which no merge-gating event reaches — so the gate that exists to make a silent
# ABI split impossible gated nothing. It is affordable here now and it was not
# before: measured 9.4 s wall on a 24-core host against 65 s for the five-type
# version, because all 90 subjects share ONE compile per arm and the nine arms
# run concurrently. Nothing here is built — `-DNROS_PLATFORM_NUTTX` selects the
# COMMITTED sizes header, the same choice `check-api-parity` makes — so it holds
# to the buildless, source-free contract, and it needs the ci-base image's
# `clang` for the AST, which that image installs for `check-api-parity` already
# and which is cheaper here (9.4 s against 28.6 s). In the -P80 fan-out it
# falls outside the ten slowest gates, so it does not become the lane's floor.
# #6475 -- it runs as many arms at once as its weight, which it reads back
# (`check-gate-lists.py --weight`, issue 2683): it ran all ten under weight 1,
# 8 `cc1plus` on a 4-token push lane. Measured on 118 (20 CPUs, idle): 24 s at
# one arm at a time, 16 s at 2, 13 s at 4, 10 s at all ten. 2 is the knee.
# Tier `compile`, not fast: it is 40 compiles (ten arms in three include
# configurations, plus the self-test's), ~32 s of CPU, and the fast tier is the
# source-only lane. It runs as a named step of gate.yml's `check-fast-compile`
# (every event) and of `warm-cache`, and in `default:`, as `declared-qos-
# registration` and `cbindgen-headers` do. One TU cannot carry the arms: the
# headers are include-guarded and define one `rclcpp::Node`, and each arm is a
# different layout of it.
[private]
[group('cpu:2')]
[metadata("tier", "compile")]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1225")]
cpp-capability-layout:
    @python3 scripts/check-cpp-capability-layout.py

# phase-476 W5 — the C++ API's hosted-only surface is an ENUMERATED family.
# Every `#if` in `packages/api/nros-cpp/include` that names a capability macro
# carries `// hosted-family: <id>`, and the ids, each with its reason and the
# macros it may name, live in the script. An untagged one, an unknown id, a
# foreign macro and an unused member all fail. That is phase-476's acceptance,
# "zero outside the documented hosted-only family", as a gate. Source-only,
# well under a second.
[private]
[metadata("topic", "cmake-build")]
cpp-hosted-family:
    @python3 scripts/check-cpp-hosted-family.py

# phase-483 W1 — no user-facing or CLI-emitted C++ names `nros::`. The C++ API
# lives in `rclcpp::` / `rclcpp_action::` / `rclcpp_lifecycle::`, and there is no
# `nros::` namespace left, so a `nros::` token in code is a compile error the
# next build of that file would report, or a reopened namespace. Comments are
# exempt (history); string literals are not (emitted code). Source-only.
[private]
[metadata("topic", "cmake-build")]
cpp-no-nros-namespace:
    @python3 scripts/check-cpp-no-nros-namespace.py

# RFC-0088 D5 / phase-421 W6 — `NROS_SERIALIZATION_FORMAT{,_ID}` names the
# format of THE image's single backend. A bridge image links two and has no
# single answer, so a bridge-linked TU referencing the macro is a wrong answer
# that compiles. Pure source scan (~1 s, no build, no fixture, no SDK), so it
# is affordable on the fast line — and it carries its own vacuity guards, since
# a gate whose subject set emptied reports the same green as one that passed.
[private]
[metadata("topic", "cmake-build")]
format-macro-scope:
    @python3 scripts/check-format-macro-scope.py

# issue 1469 -- the metadata probe's include list, on the shape that broke it.
#
# THE SCALING RULE is the subject: one C++ node package probed, two that share a
# message dependency did not, because the aggregating FFI crate `include!`d the
# shared type once per generation SITE and rustc refused with E0428. The whole
# workspace then has no source metadata, which is what phase-463's census
# reconciles a contract against.
#
# On the FAST line, which is the placement `check-gate-visibility` argues for:
# the build tier is invisible to a pull request, and this gate does not need it.
# Measured at 5.1 s on a warm host -- it configures a three-package workspace
# three times, and the cost is cmake's, not a compiler's. In a PRISTINE
# worktree it SKIPS rather than failing, for want of the in-tree CLI, which is
# the same shape `cli-fresh` already has on this line; "the CLI is not built" is
# a different claim from "it passed", so it goes through the skip ledger.
# Everything past the preconditions is a hard failure inside the script.
[group('needs:cli')]
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1469")]
probe-shared-types:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in cmake; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip probe-shared-types "missing host tool(s):$_missing"
        exit 0
    fi
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # issue 1850 — this checkout's CLI (or an explicit $NROS_CLI), never PATH.
    if ! _cli="$(nros_cli_bin --checkout-only)"; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip probe-shared-types "no in-tree CLI -- run \`just setup-cli\`"
        exit 0
    fi
    # issue 1553 -- a gate never clones Corrosion (see the helper's header).
    # shellcheck source=scripts/build/check-store-corrosion.sh
    source scripts/build/check-store-corrosion.sh
    nros_gate_require_store_corrosion_self_test || exit 1  # issue 1739
    nros_gate_require_store_corrosion probe-shared-types "$_cli" || exit 0
    NROS_CLI="$_cli" ./tests/cmake-probe-shared-types-tests.sh

# issue 2278 -- the CMake road refuses the bundled interfaces the way `nros
# configure` does. `find_package(<msg pkg>)` and `nros_generate_interfaces` fail
# with configure's remedy when neither NROS_INTERFACE_SEARCH_PATH nor
# AMENT_PREFIX_PATH names the package and only the bundled copy holds it;
# naming the bundled root on the search path opts in and keeps it after AMENT
# (tests/cmake-bundled-interfaces-tests.sh). On the fast line: configure-only,
# no compiler runs. SKIPS in a pristine worktree for want of the in-tree CLI.
[private]
[group('needs:cli')]
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-2278")]
cmake-bundled-interfaces:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cmake-bundled-interfaces "missing host tool(s): cmake"
        exit 0
    fi
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # issue 1850 — this checkout's CLI (or an explicit $NROS_CLI), never PATH.
    if ! _cli="$(nros_cli_bin --checkout-only)"; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cmake-bundled-interfaces "no in-tree CLI -- run \`just setup-cli\`"
        exit 0
    fi
    NROS_CLI="$_cli" ./tests/cmake-bundled-interfaces-tests.sh

# issue 1470 -- the probe and the real build must agree about whether a type is
# BOUNDED.
#
# Field caps (`nros-codegen.toml`) are how a consumer bounds a message it does
# not own, and the CMake lane discovered them by walking up from the codegen
# OUTPUT dir -- inside the build tree -- so RFC-0033's WORKSPACE scope was
# unreachable from CMake at all. The metadata probe compiles the USER's sources,
# so the node's own TU then refused on the poison template and every component
# in the workspace went `unprobeable`.
#
# It COMPILES, and it is on the fast line anyway -- the same placement its
# sibling `probe-shared-types` has, for the same reason: in a pristine worktree
# it SKIPS for want of the in-tree CLI rather than failing, which is what
# `.config/ungated-gates.txt` requires of a build-tier gate and this one cannot
# claim. A build-tier home would also mean NO pull_request or merge_group job
# ever runs it (`check-gate-visibility`, issue 0981), and that ratchet may only
# shrink.
#
# The compile is not optional: the poison is a `static_assert` inside a class
# TEMPLATE, evaluated where a size is asked for, so only a compiler can say
# whether it fires — the argument `check-c-array-guard-probe` makes for asking
# the compiler about a guard (issue 1167). Priced: 1 m 49 s warm, nearly all of
# it the two `pkg_a_lib` compiles, against `api-parity`'s 217 s on this same
# lane — so at -P32 it sits under the wall time the lane already has and adds
# nothing to it. phase-489 W5 halved it (135 s -> 72 s solo): each compile was a
# cold cargo build of the runtime, and the two cases now share one
# `NROS_SHARED_CARGO_ROOT` (keyed on the full cargo input set), so the second
# case reuses the first's staticlibs. If that ever stops being true, the split is the next step: the
# codegen half alone is seconds and asserts on the header's TEXT rather than on
# its effect. Preconditions SKIP through the ledger (no CLI, no cmake, no
# compiler); everything past them is a hard failure.
[group('needs:cli')]
[group('needs:cmake')]
[metadata("tier", "compile")]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1470")]
probe-workspace-caps:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in cmake c++; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip probe-workspace-caps "missing host tool(s):$_missing"
        exit 0
    fi
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # issue 1850 — this checkout's CLI (or an explicit $NROS_CLI), never PATH.
    if ! _cli="$(nros_cli_bin --checkout-only)"; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip probe-workspace-caps "no in-tree CLI -- run \`just setup-cli\`"
        exit 0
    fi
    # issue 1553 -- a gate never clones Corrosion (see the helper's header).
    # shellcheck source=scripts/build/check-store-corrosion.sh
    source scripts/build/check-store-corrosion.sh
    nros_gate_require_store_corrosion_self_test || exit 1  # issue 1739
    nros_gate_require_store_corrosion probe-workspace-caps "$_cli" || exit 0
    NROS_CLI="$_cli" ./tests/cmake-probe-workspace-caps-tests.sh

# issue 2496 -- a configure-time CMake reader of a knob (the FreeRTOS app stack,
# the Cyclone descriptor cap) sees the image's `[image.<id>.knobs]` row through
# `nros_image_env_value`, below a `-D` and the environment, on the cmake and the
# west road alike. Script mode, cmake only, ~1 s.
[group('needs:cmake')]
[metadata("topic", "knobs")]
[metadata("issue", "docs-2496")]
image-knob-readers:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip image-knob-readers "missing host tool: cmake"
        exit 0
    fi
    ./tests/cmake-image-knob-readers-tests.sh

# #6045 / #6046 -- the cmake half of an image and its cc-rs half compile C the
# same way: every cross cmake road hands cc-rs CMake's compiler and archiver
# (and never a `CFLAGS_<triple>` row, the arch profile's alone, issue 2692),
# and a board's `[board.c]` rows split back into cmake lists with a `:` in a
# define intact. Script mode, cmake only, ~1 s.
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "#6045")]
[metadata("guideline", "none", "a behaviour test for #6045/#6046; no guideline states the one-C-toolchain rule yet")]
board-c-toolchain:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip board-c-toolchain "missing host tool: cmake"
        exit 0
    fi
    ./tests/cmake-board-c-toolchain-tests.sh

# issue 1261 -- a workspace whose bringup declares a capability must pass it as
# SYSTEM. Without it `nano_ros_workspace()` resolves no capability axes, so the
# C/C++ libraries build without them while codegen (which reads the bringup
# through `nros configure`) calls them, and the build fails at LINK on an undefined
# symbol. The refusal now fires at configure. This configures three synthetic
# workspaces: a refusal, plus two shapes it must leave alone, so it can never
# harden into "SYSTEM is always required". Same skip ledger and Corrosion rule
# as `probe-workspace-caps` above, for the same reasons.
[group('needs:cc')]
[group('needs:cli')]
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1261")]
workspace-system-required:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1 || ! command -v c++ >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip workspace-system-required "missing host tool(s): cmake / c++"
        exit 0
    fi
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # issue 1850 — this checkout's CLI (or an explicit $NROS_CLI), never PATH.
    if ! _cli="$(nros_cli_bin --checkout-only)"; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip workspace-system-required "no in-tree CLI -- run \`just setup-cli\`"
        exit 0
    fi
    # shellcheck source=scripts/build/check-store-corrosion.sh
    source scripts/build/check-store-corrosion.sh
    nros_gate_require_store_corrosion_self_test || exit 1  # issue 1739
    nros_gate_require_store_corrosion workspace-system-required "$_cli" || exit 0
    NROS_CLI="$_cli" ./tests/cmake-workspace-system-required-tests.sh

# issue 2587 (phase-580 W3) -- the CMake road reads a system.toml with its
# `include = [..]` fragments: `nros_system_toml_expanded` hands a line reader
# the expansion `nros dev image system-toml` writes, with every fragment a
# configure input. Four cases: the file itself without an include, the
# expansion with one, a key stated twice refused, and nano_ros_workspace
# seeing per-image rows that sit in a fragment. Same skip ledger and Corrosion
# rule as `workspace-system-required` above.
[group('needs:cc')]
[group('needs:cli')]
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-2587")]
system-include:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1 || ! command -v ninja >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip system-include "missing host tool(s): cmake / ninja"
        exit 0
    fi
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    if ! _cli="$(nros_cli_bin --checkout-only)"; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip system-include "no in-tree CLI -- run \`just setup-cli\`"
        exit 0
    fi
    # shellcheck source=scripts/build/check-store-corrosion.sh
    source scripts/build/check-store-corrosion.sh
    nros_gate_require_store_corrosion_self_test || exit 1  # issue 1739
    nros_gate_require_store_corrosion system-include "$_cli" || exit 0
    NROS_CLI="$_cli" ./tests/cmake-system-include-tests.sh

# issue 2374 -- a Zephyr build dir keeps its application config discovery LIVE.
# Zephyr discovers `boards/<board>.conf` (and overlays) only while CONF_FILE is
# undefined, then caches the result, so an added fragment was ignored and a
# deleted one failed every configure, `cmake <dir>` included. The module hook
# (`zephyr/cmake/nros_discovered_config.cmake`) drops a DISCOVERED cache value
# before discovery and leaves a CHOSEN one (`-D`, `set()`, a cache edit) alone.
# Asserted against a stand-in for Zephyr's discovery rule, so it needs no SDK;
# ninja because "a plain build re-runs discovery" is a ninja edge.
[group('needs:cmake')]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2374")]
zephyr-discovered-config:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in cmake ninja; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zephyr-discovered-config "missing host tool(s):$_missing"
        exit 0
    fi
    ./tests/cmake-zephyr-discovered-config-tests.sh

# phase-439 W2 (RFC-0094 D1) -- the resolve phase's CMake seam, measured.
#
# Its subject is the PASS COUNT -- the thing issue 0991's fixed point spent
# (deleted, phase-530 W7) and the thing RFC-0094 A3 wanted back: every case
# asserts 0 re-configures. Its case C is the safety
# property: a seed that DISAGREES with the mid-configure producer must lose, or
# stage 3.5 could ship a number nothing stood behind.
#
# The skip ledger, for the usual reason: "the tool is
# absent" is a different claim from "it passed", and a gate that says the second
# when it means the first is worth less than no gate.
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-0991")]
resolved-seed:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in cmake ninja; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip resolved-seed "missing host tool(s):$_missing"
        exit 0
    fi
    ./tests/cmake-resolved-seed-tests.sh

# phase-530 W5 (RFC-0120 D5) -- every hooked host configure runs `nros configure`
# through ONE helper (`nros_configure_hook`): once per configure, the image the
# configure builds, no-op for a guest and inside the census host build, FATAL on
# a failed configure; and the reach -- every hooked entry calls it, and nothing
# else spells the command. A stand-in CLI, so seconds; same skip ledger.
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
configure-hook:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip configure-hook "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-configure-hook-tests.sh

# issues 2564 / 2582 -- a hand-written configure that names its image gets that
# image's facts through the one reader: `nano_ros_workspace()` claims the named
# image (its knob and env rows reach the cargo carrier, its domain is the
# configure's), and `nano_ros_add_executable(BRINGUP … IMAGE …)` asks the
# image's domain. A stand-in CLI, so seconds; same skip ledger.
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-2564")]
hand-written-image-facts:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip hand-written-image-facts "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-hand-written-image-facts-tests.sh

# RFC-0132 D6 (phase-560 W9.f) -- the census host build's CAN backend. A C/C++
# entry on a cross board is sized by its host census, and an entry that calls
# the CAN frame driver needs a backend there: `nros_entry_can_image` links the
# mock's C twin into every census host build. A tiny project drives it: the
# entry links and runs against the mock under `NROS_LEAF_CENSUS_HOST`, and
# (negative control) links no backend outside a census build with no device;
# and the metadata probe links the same mock (issue 2787).
# Configure + build of one C file; seconds.
[group('needs:cmake')]
[group('needs:cc')]
[metadata("topic", "knobs")]
[metadata("issue", "docs-2787")]
can-census-mock:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip can-census-mock "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/can-census-mock-tests.sh

# issue 2336 -- a ThreadX image's `NROS_APP_CONFIG` carries its own network. The
# images of one shared configure each state one, and the configure's single
# config TU gave every executable the last image's address. The writer is
# driven from two scopes with two networks (the real CLI resolves them) and must
# write two TUs; plus the reach (the entry writes its own, the link drops the
# shared one, both board files use the one writer). A configure-time probe.
# It drives the REAL CLI, so it claims it: the pristine lane (no CLI) lists it
# as not run instead of failing on "no in-tree nros CLI".
[group('needs:cli')]
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-2336")]
threadx-app-config-per-image:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip threadx-app-config-per-image "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/threadx-app-config-per-image-tests.sh

# issue 2363 -- a `-DNROS_OVERRIDE_<ID>` is transient (RFC-0103 D2), so the
# Zephyr module consumes it: a re-configure of the same build dir that no
# longer passes it applies none. CMake caches every `-D`, and before this only
# a wipe dropped one. A probe project that includes the module file.
[group('needs:cmake')]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2363")]
zephyr-transient-overrides:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zephyr-transient-overrides "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/zephyr-transient-overrides-tests.sh

# issue 2786 -- a conf fragment that sets a node-interface capability symbol
# (CONFIG_NROS_CAPABILITY_{PARAM_SERVICES,ROSOUT,SIM_TIME}) is refused, naming
# `node_interfaces`: the build sets those symbols after every conf file, so the
# fragment's value was dropped without a word. A probe project that includes
# the module file.
[group('needs:cmake')]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2786")]
zephyr-conf-capability-refusal:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zephyr-conf-capability-refusal "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/zephyr-conf-capability-refusal-tests.sh

# issue 2785 -- Zephyr puts the socket service thread's poll array (one
# k_poll_event per poll entry) on that thread's stack; a stack too small for it
# overflowed into .bss with no message. The module refuses that configure. A
# probe project that includes the module file.
[group('needs:cmake')]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2785")]
zephyr-socket-service-stack:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zephyr-socket-service-stack "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/zephyr-socket-service-stack-tests.sh

# zenoh's POSIX mutex/cond pools are DERIVED: the module's pre-Kconfig hook
# writes their Kconfig defaults from the counts `nros configure` resolved
# (zephyr/cmake/nros_zpico_pthread_pools.cmake), and the build's refusal takes
# its floor from the same function. A cmake -P probe, so seconds.
[group('needs:cmake')]
[metadata("topic", "knobs")]
zephyr-pthread-pool-defaults:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zephyr-pthread-pool-defaults "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/zephyr-pthread-pool-defaults-tests.sh

# phase-530 W6 (RFC-0120 D7) -- the census step: a leaf census's digest is a
# host-configure dependency refreshed by a build edge, so a body edit costs no
# re-configure and an added endpoint exactly one. A real CMake + Ninja build
# of a probe project with a stand-in CLI, so seconds; plus the reach (every
# census reader adds the step). Same skip ledger as its siblings.
[group('needs:cmake')]
[metadata("topic", "knobs")]
census-step:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in cmake ninja cc; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip census-step "missing host tool(s):$_missing"
        exit 0
    fi
    ./tests/cmake-census-step-tests.sh

# phase-530 W4 (RFC-0120 D6 case 4, issue 1699) -- a changed Kconfig default
# reaches an EXISTING Zephyr build dir in ONE configure: the module's stamp is
# written by the pre-Kconfig hook. A real Zephyr configure of a hello-world
# app, with a control that reproduces the defect without the stamp. Needs a
# Zephyr workspace: absent is a ledger skip here, never a pass.
[group('needs:zephyr')]
[metadata("tier", "live", "runs real Zephyr configures (~minutes) and needs a provisioned Zephyr 3.7 workspace; nightly.yml's dual-line Zephyr job runs it (phase-565 W4)")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-1699")]
zephyr-kconfig-stamp:
    #!/usr/bin/env bash
    set -euo pipefail
    # The test's own answer (the shared resolver), so the skip below asks
    # about the same workspace the test would use.
    _ws="$(./tests/zephyr-kconfig-stamp-tests.sh --print-workspace)"
    if [ ! -d "$_ws/zephyr" ] || ! command -v ninja >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zephyr-kconfig-stamp "no Zephyr workspace at $_ws (or no ninja)"
        exit 0
    fi
    ./tests/zephyr-kconfig-stamp-tests.sh

# #6107 -- a board package's Kconfig fragments merge AHEAD of the
# application's conf files (`zephyr/cmake/nros_board_conf_first.cmake` takes
# Zephyr's `pre_dt_board` step), so the application overrides its board. As
# EXTRA_CONF_FILE entries they merged after it and won: an application's
# `MAIN_STACK_SIZE=16384` built with the board's 131072. Buildless (`cmake -P`):
# the merge, the board's own `pre_dt_board.cmake` still chained, and the two
# fail-closed refusals. The real-Zephyr half is `zephyr-board-conf-order`.
[metadata("topic", "cmake-build")]
[metadata("issue", "#6107")]
[metadata("guideline", "GL-0121")]
board-conf-first:
    @./tests/board-conf-first-cmake-tests.sh

# #6107 -- the merged `.config` of a real Zephyr configure (hello-world,
# native_sim) where the application's `boards/<board>.conf` and a board
# package's `prj.conf` set the same symbols: the application's value lands, a
# board-only symbol still lands, an image fragment beats both, a re-configure
# keeps it, and a control with the board file as an EXTRA_CONF_FILE entry
# reproduces the defect. The same for devicetree (#6121): the merged
# `zephyr.dts` takes the application's overlay over the board package's.
# `NROS_ZEPHYR_VERSION` picks the line (default 3.7).
[group('needs:zephyr')]
[metadata("tier", "live", "runs real Zephyr configures (~1 min) and needs a provisioned Zephyr workspace; nightly.yml's dual-line Zephyr job runs it on 3.7 and 4.4")]
[metadata("topic", "zephyr")]
[metadata("issue", "#6107")]
[metadata("guideline", "GL-0121")]
zephyr-board-conf-order:
    #!/usr/bin/env bash
    set -euo pipefail
    # The test's own answer (the shared resolver), so the skip below asks
    # about the same workspace the test would use.
    _ws="$(./tests/zephyr-board-conf-order-tests.sh --print-workspace)"
    if [ ! -d "$_ws/zephyr" ] || ! command -v ninja >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zephyr-board-conf-order "no Zephyr workspace at $_ws (or no ninja)"
        exit 0
    fi
    ./tests/zephyr-board-conf-order-tests.sh

# Root-workspace rustfmt. `check-example-fmt` and `check-cli-fmt` already sit in
# the fast tier; the ROOT workspace's `fmt --check` was the one left in the build
# tier, so an unformatted file you just wrote survived `check-fast` — which is
# how `model_location.rs` (phase-330 W3.b) shipped needing a reflow.
#
# Buildless and seconds-long: rustfmt parses, it does not compile.
#
# NIGHTLY, always: `rustfmt.toml` enables nightly-only options and stable
# produces different output (CLAUDE.md).
[private]
[metadata("topic", "cmake-build")]
[metadata("family", "fmt")]
workspace-fmt:
    cargo +{{NIGHTLY}} fmt --check

# Issue 1118 — nothing may DECLARE a C++ standard below the one nros-cpp needs.
#
# The tree said C++14 in 95 places while `component_node.hpp` used `if
# constexpr`, which is C++17. GCC only warns on that, so the declared minimum
# was a claim the code violated and no build ever failed. The number lived in
# four vocabularies, two of which already disagreed with their own siblings
# (`arm-freertos-armcr52.cmake` at 17 among four toolchains at 14;
# `fvp_entry/prj.conf` at CPP17 beside its workspace's CPP14).
#
# The gate holds NO version number: it reads the floor out of
# `target_compile_features(nros-cpp-headers INTERFACE cxx_std_NN)`, so raising
# the floor is one edit and this follows. Covers `CMAKE_CXX_STANDARD`, the
# `cxx_std_N` feature and Zephyr's `CONFIG_STD_CPPN`; the `-std=` in a
# toolchain's `CMAKE_CXX_FLAGS_INIT` is deliberately out of scope and the
# script's header says why.
#
# A site that consumes no nros-cpp header and whose own build imposes an older
# dialect (uORB inside PX4 at `-std=gnu++14 -Werror`; the Cyclone wrapper on
# Zephyr at `-std=c++11`) carries `# nros-cxx-floor-exempt: <reason>`. The
# reason is required, and the exempt sites print on the GREEN path.
[group("check")]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1118")]
cxx-standard-floor:
    @python3 scripts/check-cxx-standard-floor.py

# RFC-0094 D4 / phase-439 W1 — two images differing ONLY in a derived knob must
# not share a cargo directory.
#
# `nros_shared_cargo_dir()` hashes the fields its caller supplies, and cargo
# uplifts the archive to an UNHASHED `libnros_c.a`, so two configurations that
# hash the same overwrite each other's artifact and one links the other's
# numbers (issue 0616's shape). The `nros-c` and NuttX keys carried no knob
# values at all until W1; the Zephyr key already did, because issue 0528
# measured what omitting them cost there.
#
# The gate DRIVES the production cmake (`cmake -P` on the shared module) rather
# than re-deriving the key, and its negative control runs on the normal path:
# with the knob fields taken back out — the pre-W1 shape, i.e. what reverting
# the change produces — the two images must COLLIDE. A green here is therefore
# a demonstration, not an assertion.
[group("check")]
[metadata("topic", "knobs")]
[metadata("issue", "docs-0616")]
cargo-dir-knob-key:
    @bash scripts/check-cargo-dir-knob-key.sh

# Issue 1132 -- `cmake_language(DEFER ... CALL fn "${local}")` delivers an
# EMPTY string.
#
# DEFER stores its CALL arguments UNEXPANDED and expands them when the deferred
# call runs, in the deferred directory's scope, by which time a function-local
# is gone. Measured on cmake 3.22, this repo's floor.
#
# The one site this was written for had been a no-op for its whole life: the
# callee returned at its own `if(NOT TARGET "")` guard, which reads exactly
# like a guard correctly skipping a non-target, and the eager `OBJECT_DEPENDS`
# edge beside it kept builds correct anyway. Nothing failed and nothing warned,
# so the 0088/0090 config-header ordering was never actually applied.
#
# Buildless. `--self-test` drives 7 synthetic sources, including the two forms
# that must NOT be flagged: the `cmake_language(EVAL CODE ...)` wrapper (which
# expands the argument into a literal BEFORE defer stores it, and is the only
# way to defer a call that genuinely needs one), and a comment quoting the
# broken form -- the false reading this gate shipped with and had to fix.
[group("ci")]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1132")]
deferred-call-args:
    @python3 scripts/check-deferred-call-args.py

# phase-451's first acceptance criterion, which had no check until issue 1451.
#
# Issue 1218 was a cmake module defining the public verb `nano_ros_link_rmw`
# that nothing included: it MISLED TWO OF FOUR independent readers in one
# session, and could not have worked — the `find_package` targets it named were
# deleted years apart. phase-451 W1 deleted it and wrote the rule down as an
# acceptance criterion; nothing enforced it, and the phase's own note says the
# same file was found and deleted twice in one day by two sessions because
# "nothing in this tree asks whether a declaration is REACHABLE".
#
# It searches EVERY tracked file, not just `*.cmake` and `CMakeLists.txt`, and
# counts a test's include as reachability — asked by hand this reported a
# second dead module that is included by its own test, because the hand check's
# output went through `head -6` and the first six matches were the module's own
# lines.
[private]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1451")]
cmake-verb-reachable:
    @python3 scripts/check-cmake-verb-reachable.py

# issue 1467 — a PROPAGATED runtime-umbrella link must go through the resolver.
#
# `if(TARGET NanoRos::NanoRosCpp)` asks what the build tree DEFINES, not what
# the consuming binary's other archives already contain — and every leaf does
# `add_subdirectory("${NROS_REPO_DIR}" nano_ros)`, so it is always true. The
# generated C message library therefore put `libnros_cpp.a` beside the Rust
# staticlib of a pure-Rust leaf, and all twelve `threadx_riscv64` leaves died on
# 228 `rust-lld: error: duplicate symbol` lines. Nine sites spelled the same
# ladder; the guard could only be added at all of them or forgotten at one.
#
# PRIVATE links stay literal and are RULED with a reason, because the NuttX
# boards match that name as a STRING to route the umbrella's include dirs into
# their cargo cross-build.
#
# The nine negative controls run on the NORMAL path (inside the script), not as a
# second invocation here — `check-gate-selftests` requires it, and it is right:
# a control nobody runs decays into a comment.
[private]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1467")]
[metadata("guideline", "GL-0149")]
runtime-umbrella-link-sites:
    @python3 scripts/check-runtime-umbrella-link-sites.py

# phase-485 W8 (RFC-0104 D10) — nano-ros's own build never fetches: no
# FetchContent / ExternalProject in `cmake/`, `zephyr/` or `packages/` build
# files. A user's vendor package is RFC-0087 D5's (`check-vendor-fetch-pinned`).
# Buildless, ~0.1 s; self-tests its matcher.
[private]
[metadata("topic", "cmake-build")]
no-build-time-fetch:
    @python3 scripts/check/check-no-build-time-fetch.py

# phase-349 W4 — the FreeRTOS integration shell's configure-time diagnostics
# (RFC-0072 §7: a missing target, a missing `ip_stack` capability, a missing
# include dir, no FreeRTOSConfig.h) fire and name the thing, and its two passing
# shapes compose `freertos_platform`. LANGUAGES NONE probes over directories the
# gate creates, no compiler or SDK; seven configures in well under a second.
[private]
[metadata("topic", "cmake-build")]
freertos-shell-diagnostics:
    @python3 scripts/check-freertos-shell-diagnostics.py

# issue 1953 — every cargo root cmake GENERATES (the image crate, the workspace
# runtime umbrella) carries the root workspace's `[profile.*]` tables, copied
# by `nros_root_cargo_profiles()`. Without them `--profile release` got cargo's
# default `panic = "unwind"`, and every threadx-linux C/C++ image failed at the
# nightly's CMAKE_BUILD_TYPE=Release. Three cmake script runs, no compiler; ~0.3 s.
[private]
[group('needs:cli')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-1953")]
generated-root-profiles:
    @python3 scripts/check-generated-root-profiles.py

# phase-517 W5 -- default-level cmake output (STATUS/NOTICE/WARNING, build
# COMMENTs) names no issue, RFC or phase: a correct build tells its user what
# happened, and the reasoning goes to nros_message_detail() for `nros build -v`.
# Baseline zero: any site fails, named by file:line; static, ~0.2 s.
[private]
[metadata("topic", "cmake-build")]
cmake-user-output-refs:
    @python3 scripts/check-cmake-user-output-refs.py

# phase-548 W6 — a build dir whose resolved cross compiler changed is
# reconfigured, not refused: NanoRosCrossToolchain.cmake writes
# `.nros-toolchain-changed` beside its refusal, and `nros build` answers it
# with cmake --fresh's two removals. Real configures, two stand-in compilers;
# the nros build half is unit-tested in cmd/build.rs.
[private]
[group('needs:cmake')]
[group('needs:cc')]
[metadata("topic", "cmake-build")]
toolchain-change-reconfigure:
    @bash scripts/check/check-toolchain-change-reconfigure.sh

# A path under cmake/toolchain/ never disappears: CMake records a build dir's
# toolchain file in CMakeFiles/<version>/CMakeSystem.cmake at first configure
# and includes that path on every later configure, whatever
# -DCMAKE_TOOLCHAIN_FILE says. PR #3500's rename stranded every NuttX build
# dir and stopped tier 2; #3513 left the old name as a forward. The verdict is
# a committed list (`.config/cmake-toolchain-paths.txt`), exact in any clone.
# A change deleting a file AND its line is caught against the list at ONE
# baseline commit, the one `submodule-pins` uses (pin-baseline.sh), never by a
# history walk (a treeless clone fetched a tree per commit). No baseline
# locally: NOT VERIFIED, exit 78 into the skip ledger; in CI a failure naming
# `pin-baseline.sh provide`. Buildless, ~0.1 s, self-tests first.
[private]
[group('needs:git-history')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-3500")]
[metadata("guideline", "GL-0077")]
toolchain-paths-persist:
    #!/usr/bin/env bash
    set -euo pipefail
    rc=0
    out="$(python3 scripts/check/check-toolchain-paths-persist.py)" || rc=$?
    if [ "$rc" -eq 78 ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip toolchain-paths-persist "$out"
        exit 0
    fi
    printf '%s\n' "$out"
    exit "$rc"

# issue 2608 — every tracked workspace root with a C/C++ package configures
# under `NROS_PROBE_FAILURE=refuse` (`scripts/check-workspace-probes.sh`).
# Since phase-559 W11 a failed metadata probe stops every unattended lane that
# syncs its workspace, and W11's pre-merge measurement reached 18 roots of 53:
# a Zephyr witness under `packages/testing/nros-tests/bins/` that the host
# probe could never compile stopped every Zephyr fixture build on main, and a
# fixture component that declared nothing stopped two linux rows. This is the
# same configure over all of them, so the next one is red before it merges.
# The build tier, not the fast line: it compiles every probe (1,687 s one after
# another on a warm host).
#
# Issue 2683 -- `cpu:6` IS the number of roots it configures side by side: the
# script reads it back (`check-gate-lists.py --weight workspace-probes`), so it
# is written once, here. It declared weight 1 while running 6, and on the
# 4-slot hosted runner of the daily shard that ran 6 configures on top of three
# other gates: its neighbours tripled (source-gates 427 -> 1708 s) and two hit
# the 2400 s timeout (host-tests 44228702426). nextest clamps a weight above
# `--test-threads`, so on a 4-slot runner this gate now runs alone.
[group('needs:cli')]
[group('needs:cmake')]
[group('cpu:6')]
[metadata("tier", "build")]
[metadata("cpu-basis", "knee", "the number of configures its script runs side by side (NROS_WORKSPACE_PROBE_JOBS); solo 375 s on host 139 (issue 2683)")]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-2608")]
workspace-probes:
    @bash scripts/check-workspace-probes.sh


# issue 2989 -- the end-of-configure answer to an unseeded reader: a DERIVED
# composed answer stops the configure ("the defaults can be smaller"), a
# non-derived one, which agrees with itself, is a detail line and no WARNING.
# Both arms run the real function under `cmake -P`; seconds.
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "docs-2989")]
promise-unseeded:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip promise-unseeded "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-promise-unseeded-tests.sh

# issue 3004 -- the Zephyr module hook checks ZEPHYR_SDK_INSTALL_DIR before
# Zephyr hands it to find_package: an SDK root is left alone, the store's
# `<version>/` directory one level above it resolves to it, and a value naming
# no SDK stops the configure instead of letting CMake take the registry's.
# A fake store under `cmake -P`; seconds.
[group('needs:cmake')]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-3004")]
zephyr-sdk-dir:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zephyr-sdk-dir "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-zephyr-sdk-dir-tests.sh

# #6218 -- where a package keeps its interface files, the one CMake rule
# (`cmake/NanoRosInterfaceFiles.cmake`): a group folder (`system/msg/Foo.msg`)
# is read, the kind is the immediate parent folder, nested packages and build
# output are not entered, and one name defined twice stops the configure. A
# search-path entry's package under an ignore marker gets no Find stub and no
# lookup hit, and the workspace's copy of a package wins over an underlay's
# (#6333).
# `project(NONE)` configures, no compiler; seconds.
[group('needs:cli')]
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "#6218")]
[metadata("guideline", "none", "rosidl's interface-file layout rule (#6218); no guideline states it yet")]
interface-files:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip interface-files "missing host tool(s): cmake"
        exit 0
    fi
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # #6333 -- the CLI answers where a package is; this checkout's, never PATH.
    if ! _cli="$(nros_cli_bin --checkout-only)"; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip interface-files "no in-tree CLI -- run \`just setup-cli\`"
        exit 0
    fi
    NROS_CLI="$_cli" ./tests/cmake-interface-files-tests.sh

# #6332 -- the recording configure (RFC-0152 D1): CMake runs a source
# interface package's own CMakeLists.txt with `cmake/recording/` stand-ins,
# and the record holds exactly what its rosidl_generate_interfaces call
# declares: literal, variable-built and `<abs>:<rel>` lists, an unlisted file
# left out, a missing REQUIRED dependency tolerated, and a later error leaving
# a complete record. Configures that enable no language; seconds.
[group('needs:cmake')]
[metadata("topic", "cmake-build")]
[metadata("issue", "#6332")]
[metadata("guideline", "none", "RFC-0152's declared-list rule (#6332); no guideline states it yet")]
record-interfaces:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip record-interfaces "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-record-interfaces-tests.sh

# #5779 -- every cross toolchain file under cmake/toolchain/ has a CMake-road
# smoke in `just ci matrix build` (a workspace row that builds through it, or
# `just check` recipes that do), or a written reason it needs none
# (`.config/cmake-toolchain-smoke.toml`). The file set is derived, so a new
# toolchain file with no entry fails here; a row whose board states another
# toolchain file fails too. Buildless; `--check` runs the self-test first.
[private]
[metadata("topic", "cmake-build")]
[metadata("issue", "#5779")]
[metadata("guideline", "none", "a coverage table for one CI lane, not a code convention")]
cmake-toolchain-smoke:
    @python3 scripts/ci/cmake-toolchain-smoke.py --check
