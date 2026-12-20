# cmake/NanoRosNodeRegister.cmake — Phase 212.L.9 / 212.N.6
#
# C++ cmake fn surface for the three Phase 212.L pkg shapes:
#
#   * `nano_ros_node_register(NAME <name> CLASS <UserClass>
#       [LANGUAGE C|CPP|RUST] SOURCES <files...> DEPLOY <target1> [<target2> ...]
#       [PANIC platform|halt|own] [PACKAGE <pkg> PACKAGE_DIR <dir>])`
#       — PACKAGE / PACKAGE_DIR (LANGUAGE RUST only) register a Rust package
#         from another directory; `nros_register_cargo_node` is their caller.
#       — PANIC is the ending of the image a typed-entry CARRIER creates
#         (NuttX / ThreadX / FreeRTOS / native), same vocabulary and default
#         (`platform`) as `nano_ros_entry(PANIC …)` (issue 1742).
#       — declares a Component pkg entity. Compiles SOURCES into a
#         STATIC `<pkg>_<name>_component` lib linked to the C or C++
#         nano-ros target. Rust packages import `Cargo.toml` through
#         Corrosion and expose the same component target name for entry
#         link glue. CLASS is any namespace-qualified name (RFC-0057; the
#         L.4 prefix rule is retired — pkg is explicit metadata).
#
#     `ENTITIES` was phase-403 W9's way of saying WHICH entities a component's
#     constructor creates. It is RETIRED (phase-412), and as of this wave it is
#     out of the GRAMMAR entirely — not a keyword of this verb or of
#     `nros_components_register_node`, which is what makes the latter a
#     keyword-for-keyword analog of `rclcpp_components_register_node` again.
#     A stale caller still fails loud, via `_nros_entities_retired`.
#
#     The reasoning that put it here still holds and is worth keeping: RFC-0043
#     /0044 components wire themselves in CONSTRUCTORS, at runtime, so anything
#     the macros emit is a link-section fact that exists only after linking,
#     while `NROS_EXECUTOR_MAX_CBS` and the arena are `const` sizes compiled
#     INTO nros-node before a component TU is compiled. Emitted evidence can
#     VERIFY a count; it can never SUPPLY one. Somebody has to STATE it.
#
#     What changed is WHO states it and WHERE. A list in a component's own
#     CMakeLists is hand-maintained beside the code with nothing comparing the
#     two, and that is not a hypothetical: the safety island's mrm_handler
#     declared six subscriptions for a node that creates seven, every pool
#     derived from the list was short by one, and the eleventh subscription
#     failed at boot with a transport error that named nothing. It cost days on
#     real silicon.
#
#     The replacement is a CONTRACT SIDECAR beside the launch file --
#     `<stem>.contract.yaml` next to `<stem>.launch.xml` in the bringup package
#     -- which the resolver folds into the SystemModel. One file per system
#     rather than one per component, sitting next to the launch file that says
#     which nodes run, and `nros dev image entity-inventory --model` sizes the pools
#     from it. `nano_ros_entry` passes the model automatically; nothing here
#     needs an argument.
#
#   * `nano_ros_entry(NAME <name> SOURCES <files...> [BOARD <board>]
#       DEPLOY <target1> [<target2> ...])`
#       — declares an Entry pkg entity. Renamed from
#         `nano_ros_application` per Phase 212.L.9 / 212.N.6. Defined
#         in `NanoRosEntry.cmake` (auto-included below); see that
#         module for the body + the BOARD-arg semantics.
#
#   (The `nano_ros_application` / `nano_ros_component_register` deprecation
#   shims were retired in 287-W8; `nano_ros_deploy` post-287 — the per-package
#   deploy/rmw tuple lives in package.xml `<export><nano_ros …/>`.)
#
# Side effect: every fn appends to GLOBAL props and rewrites
# `${CMAKE_BINARY_DIR}/nros-metadata.json` so `nros dev codegen system`
# can consume it at configure time. No sidecar TOML for C++ pkgs.
#
# The function is deliberately declarative/glue-only; entry generation
# lives in `NanoRosEntry.cmake`.

# issue 0326 — `_nros_is_zephyr()` lives here.
# #6000 -- the Zephyr program selector (`nros_zephyr_program_selected`).
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosZephyrPrograms.cmake")

include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCodegenCore.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosPackageXml.cmake")  # nros_package_symbol
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosHostBoard.cmake")  # phase-500 W1
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosArtifactLayout.cmake")  # issue 1852
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCliRows.cmake")  # issue #6364

# issue 1467 — `nros_link_runtime_umbrella()`: the ONE decision about which
# runtime umbrella a target links, and whether the consumer wants one.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRuntimeUmbrella.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosBoardNet.cmake")  # phase-484 W4b
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosStackFloor.cmake")  # issue 2400 W2

# issue 1523 — `_nros_set_component_lang()`: the ONE place that writes
# `NROS_COMPONENT_LANG`, and the one that refuses a non-canonical spelling.
# This file's internal language vocabulary is UPPERCASE, so it converts at that
# boundary; the property is lowercase everywhere.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosComponentLang.cmake")

# issue 0342-adjacent — the SPLIT spelling's other half.
#
# `nros_components_register_node` (below) attaches metadata to a library the
# caller created with `nano_ros_auto_add_library`, which lives in
# NanoRosVerbs.cmake. A consumer reaching this module through
# `find_package(nano_ros)` gets both; one that includes it DIRECTLY — the
# build-stage fixtures do, deliberately (issue 0041) — used to get only half the
# spelling and failed at configure time with `Unknown CMake command
# "nano_ros_auto_add_library"`. The 305-W2 sweep migrated 80 files to the split
# verbs and this include did not follow.
#
# `NanoRosVerbs.cmake` is `include_guard(GLOBAL)`, so this is idempotent and
# costs nothing on the find_package path.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosVerbs.cmake")
# phase-403 step 2 -- `nros_entity_inventory_metadata_file()`, so the declared
# QoS header below reads the same `nros-metadata.json` the knob lane does.
# Included at FILE scope, never from inside a function: with
# `include_guard(GLOBAL)` a file-scope `set()` that lands in a function frame
# is gone when the frame pops and never comes back.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosEntityInventory.cmake")

# issue 0946 — `_nros_resolve_entry_locator`, the ONE producer of the connect
# locator. The three RTOS typed-entry carriers below used to each carry their
# own per-platform default, independently of the ladder in NanoRosEntry.cmake.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosEntryLocator.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosPlatformFamily.cmake")

if(DEFINED _NROS_NODE_REGISTER_INCLUDED)
    return()
endif()
set(_NROS_NODE_REGISTER_INCLUDED TRUE)

# Capture this module's directory at include time. `CMAKE_CURRENT_LIST_DIR`
# is dynamic — inside a function body it resolves to the *caller's* list
# dir, not this file's — so the Phase 238 carrier `configure_file` must use
# this captured path to find `templates/nuttx_entry_main.cpp.in`.
# CACHE INTERNAL (like NanoRosEntry's `_NROS_ENTRY_DIR`): the workspace path
# includes this module inside a FUNCTION scope (`_nros_import_once`), so a
# normal variable dies with that frame and a member pkg's embedded-carrier
# `configure_file` resolved `/templates/…` (287-W6: every freertos workspace
# member failed "File /templates/freertos_entry_main_c_typed.cpp.in does not
# exist"; posix never touches the templates, which hid it).
set(_NROS_NODE_REGISTER_DIR "${CMAKE_CURRENT_LIST_DIR}" CACHE INTERNAL
    "nano_ros_node_register module dir")

# Issue 0088 — order any target whose TUs `#include <rclc/detail/nros_config_generated.h>`
# (or the C++ variant) AFTER the per-build header generators. The headers are
# produced by the nros-c / nros-cpp corrosion builds and mirrored into the in-tree
# `include/nros/` dir by the `nros_{c,cpp}_config_header` custom targets (OUTPUT
# edges, not POST_BUILD side effects). Depending only on `cargo-build_nros_{c,cpp}`
# is NOT enough: that orders against the cargo primary output, so a consumer TU can
# still compile before the mirror copy runs and pick up the in-tree stub header.
#
# The wiring is DEFERRED to end-of-configure: under `add_subdirectory(<repo-root>)`
# (Zephyr / examples) the consumer's `nano_ros_node_register()` often runs BEFORE
# the nros-c / nros-cpp subdirs are added, so the generator targets don't exist yet
# and an immediate `add_dependencies` would silently no-op (the `if(TARGET)` guard
# skips) — leaving the race in place (pass/fail purely by build order). A deferred
# call (`cmake_language(DEFER)` at the top-level dir) runs after every subdir is
# processed, when all targets exist, so the edge is always applied.
# ---------------------------------------------------------------------------
# issue 1033 — compose the entity inventory on the NON-ENTRY path.
#
# `nros_derive_entity_inventory_knobs` had exactly one caller, inside
# `nano_ros_entry()`. A standalone image — every `examples/zephyr/**` leaf —
# registers a node and never calls that verb, so its `ENTITIES` declaration
# reached `nros-metadata.json` and was never composed: the inventory read
# `refused / "no entity inventory composed yet"` and every derivable knob fell
# to its crate default. The declaration was captured and thrown away.
#
# DEFERRED to the TOP-LEVEL directory, for the reason the support-library flush
# documents one file over: the composer must run after EVERY registration, and
# deferring to the current directory fires at the end of whichever package
# registered first. On Zephyr the reader (`nros_resolve_knobs()`, inside
# `find_package(Zephyr)`) runs BEFORE the app's CMakeLists body, so there is no
# ordering that lets this configure both compose and read its own answer —
# which is why the readers read `nros configure`'s answer as a seed and this
# composition is held to it (phase-530 W4, RFC-0120 D5): a clean build dir
# would otherwise size the image from the "no inventory yet" placeholder.
#
# The deferred call takes NO ARGUMENTS. `cmake_language(DEFER … CALL fn(arg))`
# delivers them EMPTY, so the CLI path travels as a GLOBAL property instead.
# ---------------------------------------------------------------------------
function(_nros_node_register_schedule_inventory)
    get_property(_scheduled GLOBAL PROPERTY NROS_ENTITY_INVENTORY_SCHEDULED)
    if(_scheduled)
        return()
    endif()
    set_property(GLOBAL PROPERTY NROS_ENTITY_INVENTORY_SCHEDULED TRUE)
    cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}"
        CALL _nros_node_register_compose_inventory)
endfunction()

function(_nros_node_register_compose_inventory)
    # Once per configure: the entity-facts flush calls this first (phase-530
    # W7), so its own deferred call may find the work done.
    get_property(_done GLOBAL PROPERTY NROS_ENTITY_INVENTORY_STANDALONE_DONE)
    if(_done)
        return()
    endif()
    set_property(GLOBAL PROPERTY NROS_ENTITY_INVENTORY_STANDALONE_DONE TRUE)
    get_property(_composed GLOBAL PROPERTY NROS_ENTITY_INVENTORY_COMPOSED)
    if(_composed)
        # An entry already composed, after its own registrations. Re-composing
        # would read the same metadata and write the same bytes, so it is not
        # WRONG — it is a CLI invocation for nothing, and a second writer of one
        # artifact is the shape this repo keeps paying for.
        return()
    endif()

    get_property(_nros_bin GLOBAL PROPERTY NROS_ENTITY_INVENTORY_CLI)
    if(NOT _nros_bin)
        return()
    endif()

    # phase-530 W4 -- a standalone Zephyr leaf's inventory was already written,
    # before every reader, by `nros dev image west-leaf-sizing` (its census, its
    # `[[component]] entities` or its probe sidecars). This composer reads only
    # `nros-metadata.json`, which cannot see a census, and overwrote that answer
    # with a refusal on EVERY pass -- the talker never converged, stopping at
    # issue 0991's pass bound (that fixed point is deleted). The leaf's one derivation wins; nothing to do.
    get_property(_leaf_sized GLOBAL PROPERTY NROS_ENTITY_INVENTORY_LEAF_SIZED)
    if(NOT "${_leaf_sized}" STREQUAL "")
        return()
    endif()

    include("${_NROS_NODE_REGISTER_DIR}/NanoRosEntityInventory.cmake")
    include("${_NROS_NODE_REGISTER_DIR}/NanoRosPromise.cmake")
    nros_entity_inventory_knobs_file(_knobs_path)
    nros_promise_snapshot("${_knobs_path}" _knobs_before)
    nros_derive_entity_inventory_knobs(CLI "${_nros_bin}")
    nros_entity_inventory_recompose_bounds("${_knobs_path}")  # issue 2504
    nros_promise_check("${_knobs_path}" "${_knobs_before}"
        LABEL "this image's entity inventory (standalone)")
endfunction()

# Issue 1132 -- the target travels by GLOBAL property, and the deferred call
# takes NO ARGUMENTS.
#
# `cmake_language(DEFER ... CALL fn "${_tgt}")` stores its arguments UNEXPANDED
# and expands them when the deferred call runs, in the deferred directory's
# scope. `_tgt` is function-local and long gone by then, so the callee received
# an empty string and returned at its own `if(NOT TARGET "")` guard. Every
# `add_dependencies()` below -- the 0088/0090 config-header ordering -- had
# therefore never happened, for any image in this tree.
#
# It stayed hidden because a no-op guarded by `if(NOT TARGET "")` is
# indistinguishable from a guard that correctly skipped a non-target, and
# because the STRONGER edge beside it (the `OBJECT_DEPENDS` file dependency) is
# applied EAGERLY and does work. What was missing is the weaker target-ordering
# half, so the symptom is a rare ordering race rather than a wrong artifact.
#
# Same idiom as `_nros_node_register_schedule_inventory` above. The list form is
# needed because several callers register different targets before the deferred
# call runs.
define_property(GLOBAL PROPERTY NROS_PENDING_CONFIG_HEADER_DEPS
    BRIEF_DOCS "Targets awaiting the 0088/0090 config-header ordering edges"
    FULL_DOCS  "Issue 1132 -- appended by _nros_node_register_config_header_deps(), \
drained once by _nros_node_register_apply_config_header_deps() at DEFER time.")

function(_nros_node_register_apply_config_header_deps)
    get_property(_pending GLOBAL PROPERTY NROS_PENDING_CONFIG_HEADER_DEPS)
    foreach(_tgt IN LISTS _pending)
        _nros_node_register_apply_config_header_deps_to("${_tgt}")
    endforeach()
endfunction()

