# packages/api/nros-cpp/CMakeLists.txt
#
# nros C++ API: header-only C++14 library + Rust FFI staticlib.
# Provides the NanoRos::NanoRosCpp target.
#
# This file is included from the top-level CMakeLists.txt via add_subdirectory().
# Two variables control the build:
#   NROS_RMW      — RMW backend: zenoh, xrce, or dds (default: zenoh)
#   NROS_PLATFORM — target platform: posix, freertos_armcm3, nuttx_armv7a
#                       (default: posix)

# ---- Platform (default: posix; may already be set by nros-c) ----
if(NOT DEFINED NROS_PLATFORM)
    set(NROS_PLATFORM "posix")
endif()

# ---- Cargo features: ONE computation, shared with nros-c + the umbrella ----
# phase-314 — was ~90 lines of inline rmw/platform mapping that hardcoded
# `ros-humble` and applied capabilities only on posix. See cmake/NanoRosFeatureSet.cmake
# and issue 0311 for why the duplication was a defect rather than a tidy-up.
# Relative to THIS file, not ${NROS_REPO_DIR}: a raw `add_subdirectory(<repo>)`
# consumer (the phase-138 smoke shape) never defines NROS_REPO_DIR.
include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosFeatureSet.cmake")
option(NROS_SAFETY_E2E "Enable E2E message-integrity (CRC) — zenoh only" OFF)
set(_caps ${NROS_FEATURES})
if(NROS_SAFETY_E2E)
    list(APPEND _caps safety)
endif()
# phase-323 W2 — capabilities come from the DECLARATION on every platform.
#
# posix used to get `param_services` + `lifecycle` unconditionally. That was not
# a convenience: until W1 it was the ONLY route those axes took on hosted, since
# `NROS_FEATURES` was never populated on the workspace path (issue 0353). So
# hosted could not fail when a declaration was missing, and the same
# `system.toml` produced different runtimes depending on where it was built.
#
# W1 made `nano_ros_workspace()` resolve the axes from `SYSTEM` before the
# import, so the declaration now arrives on its own and this can go.
nros_feature_set(_cpp_features
    CRATE        cpp
    RMW          "${NROS_RMW}"
    PLATFORM     "${NROS_PLATFORM}"
    BOARD        "${NROS_BOARD}"
    CAPABILITIES "${_caps}")

# ---- Build nros-cpp via Corrosion ----
# phase-336 — PROFILE is passed explicitly. Without it Corrosion falls back to
# its own CMAKE_BUILD_TYPE mapping (Debug→dev, EVERYTHING else→release), so a
# Debug or MinSizeRel build of the C/C++ half still got a fat-LTO cargo build.
# Relative to THIS file, like the FeatureSet include above — a raw
# `add_subdirectory(<repo>)` consumer never defines NROS_REPO_DIR.
include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosCargoProfile.cmake")
# phase-347 W3 — `nros_rmw_dispatch()` / `nros_rmw_is_known()` (RFC-0071).
include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosRmwDispatch.cmake")
nros_resolve_cargo_profile()
# RFC-0071 D9 (phase-506 W4a) — a backend bundled as an rlib reaches this
# staticlib through a generated IMAGE crate that depends on `nros-cpp` without a
# backend feature and on the backend crate its descriptor names. Its lib keeps
# the name `nros_cpp`, so every target below keeps its name. A
# backend that is not bundled, or none, imports `nros-cpp` exactly as before.
include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosImageCrate.cmake")
# phase-553 W4 (RFC-0130 D2) — on bare metal the board's Rust startup rides in
# this staticlib, because CMake owns the final link.
set(_nros_cpp_board_args "")
set(_nros_cpp_bm_LINK_PACKAGES "")
if(NROS_PLATFORM STREQUAL "baremetal" OR NROS_PLATFORM STREQUAL "bare-metal")
    include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosBareMetalPlatform.cmake")
    nros_baremetal_board_crate(_nros_cpp_bm "${NROS_BOARD}"
        "${CMAKE_CURRENT_LIST_DIR}/../../..")
    set(_nros_cpp_board_args BAREMETAL_BOARD "${NROS_BOARD}")