function(_nros_node_register_apply_config_header_deps_to _tgt)
    if(NOT TARGET ${_tgt})
        return()
    endif()
    # Two header-generation flavours, depending on the consuming build:
    #  * Native / examples (add_subdirectory(<repo-root>) → Corrosion): the
    #    `cargo-build_nros_c` / `nros_runtime_cargo_build` cargo targets (the
    #    latter the C++ runtime's, umbrella or not) + the `nros_{c,cpp}_config_header`
    #    OUTPUT-mirror targets (packages/core/nros-{c,cpp}/CMakeLists.txt).
    #  * Zephyr (`zephyr/CMakeLists.txt` → `nros_cargo_build`): the
    #    `nros_{c,cpp}_cargo_build` targets, which emit the per-build header into
    #    the cargo target dir's `nros-{c,cpp}-generated`. `app` already
    #    depends on these, but a `nano_ros_node_register` component lib is a
    #    SEPARATE target and otherwise races them → in-tree stub (issue 0088).
    # Guarded by `if(TARGET)`, so each flavour contributes only where it exists.
    foreach(_dep nros_runtime_cargo_build cargo-build_nros_c
                 nros_cpp_config_header nros_c_config_header
                 nros_cpp_cargo_build nros_c_cargo_build)
        if(TARGET ${_dep})
            add_dependencies(${_tgt} ${_dep})
        endif()
    endforeach()
    # Issue 1569 — the third flavour has NO cmake-side header at all: on NuttX
    # the per-build sizes headers are written inside the image's own
    # `nros-nuttx-ffi` cargo build, and every C/C++ TU the image links is
    # compiled THERE (cc-rs, `nros_board_link_app` hands it this target's
    # SOURCES). This target's cmake compile of the same sources was never
    # linked into anything; it existed only to compile, and it compiled against
    # the committed snapshot the stub used to dispatch to under
    # `NROS_PLATFORM_NUTTX` — a second compile of the image's code against a
    # different set of sizes. With that dispatch gone it has no header to
    # compile against, so it is not built by default. Building it explicitly
    # stops at the stub's `#error`, which is the truth: there is no size for it
    # outside an image.
    get_property(_cargo_lane GLOBAL PROPERTY NROS_SIZES_HEADERS_FROM_IMAGE_CARGO)
    if(_cargo_lane)
        set_target_properties(${_tgt} PROPERTIES EXCLUDE_FROM_ALL TRUE)
    endif()
endfunction()

function(_nros_node_register_config_header_deps _tgt)
    set_property(GLOBAL APPEND PROPERTY NROS_PENDING_CONFIG_HEADER_DEPS "${_tgt}")
    # Schedule the drain ONCE. Deferring per call would re-drain the whole list
    # for every registered target -- harmless (add_dependencies is idempotent)
    # but N^2 and noisy.
    get_property(_scheduled GLOBAL PROPERTY NROS_CONFIG_HEADER_DEPS_SCHEDULED)
    if(_scheduled)
        return()
    endif()
    set_property(GLOBAL PROPERTY NROS_CONFIG_HEADER_DEPS_SCHEDULED TRUE)
    cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}"
        CALL _nros_node_register_apply_config_header_deps)
endfunction()

define_property(GLOBAL PROPERTY NROS_COMPONENTS_JSON
    BRIEF_DOCS "Accumulated component JSON fragments"
    FULL_DOCS  "Phase 212.L.9 — appended by nano_ros_node_register().")
define_property(GLOBAL PROPERTY NROS_APPLICATIONS_JSON
    BRIEF_DOCS "Accumulated application JSON fragments"
    FULL_DOCS  "Phase 212.L.9 / 212.N.6 — appended by nano_ros_entry().")
set_property(GLOBAL PROPERTY NROS_COMPONENTS_JSON "")
set_property(GLOBAL PROPERTY NROS_APPLICATIONS_JSON "")

# Emit the JSON file. Idempotent — called after every fn so the file
# is always current. Keep small: writes the whole doc each time.
function(_nros_metadata_emit)
    get_property(_comps   GLOBAL PROPERTY NROS_COMPONENTS_JSON)
    get_property(_apps    GLOBAL PROPERTY NROS_APPLICATIONS_JSON)
    set(_doc "{\n")
    string(APPEND _doc "  \"components\": [${_comps}\n  ],\n")
    string(APPEND _doc "  \"applications\": [${_apps}\n  ]\n")
    string(APPEND _doc "}\n")
    file(WRITE "${CMAKE_BINARY_DIR}/nros-metadata.json" "${_doc}")
endfunction()

# Helper: render a string list as a JSON array body.
function(_nros_json_strlist out_var)
    set(_acc "")
    set(_first TRUE)
    foreach(_v IN LISTS ARGN)
        if(_first)
            set(_acc "\"${_v}\"")
            set(_first FALSE)
        else()
            set(_acc "${_acc}, \"${_v}\"")
        endif()
    endforeach()
    set(${out_var} "${_acc}" PARENT_SCOPE)
endfunction()

# ---------------------------------------------------------------------------
# _nros_node_register_entry_tu(<board> <lang> <out_path>)   (phase-432 W2.6)
#
# Generate the single-node entry TU through the SHARED entry pack.
#
# This replaces ten `configure_file()` calls on six
# `cmake/templates/*_entry_main*.cpp.in` templates. Those templates were a
# SECOND PRODUCER of the entry TU — the `nros build` path emits the same
# artifact from `codegen/entry/templates/cpp_entry.cpp.jinja` — and they
# drifted exactly as a second producer does. Issue 1003: ten of them called
# `run_components(&__nros_entry_setup)`, binding the delegating overload that
# hard-codes `"node"`, so every image built through `nano_ros_add_node`
# registered under one name and the XRCE client key collided. It lived from
# 2026-06-13 to 2026-09-03 beside the correct sibling.
#
# The templates could not simply MOVE into the pack: `configure_file` does
# `@VAR@` substitution and nothing else, so it cannot render a jinja template.
# One renderer had to win, and minijinja is the one that can express a shape
# `@VAR@` cannot — which is why the retired templates pushed their single
# variable axis (`@NROS_ENTRY_SHAPE_RCLCPP@`) into a C PREPROCESSOR branch and
# could express no other.
#
# The node's facts cross as ARGUMENTS, not as a synthesised `SystemModel`: a
# model is a build artifact of `nros configure`, never hand-authored, and a
# cmake-side YAML writer would trade a duplicated template for a duplicated IR.
# `nros dev codegen entry-node` builds the one-node plan in Rust — the same shape
# the metadata probe already used (`render_probe_main`).
#
# The CLI is not a new dependency for this path: every in-tree package reaching
# it declares message deps, so `nros_find_interfaces` already shells out to
# `nros` at configure time.
# ---------------------------------------------------------------------------
function(_nros_node_register_entry_tu _board _lang _out)
    nros_resolve_cli(_nre_cli CONTEXT "nano_ros_node_register(TYPED) entry TU")

    set(_nre_args
        codegen entry-node
        --lang "${_lang}"
        --board "${_board}"
        # Issue 1017 — the SESSION name, and it comes from the node's own name.
        # A constant here would give every image built through this verb the
        # same name, which is issue 1003's collision with the emitter left
        # correct. `NROS_ENTRY_NODE_NAME` is set ONCE, at the top of
        # `nano_ros_node_register`, from `${_NRC_NAME}`.
        --node-name "${NROS_ENTRY_NODE_NAME}"
        --pkg-sym "${NROS_ENTRY_PKG_SYM}"
        --out "${_out}")
    if(_lang STREQUAL "cpp")
        list(APPEND _nre_args --class "${NROS_ENTRY_CLASS}")
        # GitHub #6930 -- a FACTORY registration names no header.
        if(NROS_ENTRY_CLASS_FACTORY)
            list(APPEND _nre_args --factory)
        else()
            list(APPEND _nre_args --header "${NROS_ENTRY_CLASS_HEADER}")
        endif()
        # `NROS_ENTRY_SHAPE_RCLCPP` was a 0/1 the template turned into a
        # preprocessor branch. The branch is now taken in Rust, so the flag
        # carries the shape by name and only the live arm is emitted.
        if(NROS_ENTRY_SHAPE_RCLCPP)
            list(APPEND _nre_args --shape rclcpp)
        else()
            list(APPEND _nre_args --shape configure)
        endif()
    endif()

    execute_process(
        COMMAND "${_nre_cli}" ${_nre_args}
        RESULT_VARIABLE _nre_rc
        OUTPUT_VARIABLE _nre_out
        ERROR_VARIABLE _nre_err)
    if(NOT _nre_rc EQUAL 0)
        message(FATAL_ERROR
            "nano_ros_node_register(${NROS_ENTRY_NODE_NAME}): "
            "`nros dev codegen entry-node` failed (rc=${_nre_rc}).\n"
            "  CLI: ${_nre_cli} ${_nre_args}\n"
            "  stdout: ${_nre_out}\n"
            "  stderr: ${_nre_err}")
    endif()

    # Issue 1018 — a CONFIGURE-time emitter has no `DEPENDS` to carry its tool.
    # `execute_process` has already run by the time ninja decides anything, so
    # the freshness of what it emits reduces to *does a configure happen*. The
    # tool goes in `CMAKE_CONFIGURE_DEPENDS`; this is the one spelling of that.
    nros_codegen_tool_reconfigure("${_nre_cli}")
endfunction()

# ---------------------------------------------------------------------------
# _nros_node_register_bake_locator(<target>)                (phase-432 W2.6)
#
# Bake the resolved connect locator onto the carrier target.
#
# The retired templates SUBSTITUTED it (`"@NROS_ENTRY_LOCATOR@"` became a
# string literal in the TU); the shared emitter writes the MACRO, which is what
# `nano_ros_entry`'s lane has always done and what `<rclcpp/detail/main.hpp>` documents
# (it carries the per-transport defaults behind `#ifndef NROS_ENTRY_LOCATOR`).
# So the value moves from a configure-time substitution to a compile
# definition, and the resolved string is unchanged — `_nros_resolve_entry_locator`
# is still the one producer (issue 0946).
#
# Called right after `add_executable`, BEFORE `nros_platform_link_app`: on NuttX
# the board overlay ferries the target's COMPILE_DEFINITIONS into the cargo
# cc-rs kernel build at CONFIGURE time, so a definition added later never
# reaches the entry TU and the image dials the header default instead of the
# host router.
#
# Native is exempt: the host board resolves its locator at run time
# (`$NROS_LOCATOR`), so its `run_components` takes no locator at all. Zephyr is
# exempt: its locator threads through `CONFIG_NROS_LOCATOR`, which is
# exactly the `#ifndef` default the header picks up.
# ---------------------------------------------------------------------------
function(_nros_node_register_bake_locator _target)
    if(NOT TARGET ${_target})
        message(FATAL_ERROR
            "_nros_node_register_bake_locator: '${_target}' is not a target")
    endif()
    nros_locator_c_define(_loc_def NROS_ENTRY_LOCATOR "${NROS_ENTRY_LOCATOR}")
    target_compile_definitions(${_target} PRIVATE "${_loc_def}")
endfunction()

# Issue 1003 — derive the RTOS board class from the family NAME, so a family is
# named once and everything else follows.
#
# NuttX, ThreadX and FreeRTOS all boot the same way (the board's `startup.c`
# owns `main` and dispatches to `nros_app_main`). They used to have three
# near-identical entry templates apiece, then one shared template; now the
# emitter derives the boot shape from the board key and this macro survives for
# the FreeRTOS app-config TU, which is still a `configure_file` template.
macro(_nros_rtos_entry_family _fam)
    set(NROS_ENTRY_RTOS_TAG "${_fam}")
    string(TOUPPER "${_fam}" NROS_ENTRY_RTOS_UPPER)
    # `nuttx` -> `Nuttx`, so `::rclcpp::board::NuttxBoard`.
    string(SUBSTRING "${_fam}" 0 1 _nros_fam_head)
    string(SUBSTRING "${_fam}" 1 -1 _nros_fam_tail)
    string(TOUPPER "${_nros_fam_head}" _nros_fam_head)
    set(NROS_ENTRY_BOARD_CPP "::rclcpp::board::${_nros_fam_head}${_nros_fam_tail}Board")
endmacro()

# ---------------------------------------------------------------------------
# _nros_entities_retired(<call> <args…>)
#
# The `ENTITIES` tombstone, shared by every verb that used to accept it
# (`nano_ros_node_register` and `nros_components_register_node`).
#
# phase-412 retired the keyword and phase-454 W9 removed the last producer it
# fed. This wave takes it out of the GRAMMAR — it is no longer a
# `cmake_parse_arguments` multi-value keyword anywhere — which is what restores
# exact keyword parity between `nros_components_register_node` and upstream's
# `rclcpp_components_register_node`.
#
# What stays is this refusal, and it reads ARGN rather than a parse result
# precisely BECAUSE the keyword is gone from the grammar. With no keyword there
# are two ways a stale caller can fail and both are bad: `ENTITIES` written
# after a multi-value keyword is swallowed INTO it (`SOURCES a.cpp ENTITIES
# sub:…` compiles a source file called `ENTITIES`), and written anywhere else
# it lands in `_NRC_UNPARSED_ARGUMENTS`, which nothing reads — a SILENT drop of
# the declaration the caller believes is sizing its pools. An `IN_LIST ARGN`
# test catches both, so this is strictly stronger than the parse-result test it
# replaces.
#
# It is a tombstone, not a feature: it can go once copy-out projects predating
# 2026-09-05 are not a concern. Until then a loud refusal beats either failure
# above.
# ---------------------------------------------------------------------------
# phase-459 W6 -- hand a component's `CALLBACK_GROUPS` to its OWN compile, as
# `NROS_DECLARED_CALLBACK_GROUPS="|a|b|"`. The `NROS_COMPONENT` factory reads it
# (it expands in the component's TU, the only one that sees this target's
# definitions) and holds `create_callback_group` to it: a group created and not
# declared, or declared and never created (with more than one declared), halts
# boot naming both. The keyword already reaches the sched task derivation through
# `nros-metadata.json`; this is the same list reaching the code it describes.
#
# Through a target PROPERTY, appended per registration, so an EXISTING_TARGET
# that hosts more than one registration gets the union under ONE definition
# rather than two `-D`s that disagree. No keyword => no definition => the
# factory checks nothing (the registration said nothing).
function(_nros_declare_callback_groups _tgt)
    if(NOT ARGN)
        return()
    endif()
    set_property(TARGET ${_tgt} APPEND PROPERTY NROS_DECLARED_CALLBACK_GROUPS ${ARGN})
    get_target_property(_armed ${_tgt} NROS_DECLARED_CALLBACK_GROUPS_DEFINED)
    if(_armed)
        return()
    endif()
    set_property(TARGET ${_tgt} PROPERTY NROS_DECLARED_CALLBACK_GROUPS_DEFINED TRUE)
    target_compile_definitions(${_tgt} PRIVATE
        "NROS_DECLARED_CALLBACK_GROUPS=\"|$<JOIN:$<REMOVE_DUPLICATES:$<TARGET_PROPERTY:${_tgt},NROS_DECLARED_CALLBACK_GROUPS>>,|>|\"")