endif()
nros_image_crate(_nros_cpp_img
    FLAVOR       cpp
    RMW          "${NROS_RMW}"
    OUT_DIR      "${CMAKE_CURRENT_BINARY_DIR}/nros-cpp-image"
    ${_nros_cpp_board_args}
    API_FEATURES ${_cpp_features})
set(_nros_cpp_cargo_manifest "${_nros_cpp_img_MANIFEST}")
corrosion_import_crate(
    MANIFEST_PATH "${_nros_cpp_cargo_manifest}"
    CRATES        ${_nros_cpp_img_CRATE}
    CRATE_TYPES   staticlib
    NO_DEFAULT_FEATURES
    FEATURES      ${_nros_cpp_img_FEATURES}
    PROFILE       ${NROS_CARGO_PROFILE}
    ${_nros_cpp_img_LOCKED}
)
include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosConfigHeaderMirror.cmake")
# issue 1824 — cargo runs under the placer (see nros-c/CMakeLists.txt). This
# image mirrors TWO headers and they come from two build scripts: nros-cpp's
# writes the C++ one, and nros-c's — a dependency built in the same cargo run —
# the C one, each into its own `$OUT_DIR`. So both packages are named.
set(_nros_cpp_placed_dir "${CMAKE_CURRENT_BINARY_DIR}/nros-placed")
if(_nros_cpp_bm_LINK_PACKAGES)
    nros_config_header_place(nros_cpp "${_nros_cpp_placed_dir}" nros-cpp nros-c
        LINK_SCRIPTS ${_nros_cpp_bm_LINK_PACKAGES})
    # The startup, board and PAC linker scripts, for whichever umbrella the
    # image links (phase-553 W4): the board overlay names the script with `-T`,
    # this directory is where the linker finds it and what it INCLUDEs.
    target_link_options(nros_cpp-static INTERFACE "-L${_nros_cpp_placed_dir}/link")
else()
    nros_config_header_place(nros_cpp "${_nros_cpp_placed_dir}" nros-cpp nros-c)
endif()
# Where this image's headers (and link scripts) are placed, for the workspace
# runtime umbrella: when it exists it is the cargo run that places them, into
# this same directory (nros_runtime_cargo_build_select below).
set_property(GLOBAL PROPERTY NROS_CPP_PLACED_DIR "${_nros_cpp_placed_dir}")
set_property(GLOBAL PROPERTY NROS_CPP_LINK_SCRIPT_PACKAGES "${_nros_cpp_bm_LINK_PACKAGES}")
# The preset's definition, so the crate resolves `--profile nros-…` without a
# `[profile.*]` block of its own. No-op for a user-owned profile.
nros_cargo_profile_env(nros_cpp-static)
# phase-559 W10 — the probe shares one cargo build-dir per key (opt-in).
nros_image_share_build_dir(nros_cpp-static ROOT_ID "${_nros_cpp_img_ROOT_ID}")
# issue 0657 — the riscv64 float ABI, per target (see the helper's comment).
nros_riscv64_rustflags_env(nros_cpp-static)
# issue 2400 W2 -- keep bitcode + .su for the stack-floor CHECK (after the
# helpers above: it merges into their RUSTFLAGS / CFLAGS).
nros_stack_floor_cargo_env(nros_cpp-static)

# phase-392 W5.g follow-up — the entity figures the RMW sizes its queryable
# table and payload classes from.
#
# HERE, and not only on the workspace umbrella, because `zpico-sys` is compiled
# once per CARGO ROOT and this staticlib imports from the REPO ROOT while the
# umbrella imports from its own synthesised one. Measured on
# `examples/workspaces/mixed`: 6 `zpico-sys` units, of which only the umbrella's
# could ever see the env. A pure-C/C++ workspace never even reaches the umbrella
# call site (`nros_synth_runtime_umbrella` returns early for it), so no unit was
# reachable at all — which is why W5.g found the delivery missing in every
# workspace it checked.
#
# DEFERRED: the accumulator is filled by `nano_ros_add_entry()`, which runs long
# after this file. Applying it inline reads an empty set, which is the W5.g
# defect itself.
# Relative to THIS file, not ${NROS_REPO_DIR} — see the note above.
include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosEntityFacts.cmake")
nros_entity_facts_env_deferred(nros_cpp-static)