endfunction()

function(_nros_entities_retired _call)
    if(NOT "ENTITIES" IN_LIST ARGN)
        return()
    endif()
    # History: phase-412, RFC-0098 D8, phase-403.
    message(FATAL_ERROR
        "${_call}: ENTITIES was retired.\n"
        "  What this component creates is now stated ONCE PER SYSTEM, in a contract\n"
        "  sidecar beside the launch file that runs it:\n"
        "\n"
        "      <bringup>/launch/<stem>.contract.yaml   (beside <stem>.launch.xml)\n"
        "\n"
        "  nodes: names each node's `pub` / `sub` / `srv` / `cli` endpoints and its\n"
        "  `paths:` (a path whose trigger is `{ timer: { rate: NHz } }` IS a timer);\n"
        "  topics: / services: / actions: wire those endpoints to absolute names.\n"
        "  The resolver folds it into the SystemModel and `nano_ros_entry` passes\n"
        "  that model to `nros dev image entity-inventory`, so the pools size themselves.\n"
        "\n"
        "  A STANDALONE leaf has no bringup and no model. It states the same facts\n"
        "  on its own `system.toml` `[[component]] entities` rows.\n"
        "\n"
        "  Delete the ENTITIES argument. A system with no contract yet keeps its\n"
        "  configured NROS_EXECUTOR_MAX_CBS, exactly as before.")
endfunction()

# ---------------------------------------------------------------------------
# _nros_node_register_carrier_image(<target> <pkg_sym> <panic> <sources…>)
#
# issue 1742 — the ONE place a typed-entry carrier (NuttX, ThreadX, FreeRTOS,
# native) CREATES its image, and therefore the place that image's ending is
# decided. RFC-0077's amendment puts the panic policy on whoever links the final
# image; for a carrier that is this function, not the
# `nros_{platform,board}_link_app` seam it hands the target to next. Seams are
# policy-free plumbing: 14 of the 17 never applied it, so "the seam does it"
# was true for three of them and gated for one.
#
# `<panic>` is `nano_ros_node_register(PANIC platform|halt|own)`, the same
# vocabulary as `nano_ros_entry(PANIC …)`; empty means `platform`. It goes
# through `nros_apply_panic_policy`, so a lane that applies the ending itself
# (NuttX's committed `nros-nuttx-ffi` manifest, issue 0689) VERIFIES the
# request against what it built rather than being asked to build it.
# ---------------------------------------------------------------------------
function(_nros_node_register_carrier_image _target _pkg_sym _panic)
    # phase-518 — a generated carrier, never a stock executable the ament
    # surface's `add_executable` wrapper should route.
    set(_NROS_IN_IMAGE_ADD_EXECUTABLE TRUE)
    add_executable(${_target} ${ARGN})
    # phase-583 W1 -- the artifact is the program's name, `<exe>`; the target
    # carries the package prefix only to stay unique across packages.
    set_target_properties(${_target} PROPERTIES OUTPUT_NAME "${_NRC_NAME}")
    nros_apply_panic_policy("${_panic}"
        "nano_ros_node_register(${_target}) carrier [${NROS_PLATFORM}]")
    target_include_directories(${_target} PRIVATE
        "${CMAKE_CURRENT_SOURCE_DIR}/include"
        "${CMAKE_CURRENT_SOURCE_DIR}/src")
    # NROS_PKG_NAME reaches the class TU through nros_board_link_app's
    # COMPILE_DEFINITIONS → APP_COMPILE_DEFS forwarding (Phase 238).
    target_compile_definitions(${_target} PRIVATE NROS_PKG_NAME=${_pkg_sym})
    # issue 2817 -- an EXISTING_TARGET registration's carrier links the
    # library rather than recompiling its sources (the caller passes none), so
    # the entry TU sees every PUBLIC / INTERFACE usage requirement the library
    # has, as the Zephyr carrier's `app` does. On NuttX the board link finds the
    # library on LINK_LIBRARIES and recompiles its SOURCES for the target.
    if(_NRC_EXISTING_TARGET)
        target_link_libraries(${_target} PRIVATE ${_NRC_EXISTING_TARGET})
    endif()
    if(TARGET NanoRos::NanoRosCpp)
        target_link_libraries(${_target} PRIVATE NanoRos::NanoRosCpp)
    elseif(TARGET NanoRos::NanoRos)
        target_link_libraries(${_target} PRIVATE NanoRos::NanoRos)
    endif()
    get_directory_property(_nros_iface_libs NROS_GENERATED_INTERFACE_LIBS)
    if(_nros_iface_libs)
        list(REMOVE_DUPLICATES _nros_iface_libs)
        target_link_libraries(${_target} PRIVATE ${_nros_iface_libs})
    endif()
endfunction()

# `_nros_carrier_board_clock_refusal(<carrier-target>)`: refuse a native
# carrier image in a configure whose `[knobs.clock] source` names `board`.
#
# Issue 2841. The board's `nros_board_wall_clock_ns` belongs to the IMAGE, so
# a component's own carrier built against a `board`-selected runtime fails to
# link, naming a hook the reader never asked about. A workspace configure that
# exists for an image's configuration no longer builds those carriers
# (`NROS_CONFIGURE_BUILDS_IMAGES_ONLY`); this refusal stays for a configure
# that does, a standalone leaf whose own carrier is its program. The value is
# the one the image's cargo commands see (`nros_image_env_value`).
function(_nros_carrier_board_clock_refusal _target)
    if(NOT COMMAND nros_image_env_value)
        return()
    endif()
    nros_image_env_value(_src NROS_CLOCK_SOURCE)
    string(REPLACE "," ";" _srcs "${_src}")
    foreach(_s IN LISTS _srcs)
        string(STRIP "${_s}" _s)
        if(_s STREQUAL "board")
            message(FATAL_ERROR
                "nano-ros: `[knobs.clock] source = \"${_src}\"` names `board`, and "
                "`${_target}` is a component's own executable in this image's build. "
                "The board clock source is not supported yet for an image whose C or "
                "C++ components build their own executables: those executables cannot "
                "link the image's board clock hook (`nros_board_wall_clock_ns`). "
                "Use `board` in a Rust image, or one whose components build no "
                "executable of their own.")
        endif()
    endforeach()
endfunction()

# `_nros_carrier_claim(<var> <road> <carrier-target>)`: the ONE rule for a
# registration that would build a single-node carrier image (NuttX, ThreadX,
# FreeRTOS, native, Zephyr). `<var>` names the caller's "this registration
# builds the carrier" flag; it comes back TRUE only when it builds one.
#
# phase-583 W1 (RFC-0071 D20): one carrier per EXECUTABLE, so a package may
# register several components and each builds its own firmware, named for its
# EXECUTABLE. What is refused:
#   - the same EXECUTABLE registered twice in one package, when the
#     registration names a DEPLOY: two components cannot both be one program;
#   - on Zephyr, any second registration: a west build is ONE image, so a
#     second program has nowhere to go (issue 2746).
# A registration with no DEPLOY is a workspace member's component, which a
# generated entry composes from its library; a duplicate one is skipped, which
# loses nothing. A package's own program of the same name (`add_executable(
# <exe>)`) turns the carrier off, as a target of the package's name used to.
function(_nros_carrier_claim _var _road _target)
    if(NOT ${_var})
        return()
    endif()
    if(_road STREQUAL "zephyr")
        # #6000 -- an image of a several-program sysbuild build builds ONE
        # program; the package's others are other images' (not a second here).
        nros_zephyr_program_selected("${_NRC_NAME}" _nrc_selected)
        if(NOT _nrc_selected)
            set(${_var} FALSE PARENT_SCOPE)
            return()
        endif()
        get_property(_prev DIRECTORY PROPERTY _NROS_CARRIER_CLAIM)
        if(_prev AND NOT _NRC_DEPLOY)
            set(${_var} FALSE PARENT_SCOPE)
            return()
        endif()
        if(_prev)
            message(FATAL_ERROR
                "nano_ros_node_register: package `${PROJECT_NAME}` registers a second "
                "component for Zephyr (`${_NRC_NAME}`, class `${_NRC_CLASS}`) after ${_prev}. "
                "A Zephyr build makes ONE program per package, so the second would have "
                "no image to go in. Split the package: put each program in its own "
                "package, or compose the components in a bringup whose image uses a "
                "generated entry. `nros build` builds an owned entry's several "
                "programs as one sysbuild image each; a plain `west build` cannot.")
        endif()
        if(TARGET ${_target})
            set(${_var} FALSE PARENT_SCOPE)
            return()
        endif()
        set_property(DIRECTORY PROPERTY _NROS_CARRIER_CLAIM
            "`${_NRC_NAME}` (class `${_NRC_CLASS}`)")
        return()
    endif()
    if(TARGET ${_target})
        if(NOT _NRC_DEPLOY)
            set(${_var} FALSE PARENT_SCOPE)
            return()
        endif()
        get_property(_prev DIRECTORY PROPERTY _NROS_CARRIER_CLAIM_${_NRC_NAME})
        message(FATAL_ERROR
            "nano_ros_node_register: package `${PROJECT_NAME}` registers EXECUTABLE "
            "`${_NRC_NAME}` twice for its ${_road} image: class `${_NRC_CLASS}` after "
            "${_prev}. Each EXECUTABLE is one program. Give each component its own "
            "EXECUTABLE name.")
    endif()
    # Only THIS package's own program: target names are global, and another
    # package's `talker` says nothing about this one.
    if(TARGET ${_NRC_NAME})
        get_target_property(_own_dir ${_NRC_NAME} SOURCE_DIR)
        if(_own_dir STREQUAL CMAKE_CURRENT_SOURCE_DIR)
            set(${_var} FALSE PARENT_SCOPE)
            return()
        endif()
    endif()
    set_property(DIRECTORY PROPERTY _NROS_CARRIER_CLAIM_${_NRC_NAME}
        "class `${_NRC_CLASS}`")
endfunction()

# #6131 -- `RCLC_C_COMPONENT` (rclc/component.h) emits
# `__nros_c_component_<pkg>_create` / `_configure`, keyed on NROS_PKG_NAME,
# and the generated entry calls each C class through that pair. A package
# with two C component classes therefore defines the pair twice, once in each
# component's static library: the linker takes the first definition it meets
# and never reports the second, so the image runs the first class twice and
# never the other. Refused here, at configure, naming both classes.
#
# Keyed on the package symbol (the seam's own key) and compared by CLASS: the
# same class registered again (a second carrier for one node) is the same
# component and passes. A C++ component's seam is keyed on its class, so only
# C components are counted.
function(_nros_refuse_second_c_component name class)
    nros_package_symbol(_pkg_sym)
    get_property(_prev GLOBAL PROPERTY "_NROS_C_COMPONENT_OF_${_pkg_sym}")
    if(NOT _prev)
        set_property(GLOBAL PROPERTY "_NROS_C_COMPONENT_OF_${_pkg_sym}"
            "${class};${name}")
        return()
    endif()
    list(GET _prev 0 _prev_class)
    list(GET _prev 1 _prev_name)
    if(_prev_class STREQUAL class)
        return()
    endif()
    message(FATAL_ERROR
        "nano-ros: package `${PROJECT_NAME}` registers two C components, "
        "`${_prev_class}` (node `${_prev_name}`) and `${class}` (node `${name}`). "
        "A C component's entry points are named after its PACKAGE "
        "(__nros_c_component_${_pkg_sym}_create / _configure, from "
        "RCLC_C_COMPONENT), so both would define the same symbols and the image "
        "would run `${_prev_class}` twice and `${class}` never. "
        "Put each C component in its own package (its own package.xml and "
        "CMakeLists.txt); a C++ component is not affected, its entry points are "
        "named after its class.")
endfunction()