# issue 1541 — the BOARD facts (`nros dev image board-facts`: NROS_PLATFORM_NAME,
# NROS_BOARD_TOML, site config), which `nros-node` / `nros-params` resolve the
# RFC-0049 platform and board knob rungs from. Without them this crate's build
# scripts saw no platform and took every knob's builtin. DEFERRED for the same
# reason as the entity facts above: the deploy is parsed after this file runs.
include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosBoardFacts.cmake")
nros_board_facts_env_deferred(nros_cpp-static)


# ---- Header-only C++ interface library ----
add_library(nros-cpp-headers INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros-cpp-headers)

target_include_directories(nros-cpp-headers INTERFACE
    $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>
    $<INSTALL_INTERFACE:include>
)

# Phase 144 — mirror the per-build `nros_cpp_config_generated.h` (produced
# by nros-cpp's build.rs into CMAKE_CURRENT_BINARY_DIR via corrosion) to
# a sibling `include/nros/` dir that we add to nros-cpp-headers' INTERFACE.
# Same pattern as the nros-c sub-project (see Phase 137 comment block in
# `packages/api/nros-c/CMakeLists.txt`). The mirrored copy is searched
# BEFORE the source-tree stub, so per-variant storage sizes take effect
# under add_subdirectory(<repo-root>) consumption.
set(_nros_cpp_intree_include_dir "${CMAKE_CURRENT_BINARY_DIR}/include")
# The C++ header sits under `nros/`, the C one this crate also mirrors under
# `rclc/detail/` (phase-501 W2) — each language's subdir, from artifact.rs.
include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosArtifactLayout.cmake")
nros_generated_header_subdir(_nros_cpp_hdr_sub_cpp cpp)
nros_generated_header_subdir(_nros_cpp_hdr_sub_c c)
file(MAKE_DIRECTORY "${_nros_cpp_intree_include_dir}/${_nros_cpp_hdr_sub_cpp}")
file(MAKE_DIRECTORY "${_nros_cpp_intree_include_dir}/${_nros_cpp_hdr_sub_c}")
if(TARGET cargo-build_nros_cpp)
    # Issue 0088 — first-class OUTPUT + custom target instead of a POST_BUILD side
    # effect (see the matching comment in packages/api/nros-c/CMakeLists.txt). The
    # POST_BUILD `BYPRODUCTS` gave consumers no real edge to the mirrored headers, so
    # a consumer TU could compile before the copy ran and pick up the in-tree stub.
    # `cargo-build_nros_cpp` emits BOTH the C++ variant header AND (since the C++
    # umbrella bundles nros-c, Phase 241.D3-rev) the C variant header into this dir.
    set(_nros_cpp_gen_cpp_header "${_nros_cpp_intree_include_dir}/${_nros_cpp_hdr_sub_cpp}/nros_cpp_config_generated.h")
    set(_nros_cpp_gen_c_header "${_nros_cpp_intree_include_dir}/${_nros_cpp_hdr_sub_c}/nros_config_generated.h")
    # Issues 0268 / 1783 — see the matching comment block in
    # packages/api/nros-c/CMakeLists.txt. One spelling for both crates: the
    # mirror re-runs every build (write-if-changed + restat), because the
    # staticlib it used to key on does not change when only the header does.
    set(_NROS_CPP_MIRROR_SH "${CMAKE_CURRENT_LIST_DIR}/../../../scripts/build/mirror-generated-header.sh")
    include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosConfigHeaderMirror.cmake")
    # issue 1824 — the PLACED copies, `-` as the gen-subdir (see nros-c).
    nros_config_header_placed(_nros_cpp_placed_cpp "${_nros_cpp_placed_dir}"
        cpp nros_cpp_config_generated.h)
    nros_config_header_placed(_nros_cpp_placed_c "${_nros_cpp_placed_dir}"
        c nros_config_generated.h)
    # The cargo run that places the headers is chosen at the end of the
    # configure: this crate's, or the workspace runtime umbrella's, which
    # bundles nros-cpp and makes this archive unlinked. Everything that orders
    # on "the C++ runtime's cargo build" names this target, so an umbrella
    # workspace does not build the unlinked archive as well.
    add_custom_target(nros_runtime_cargo_build)
    cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}"
        CALL nros_runtime_cargo_build_select)
    nros_config_header_mirror(nros_cpp_config_header nros_runtime_cargo_build
        "${_nros_cpp_placed_cpp}" "-" "nros_cpp_config_generated.h"
        "${_nros_cpp_gen_cpp_header}"
        "${_nros_cpp_placed_c}" "-" "nros_config_generated.h"
        "${_nros_cpp_gen_c_header}")
    # Issue 0268 — heal an ALREADY-drifted mirror at configure time. The Ninja edge
    # above only fires when the crate rebuilds, so a tree that went stale under the
    # old order-only rule keeps its museum copy until something happens to touch the
    # crate. `file(COPY_FILE)` deliberately, NOT `configure_file`: the latter adds a
    # CMAKE_CONFIGURE_DEPENDS edge on a file cargo rewrites mid-build, which would
    # re-trigger configure on every build.
    # (Since issue 1783 the build-time mirror re-runs every build, so this heal
    # is no longer the only repair; it stays as a configure-time one.)
    # Issue 0985 — the heal runs the SAME resolver the build-time mirror runs.
    #
    # It used to `file(COPY_FILE)` straight from `${CMAKE_CURRENT_BINARY_DIR}`,
    # i.e. the leaf's OWN corrosion output — which is exactly the "present is
    # not current" source issue 0978 removed from the mirror script. Once
    # leaves share a cargo target dir the build script runs once per
    # (crate, feature set), so that copy is present and arbitrarily old for
    # every leaf after the first, and this loop wrote a museum header over a
    # correct one.
    #
    # It then made the drift UNREPAIRABLE, which is the half worth spelling out:
    # the copy stamps the mirror's OUTPUT with a NEW mtime, so ninja finds the
    # output newer than `$<TARGET_FILE:nros_cpp-static>` and skips the very
    # custom command that would have written the current bytes. A repair for
    # drift (issue 0268) that causes drift and then suppresses its own fix.
    #
    # Measured 2026-09-02 in examples/linux/c/listener/build-zenoh: the C copy
    # current at 03:12:42, the C++ copy STALE at 03:12:43 — one second later,
    # same build, same generated content — and `c_listener` failing to link on
    # issue 0369's size anchor.
    #
    # Best-effort by construction: on a tree that has never built, the placed
    # copy does not exist yet and the script exits non-zero saying so. That is not a
    # configure error — the build-time edge is the real mechanism and this is
    # only a repair for a tree that is already drifted — so the result is
    # ignored, exactly as the old `if(EXISTS ...)` guard made it best-effort.
    # Issue 1824 -- the heal reads the placed copies too, `-` as the gen-subdir.
    foreach(_nros_cpp_heal
            "nros_cpp_config_generated.h;${_nros_cpp_placed_cpp};${_nros_cpp_hdr_sub_cpp}"
            "nros_config_generated.h;${_nros_cpp_placed_c};${_nros_cpp_hdr_sub_c}")
        list(GET _nros_cpp_heal 0 _nros_cpp_hdr)
        list(GET _nros_cpp_heal 1 _nros_cpp_src)
        list(GET _nros_cpp_heal 2 _nros_cpp_sub)
        # Issue 1746 -- QUEUED, not run here: at this scope the shared cargo
        # link may still point at a provisional key (see
        # `nros_config_header_heal` in NanoRosEntityFacts.cmake).
        nros_config_header_heal("${_NROS_CPP_MIRROR_SH}"
            "${_nros_cpp_src}"
            "${CMAKE_BINARY_DIR}" "-" "${_nros_cpp_hdr}"
            "${_nros_cpp_intree_include_dir}/${_nros_cpp_sub}/${_nros_cpp_hdr}")
    endforeach()
    target_include_directories(nros-cpp-headers BEFORE INTERFACE
        $<BUILD_INTERFACE:${_nros_cpp_intree_include_dir}>)
    # Issue 0090 — export the absolute mirror-header paths (see nros-c/CMakeLists)
    # for a FILE-level OBJECT_DEPENDS on the threadx carrier's C++ TUs.
    set_property(GLOBAL PROPERTY NROS_CPP_CONFIG_HEADER_FILE
        "${_nros_cpp_gen_c_header};${_nros_cpp_gen_cpp_header}")
    # Issue 0123 — the mirror dir above is prepended to nros-cpp-headers' INTERFACE, but
    # the `nros_cpp_config_header` target (which mirrors BOTH the cpp and the c sizes
    # headers into it) only builds if something depends on it. A plain rclcpp/ament
    # consumer that pulls nros-cpp only transitively (e.g. workspace-shadowing's
    # `consumer` via the std_msgs binding) never wires that dep, so the mirror never
    # runs during `all` → its dir stays empty → the consumer reads the in-tree stub.
    # Make the real staticlib depend on the mirror so ANY consumer linking nano-ros C++
    # (directly or transitively) builds the per-build headers before compiling.
    if(TARGET nros_cpp-static)
        add_dependencies(nros_cpp-static nros_cpp_config_header)
    endif()
    # phase-578 W8 — this cargo run is the image's ONLY one, so it is also the
    # C API's: `nros_c-static` (packages/api/nros-c) is an INTERFACE over this
    # archive, and the C sizes header it compiles against is the one mirrored
    # just above, from this same run. Ahead of nros-c's in-tree `#error` stub.
    # `nros_c_config_header` keeps its name for the consumers that order on it.
    if(TARGET nros_c-static)
        target_include_directories(nros_c-static BEFORE INTERFACE
            $<BUILD_INTERFACE:${_nros_cpp_intree_include_dir}>)
        add_custom_target(nros_c_config_header)
        add_dependencies(nros_c_config_header nros_cpp_config_header)
        set_property(GLOBAL PROPERTY NROS_C_CONFIG_HEADER_FILE "${_nros_cpp_gen_c_header}")
    endif()