function(nano_ros_node_register)
    cmake_parse_arguments(_NRC "TYPED;FACTORY" "NAME;CLASS;LANGUAGE;HEADER;SHAPE;EXISTING_TARGET;PANIC;PACKAGE;PACKAGE_DIR" "SOURCES;DEPLOY;CALLBACK_GROUPS" ${ARGN})
    _nros_entities_retired("nano_ros_node_register(${_NRC_NAME})" ${ARGN})
    # issue 1795 — the RTOS carrier arms below dispatch on the FAMILY. The
    # recipes pass `threadx_riscv64` / `nuttx_armv7a` / `freertos_armcm3`, and
    # a raw `STREQUAL "threadx"` never fired on any lane-built leaf.
    nros_platform_family(_nrc_family "${NROS_PLATFORM}")
    # phase-583 W1 (RFC-0071 D20) -- one carrier per EXECUTABLE, as
    # `rclcpp_components_register_node` makes one executable per node. The
    # target is `<pkg>__<exe>` because CMake target names are global and two
    # packages may both register a `talker`; its OUTPUT_NAME is `<exe>`
    # (`_nros_node_register_carrier_image`), and its entry TU lives in
    # `nros-entry/<exe>/`.
    set(_nrc_target "${PROJECT_NAME}__${_NRC_NAME}")

    # Issue 1017 — the entry's session name is DERIVED here, once, from the
    # node's own name, and every entry shape below reads it.
    #
    # It used to be set separately in each of the FIVE shape branches, all
    # spelling the same assignment. Five copies of one fact is the shape that
    # produced issue 1003 one layer up: if a single branch drifted to a
    # literal, every image built through THAT shape would share a name — and
    # the templates, which only substitute `@NROS_ENTRY_NODE_NAME@`, would
    # still look correct. Hoisting removes the possibility rather than
    # checking for it.
    set(NROS_ENTRY_NODE_NAME "${_NRC_NAME}")
    # RFC-0057 (phase-305 W1.1) — EXISTING_TARGET mode: the component library
    # was created separately (`nano_ros_auto_add_library`); attach
    # registration (class define, metadata row, carrier glue) to it instead
    # of creating one. SOURCES is recovered from the target for the carrier
    # branches + metadata.
    if(_NRC_EXISTING_TARGET)
        if(NOT TARGET ${_NRC_EXISTING_TARGET})
            message(FATAL_ERROR
                "nano_ros_node_register: EXISTING_TARGET '${_NRC_EXISTING_TARGET}' is not a target")
        endif()
        if(NOT _NRC_SOURCES)
            get_target_property(_nrc_tgt_srcs ${_NRC_EXISTING_TARGET} SOURCES)
            if(_nrc_tgt_srcs)
                set(_NRC_SOURCES ${_nrc_tgt_srcs})
            endif()
        endif()
    endif()
    # Phase 248 C6b (#60 T5) — DEPLOY is OPTIONAL on a Node pkg. A reusable Node
    # pkg must NOT name a deploy target; the Entry pkg (`nano_ros_entry(... DEPLOY
    # …)`) + the bringup `system.toml` select RMW/platform/deploy. Embedded Node
    # pkgs that drive a single-node carrier (NuttX/ThreadX/Zephyr branches below)
    # still pass `DEPLOY <rtos>` — those branches gate on `<rtos> IN_LIST
    # _NRC_DEPLOY`, so absence is a no-op (the metadata `deploy` array is empty
    # and the Entry/system.toml is the selection point).
    nros_refuse_retired_deploy("nano_ros_node_register(${_NRC_NAME})" ${_NRC_DEPLOY})
    set(_nrc_required NAME CLASS SOURCES)
    if(_NRC_EXISTING_TARGET)
        set(_nrc_required NAME CLASS) # sources live on the existing target
    endif()
    foreach(_req ${_nrc_required})
        if(NOT _NRC_${_req})
            message(FATAL_ERROR
                "nano_ros_node_register: ${_req} required")
        endif()
    endforeach()
    # Phase 242.4 (RFC-0044) — component SHAPE: `rclcpp` (IS-A-node, ctor-wired,
    # construct-with-handle — the typed entry placement-news it with the executor
    # handle *after* init and checks `ok()`) or `configure` (RFC-0043, the
    # default/back-compat: default-construct + `configure(node)`). Recorded in the
    # metadata JSON (the CLI `emit_typed` reads it onto `PlanNode.shape`) AND
    # surfaced to the carrier template as `NROS_ENTRY_SHAPE_RCLCPP` (0|1).
    if(_NRC_SHAPE)
        string(TOLOWER "${_NRC_SHAPE}" _nrc_shape)
    else()
        set(_nrc_shape "configure")
    endif()
    if(NOT (_nrc_shape STREQUAL "rclcpp" OR _nrc_shape STREQUAL "configure"))
        message(FATAL_ERROR
            "nano_ros_node_register: SHAPE '${_NRC_SHAPE}' rejected — "
            "expected rclcpp or configure")
    endif()
    if(_nrc_shape STREQUAL "rclcpp")
        set(_nrc_shape_rclcpp 1)
    else()
        set(_nrc_shape_rclcpp 0)
    endif()
    if(_NRC_LANGUAGE)
        string(TOUPPER "${_NRC_LANGUAGE}" _nrc_lang)
    else()
        # Back-compat: old C examples omitted LANGUAGE.
        #
        # phase-469 S3 — the inference is ASKED, not spelled here. This was the
        # THIRD copy of extension→language in cmake and the one that disagreed:
        # it read "extension is not exactly `.c`" ⇒ CPP, while
        # `_nros_infer_lang()` and `nano_ros_entry()` read "no C++ extension"
        # ⇒ c. So a `Cargo.toml` or a `.h` in SOURCES was C++ here and C there,
        # and neither reader knew it was guessing. `nros dev codegen
        # source-language` REFUSES a spelling it does not know.
        #
        # THE DEFAULT IS STATED: an unresolved list — no sources, or only files
        # that carry no language — reads C, which is what this site produced for
        # an EMPTY list. The behaviour that changes is a headers-only SOURCES
        # list, which used to read CPP by falling through the "not `.c`" test;
        # no in-tree caller has one (measured across every `nano_ros_add_node` /
        # `nano_ros_entry` / `nano_ros_node_register` call: only `.c`, `.cpp`,
        # `Cargo.toml` beside an explicit `LANGUAGE RUST`, and variables).
        #
        # The internal vocabulary here is UPPERCASE — ~30 comparisons and the
        # `NROS_COMPONENT_LANG` property this file writes — so the query's
        # canonical lowercase answer is upper-cased right here, at the boundary,
        # rather than a second spelling travelling inward.
        nros_language_of_sources(_nrc_lang_lower
            CONTEXT "nano_ros_node_register(${_NRC_NAME})"
            SOURCES ${_NRC_SOURCES})
        if(_nrc_lang_lower)
            string(TOUPPER "${_nrc_lang_lower}" _nrc_lang)
        else()
            set(_nrc_lang C)
        endif()
        message(VERBOSE
            "nano-ros: nano_ros_node_register(${_NRC_NAME}): "
            "component language ${_nrc_lang}")
    endif()
    if(_nrc_lang STREQUAL "CXX")
        set(_nrc_lang CPP)
    endif()
    if(_nrc_lang STREQUAL "RUST" OR _nrc_lang STREQUAL "RS")
        set(_nrc_lang RUST)
    endif()
    if(NOT (_nrc_lang STREQUAL "C" OR _nrc_lang STREQUAL "CPP" OR _nrc_lang STREQUAL "RUST"))
        message(FATAL_ERROR
            "nano_ros_node_register: LANGUAGE '${_NRC_LANGUAGE}' rejected — "
            "expected C, CPP, or RUST")
    endif()
    string(TOLOWER "${_nrc_lang}" _nrc_lang_lc)
    # PACKAGE / PACKAGE_DIR — a Rust node registered by DERIVATION, from a
    # directory that is not this one (`nros_register_cargo_node`, below). The
    # package is then not `PROJECT_NAME` and its `Cargo.toml` is not beside the
    # calling list file. Rust only: a C/C++ component compiles sources and
    # include dirs relative to its own directory.
    set(_nrc_pkg_dir "${CMAKE_CURRENT_SOURCE_DIR}")
    if(_NRC_PACKAGE OR _NRC_PACKAGE_DIR)
        if(NOT _nrc_lang STREQUAL "RUST")
            message(FATAL_ERROR
                "nano_ros_node_register(${_NRC_NAME}): PACKAGE / PACKAGE_DIR "
                "register a Rust node from another directory and need LANGUAGE RUST")
        endif()
        if(_NRC_PACKAGE)
            # Function scope: shadows the caller's project for this call only.
            set(PROJECT_NAME "${_NRC_PACKAGE}")
        endif()
        if(_NRC_PACKAGE_DIR)
            get_filename_component(_nrc_pkg_dir "${_NRC_PACKAGE_DIR}" ABSOLUTE)
        endif()
    endif()
    # #6131 -- a C component's seam is keyed on the PACKAGE, so a package
    # holds one C component class at most.
    if(_nrc_lang STREQUAL "C")
        _nros_refuse_second_c_component("${_NRC_NAME}" "${_NRC_CLASS}")
    endif()
    # RFC-0057 D2 — the Phase 212.L.4 class-prefix rule is RETIRED: the pkg
    # is written explicitly into the metadata row below (`"pkg":
    # "${PROJECT_NAME}"`), so CLASS may carry any qualified C++ name
    # (verbatim upstream namespaces, e.g. `autoware::x::Node`). CLASS must
    # still be namespace-qualified — the entry codegen needs a real type name.
    # A FACTORY class is only ever named, never included, so it may sit at
    # global scope as an upstream PLUGIN may (GitHub #6930).
    string(FIND "${_NRC_CLASS}" "::" _idx)
    if(_idx EQUAL -1 AND NOT _NRC_FACTORY)
        message(FATAL_ERROR
            "nano_ros_node_register: CLASS '${_NRC_CLASS}' must be a "
            "namespace-qualified C++ name (`ns::Class`).")
    endif()

    # Phase 240.2b (RFC-0043) — the typed Entry emitter `#include`s the
    # component's class header to construct it. Accept an explicit HEADER or
    # derive it from CLASS by convention: `pkg::Sub::Class` → `pkg/Sub/Class.hpp`
    # (namespace `::` → `/`, `.hpp` suffix), which resolves against the component
    # lib's `include/` (added to its PUBLIC include dirs below). Recorded in the
    # metadata JSON so the codegen can populate `PlanNode.class_header`.
    #
    # GitHub #6930 -- FACTORY: the class is constructed through the factory its
    # own translation unit defines (`RCLCPP_COMPONENTS_REGISTER_NODE`), for a
    # registration that knows the class by name alone, as upstream's
    # `rclcpp_components_register_node` does. No header is derived or
    # included; the metadata row says `"construct": "factory"`.
    set(_nrc_construct_json "")
    if(_NRC_FACTORY)
        if(_NRC_HEADER)
            message(FATAL_ERROR
                "nano_ros_node_register(${_NRC_NAME}): FACTORY and HEADER are two ways "
                "to construct the class; name one.")
        endif()
        if(NOT _nrc_lang STREQUAL "CPP" OR NOT _nrc_shape STREQUAL "rclcpp")
            message(FATAL_ERROR
                "nano_ros_node_register(${_NRC_NAME}): FACTORY constructs a C++ "
                "`rclcpp`-shape component (LANGUAGE CPP, SHAPE rclcpp).")
        endif()
        set(_nrc_header "")
        set(_nrc_construct_json "\"construct\": \"factory\", ")
    elseif(_NRC_HEADER)
        set(_nrc_header "${_NRC_HEADER}")
    else()
        string(REPLACE "::" "/" _nrc_header "${_NRC_CLASS}")
        set(_nrc_header "${_nrc_header}.hpp")
    endif()

    # Issue 0088 (Zephyr path) — on Zephyr the per-build nros config headers are
    # BYPRODUCTS of an always-run `nros_{c,cpp}_cargo_build` target
    # (zephyr/cmake/nros_cargo_build.cmake), written into
    # the cargo target dir's `nros-{c,cpp}-generated`. The Zephyr component
    # lib is a plain `add_library` that inherits the generated + stub include dirs
    # (via `zephyr_include_directories`) but has no hard edge to the byproduct, so
    # its TUs can compile before the cargo build writes the real header and pick up
    # the in-tree stub (`#error "must be supplied per-build"`). `add_dependencies`
    # on the cargo target proved insufficient across the configure-order / typed-C
    # matrix; a file-level `OBJECT_DEPENDS` is a HARD Ninja edge — the TU won't
    # compile until the byproduct exists — independent of target name / order.
    # The C-variant header is a byproduct of EVERY nros Zephyr build (declared on
    # nros-c, or on nros-cpp when nros-c isn't built separately), so listing it is
    # always safe; depending on it also transitively orders after the same cargo
    # target that writes the C++ variant, covering C / typed-C / C++ consumers.
    # issue 0326 — NROS_PLATFORM is directory-scoped, so it is UNSET in an
    # add_subdirectory'd package and the bare STREQUAL silently took the
    # non-Zephyr path.
    _nros_is_zephyr(_nrc_is_zephyr)
    if(_nrc_is_zephyr AND _NRC_SOURCES)
        # phase-400 W5.a — ask where the headers ARE, do not restate where they
        # were. A file-level OBJECT_DEPENDS naming a path cargo no longer writes
        # is a ninja edge to a file that never appears.
        _nros_generated_header_dir(_nrc_gen_dir)
        nros_generated_header(_nrc_c_cfg "${_nrc_gen_dir}" c nros_config_generated.h)
        nros_generated_header(_nrc_c_api "${_nrc_gen_dir}" c nros_generated.h)
        set_source_files_properties(${_NRC_SOURCES} PROPERTIES OBJECT_DEPENDS
            "${_nrc_c_cfg};${_nrc_c_api}")
    endif()

    set(_lib "${PROJECT_NAME}_${_NRC_NAME}_component")
    if(_NRC_EXISTING_TARGET)
        # RFC-0057: the register decorations the fused path applies inside
        # the add_library block were already applied by
        # nano_ros_auto_add_library; here we add the per-register class
        # define and keep the conventional `<pkg>_<exec>_component` name
        # alive as an INTERFACE wrapper (the CLI-emitted entry sidecar
        # links that name).
        target_compile_definitions(${_NRC_EXISTING_TARGET} PRIVATE
            "NROS_NODE_CLASS_NAME=\"${_NRC_CLASS}\"")
        _nros_declare_callback_groups(${_NRC_EXISTING_TARGET} ${_NRC_CALLBACK_GROUPS})
        if(NOT _lib STREQUAL "${_NRC_EXISTING_TARGET}" AND NOT TARGET ${_lib})
            add_library(${_lib} INTERFACE)
            target_link_libraries(${_lib} INTERFACE ${_NRC_EXISTING_TARGET})
            # phase-305 W2 fix: consumers that reach a component by its
            # CONVENTIONAL name must still find the facts they read off it —
            # notably the NuttX kernel link (cmake/board/nano-ros-board-*-nuttx),
            # which recompiles each C component's SOURCES for the ARM target
            # tagged with its own `-DNROS_PKG_NAME` (phase-263 C2b) and pulls the
            # include dirs. An INTERFACE wrapper carries none of that by default:
            # the symbols `__nros_c_component_<pkg>_{create,configure}` then never
            # get built for the target arch and the kernel link fails undefined.
            # Mirror the properties from the real library (INTERFACE targets may
            # carry SOURCES since CMake 3.19; they are metadata, never compiled).
            get_target_property(_et_srcs ${_NRC_EXISTING_TARGET} SOURCES)
            if(_et_srcs)
                set_property(TARGET ${_lib} PROPERTY SOURCES ${_et_srcs})
            endif()
            get_target_property(_et_pkg_sym ${_NRC_EXISTING_TARGET} NROS_COMPONENT_PKG_SYM)
            if(_et_pkg_sym)
                set_property(TARGET ${_lib} PROPERTY NROS_COMPONENT_PKG_SYM "${_et_pkg_sym}")
            endif()
            get_target_property(_et_lang ${_NRC_EXISTING_TARGET} NROS_COMPONENT_LANG)
            if(_et_lang)
                # issue 1523 — through the shared write even though the value is
                # MIRRORED from a target that already passed it. That is the
                # point: this wrapper is exactly where a value from a producer
                # this file does not control lands, so it is where an off-vocabulary
                # spelling would enter without anyone looking.
                _nros_set_component_lang(${_lib} "${_et_lang}")
            endif()
            get_target_property(_et_incs ${_NRC_EXISTING_TARGET} INTERFACE_INCLUDE_DIRECTORIES)
            if(_et_incs)
                set_property(TARGET ${_lib} APPEND PROPERTY
                    INTERFACE_INCLUDE_DIRECTORIES ${_et_incs})
            endif()
            # Issue 0149 descent (NuttX): consumers read the component's
            # LINK_LIBRARIES to find its generated interface libs
            # (`<pkg>__nano_ros_{c,cpp}`) — their include dirs, codegen order
            # and (C lane) serdes SOURCES all flow from there. Those links live
            # on the REAL library, so re-expose them on the wrapper's own
            # LINK_LIBRARIES, otherwise the walk sees only the wrapper→lib edge
            # and the cross-compile dies on `std_msgs/std_msgs.h`.
            get_target_property(_et_links ${_NRC_EXISTING_TARGET} LINK_LIBRARIES)
            if(_et_links)
                foreach(_et_l IN LISTS _et_links)
                    if(_et_l MATCHES "__nano_ros_(c|cpp)$")
                        set_property(TARGET ${_lib} APPEND PROPERTY LINK_LIBRARIES ${_et_l})
                    endif()
                endforeach()
            endif()
        endif()
        set(_lib "${_NRC_EXISTING_TARGET}")
    endif()
    # issue 2817 -- what a carrier image below compiles besides its own entry
    # TU(s). A fused registration owns its SOURCES, so its carrier compiles
    # them. An EXISTING_TARGET registration does not: the library is already
    # built, with whatever include directories, definitions and links its
    # package states (before or after this call), so the carrier LINKS it
    # (`_nros_node_register_carrier_image`) and compiles nothing of it.
    # Compiling `${_NRC_SOURCES}` too would define every symbol twice, and
    # compile them blind to the library's usage requirements.
    if(_NRC_EXISTING_TARGET)
        set(_nrc_carrier_srcs "")
    else()
        set(_nrc_carrier_srcs ${_NRC_SOURCES})
    endif()
    if(NOT TARGET ${_lib})
        # Phase 212.M.5.a.1 — package symbol used by C/C++ macros and
        # mirrored by Rust `nros::node!()`.
        nros_package_symbol(_pkg_sym)

        if(_nrc_lang STREQUAL "RUST")
            # Phase 241 W11 (Option D) — a Rust Node pkg is NO LONGER imported as its own
            # Corrosion staticlib. A per-node `lib<pkg>.a` bundles its full `nros` closure
            # (incl. `nros-rmw-cffi`'s `#[no_mangle]` C ABI + REGISTRY); linked beside the
            # umbrella it collided (`multiple definition`) once single-runtime dropped
            # `--allow-multiple-definition`, and split the stateful REGISTRY (issue the W1
            # un-gate closed). Instead the workspace's per-configure runtime umbrella
            # (`nros_ws_runtime`, synthesised by `nano_ros_workspace`) bundles this node as
            # a cargo **rlib** path-dep — one Rust staticlib for the whole binary.
            #
            # `${_lib}` stays as an EMPTY INTERFACE target so the CLI-emitted entry
            # auto-link sidecar (`target_link_libraries(<entry> PRIVATE
            # <pkg>_<exec>_component)`, Phase 219.J) resolves to a harmless no-op — the
            # node's `__nros_component_<pkg>_register` symbol arrives via the runtime
            # umbrella, which the entry already links through `NanoRos::NanoRosCpp`.
            if(NOT EXISTS "${_nrc_pkg_dir}/Cargo.toml")
                message(FATAL_ERROR
                    "nano_ros_node_register(LANGUAGE RUST): expected Cargo.toml "
                    "in ${_nrc_pkg_dir}")
            endif()
            add_library(${_lib} INTERFACE)
        else()
            add_library(${_lib} STATIC ${_NRC_SOURCES})
            _nros_declare_callback_groups(${_lib} ${_NRC_CALLBACK_GROUPS})
            if(_nrc_lang STREQUAL "C")
                set_target_properties(${_lib} PROPERTIES LINKER_LANGUAGE C)
            endif()
            # Phase 215.J / 242 — on Zephyr the component lib is a plain
            # add_library(STATIC), so unlike the `find_package(Zephyr)`-owned
            # `app` target it does NOT inherit Zephyr's compile context (the
            # C++ standard from CONFIG_STD_CPP17, the zephyr + autogen include
            # dirs, the CONFIG_* defines). Without it, C++ sources that compiled
            # in a monolithic Zephyr app (e.g. ASI's vendored autoware libs)
            # fail (default `-std` + missing zephyr headers). `zephyr_interface`
            # is the INTERFACE target carrying exactly that build context; link
            # it so the component sources compile identically to `app`.
            if(TARGET zephyr_interface)
                target_link_libraries(${_lib} PRIVATE zephyr_interface)
            endif()
            # Phase 242 — the per-build `<rclcpp/detail/nros_cpp_config_generated.h>` /
            # `<rclc/detail/nros_config_generated.h>` (storage sizes, etc.) are emitted
            # as byproducts of the nros-cpp / nros-c cargo builds into
            # the cargo target dir's `nros-{cpp,c}-generated` (prepended
            # to the include path by zephyr/CMakeLists.txt). `app` already
            # depends on those targets, but this component lib is a SEPARATE
            # add_library; without the same dependency its TUs can compile
            # before the headers exist (clean-build race) and pick up the
            # in-tree stub header, which #errors. Order it after the generators.
            # (Target names are `cargo-build_nros_{cpp,c}` — the corrosion cargo
            # targets; the pre-257 names `nros_{cpp,c}_cargo_build` never matched.
            # Issue 0088: also depend on the `nros_{c,cpp}_config_header` mirror
            # targets — the cargo dep alone races the POST_BUILD-era copy.)
            _nros_node_register_config_header_deps(${_lib})
            # Phase 257 (W0-A) — a TYPED C component (`RCLC_C_COMPONENT`) calls the
            # `nros_cpp_*` seam (publisher/subscription/timer), which lives in the
            # C++ umbrella (nros-cpp), so it links NanoRosCpp like a C++ component —
            # NOT the C-only NanoRos. (A legacy declarative C node keeps NanoRos.)
            # The umbrella bundles nros-c's C ABI, so `nros_*` C calls still resolve,
            # and only ONE Rust staticlib is linked (no double `std`/REGISTRY).
            #
            # issue 0425 — the C-only branch is taken ONLY when no C++ umbrella
            # exists in this configure. A MIXED workspace (C node pkg + C++ node
            # pkg + C++ entry) otherwise links BOTH archives into one
            # executable: the C node drags `libnros_c.a`, the C++ side drags
            # `libnros_cpp.a`, and since Phase 241.D3-rev the latter BUNDLES
            # nros-c — ~96 duplicate `nros_log_*` / `nros_lifecycle_*`
            # definitions, which is the "NEVER both" rule stated in
            # NanoRosEntry.cmake being violated through a DEPENDENCY rather than
            # by the entry's own LANG.
            #
            # Preferring the C++ umbrella when it is present is exactly the
            # reasoning the TYPED branch above already relies on — it bundles
            # nros-c, so a C node's `nros_*` calls still resolve and the binary
            # links ONE Rust staticlib. A pure-C workspace instantiates no
            # `NanoRosCpp` target and so keeps `NanoRos`, unchanged.
            #
            # issue 1467 — PUBLIC, so the umbrella is a requirement propagated
            # to whatever binary links this component. The shared resolver
            # guards that propagation on the consumer, which is the half 0425
            # could not see from here.
            nros_link_runtime_umbrella(${_lib} PUBLIC)
            target_include_directories(${_lib} PUBLIC
                "${CMAKE_CURRENT_SOURCE_DIR}/include"
                "${CMAKE_CURRENT_SOURCE_DIR}/src")
            target_compile_definitions(${_lib} PRIVATE
                NROS_PKG_NAME=${_pkg_sym}
                "NROS_NODE_CLASS_NAME=\"${_NRC_CLASS}\"")
            # phase-263 C2b — record the pkg sym + language on the component lib so a
            # consumer that must RECOMPILE this node's sources with the right
            # `-DNROS_PKG_NAME` (the NuttX kernel link: cc-rs builds each component source
            # for the ARM target separately, since the host-built `.a` is the wrong arch)
            # can recover it without re-deriving from the target name. SOURCES + SOURCE_DIR
            # are standard properties the consumer also reads.
            #
            # issue 1523 — `_nrc_lang_lc`, NOT `_nrc_lang`. This file's internal
            # vocabulary is UPPERCASE (~30 comparisons); `NROS_COMPONENT_LANG` is
            # a vocabulary this file SHARES, and its canonical spelling is the
            # lowercase `Language::as_str` one — what `nros dev codegen
            # source-language` answers, what `nano_ros_add_node` forwards as
            # `LANGUAGE ${_lang}`, what `nano_ros_auto_add_library` writes, and
            # what the `"lang"` field of the metadata row below already carries.
            # Writing the uppercase form here put TWO spellings on one property
            # against three case-sensitive `STREQUAL` readers, so every
            # `nano_ros_auto_add_library` C component took the C++ branch at each
            # of them. Normalised HERE, at the boundary where the value leaves
            # the uppercase vocabulary — the mirror of the TOUPPER that admits
            # the query's answer into it (phase-469 S3) — and not with a TOUPPER
            # at each reader, which would leave two vocabularies in the tree.
            set_target_properties(${_lib} PROPERTIES
                NROS_COMPONENT_PKG_SYM "${_pkg_sym}")
            _nros_set_component_lang(${_lib} "${_nrc_lang_lc}")
        endif()

        # Phase 220.G.2 — auto-link every `<pkg>__nano_ros_{c,cpp}`
        # interface lib that `nros_generate_interfaces` registered in
        # this directory's scope. Without this, an example whose src
        # `#include "std_msgs.h"` (or `.hpp`) fails with
        # `No such file or directory` because the include dirs live on
        # the interface lib's INTERFACE_INCLUDE_DIRECTORIES. Pre-220.G
        # every example had to append a per-pkg manual
        # `target_link_libraries(<component> PUBLIC <pkg>__nano_ros_X)`
        # (the 220.G.1 boilerplate, now revertible).
        # DIRECTORY scope — see the property write in
        # NanoRosGenerateInterfaces.cmake.
        if(NOT _nrc_lang STREQUAL "RUST")
            # phase-263 C2c — on Zephyr the generated interface FFI is whole-archived into
            # `app` directly (the Zephyr generator), NOT exposed as a per-pkg
            # `<pkg>__nano_ros_cpp` linkable lib, so `NROS_GENERATED_INTERFACE_LIBS` may carry
            # a NON-target name → the component link tries `-l<name>` and fails ("cannot find
            # -lstd_msgs__nano_ros_cpp"). Skip the interface-lib link on Zephyr; the component
            # gets the generated msg headers via the `app` include mirror below.
            # issue 0326 — inverted guard: with NROS_PLATFORM unset this read TRUE
    # on Zephyr and linked non-target `-lstd_msgs__nano_ros_cpp` names.
    _nros_is_zephyr(_nrc_is_zephyr_link)
    if(NOT _nrc_is_zephyr_link)
                get_directory_property(_nros_iface_libs NROS_GENERATED_INTERFACE_LIBS)
                if(_nros_iface_libs)
                    list(REMOVE_DUPLICATES _nros_iface_libs)
                    target_link_libraries(${_lib} PUBLIC ${_nros_iface_libs})
                endif()
            endif()
            # Phase 244.C2 — on Zephyr the generated message include dirs
            # (std_msgs.hpp, example_interfaces, …) are added by the Zephyr
            # `nros_generate_interfaces` directly to `app` PRIVATE
            # (zephyr/cmake/nros_generate_interfaces.cmake:290), NOT via the
            # NROS_GENERATED_INTERFACE_LIBS interface-lib path that native/nuttx
            # use. This component lib is a SEPARATE add_library (not `app`), so it
            # never sees those headers and a TYPED component that #includes a
            # generated msg header fails (`std_msgs.hpp: No such file`). Mirror
            # `app`'s full include set onto it — it compiles the same TUs `app`
            # would. Genexpr → captured at generate time, so it picks up includes
            # `find_package(<msg pkg>)` adds to `app` after this point too.
            # issue 0326 — the helper already requires TARGET app.
    _nros_is_zephyr(_nrc_is_zephyr_mirror)
    if(_nrc_is_zephyr_mirror)
                target_include_directories(${_lib} PRIVATE
                    $<TARGET_PROPERTY:app,INCLUDE_DIRECTORIES>)
                # phase-263 C2c — HARD file edge for the per-build sizes headers. A C++
                # component pulls the full nros-cpp surface (action/client/service →
                # `<nros/nros_{,cpp_}config_generated.h>`); on a PRISTINE multi-node build a
                # SEPARATE component lib can compile before the Zephyr cargo build emits those
                # headers, falling through the include path to the in-tree stub (`#error`).
                # `_nros_node_register_config_header_deps` (above) orders the target but ninja
                # can still start the object compile early (issue 0090); a file-level
                # OBJECT_DEPENDS forces each TU to wait for the generated headers. (A C node /
                # the single-node carrier compiles into `app`, which already depends on the
                # cargo build, so neither hits this.)
                _nros_generated_header_dir(_nrc_gen_dir)
                nros_generated_header(_nrc_cpp_cfg "${_nrc_gen_dir}" cpp nros_cpp_config_generated.h)
                nros_generated_header(_nrc_c_cfg "${_nrc_gen_dir}" c nros_config_generated.h)
                set_source_files_properties(${_NRC_SOURCES} PROPERTIES OBJECT_DEPENDS
                    "${_nrc_cpp_cfg};${_nrc_c_cfg}")
            endif()
        endif()
    endif()

    # Phase 238 — NuttX bootable-ELF carrier. The Component lib above is
    # build-coverage only; the rtos_e2e harness + `build_nuttx_cpp_*`
    # resolvers need a bootable kernel ELF named for the registration's
    # EXECUTABLE (phase-583 W1).
    # When this Node pkg deploys to nuttx AND the NuttX platform/board
    # overlay is active (`nros_platform_link_app` defined), synthesise a
    # single-node entry TU + a carrier `add_executable(<pkg>__<exe> …)`
    # and delegate to `nros_platform_link_app` (→ `nros_board_link_app` →
    # `nros_nuttx_build_example`), which drives the cargo `nros-nuttx-ffi`
    # kernel link and copies the ELF to `<build>/<exe>`.
    #
    # Scope: pub/sub (talker/listener), C AND C++ (238.C). The generated
    # entry is ALWAYS C++ (it drives the header-only C++ EntryNodeRuntime);
    # a C example's declarative node (`Talker.c`) is added as an extra source
    # and compiled as C by the mixed-language cargo build
    # (nros-board-common::nuttx_ffi_build), so its C-linkage
    # `__nros_component_<pkg>_register` symbol matches the entry's
    # `extern "C"` decl. Services / actions register but do not execute
    # (interpreter limit; deferred — see phase-238).
    # issue 2744 -- one carrier image per package: a second registration
    # that would build this carrier is refused, never dropped.
    set(_nrc_carrier FALSE)
    if((_nrc_lang STREQUAL "CPP" OR _nrc_lang STREQUAL "C")
       AND "nuttx" IN_LIST _NRC_DEPLOY
       AND _nrc_family STREQUAL "nuttx"
       AND COMMAND nros_platform_link_app)
        set(_nrc_carrier TRUE)
    endif()
    _nros_carrier_claim(_nrc_carrier "nuttx" "${_nrc_target}")
    if(_nrc_carrier)
        nros_package_symbol(_pkg_sym)
        set(NROS_ENTRY_PKG_SYM "${_pkg_sym}")
        # Baked connect locator. QEMU slirp routes the guest to the host
        # zenoh router at `10.0.2.2:<port>`. Override per-build with
        # `-DNROS_ENTRY_LOCATOR=tcp/10.0.2.2:<port>` (issue 1795; `NROS_NUTTX_LOCATOR` is the old fallback) (the rtos_e2e harness
        # passes the per-cell `zenohd_port_for` port); the default 7447
        # serves manual `zenohd` runs. Mirrors the Rust `*_entry`
        # `[…entry] locator = …` bake.
        #
        # issue 0946 — the default lives in NanoRosEntryLocator.cmake now, with
        # the entry lane's, so the two cannot drift apart unnoticed. They still
        # DIFFER where they always did; the `node-register` rung preserves this
        # lane's answer exactly. `NROS_ENTRY_LOCATOR` here is the
        # `@NROS_ENTRY_LOCATOR@` template substitution the carrier TU reads, not
        # a second producer.
        _nros_resolve_entry_locator(node-register
            "${_nrc_family}" "${NROS_BOARD}" NROS_ENTRY_LOCATOR)
        set(_entry_dir "${CMAKE_CURRENT_BINARY_DIR}/nros-entry/${_NRC_NAME}")
        set(_entry_src "${_entry_dir}/main.cpp")
        # Phase 240.3 (RFC-0043) — TYPED routes the carrier to the real
        # executor via the component object (`NuttxBoard::run_components`
        # constructs `CLASS` + calls `configure(node)`), instead of the legacy
        # register-symbol → `EntryNodeRuntime` interpreter. Substitution vars
        # `NROS_ENTRY_CLASS` / `NROS_ENTRY_CLASS_HEADER` / `NROS_ENTRY_NODE_NAME`
        # feed the typed template. C++ only (the C path is 240.4).
        if(_NRC_TYPED)
            set(NROS_ENTRY_SHAPE_RCLCPP "${_nrc_shape_rclcpp}")
            _nros_rtos_entry_family(nuttx)
            if(_nrc_lang STREQUAL "CPP")
                set(NROS_ENTRY_CLASS "${_NRC_CLASS}")
                set(NROS_ENTRY_CLASS_HEADER "${_nrc_header}")
                set(NROS_ENTRY_CLASS_FACTORY "${_NRC_FACTORY}")
                _nros_node_register_entry_tu(nuttx cpp "${_entry_src}")
            elseif(_nrc_lang STREQUAL "C")
                # Phase 240.4 — C typed component. The entry TU is C++ but
                # constructs the C component via its `__nros_c_component_<pkg>_*`
                # factory/configure seam (RCLC_C_COMPONENT). `NROS_ENTRY_PKG_SYM`
                # is already set above to the sanitized pkg.
                _nros_node_register_entry_tu(nuttx c "${_entry_src}")
            else()
                message(FATAL_ERROR
                    "nano_ros_node_register(TYPED): NuttX carrier supports "
                    "LANGUAGE C or CPP (got '${_nrc_lang}').")
            endif()
        else()
            # Phase 257 (Stage-3) — the non-TYPED NuttX carrier drove the retired
            # `EntryNodeRuntime` interpreter (`NuttxBoard::run`); it is gone. Every
            # NuttX Node pkg is now TYPED (`RCLC_C_COMPONENT` / `configure`).
            # History: phase-257.
            message(FATAL_ERROR
                "nano_ros_node_register: the non-typed NuttX carrier is retired. "
                "Pass `TYPED` (LANGUAGE C or CPP) for the real-executor "
                "carrier.")
        endif()

        # Carrier executable `<pkg>__<exe>`, whose ELF lands at `<build>/<exe>`
        # (phase-583 W1). SOURCES = entry (main.cpp, picked
        # up as MAIN_SOURCE by nros_board_link_app's `/main\.cpp$` match) +
        # the Component class source(s) (compiled as APP_EXTRA_SOURCES) of a
        # fused registration; an EXISTING_TARGET library's reach the cargo
        # build through LINK_LIBRARIES instead (issue 2817).
        _nros_node_register_carrier_image(${_nrc_target} "${_pkg_sym}" "${_NRC_PANIC}" "${_entry_src}" ${_nrc_carrier_srcs})
        _nros_node_register_bake_locator(${_nrc_target})
        # Issue 0088 — the carrier executable compiles ${_NRC_SOURCES} (C/C++ TUs
        # that include <rclc/detail/nros_config_generated.h>); order them after the header
        # mirror targets so they never pick up the in-tree stub.
        _nros_node_register_config_header_deps(${_nrc_target})
        nros_platform_link_app(${_nrc_target})
    endif()

    # Phase 246 (RFC-0043) — ThreadX typed-entry carrier. Mirrors the NuttX
    # branch above (bare-metal riscv64 + threadx-linux host sim both set
    # `NROS_PLATFORM threadx`): synthesise a single-node C++ entry TU that
    # routes the component to the real executor via `ThreadxBoard::run_components`
    # (construct `CLASS` + `configure(node)`), then delegate to
    # `nros_platform_link_app` for the kernel/netstack/startup link. The board's
    # `startup.c` dispatches to the entry's `app_main` inside the app thread, so
    # the typed entry's `NROS_APP_MAIN_REGISTER_VOID()` symbol is the boot target.
    #
    # TYPED-only: the legacy declarative-register + `NanoRosThreadxSystemCodegen`
    # NULL-context stub is retired on ThreadX (phase-246). Both C and C++.
    # issue 2744 -- one carrier image per package: a second registration
    # that would build this carrier is refused, never dropped.
    set(_nrc_carrier FALSE)
    if((_nrc_lang STREQUAL "CPP" OR _nrc_lang STREQUAL "C")
       AND _nrc_family STREQUAL "threadx"
       AND COMMAND nros_platform_link_app
       AND _NRC_DEPLOY)
        set(_nrc_carrier TRUE)
    endif()
    _nros_carrier_claim(_nrc_carrier "threadx" "${_nrc_target}")
    if(_nrc_carrier)
        if(NOT _NRC_TYPED)
            # History: RFC-0043.
            message(FATAL_ERROR
                "nano_ros_node_register: the ThreadX carrier requires TYPED — "
                "pass `TYPED` (LANGUAGE C or CPP) for the real-callback component path. The legacy "
                "declarative-register / NULL-context baker entry is retired on "
                "ThreadX.")
        endif()
        nros_package_symbol(_pkg_sym)
        set(NROS_ENTRY_PKG_SYM "${_pkg_sym}")
        # Baked connect locator. QEMU slirp routes the guest to the host zenoh
        # router at `10.0.2.2:<port>`. Override with `-DNROS_ENTRY_LOCATOR=…` (issue 1795; `-DNROS_THREADX_LOCATOR` is the old fallback name);
        # the default 7553 matches the rv-virt-threadx fixture port.
        # CycloneDDS ignores the locator (no router); domain id is compile-time.
        #
        # issue 0946 — resolved through the ONE producer. Note this lane's
        # threadx default (7553, slirp host) is NOT the entry lane's
        # (127.0.0.1:7447 on threadx-linux); both are preserved deliberately.
        _nros_resolve_entry_locator(node-register
            "${_nrc_family}" "${NROS_BOARD}" NROS_ENTRY_LOCATOR)
        set(NROS_ENTRY_SHAPE_RCLCPP "${_nrc_shape_rclcpp}")
        _nros_rtos_entry_family(threadx)
        set(_entry_dir "${CMAKE_CURRENT_BINARY_DIR}/nros-entry/${_NRC_NAME}")
        set(_entry_src "${_entry_dir}/main.cpp")
        if(_nrc_lang STREQUAL "CPP")
            set(NROS_ENTRY_CLASS "${_NRC_CLASS}")
            set(NROS_ENTRY_CLASS_HEADER "${_nrc_header}")
            set(NROS_ENTRY_CLASS_FACTORY "${_NRC_FACTORY}")
            _nros_node_register_entry_tu(threadx cpp "${_entry_src}")
        else() # C
            _nros_node_register_entry_tu(threadx c "${_entry_src}")
        endif()

        _nros_node_register_carrier_image(${_nrc_target} "${_pkg_sym}" "${_NRC_PANIC}" "${_entry_src}" ${_nrc_carrier_srcs})
        _nros_node_register_bake_locator(${_nrc_target})
        # Issue 0088 — the carrier executable compiles ${_NRC_SOURCES} (C/C++ TUs
        # that include <rclc/detail/nros_config_generated.h>); order them after the header
        # mirror targets so they never pick up the in-tree stub.
        _nros_node_register_config_header_deps(${_nrc_target})
        # Issue 0090 — `add_dependencies` (above) orders the TARGET but does not stop
        # a TU compiling before the per-build header is mirrored on the threadx link
        # path, so it reads the in-tree stub (`*_OPAQUE_U64S undeclared`) — exactly
        # the 0088 zephyr failure on yet another provisioning path. Add a HARD
        # file-level OBJECT_DEPENDS on the Corrosion mirror header (abs path exported
        # as a global by nros-{c,cpp}/CMakeLists), so the TU won't compile until it
        # exists. C carrier reads the C header; C++ reads both — list whichever the
        # build provides (harmless extra edge).
        if(_NRC_SOURCES)
            # issue 0740 — local stamp, not the cross-directory mirror path.
            nros_config_header_object_depends(${_nrc_target} ${_NRC_SOURCES})
        endif()
        nros_platform_link_app(${_nrc_target})
    endif()

    # Phase 240.6 (RFC-0043) — FreeRTOS typed-entry carrier. Mirrors the NuttX /
    # ThreadX branches above (NROS_PLATFORM freertos, QEMU MPS2-AN385 + lwIP):
    # synthesise a single-node C++ entry TU that routes the component to the real
    # executor via `FreertosBoard::run_components` (construct `CLASS` +
    # `configure(node)`), then delegate to `nros_platform_link_app` for the
    # kernel/lwIP/netif/startup link. The board's `startup.c` `_start` spawns the
    # app task + starts the scheduler; that task's `app_task_entry` brings up the
    # network + poll/zenoh tasks, then dispatches to the entry's `app_main`, so the
    # typed entry's `NROS_APP_MAIN_REGISTER_VOID()` symbol is the boot target —
    # same shape as the NuttX carrier (network is up by the time `app_main` runs).
    #
    # Unlike the Rust FreeRTOS path (which links the board crate's build.rs-emitted
    # NROS_APP_CONFIG), the cmake C/C++ carrier does not pull the Rust board crate,
    # so it generates the NROS_APP_CONFIG TU that startup.c reads (network +
    # scheduling) from `templates/freertos_app_config.c.in`.
    #
    # TYPED-only: the legacy declarative-register / NULL-context baker entry is
    # retired on FreeRTOS (phase-240.6). Both C and C++.
    # issue 2744 -- one carrier image per package: a second registration
    # that would build this carrier is refused, never dropped.
    set(_nrc_carrier FALSE)
    if((_nrc_lang STREQUAL "CPP" OR _nrc_lang STREQUAL "C")
       AND _nrc_family STREQUAL "freertos"
       AND COMMAND nros_platform_link_app
       AND _NRC_DEPLOY)
        set(_nrc_carrier TRUE)
    endif()
    _nros_carrier_claim(_nrc_carrier "freertos" "${_nrc_target}")
    if(_nrc_carrier)
        if(NOT _NRC_TYPED)
            # History: RFC-0043.
            message(FATAL_ERROR
                "nano_ros_node_register: the FreeRTOS carrier requires TYPED — "
                "pass `TYPED` (LANGUAGE C or CPP) for the real-callback component path. The legacy "
                "declarative-register / NULL-context baker entry is retired on "
                "FreeRTOS.")
        endif()
        nros_package_symbol(_pkg_sym)
        set(NROS_ENTRY_PKG_SYM "${_pkg_sym}")
        # Baked connect locator. QEMU slirp routes the guest to the host zenoh
        # router at `10.0.2.2:<port>`. Override with `-DNROS_ENTRY_LOCATOR=…` (issue 1795; `-DNROS_FREERTOS_LOCATOR` is the old fallback name);
        # the default 7447 matches the mps2-an385-freertos example deploy + the
        # rtos_e2e harness's manual `zenohd` default.
        #
        # issue 0946 — resolved through the ONE producer. This is the rung that
        # DISAGREES most visibly with the entry lane: 10.0.2.2 (slirp host) here
        # against 192.0.3.1 (static-lwIP gateway) there — until phase-484 W4b-2
        # put both FreeRTOS QEMU boards on QEMU's own network (RFC-0103 D10),
        # so a named board now resolves 10.0.2.2 on both lanes. Both justifications are
        # on the record and they name different networks, so the disagreement is
        # carried forward rather than resolved by reading — deciding it needs a
        # QEMU run per lane.
        _nros_resolve_entry_locator(node-register
            "${_nrc_family}" "${NROS_BOARD}" NROS_ENTRY_LOCATOR)
        set(NROS_ENTRY_SHAPE_RCLCPP "${_nrc_shape_rclcpp}")
        _nros_rtos_entry_family(freertos)
        set(_entry_dir "${CMAKE_CURRENT_BINARY_DIR}/nros-entry/${_NRC_NAME}")
        set(_entry_src "${_entry_dir}/main.cpp")
        if(_nrc_lang STREQUAL "CPP")
            set(NROS_ENTRY_CLASS "${_NRC_CLASS}")
            set(NROS_ENTRY_CLASS_HEADER "${_nrc_header}")
            set(NROS_ENTRY_CLASS_FACTORY "${_NRC_FACTORY}")
            _nros_node_register_entry_tu(freertos cpp "${_entry_src}")
        else() # C
            _nros_node_register_entry_tu(freertos c "${_entry_src}")
        endif()

        # NROS_APP_CONFIG definition TU (network + scheduling) for startup.c.
        # `.transport.locator` is cosmetic on the typed path; bake the entry locator
        # for consistency and a domain id of 0 (the deploy DOMAIN_ID default —
        # the typed path's runtime domain is the compile-time NROS_ENTRY_DOMAIN_ID).
        set(NROS_ENTRY_APP_DOMAIN_ID 0)
        # phase-484 W4b / phase-497 W2 — the board's `[board.net]` with the
        # image's own network over it (a test pair's members state distinct
        # `host`s — identical IP+MAC seeds give identical zenoh ZIDs).
        _nros_freertos_entry_network(NROS_ENTRY_NETWORK_C "")
        _nros_freertos_entry_app_stack(NROS_ENTRY_APP_STACK_BYTES)
        set(_appcfg_src "${_entry_dir}/nros_app_config_def.c")
        configure_file(
            "${_NROS_NODE_REGISTER_DIR}/templates/freertos_app_config.c.in"
            "${_appcfg_src}" @ONLY)

        _nros_node_register_carrier_image(${_nrc_target} "${_pkg_sym}" "${_NRC_PANIC}" "${_entry_src}" "${_appcfg_src}" ${_nrc_carrier_srcs})
        # issue 2400 W2 -- CHECK the stack just baked against the measured floor.
        # phase-583 W4 -- keyed by the PACKAGE (`<pkg>@<board>`, as before the
        # carrier became one per executable), or `<pkg>/<exe>@<board>` once the
        # package checks several programs.
        nros_stack_floor_freertos_check(${_nrc_target} "${NROS_ENTRY_APP_STACK_BYTES}" ""
            ENTRY "${PROJECT_NAME}" PROGRAM "${_NRC_NAME}")
        _nros_node_register_bake_locator(${_nrc_target})
        # Issue 0088 — the carrier executable compiles ${_NRC_SOURCES} (C/C++ TUs
        # that include <rclc/detail/nros_config_generated.h>); order them after the header
        # mirror targets so they never pick up the in-tree stub.
        _nros_node_register_config_header_deps(${_nrc_target})
        # Issue 0090 — `add_dependencies` (above) orders the TARGET but does not stop
        # a TU compiling before the per-build header is mirrored on the freertos link
        # path, so it reads the in-tree stub (`*_OPAQUE_U64S undeclared`) — exactly the
        # 0088/0090 race the zephyr + threadx carriers already guard. Add a HARD
        # file-level OBJECT_DEPENDS on the Corrosion mirror header(s) so each TU waits
        # for the generated header to exist. Apply to the WHOLE carrier source set: the
        # generated C++ entry (`${_entry_src}`) drives the full nros-cpp surface and the
        # C node source(s) (`${_NRC_SOURCES}`) include <rclc/detail/nros_config_generated.h>.
        # The source-file property is directory-scoped, so listing `${_NRC_SOURCES}`
        # ALSO covers the SEPARATE build-coverage component lib (`${_lib}`) that
        # compiles the same file. C carrier reads the C header; C++ reads both — list
        # whichever the build provides (harmless extra edge).
        # issue 0740 — local stamp, not the cross-directory mirror path.
        nros_config_header_object_depends(${_nrc_target}
            "${_entry_src}" "${_appcfg_src}" ${_NRC_SOURCES})
        nros_platform_link_app(${_nrc_target})
    endif()

    # Phase 244.C4 (RFC-0043) — native (host) typed-entry carrier. Mirrors
    # the FreeRTOS self-executable branch above (add_executable + the generated
    # entry + the component sources + nros_platform_link_app), but the host board
    # resolves locator/domain from $NROS_LOCATOR / $ROS_DOMAIN_ID at runtime
    # (`LinuxBoard::run_components` -> `nros::init()`), so there is no baked
    # locator and no FreeRTOS app-config TU.
    #
    # TYPED gates the branch (not a FATAL): native supports BOTH the typed carrier
    # AND the imperative hand-written `main` via `nano_ros_entry`. A non-TYPED
    # posix node pkg (declarative / Component-only, e.g. a workspace node compiled
    # only into its component lib above) must fall through here — FATALing would
    # break every non-TYPED posix `nano_ros_node_register` (the 244.C4-collision
    # the phase-247 template sweep hit).
    # issue 2744 -- one carrier image per package: a second registration
    # that would build this carrier is refused, never dropped.
    set(_nrc_carrier FALSE)
    if((_nrc_lang STREQUAL "CPP" OR _nrc_lang STREQUAL "C")
       AND NROS_PLATFORM STREQUAL "posix"
       AND _NRC_TYPED
       AND COMMAND nros_platform_link_app)
        set(_nrc_carrier TRUE)
    endif()
    # Issue 2841 -- a configure that exists for its images' own configuration
    # (`-cfg<hash>`) builds those images only. A component's own executable is
    # not one of them, and an image-only link requirement (the board clock
    # hook) would break it; the configure with the default runtime builds it.
    if(_nrc_carrier AND NROS_CONFIGURE_BUILDS_IMAGES_ONLY)
        set(_nrc_carrier FALSE)
    endif()
    _nros_carrier_claim(_nrc_carrier "native" "${_nrc_target}")
    if(_nrc_carrier)
        _nros_carrier_board_clock_refusal("${_nrc_target}")
        nros_package_symbol(_pkg_sym)
        set(NROS_ENTRY_PKG_SYM "${_pkg_sym}")
        set(NROS_ENTRY_SHAPE_RCLCPP "${_nrc_shape_rclcpp}")
        set(_entry_dir "${CMAKE_CURRENT_BINARY_DIR}/nros-entry/${_NRC_NAME}")
        set(_entry_src "${_entry_dir}/main.cpp")
        # phase-432 W2.6 — the 244.C4 workspace-subdir bug that made this branch
        # reach for `CMAKE_CURRENT_FUNCTION_LIST_DIR` (an empty
        # `_NROS_NODE_REGISTER_DIR` resolving a bogus `/templates/...` root
        # path) cannot recur: the emitter is a BINARY resolved by
        # `nros_resolve_cli`, not a path relative to this module.
        if(_nrc_lang STREQUAL "CPP")
            set(NROS_ENTRY_CLASS "${_NRC_CLASS}")
            set(NROS_ENTRY_CLASS_HEADER "${_nrc_header}")
            set(NROS_ENTRY_CLASS_FACTORY "${_NRC_FACTORY}")
            _nros_node_register_entry_tu("${NROS_HOST_DEPLOY}" cpp "${_entry_src}")
        else() # C
            _nros_node_register_entry_tu("${NROS_HOST_DEPLOY}" c "${_entry_src}")
        endif()

        _nros_node_register_carrier_image(${_nrc_target} "${_pkg_sym}" "${_NRC_PANIC}" "${_entry_src}" ${_nrc_carrier_srcs})
        # Issue 0088 — the carrier executable compiles ${_NRC_SOURCES} (C/C++ TUs
        # that include <rclc/detail/nros_config_generated.h>); order them after the header
        # mirror targets so they never pick up the in-tree stub.
        _nros_node_register_config_header_deps(${_nrc_target})
        nros_platform_link_app(${_nrc_target})
    endif()

    # Phase 240.8 (RFC-0043) — Zephyr typed-entry carrier. Unlike NuttX (a
    # standalone bootable ELF via add_executable + nros_platform_link_app), a
    # Zephyr app IS the find_package(Zephyr)-owned monolithic `app` target. The
    # carrier APPENDS the generated typed entry TU to `app` and links the
    # component lib (`${_lib}`, built above) into it — no second executable, no
    # per-node component lib the build has to expose separately. The component
    # lib's PUBLIC include dirs (the class header + generated interface libs)
    # propagate to `app`, so the entry TU's `#include "<class_header>"` resolves.
    #
    # Each Node pkg is its own `project(<pkg>)` subdirectory (e.g. ASI
    # `add_subdirectory(controller_pkg)` with `project(controller_pkg)`); the
    # Zephyr `app` target is global, so `target_sources(app …)` from that subdir
    # composes into the outer app. SINGLE-NODE per app: one Node pkg deploys to
    # zephyr per `app` (it owns the one `int main`). Multi-node Zephyr uses the
    # `nros dev codegen entry --typed` multi-node emitter (one entry constructs all
    # nodes) — out of scope here.
    # issue 0326 — the fused Zephyr carrier guard; the helper subsumes both the
    # platform test and the `TARGET app` requirement.
    _nros_is_zephyr(_nrc_is_zephyr_carrier)
    # issue 2744 -- one carrier image per package: a second registration
    # that would build this carrier is refused, never dropped.
    set(_nrc_carrier FALSE)
    if((_nrc_lang STREQUAL "CPP" OR _nrc_lang STREQUAL "C")
       AND "zephyr" IN_LIST _NRC_DEPLOY
       AND _nrc_is_zephyr_carrier)
        set(_nrc_carrier TRUE)
    endif()
    _nros_carrier_claim(_nrc_carrier "zephyr" "${PROJECT_NAME}_nros_zephyr_entry")
    if(_nrc_carrier)
        if(NOT _NRC_TYPED)
            # History: RFC-0043.
            message(FATAL_ERROR
                "nano_ros_node_register: the Zephyr carrier requires TYPED — "
                "pass `TYPED` (LANGUAGE C or CPP) for the real-callback component path. The legacy "
                "declarative-register entry is not generated on Zephyr.")
        endif()
        set(_zephyr_entry_src "${CMAKE_CURRENT_BINARY_DIR}/nros-entry/zephyr_entry_main.cpp")
        # phase-432 W2.6 — hoisted out of the C arm, where it alone used to
        # live, to match the other four carrier branches. The sanitized pkg
        # name is the infix of the C component's
        # `__nros_c_component_<pkg>_{create,configure}` seam and is what the
        # C source was compiled with (`-DNROS_PKG_NAME=`); a C++ node carries
        # it harmlessly, and setting it in one place beats a fifth spelling.
        nros_package_symbol(_pkg_sym)
        set(NROS_ENTRY_PKG_SYM "${_pkg_sym}")
        if(_nrc_lang STREQUAL "CPP")
            set(NROS_ENTRY_CLASS "${_NRC_CLASS}")
            set(NROS_ENTRY_CLASS_HEADER "${_nrc_header}")
            set(NROS_ENTRY_CLASS_FACTORY "${_NRC_FACTORY}")
            set(NROS_ENTRY_SHAPE_RCLCPP "${_nrc_shape_rclcpp}")
            _nros_node_register_entry_tu(zephyr cpp "${_zephyr_entry_src}")
        else()
            # Phase 244.C2 — Zephyr C typed carrier (mirrors the NuttX C path).
            # The entry TU is C++ but constructs the C component via its
            # `__nros_c_component_<pkg>_*` factory/configure seam
            # (RCLC_C_COMPONENT).
            _nros_node_register_entry_tu(zephyr c "${_zephyr_entry_src}")
        endif()
        # Idempotency marker — guard one entry TU per Node pkg (re-runnable
        # configure). PROJECT_NAME is the Node pkg (its own project()), so the
        # marker is per-pkg, not per-app.
        add_custom_target(${PROJECT_NAME}_nros_zephyr_entry)
        # Issue 2746 -- one program per Zephyr image.
        _nros_zephyr_claim_app_program("${_NRC_NAME}"
            "nano_ros_node_register(${_NRC_NAME}) in package `${PROJECT_NAME}`")
        target_sources(app PRIVATE "${_zephyr_entry_src}")
        # issue 0638 — the entry TU needs the FILE-level edge too, and the
        # block above says why while exempting this very case: "a C node / the
        # single-node carrier compiles into `app`, which already depends on the
        # cargo build, so neither hits this". But three lines earlier the same
        # comment records that a target edge "orders the target [while] ninja
        # can still start the object compile early (issue 0090)" — which is
        # exactly what `app` gives this source. The exemption assumes a target
        # dependency does something it explicitly does not do.
        #
        # Measured: in one `just zephyr build-fixtures`, `build-c-talker-
        # cyclonedds` compiled this TU after the cargo build and linked, while
        # `build-c-listener-cyclonedds` compiled it before and fell through the
        # include path to the in-tree stub — `#error
        # "nros_cpp_config_generated.h must be supplied per-build"`. Same
        # platform, same language, same RMW, same configure run: the only
        # difference was scheduling, which is the signature of a race rather
        # than a missing feature.
        #
        # APPEND for the reason the sibling site gives: the Zephyr
        # interface-codegen module stamps OBJECT_DEPENDS on sources too, and a
        # plain set CLOBBERS whichever side ran first.
        _nros_generated_header_dir(_nrc_gen_dir)
        nros_generated_header(_nrc_cpp_cfg "${_nrc_gen_dir}" cpp nros_cpp_config_generated.h)
        nros_generated_header(_nrc_c_cfg "${_nrc_gen_dir}" c nros_config_generated.h)
        set_property(SOURCE "${_zephyr_entry_src}" APPEND PROPERTY OBJECT_DEPENDS
            "${_nrc_cpp_cfg}" "${_nrc_c_cfg}")
        target_link_libraries(app PRIVATE ${_lib})
    endif()

    _nros_json_strlist(_sources_json ${_NRC_SOURCES})
    _nros_json_strlist(_deploy_json  ${_NRC_DEPLOY})
    _nros_json_strlist(_cbgs_json    ${_NRC_CALLBACK_GROUPS})

    # phase-454 W9 removed the `_entities_field` that used to be interpolated
    # into the JSON below; there is no metadata `"entities"` key any more.
    # Registered in `scripts/check/check-knob-single-reader.py`: no cmake file
    # may write one again.
    #
    # The three-valued rule it existed for — "did not say" vs "creates none" vs
    # the specs — is not gone, it MOVED: a component the model describes is
    # stated, a component the model does not describe is "did not say" and still
    # makes the image refuse rather than derive a total that is short.
    #
    # The refusal for a stale caller is `_nros_entities_retired`, raised at the
    # top of this function so it fires before any target is created.

    get_property(_acc GLOBAL PROPERTY NROS_COMPONENTS_JSON)
    if(_acc)
        set(_sep ",")
    else()
        set(_sep "")
    endif()
    set(_entry
"${_sep}\n    {\"name\": \"${_NRC_NAME}\", \"pkg\": \"${PROJECT_NAME}\", \"class\": \"${_NRC_CLASS}\", \
${_nrc_construct_json}\"class_header\": \"${_nrc_header}\", \"shape\": \"${_nrc_shape}\", \
\"sources\": [${_sources_json}], \"deploy\": [${_deploy_json}], \
\"pkg_dir\": \"${_nrc_pkg_dir}\", \"lang\": \"${_nrc_lang_lc}\", \
\"callback_groups\": [${_cbgs_json}]}")
    set_property(GLOBAL APPEND_STRING PROPERTY NROS_COMPONENTS_JSON "${_entry}")
    _nros_metadata_emit()

    # issue 1033 — arm the deferred composer. The metadata is written above; on
    # a standalone image nothing else ever composes it into knobs, so this is
    # where that gets scheduled. Idempotent (guarded on a GLOBAL property) and
    # a no-op when an entry composes first.
    #
    # The CLI travels by GLOBAL property because the deferred call takes no
    # arguments. OPTIONAL: a tree without the CLI resolvable still registers
    # fine, it simply derives nothing — which is the behaviour it had before
    # this existed, not a new failure.
    get_property(_nros_inv_cli GLOBAL PROPERTY NROS_ENTITY_INVENTORY_CLI)
    if(NOT _nros_inv_cli)
        nros_resolve_cli(_nros_inv_cli OPTIONAL
            CONTEXT "entity inventory (standalone image)")
        if(_nros_inv_cli)
            set_property(GLOBAL PROPERTY NROS_ENTITY_INVENTORY_CLI
                "${_nros_inv_cli}")
        endif()
    endif()
    _nros_node_register_schedule_inventory()

    # phase-403 step 2 / issue 1084 -- carry the declared QoS depth to the
    # COMPILER. Two halves, and the SPLIT is what makes a model-driven producer
    # possible at all: the include PATH is claimed here, in the scope that owns
    # the target; the TABLE is rendered after `nano_ros_entry()` has resolved
    # the model that states the depths. See `_nros_declared_qos_arm`.
    _nros_declared_qos_arm("${_NRC_NAME}" "${_lib}" "${_nrc_lang}")
endfunction()

# =============================================================================
# nros_register_cargo_node(<pkg> <dir> <name> <class>)
# =============================================================================
#
# Register the Rust node package at <dir> (a cargo crate with no
# CMakeLists.txt of its own) as component <name> of class <class>. The CLI
# derives these four words from the bringup's `[[component]]` row and writes
# this call (the generated Zephyr application) or a `CARGO_NODES` tuple of
# `nano_ros_workspace()` (the generated workspace root), so a Rust package
# builds unchanged in a pure-Rust image and in a mixed one. A package that
# ships its own CMakeLists.txt registers itself and is never derived. A
# relative <dir> resolves against the caller's source directory.
function(nros_register_cargo_node _pkg _dir _name _class)
    if(NOT IS_ABSOLUTE "${_dir}")
        set(_dir "${CMAKE_CURRENT_SOURCE_DIR}/${_dir}")
    endif()
    get_filename_component(_dir "${_dir}" ABSOLUTE)
    nano_ros_node_register(
        NAME        ${_name}
        CLASS       ${_class}
        LANGUAGE    RUST
        PACKAGE     ${_pkg}
        PACKAGE_DIR "${_dir}"
        SOURCES     "${_dir}/Cargo.toml")
endfunction()

# =============================================================================
# _nros_declared_qos_arm(<component> <target> <lang>)   -- issue 1084
# =============================================================================
#
# The DECLARED QoS history depth of this component's subscriptions, on its own
# include path, so `NROS_SUBSCRIBE` can static_assert the QoS at each call site
# against what the system said beside it.
#
# -----------------------------------------------------------------------------
# Why this is TWO functions and not one
# -----------------------------------------------------------------------------
#
# phase-403 step 2 did the whole thing here, in one `execute_process`, because
# its producer was the `ENTITIES` argument of this very call. phase-412 retired
# `ENTITIES` and the depth moved into the contract sidecar, which means the
# depths now live in a SystemModel that only `nano_ros_entry()` resolves -- and
# the entry runs AFTER every register call. Issue 1084 is that gap.
#
# The gap closes once the two halves are separated, because they need different
# moments and only one of them needs the model:
#
#   * the include PATH is a pure function of `(PROJECT_NAME, component)`. It is
#     claimed HERE, eagerly, in the directory scope that created `${_target}` --
#     `target_include_directories()` on a target from another directory is not
#     something this module relies on anywhere else, and this is not the place
#     to start.
#   * the TABLE is rendered by a `cmake_language(DEFER DIRECTORY
#     ${CMAKE_SOURCE_DIR})` call, which runs at the end of the TOP-LEVEL
#     directory -- after every `add_subdirectory()`, and therefore after the
#     entry. That is the same mechanism `_nros_node_register_schedule_inventory`
#     already uses for the image-wide knobs (issue 1033).
#
# So the ORDERING objection this file used to record is answered without a
# second configure pass: the directory exists and is on the include path before
# generate, the header lands in it later in the SAME configure, and no compile
# happens until configure is over. Nothing here needs a re-configure (issue
# 0991's fixed point is deleted) -- a generated header is an ordinary compile input that ninja tracks through
# the depfile, so an edited table reaches the next COMPILE without a re-configure
# (issue 1119: reconfigure passes are not free, and this one buys nothing).
#
# The KEYS objection is answered by `--component`: the table is rendered per
# component from a narrowed inventory, so two components that subscribe to one
# topic at different depths get two different tables.
#
# -----------------------------------------------------------------------------
# ABSENT IS THE NORMAL CASE
# -----------------------------------------------------------------------------
#
# No contract, no CLI, a RUST or INTERFACE target, a component whose endpoints
# state no depth: no header is written, `rclcpp/detail/declared_qos.hpp` finds none, the
# table is empty and every call site compiles exactly as it did before. A
# missing table means "nobody declared", never "declared zero" -- which is why
# every one of those paths is silent rather than a warning.
function(_nros_declared_qos_arm _component _target _lang)
    # A Rust component has no C++ call site to check, and a target that is not
    # a real library has no include path to put a header on.
    if(_lang STREQUAL "RUST")
        return()
    endif()
    if(NOT TARGET ${_target})
        return()
    endif()
    get_target_property(_nrq_type ${_target} TYPE)
    if(_nrq_type STREQUAL "INTERFACE_LIBRARY")
        return()
    endif()

    # One dir per component, and the `rclc/detail/` and `rclcpp/detail/` levels
    # are what make the include spellings `<rclc/detail/nros_declared_qos_generated.h>`
    # and `<rclcpp/detail/nros_declared_params_generated.h>` -- the same shape
    # the per-build sizes headers use, so nothing here needs a new convention.
    set(_nrq_dir "${CMAKE_CURRENT_BINARY_DIR}/nros-declared-qos/${_component}")
    file(MAKE_DIRECTORY "${_nrq_dir}/rclc/detail" "${_nrq_dir}/rclcpp/detail")

    # PRIVATE: this table describes THIS component's call sites. A consumer that
    # links the component must not inherit it, or its own NROS_SUBSCRIBE calls
    # would be checked against somebody else's declaration.
    target_include_directories(${_target} PRIVATE "${_nrq_dir}")
    # The single-node carriers (FreeRTOS / native TYPED, further up) compile the
    # SAME `${_NRC_SOURCES}` into an executable of their own. Without this they
    # would compile those TUs with every declared-depth assertion disabled while
    # the coverage library next to them checks them -- one component, two answers.
    if(TARGET ${PROJECT_NAME} AND NOT "${_target}" STREQUAL "${PROJECT_NAME}")
        get_target_property(_nrq_carrier_type ${PROJECT_NAME} TYPE)
        if(NOT _nrq_carrier_type STREQUAL "INTERFACE_LIBRARY")
            target_include_directories(${PROJECT_NAME} PRIVATE "${_nrq_dir}")
        endif()
    endif()

    # The work list travels by GLOBAL property and the deferred call takes NO
    # ARGUMENTS, which is not a style choice: `cmake_language(DEFER ... CALL fn
    # "${x}")` stores the argument UNEXPANDED and expands it when the call runs,
    # in the deferred directory's scope -- where a function-local `${x}` is
    # gone, so the callee silently receives an empty string. Measured on cmake
    # 3.22. Same shape `_nros_node_register_schedule_inventory` uses, and for
    # the same reason.
    set_property(GLOBAL APPEND PROPERTY NROS_DECLARED_QOS_PENDING
        "${PROJECT_NAME}|${_component}|${_nrq_dir}")
    get_property(_nrq_scheduled GLOBAL PROPERTY NROS_DECLARED_QOS_SCHEDULED)
    if(NOT _nrq_scheduled)
        set_property(GLOBAL PROPERTY NROS_DECLARED_QOS_SCHEDULED TRUE)
        cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}"
            CALL _nros_emit_declared_qos_headers)
    endif()