endif()
# Issue 0945 item 1 — the witness that cargo built into the shared directory,
# armed on the crate that builds (nros-c keyed the directory, see there). Armed
# by nros_runtime_cargo_build_select, at the end of the configure: in a
# workspace with a runtime umbrella this archive is not built, and a witness on
# it would build it.

# Phase 241.D3-rev — the C++ umbrella (bundles nros-c + the backend) is the ONLY
# Rust staticlib on a C++ link line ⇒ `std` once ⇒ no `--allow-multiple-definition`.
# Linked NORMALLY (not whole-archive): whole-archiving a Rust staticlib drags its
# compiler-builtins intrinsics into a collision with the system libgcc. The surface
# is pulled lazily; the backend registers via the NanoRosLink.cmake stub.
target_link_libraries(nros-cpp-headers INTERFACE nros_cpp-static)

# Phase 241.D3-rev — pull NanoRos's C-side HEADERS + platform-compile-def + platform
# shim, but NOT its `nros_c-static` ARCHIVE: a C++ binary links ONLY libnros_cpp.a
# (already bundling nros-c). Linking the C archive too would put a SECOND Rust
# staticlib (a second `std`) on the line — the exact duplicate this phase removes.
# Deferred to the root dir where NanoRos + NanoRos::Platform are declared (after this
# add_subdirectory). 192.3: root via NROS_REPO_DIR; relative fallback standalone.
if(NOT DEFINED NROS_REPO_DIR)
    set(NROS_REPO_DIR "${CMAKE_CURRENT_LIST_DIR}/../../..")