endfunction()

# _nros_emit_declared_qos_headers()  -- the deferred render, once per configure.
#
# Runs at the end of the TOP-LEVEL directory, which is after every
# `add_subdirectory()` and therefore after `nano_ros_entry()` has recorded its
# model. Walks the components that armed themselves above.
function(_nros_emit_declared_qos_headers)
    get_property(_nrq_pending GLOBAL PROPERTY NROS_DECLARED_QOS_PENDING)
    foreach(_nrq_row IN LISTS _nrq_pending)
        string(REPLACE "|" ";" _nrq_fields "${_nrq_row}")
        list(LENGTH _nrq_fields _nrq_n)
        if(NOT _nrq_n EQUAL 3)
            continue()
        endif()
        list(GET _nrq_fields 0 _nrq_pkg)
        list(GET _nrq_fields 1 _nrq_comp)
        list(GET _nrq_fields 2 _nrq_out_dir)
        _nros_emit_declared_qos_header("${_nrq_pkg}" "${_nrq_comp}" "${_nrq_out_dir}")
    endforeach()
endfunction()

# _nros_declared_qos_record_model(<resolved system_model.yaml>)  -- issue 1084
#
# The entry's resolved SystemModel, remembered for the deferred renderer above.
# A register call does not know which bringup its component belongs to, and the
# entry that does runs later; this is the one wire between them.
#
# A LIST rather than a single value, because a configure may hold several
# entries. Which one describes a given component is not decidable here, and it
# does not need to be: the component is compiled once for all of them, so the
# renderer hands EVERY distinct model to the CLI, which renders their union and
# refuses on a conflict (issue 1564) -- see `_nros_emit_declared_qos_header`.
function(_nros_declared_qos_record_model _model)
    if(NOT _model OR NOT EXISTS "${_model}")
        return()
    endif()
    file(REAL_PATH "${_model}" _nrq_model_real)
    get_property(_nrq_models GLOBAL PROPERTY NROS_DECLARED_QOS_MODELS)
    if("${_nrq_model_real}" IN_LIST _nrq_models)
        return()
    endif()
    set_property(GLOBAL APPEND PROPERTY NROS_DECLARED_QOS_MODELS
        "${_nrq_model_real}")