endif()
# C-side headers: pull from `nros_c-static`'s INTERFACE — it carries the public C
# headers AND the per-build variant header (`nros_config_generated.h`, the
# *_OPAQUE_U64S sizes). NanoRos's OWN INTERFACE_INCLUDE_DIRECTORIES does NOT contain
# them: NanoRos gets them transitively via its link to nros_c-static, and
# `$<TARGET_PROPERTY>` resolves only the named target's own property, not transitive
# usage requirements. Without the variant header the C++ TU reaches nros-c's stub
# `nros_config_generated.h` and fails (`*_OPAQUE_U64S not declared`). NuttX (no
# nros_c-static) falls back to NanoRos's manually-added include tree.
if(TARGET nros_c-static)
    cmake_language(DEFER DIRECTORY "${NROS_REPO_DIR}" CALL
        target_include_directories nros-cpp-headers INTERFACE
        "$<TARGET_PROPERTY:nros_c-static,INTERFACE_INCLUDE_DIRECTORIES>")
else()
    cmake_language(DEFER DIRECTORY "${NROS_REPO_DIR}" CALL
        target_include_directories nros-cpp-headers INTERFACE
        "$<TARGET_PROPERTY:NanoRos,INTERFACE_INCLUDE_DIRECTORIES>")
endif()
cmake_language(DEFER DIRECTORY "${NROS_REPO_DIR}" CALL
    target_compile_definitions nros-cpp-headers INTERFACE
    "$<TARGET_PROPERTY:NanoRos,INTERFACE_COMPILE_DEFINITIONS>")
cmake_language(DEFER DIRECTORY "${NROS_REPO_DIR}" CALL
    target_link_libraries nros-cpp-headers INTERFACE NanoRos::Platform)

# Phase 117.8: when the consumer asks for the Cyclone DDS RMW backend,
# pull in the standalone `nros-rmw-cyclonedds` library + Cyclone DDS
# itself transitively, and flip on the auto-register call inside
# `nros::init` via the `NROS_RMW_CYCLONEDDS` macro.
# phase-347 W3 — one descriptor-driven block, replacing a four-arm
# `if(NROS_RMW STREQUAL ...)` chain. That chain was the THIRD closed list of
# backends in the tree: it accepted uorb, `NanoRosFeatureSet` accepted uorb, and
# the generated `nros_rmw_dispatch` FATAL_ERROR'd on it. Three lists, and they
# disagreed.
#
# The defines are unchanged and come from each backend's `nros-rmw.toml`
# (`cpp_define`). Their spellings are INCONSISTENT by history — `_CFFI` on
# xrce/zenoh, bare on cyclonedds/uorb — and are preserved exactly, because
# consumer headers `#if` on them. Normalising them is a separate, breaking
# change; this wave moves the fact, it does not rename it.
#
# The per-backend comments that lived on each arm are now on the descriptors.
if(NROS_RMW AND NOT NROS_RMW STREQUAL "none")
    nros_rmw_is_known("${NROS_RMW}" _nros_cpp_rmw_known)
    if(NOT _nros_cpp_rmw_known)
        nros_rmw_known(_nros_cpp_rmw_names)
        message(FATAL_ERROR
            "nros-cpp: RMW '${NROS_RMW}' does not resolve "
            "(announced by a provider: ${_nros_cpp_rmw_names}). "
            "The provider scan says:\n${_nros_cpp_rmw_known_WHY}")
    endif()
    nros_rmw_dispatch("${NROS_RMW}")
    if(NROS_RMW_CPP_DEFINE)
        target_compile_definitions(nros-cpp-headers INTERFACE ${NROS_RMW_CPP_DEFINE}=1)
    endif()
    # uorb's PX4 shell add_subdirectory's the backend and exposes this target;
    # the guard stays because a consumer may select the rmw without that shell.
    if(NROS_RMW_CMAKE_TARGET AND TARGET ${NROS_RMW_CMAKE_TARGET})
        target_link_libraries(nros-cpp-headers INTERFACE ${NROS_RMW_CMAKE_TARGET})
    endif()
endif()