endfunction()

# _nros_emit_declared_qos_header(<pkg> <component> <dir>)
#
# Render one component's declared QoS depths into `<dir>/nros/`. Deferred to the
# end of the top-level directory by `_nros_declared_qos_arm`, so by the time it
# runs `nano_ros_entry()` has resolved the model and recorded it above.
#
# The CLI owns the grammar and the rendering -- `--component` narrows the
# inventory to this one row, `--model` supplies the depths. Nothing is parsed in
# cmake, and no depth is defaulted anywhere.
function(_nros_emit_declared_qos_header _pkg _component _dir)
    get_property(_nrq_models GLOBAL PROPERTY NROS_DECLARED_QOS_MODELS)
    list(LENGTH _nrq_models _nrq_model_count)
    if(_nrq_model_count EQUAL 0)
        # No contract in this image. The depths have no other producer since
        # phase-412, so there is nothing to render and nothing to say: an image
        # that has not opted in is not an image in error.
        return()
    endif()
    # Several entries resolve several models, and the component is compiled ONCE
    # for every image that launches it -- so every model goes to the CLI, which
    # renders the UNION and refuses (naming both) where two of them state
    # different values for one endpoint (issue 1564). This used to ABSTAIN for
    # any count above one, and on the native road that is every workspace
    # configure: `examples/workspaces/cpp` resolves seven models, so all six of
    # its components compiled with every declared-QoS check OFF and no C++
    # image in the tree could adopt the check at all.
    set(_nrq_model_args "")
    foreach(_nrq_model IN LISTS _nrq_models)
        list(APPEND _nrq_model_args --model "${_nrq_model}")
    endforeach()

    nros_resolve_cli(_nrq_cli OPTIONAL CONTEXT "declared QoS depths (issue 1084)")
    if(NOT _nrq_cli OR NOT EXISTS "${_nrq_cli}")
        # Same rule the knob lane holds: no CLI is a refusal, never a guess.
        return()
    endif()
    # ONE spelling of the metadata path, shared with the knob lane that also
    # reads it. A second one here is how a producer and a consumer of the same
    # file quietly stop meeting.
    nros_entity_inventory_metadata_file(_nrq_metadata)
    if(NOT EXISTS "${_nrq_metadata}")
        return()
    endif()

    set(_nrq_hdr "${_dir}/rclc/detail/nros_declared_qos_generated.h")
    file(MAKE_DIRECTORY "${_dir}/rclc/detail" "${_dir}/rclcpp/detail")
    execute_process(
        COMMAND "${_nrq_cli}" dev image entity-inventory
                --metadata "${_nrq_metadata}"
                ${_nrq_model_args}
                --component "${_pkg}::${_component}"
                --output-header "${_nrq_hdr}"
                # phase-446 W6 -- each node's DECLARED parameters, from the
                # same model, into the same PRIVATE dir; `Node::
                # declare_parameter` checks against it at boot.
                --output-params-header "${_dir}/rclcpp/detail/nros_declared_params_generated.h"
        OUTPUT_VARIABLE _nrq_out
        ERROR_VARIABLE _nrq_err
        RESULT_VARIABLE _nrq_rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _nrq_rc EQUAL 0)
        # A broken declaration is fatal and names the component, exactly as the
        # image-wide lane makes it fatal. The difference from "no CLI" above is
        # the difference between "you have not declared" and "what you declared
        # is wrong", and they license different actions.
        nros_cli_failure(_nrq_why "${_nrq_rc}" "${_nrq_err}")
        message(FATAL_ERROR
            "nros: could not render the declared QoS depths of "
            "${_pkg}::${_component}, ${_nrq_why}\n"
            "  Usually the contract sidecar beside the launch file is wrong -- a "
            "`qos: { depth: 0 }`, or a subscriber endpoint no topic wires up.\n"
            "  FATAL and not skipped on purpose: a component whose table is missing "
            "compiles with every declared-depth check disabled, which looks exactly "
            "like a component whose depths all agree.")
    endif()
    # A conflict between two models is NOT fatal -- each contract is fine on
    # its own, and the image that is never built together with the other would
    # not be in error -- but it turns this component's checks off, so it is said
    # out loud, exactly as the abstention it replaces was. The CLI prints one
    # `nros: declared QoS:` line for it; the header carries the full reason.
    if(_nrq_err MATCHES "nros: declared QoS:")
        string(STRIP "${_nrq_err}" _nrq_err)
        message(STATUS "${_nrq_err}")
    endif()
endfunction()

# (The 212.N.6 `nano_ros_application` and 213.B.1 `nano_ros_component_register`
# deprecation shims were retired in 287-W8 -- both caller sweeps completed long
# ago; zero callers remained.)

# (`nano_ros_deploy` was retired post-287 -- nothing consumed its
# deploy_targets JSON: the CLI's MetadataDoc reads only `components`, and the
# per-package deploy/rmw tuple lives in package.xml `<export><nano_ros …/>`
# since 287-W4. `nros_system_generate`'s self-pkg detection now keys on the
# package.xml tuple instead of the retired cmake call.)

# Phase 212.N.6 — pull in `nano_ros_entry`. The Entry module
# back-includes this file (guarded) for the shared helpers
# (`_nros_metadata_emit`, `_nros_json_strlist`) + GLOBAL property
# definitions; doing the include LAST ensures those helpers are
# already defined by the time NanoRosEntry's body runs, and that the
# deprecation shim above can resolve `nano_ros_entry` at call time.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosEntry.cmake")

# `_nros_config_header_stamp` and the consumer edge it serves live in
# NanoRosConfigHeaderMirror.cmake (issue 1783), beside the mirror they track.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosConfigHeaderMirror.cmake")