# Issue 0073 — when the E2E-safety cargo feature is compiled into nros-cpp (above),
# also surface the matching preprocessor define to HEADER CONSUMERS. `node.hpp` /
# `subscription.hpp` gate the validated-subscription API
# (`create_subscription_with_safety`) behind `#if defined(NROS_SAFETY_E2E)`, so a
# component TU that links `NanoRos::NanoRosCpp` needs the define to see it. Without
# this, the cargo symbol exists but the C++ method is hidden at compile time.
# phase-347 W4 — the backend condition is DECLARED, not named. This read
# `AND NROS_RMW STREQUAL "zenoh"`, which is a capability coupled to one
# backend by name in a user-facing library. The backend now declares `safety` in
# its `nros-rmw.toml` `[rmw.capabilities]`, and `nros_rmw_dispatch` reports the
# set as `NROS_RMW_CAPABILITIES` — so a third-party backend offering `safety`
# gets the define with no edit here.
# GitHub #7351 — `e2e-companion` builds the same API on any backend: the
# companion receiver runs in the runtime, so no backend carrier is asked for.
if((NROS_SAFETY_E2E AND "safety" IN_LIST NROS_RMW_CAPABILITIES)
   OR "e2e-companion" IN_LIST NROS_FEATURES)
    target_compile_definitions(nros-cpp-headers INTERFACE NROS_SAFETY_E2E)
endif()

# THE declared C++ floor for everything that consumes nros-cpp — issue 1118.
#
# It read `cxx_std_14` while `component_node.hpp` used `if constexpr` at three
# sites (four with `NROS_CPP_STD`), which is C++17. GCC only WARNS on that
# (`'if constexpr' only available with '-std=c++17'`), so the declaration was a
# claim the code violated and nothing failed. `just check cpp`'s ~15
# `-std=c++14` probes could not see it either: the block sits behind
# `#if defined(NROS_SYSTEM_PARAM_SERVICES)`, a macro only
# `NanoRosCapabilities.cmake` defines and no probe does.
#
# UPDATED 2026-09-07 (phase-426 W4): that `if constexpr` chain is GONE. It was
# `ComponentNode::adopt_launch_seed_`, which existed to copy launch-seeded
# values out of the executor's parameter store into the node's own — and with
# one store there is nothing to copy, so the helper went with the member. No
# header in this package uses a C++17 construct today, and the new forwarder set
# (`node_parameters.hpp`) is written as C++14 overloads on purpose.
#
# The floor STAYS AT 17 anyway, and the reason is the paragraph below rather
# than any single construct: 17 is what ROS 2 Humble's `rclcpp` exports, so a
# ported file's own dependencies already require it, and lowering a declared
# floor is a decision about what we support rather than a tidy-up that follows
# from one deletion. What is retired is the claim that a specific line forces
# it.
#
# C++17 and not C++20, deliberately: 17 is what the code already needs, what
# ROS 2 Humble's `rclcpp` exports (`cxx_std_17`), and what every toolchain this
# tree pins supports. Nothing in nros-cpp uses a C++20 feature, and C++20
# support varies across the embedded toolchains — that move needs its own
# survey.
#
# This is the REQUIREMENT. It is not the whole ENFORCEMENT: a compile FEATURE
# emits no `-std=` flag when the compiler default already satisfies it, so it
# cannot defend against a raw `-std=c++14` arriving from a toolchain file's
# `CMAKE_CXX_FLAGS_INIT` or from Zephyr's `CONFIG_STD_CPP*`. That is why the
# leaf packages still carry `set(CMAKE_CXX_STANDARD 17)` +
# `CXX_STANDARD_REQUIRED ON` — measured: with REQUIRED, CMake emits the
# standard flag LAST and it wins; without a leaf standard, the raw flag is the
# only `-std=` on the line. `check-cxx-standard-floor` reads the number BELOW
# out of this line and holds every other declaration in the tree at or above
# it, so the floor has exactly one home.
target_compile_features(nros-cpp-headers INTERFACE cxx_std_17)

# Phase 140 — install rules deleted. nros-cpp is consumed in-tree
# via `add_subdirectory(<repo-root>)`; the build-dir variant header
# path is wired via `target_include_directories(nros-cpp-headers
# BEFORE INTERFACE …)` above. NanoRos::NanoRosCpp resolves directly
# against the in-tree `nros-cpp-headers` INTERFACE target.
