# NanoRosCodegenCore.cmake — shared helpers for the two nros_generate_interfaces()
# implementations (canonical cmake/NanoRosGenerateInterfaces.cmake +
# zephyr/cmake/nros_generate_interfaces.cmake). Phase 246.
#
# These two generators target genuinely different deployment models (library
# target vs Zephyr `app`, build-time vs configure-time codegen), so they remain
# separate entry points — but the CONTEXT-FREE pieces below were copy-pasted and
# drifted into shipped bugs three times (issues 0052, 0056, Phase 214.B.1). They
# live here now, in one place. Include this from both generators.
#
# Scope note: a `function()`'s `PARENT_SCOPE` reaches only its immediate caller
# (the generator), not the generator's caller (the user). So the helpers that
# must publish a variable to the USER's scope RETURN their result via an out-var
# (landing in the generator's scope); the generator then does the final
# one-line `set(<pkg>_GENERATED_RS_FILES ... PARENT_SCOPE)`. Helpers only read
# enclosing-scope vars (which cascade up) and write the global CACHE (which does
# not).

include_guard(GLOBAL)

# phase-403 W8 (issue 0940) -- the READER for the bound inventory W6 exports.
# Included here rather than in each generator so both lanes register their
# fragments through one function and `nros_find_interfaces()` below can compose
# them without knowing which generator produced them.
# Issue 1304 — `nros_rust_tool`, the one spelling of which cargo/rustc an
# emitted command runs. FILE scope, like its neighbours.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRustTool.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosKnobEnv.cmake")  # issue 2869
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosMessageBounds.cmake")

# phase-403 step 1 -- and its second input. `nros_find_interfaces()` below hands
# the entity inventory's fragment to the bound reader so the payload classes
# derive over the types this image RECEIVES, so it needs that module's path
# helpers (`nros_entity_inventory_knobs_file`, `..._seed_knobs_file`) here. The
# include is a no-op when `nano_ros_entry()` has already pulled it in.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosEntityInventory.cmake")
# phase-439 W2 (RFC-0094 D1) -- `nros_resolved_seed_entity_inventory`, the
# configure-side reader for `nros build`'s resolve phase. Beside its sibling for
# the same reason: this file is reachable from inside a function frame, so both
# must be included at FILE scope.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosResolved.cmake")
# `nros_resolve_cli` -- its own file since phase-481 W1, so the Zephyr module's
# `module_ext_root` hook can reach the CLI before `project()` without loading
# the whole codegen core.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCli.cmake")

# Issue 0991, phase-530 W4 -- both fragments above are written LATER in a
# configure than they are read. Their readers read `nros configure`'s seed and
# the producers are held to it (RFC-0120 D5, NanoRosPromise.cmake). At FILE
# scope, not inside the function that uses it: `include()` in a function
# frame drops the included file's normal variables when the frame pops, and this
# module's `CMAKE_CURRENT_LIST_DIR` is only correct here.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosPromise.cmake")

# _nros_collect_rs_closure(<out_var> DEPS <pkgs...> OWN <rs-files...>)
#
# Compute the de-duplicated transitive closure of generated FFI `.rs` files:
# each dependency's `<dep>_GENERATED_RS_FILES` (or the `_NROS_PKG_<dep>_*` CACHE
# stash, for multi-level scope chains where PARENT_SCOPE didn't reach) PLUS the
# package's own files. De-dup is REQUIRED: a diamond dependency would otherwise
# carry the same leaf file twice → both the lib.rs `include!()` of it twice
# (Rust E0428, issue 0052) and a doubled closure export. Returns the list in
# <out_var> (in the CALLER's scope).
#
# phase-306 W1 (issue 0253): codegen splits each stem into `<stem>_types.rs`
# (crate-mangled structs + plain field serializers — safe to duplicate across
# per-package crates) and `<stem>_exports.rs` (the `#[no_mangle]` C-ABI
# wrappers). Dependencies contribute their TYPES files ONLY — their exports
# live in their OWN crate/archive — so every package builds its own FFI crate
# and any combination of interface archives links without duplicate
# `nros_cpp_*` definitions. OWN files keep both halves.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRosEdition.cmake")
# Issue 2278 — the bundled-interfaces opt-in and refusal every generator applies.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosBundledInterfaces.cmake")

# _nros_rs_type_key(<file> <out_var>) -- issue 1469.
#
# The IDENTITY of a generated FFI `.rs` file: `<package>/<kind>/<stem>.rs`, the
# tail of `<output-dir>/<package>/<msg|srv|action>/<file>.rs`. It is what the
# file DEFINES, which is what rustc refuses a second copy of; the absolute path
# is only where one copy happens to sit. A package's umbrella `<pkg>/mod.rs` has
# no `<kind>` level and keys as `<umbrella>/<pkg>/mod.rs` -- still one key per
# package, which is all this is asked for.
function(_nros_rs_type_key _file _out_var)
    get_filename_component(_name "${_file}" NAME)
    get_filename_component(_dir1 "${_file}" DIRECTORY)
    get_filename_component(_kind "${_dir1}" NAME)
    get_filename_component(_dir2 "${_dir1}" DIRECTORY)
    get_filename_component(_pkg "${_dir2}" NAME)
    set(${_out_var} "${_pkg}/${_kind}/${_name}" PARENT_SCOPE)
endfunction()

# _nros_dedup_rs_by_type(<out_var> <files...>) -- issue 1469.
#
# Keep ONE file per `_nros_rs_type_key`, preferring the LAST occurrence.
#
# WHY A SECOND DE-DUP, when the caller already runs `list(REMOVE_DUPLICATES)`.
# That one de-dups by PATH, and the same message type can be generated at TWO
# paths: the generation site of a shared type is whichever consuming package
# reaches it first, and `_NROS_PKG_<pkg>_GENERATED_RS_FILES` is a `CACHE
# INTERNAL` entry, so it PERSISTS ACROSS CONFIGURES. A build directory that is
# re-configured with a different set of packages (the metadata probe's
# drop-and-retry loop, and a sync where a component's marker cleared) therefore
# mixes one dep's closure from this pass with another dep's from the last, each
# naming a different site for the same transitive type. Two different paths, no
# path duplicate, and `include!()` is textual -- so rustc gets two definitions
# of every item in the file and refuses with E0428 (issue 1469: eight of them on
# the Autoware Safety Island, from `builtin_interfaces/msg/{Time,Duration}`).
#
# LAST wins because the caller appends OWN after every dep contribution, so a
# package's own freshly-emitted file always beats a dep's stale copy of it. That
# is the one ordering under which the kept path is always a file THIS configure
# emits a rule for.
function(_nros_dedup_rs_by_type _out_var)
    set(_files ${ARGN})
    if(NOT _files)
        set(${_out_var} "" PARENT_SCOPE)
        return()
    endif()
    list(REVERSE _files)
    set(_keys "")
    set(_kept "")
    foreach(_f ${_files})
        _nros_rs_type_key("${_f}" _key)
        if("${_key}" IN_LIST _keys)
            continue()
        endif()
        list(APPEND _keys "${_key}")
        list(APPEND _kept "${_f}")
    endforeach()
    list(REVERSE _kept)
    set(${_out_var} "${_kept}" PARENT_SCOPE)
endfunction()

function(_nros_collect_rs_closure _out_var)
    cmake_parse_arguments(_C "" "" "DEPS;OWN" ${ARGN})
    set(_all "")
    foreach(_dep ${_C_DEPS})
        set(_dep_files "")
        if(DEFINED ${_dep}_GENERATED_RS_FILES)
            set(_dep_files "${${_dep}_GENERATED_RS_FILES}")
        elseif(DEFINED CACHE{_NROS_PKG_${_dep}_GENERATED_RS_FILES})
            set(_dep_files "$CACHE{_NROS_PKG_${_dep}_GENERATED_RS_FILES}")
        endif()
        # Types-only dep contribution (see above). The dep's exported closure
        # carries its own exports (plus transitively-filtered dep types);
        # strip every `_exports.rs` here so only the owning package's crate
        # ever includes them.
        list(FILTER _dep_files EXCLUDE REGEX "_exports\\.rs$")
        list(APPEND _all ${_dep_files})
    endforeach()
    list(APPEND _all ${_C_OWN})
    if(_all)
        list(REMOVE_DUPLICATES _all)
    endif()
    # ... and then by TYPE, which is what `include!()` actually collides on
    # (issue 1469). The path de-dup above cannot see two generation sites for
    # one type; this can.
    _nros_dedup_rs_by_type(_all ${_all})
    set(${_out_var} "${_all}" PARENT_SCOPE)
endfunction()

# _nros_export_rs_closure(<target> <rs-closure-list>)
#
# Stash the (already de-duplicated) closure in the INTERNAL CACHE under
# `_NROS_PKG_<target>_GENERATED_RS_FILES` so deps generated in a sibling call
# tree can read it when PARENT_SCOPE re-export doesn't reach them (Phase
# 210.E.3). The CACHE write is global, so it is scope-safe to do here; the
# matching `set(<target>_GENERATED_RS_FILES ... PARENT_SCOPE)` must stay in the
# generator body (see the scope note above).
function(_nros_export_rs_closure _target _closure)
    set(_NROS_PKG_${_target}_GENERATED_RS_FILES "${_closure}"
        CACHE INTERNAL "nros cached GENERATED_RS_FILES closure for ${_target}" FORCE)
endfunction()

# _nros_write_ffi_lib_rs(CRATE_SRC <dir> TEMPLATE <ffi_lib_rs.in> RS_FILES <list>
#                        PATH_MODE relative|absolute)
#
# Assemble the FFI crate's `src/lib.rs` from the shared `ffi_lib_rs.in` template:
# one `include!()` per unique generated FFI `.rs` file (skipping `mod.rs`), so all
# cross-package types share one flat module scope. PATH_MODE selects how the
# include path is spelled:
#   relative — emit `file(RELATIVE_PATH …)` from <CRATE_SRC>; portable across
#              clean clones / differing CI paths (Phase 214.B.1). Canonical path.
#   absolute — emit the path verbatim. The Zephyr path uses this (its crate dir
#              and outputs share a binary tree that always co-resolve).
# The template's `@NROS_CPP_FFI_INCLUDES@` placeholder is filled and the result
# written to <CRATE_SRC>/lib.rs. Pure file output — function-scope safe.
function(_nros_write_ffi_lib_rs)
    cmake_parse_arguments(_L "" "CRATE_SRC;TEMPLATE;PATH_MODE" "RS_FILES" ${ARGN})
    if(NOT _L_PATH_MODE STREQUAL "relative" AND NOT _L_PATH_MODE STREQUAL "absolute")
        message(FATAL_ERROR "_nros_write_ffi_lib_rs: PATH_MODE must be relative|absolute, got '${_L_PATH_MODE}'")
    endif()
    set(NROS_CPP_FFI_INCLUDES "")
    foreach(_rs_file ${_L_RS_FILES})
        get_filename_component(_rs_name "${_rs_file}" NAME)
        if(_rs_name STREQUAL "mod.rs")
            continue()
        endif()
        if(_L_PATH_MODE STREQUAL "relative")
            file(RELATIVE_PATH _rs_path "${_L_CRATE_SRC}" "${_rs_file}")
        else()
            set(_rs_path "${_rs_file}")
        endif()
        string(APPEND NROS_CPP_FFI_INCLUDES "include!(\"${_rs_path}\");\n")
    endforeach()
    configure_file("${_L_TEMPLATE}" "${_L_CRATE_SRC}/lib.rs" @ONLY)
endfunction()

# nros_codegen_tool_reconfigure(<tool>) -- issue 1018; defined in NanoRosCli.cmake
# (moved there by phase-481 W1 with `nros_resolve_cli`, for the Zephyr module's
# pre-`project()` hook), and reached through the include at the top of this file.

# ---------------------------------------------------------------------------
# The EMITTED CODEGEN VERSION as a freshness input (issue 1360).
#
# `nros_codegen_tool_reconfigure()` above keys freshness on the TOOL: a newer
# `nros` re-runs the configure, and the emitter's own `IS_NEWER_THAN` loop
# re-emits. That is the right edge and it is not sufficient, because the tool it
# names is only the tool THIS build dir was configured with:
#
#   * `_NANO_ROS_CODEGEN_TOOL` / `_NROS_ZEPHYR_CODEGEN_TOOL` are `CACHE INTERNAL`
#     and only dropped when the path stops EXISTING, so a PERSISTENT build dir
#     keeps whichever binary first configured it;
#   * RFC-0095 D4 moved the Zephyr workspace to `$NROS_HOME/workspaces/zephyr/
#     <version>`, outside every checkout, so its build dirs outlive any one
#     checkout — and on the self-hosted runner the one that configures them
#     (`runner-bootstrap.sh`'s `~/src/nano-ros`) is NOT the one CI builds from
#     (`~/_work/nano-ros/nano-ros`). That binary is never rebuilt by the job, so
#     its mtime never advances and BOTH the configure-depends edge and the
#     `IS_NEWER_THAN` loop are satisfied by a tool this job never rebuilt.
#
# The result is issue 1360: every Zephyr fixture in tier 2 / tier-2-nightly
# failed to COMPILE on `#error "nros: this generated tree was emitted at a
# codegen version the runtime does not accept"` — the RFC-0090 guard doing
# exactly its job, against trees nothing had regenerated since
# `NROS_CODEGEN_VERSION_MIN` moved. The guard is right; the freshness decision
# was missing its most direct input.
#
# So ask the artifacts. A generated header STATES the version it was emitted at
# (`#define NROS_EMITTED_CODEGEN_VERSION <n>`, `_codegen_version.jinja`), and
# this tree STATES the range it accepts, in the same file the CLI's `abi_guard`
# parses as text. Comparing the two is a pure function of two files on disk —
# independent of mtimes, of which binary is cached, and of which checkout
# provisioned the directory. When it says no, the tree is regenerated (by the
# lane's own emitter) with the reason logged; never wiped.
#
# WHY THE SOURCE AND NOT `nros --codegen-version`. The authority has to be the
# RUNTIME this image will link, not the emitter: a stale tool reports a stale
# version, agrees with the stale tree it emitted, and reports FRESH. Same reason
# `abi_guard` reads `codegen_version.rs` rather than trusting the binary
# (`abi_guard.rs`, "Where each side reads its number").
#
# WHY NOT the per-build `nros_config_generated.h`, which is what the compiler
# actually compares against: it is a cargo build-script byproduct, so at
# configure time it is either absent (clean tree) or from the previous build,
# and a regeneration cannot fix a disagreement whose stale side is that header.
# Reading it here would turn "the tree is stale" into "something is stale",
# which is the diagnosis issue 1360 already had.

# The nano-ros tree these cmake modules belong to. Derived from this file's own
# location — `<root>/cmake/NanoRosCodegenCore.cmake` — so it is the checkout
# DRIVING this configure, with no variable and no env var to inherit from
# somewhere else (issue 1280's class). Captured at FILE scope into the cache:
# every function below may run inside a nested frame where a plain variable set
# here is gone (the `_NROS_ENTRY_DIR` pattern).
get_filename_component(_nros_cgcore_tree "${CMAKE_CURRENT_LIST_DIR}/.." ABSOLUTE)
set(_NROS_CODEGEN_CORE_TREE "${_nros_cgcore_tree}" CACHE INTERNAL
    "issue 1360: the nano-ros tree these cmake modules came from" FORCE)
unset(_nros_cgcore_tree)

# nros_codegen_accepted_range(<min_var> <max_var>)
#
# The codegen versions THIS tree's runtime accepts, read out of
# `packages/core/nros-core/src/codegen_version.rs` — the single declaration, and
# the same text `abi_guard::accepted_range_in_tree` parses, for the same reason
# (a consumer cannot compile Rust to ask a question about its build inputs).
#
# Both out-vars are EMPTY when the range cannot be read: an installed layout
# with no `packages/`, or a tree predating phase-429. Absence of evidence is not
# evidence of a mismatch — note-and-continue, exactly `abi_guard`'s contract.
#
# DELIBERATELY NOT CACHED ACROSS CONFIGURES. The first draft of this function
# stashed the range in a `CACHE INTERNAL` pair and returned it on every later
# call — which is issue 1360's own defect one layer up: a persistent build dir
# would then answer with the range of whichever checkout configured it, and a
# `NROS_CODEGEN_VERSION_MIN` bump would be invisible to the check that exists to
# notice it. Two `file(STRINGS)` over a 200-line file is not worth a staleness
# hazard; measured, a re-configure of a 30-header package is still 0.0 s.
#
# It also registers that file as a configure dependency, so a version bump
# re-runs the configure on its own rather than waiting for a tool rebuild to do
# it — the same move `nros_codegen_tool_reconfigure()` makes for the binary.
function(nros_codegen_accepted_range _min_var _max_var)
    set(_src "${_NROS_CODEGEN_CORE_TREE}/packages/core/nros-core/src/codegen_version.rs")
    if(EXISTS "${_src}")
        get_property(_ncar_deps DIRECTORY PROPERTY CMAKE_CONFIGURE_DEPENDS)
        if(NOT "${_src}" IN_LIST _ncar_deps)
            set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_src}")
        endif()
    endif()
    set(_min "")
    set(_max "")
    if(EXISTS "${_src}")
        # `NROS_CODEGEN_VERSION` is a PREFIX of `NROS_CODEGEN_VERSION_MIN`, so
        # the max line is matched with the `:` anchored right after the name —
        # the same trap `abi_guard`'s `const_u32_in` has a regression test for.
        file(STRINGS "${_src}" _max_line
            REGEX "^pub const NROS_CODEGEN_VERSION:[ \t]*u32[ \t]*=[ \t]*[0-9]+")
        file(STRINGS "${_src}" _min_line
            REGEX "^pub const NROS_CODEGEN_VERSION_MIN:[ \t]*u32[ \t]*=[ \t]*[0-9]+")
        if(_max_line AND _min_line)
            list(GET _max_line 0 _max_line)
            list(GET _min_line 0 _min_line)
            # Anchor on the `=`, never a bare `[0-9]+`: the TYPE is spelled
            # `u32`, so the first run of digits on the line is `32`. Measured —
            # the first draft of this parse reported the range as `32..32`.
            if("${_max_line}" MATCHES "=[ \t]*([0-9]+)")
                set(_max "${CMAKE_MATCH_1}")
            endif()
            if("${_min_line}" MATCHES "=[ \t]*([0-9]+)")
                set(_min "${CMAKE_MATCH_1}")
            endif()
        endif()
    endif()
    set(${_min_var} "${_min}" PARENT_SCOPE)
    set(${_max_var} "${_max}" PARENT_SCOPE)
endfunction()

# nros_codegen_emitted_version(<file> <out_var>)
#
# The codegen version `<file>` says it was emitted at, or empty when it carries
# no stamp. Empty is a legitimate answer for a generated header and NOT a
# finding: only the per-TYPE headers carry the stamp (that is where
# `_codegen_version.jinja` is included), while the per-package umbrella
# (`<pkg>.h` / `<pkg>.hpp`) and the C++ short aliases (`msg/string.hpp`) do not.
function(nros_codegen_emitted_version _file _out_var)
    set(${_out_var} "" PARENT_SCOPE)
    if(NOT EXISTS "${_file}")
        return()
    endif()
    file(STRINGS "${_file}" _stamp
        REGEX "^#define[ \t]+NROS_EMITTED_CODEGEN_VERSION[ \t]+[0-9]+" LIMIT_COUNT 1)
    if(NOT _stamp)
        return()
    endif()
    list(GET _stamp 0 _stamp)
    string(REGEX REPLACE "^#define[ \t]+NROS_EMITTED_CODEGEN_VERSION[ \t]+" "" _stamp "${_stamp}")
    string(REGEX MATCH "[0-9]+" _stamp "${_stamp}")
    set(${_out_var} "${_stamp}" PARENT_SCOPE)
endfunction()

# nros_codegen_version_stale(<stale_var> [REJECTED <var>] [CONTEXT <label>]
#                            [QUIET] FILES <files...>)
#
# TRUE in `<stale_var>` when at least one existing FILE states an emitted codegen
# version this tree's runtime does not accept — i.e. when compiling that tree
# WOULD hit the RFC-0090 `#error`. `REJECTED` collects those files, for a caller
# whose emitter is driven by its outputs' absence rather than by a flag.
#
# One STATUS line per rejected file, naming the version, the range and the tree
# the range came from: issue 1360 point 2, which cost an archaeology session
# because the `#error` can only name macros, never their values. `QUIET`
# suppresses it — for a RE-ask after a regeneration, where "regenerating" is
# exactly what did not happen and repeating the line would misreport it.
function(nros_codegen_version_stale _stale_var)
    cmake_parse_arguments(_V "QUIET" "REJECTED;CONTEXT" "FILES" ${ARGN})
    set(${_stale_var} FALSE PARENT_SCOPE)
    if(_V_REJECTED)
        set(${_V_REJECTED} "" PARENT_SCOPE)
    endif()
    nros_codegen_accepted_range(_min _max)
    if(_min STREQUAL "" OR _max STREQUAL "")
        return()
    endif()
    set(_context "${_V_CONTEXT}")
    if(_context STREQUAL "")
        set(_context "nros dev codegen")
    endif()
    set(_rejected "")
    foreach(_f ${_V_FILES})
        nros_codegen_emitted_version("${_f}" _emitted)
        if(_emitted STREQUAL "")
            continue()
        endif()
        if(_emitted LESS _min OR _emitted GREATER _max)
            list(APPEND _rejected "${_f}")
            if(NOT _V_QUIET)
                message(STATUS
                    "${_context}: regenerating — ${_f} was emitted at codegen version "
                    "${_emitted}, and this runtime accepts ${_min}..${_max} "
                    "(${_NROS_CODEGEN_CORE_TREE}/packages/core/nros-core/src/codegen_version.rs)")
            endif()
        endif()
    endforeach()
    if(_rejected)
        set(${_stale_var} TRUE PARENT_SCOPE)
        if(_V_REJECTED)
            set(${_V_REJECTED} "${_rejected}" PARENT_SCOPE)
        endif()
    endif()
endfunction()

# nros_codegen_version_assert_fresh(<tool> [CONTEXT <label>] FILES <files...>)
#
# Called AFTER a regeneration: a tree still stating a refused version means the
# TOOL that just emitted it is not one this runtime accepts, and no amount of
# re-running will change that. Fail here, naming the binary and both numbers,
# rather than 15 minutes later as a `#error` inside a museum header (the shape
# `check-zephyr-workspace-checkout.sh`'s own header argues against).
function(nros_codegen_version_assert_fresh _tool)
    cmake_parse_arguments(_A "" "CONTEXT" "FILES" ${ARGN})
    nros_codegen_version_stale(_still_stale REJECTED _bad QUIET
        CONTEXT "${_A_CONTEXT}" FILES ${_A_FILES})
    if(NOT _still_stale)
        return()
    endif()
    nros_codegen_accepted_range(_min _max)
    list(GET _bad 0 _first)
    nros_codegen_emitted_version("${_first}" _emitted)
    # issue 1360.
    message(FATAL_ERROR
        "nros dev codegen: the regenerated tree is STILL at a codegen version this "
        "runtime refuses.\n"
        "  emitted:          ${_emitted}\n"
        "  this tree accepts ${_min}..${_max}\n"
        "  runtime:          ${_NROS_CODEGEN_CORE_TREE}\n"
        "  emitted by:       ${_tool}\n"
        "  first offender:   ${_first}\n"
        "\n"
        "The tool above is not this runtime's emitter. That happens when a "
        "PERSISTENT build directory — a provisioned Zephyr workspace under "
        "$NROS_HOME/workspaces/, which lives outside every checkout — was "
        "configured by a DIFFERENT nano-ros checkout, whose `nros` it then "
        "cached and keeps using. Re-run the configure with this tree's binary "
        "— build it with ./scripts/bootstrap.sh (contributors: source "
        "./activate.sh && just setup-cli), then:\n"
        # host-tool-path-ok: a remedy a person types, not a lookup.
        "  cmake -D_NANO_ROS_CODEGEN_TOOL=<this tree>/packages/cli/target/release/nros <build-dir>\n"
        "and see `just check tier-preconditions`, which asks whether the "
        "workspace belongs to this checkout at all.")
endfunction()

# _nros_codegen_config_chain(<start_dir> <out_var>) -- issue 1470.
#
# The `nros-codegen.toml` files that apply to a generation driven from
# `<start_dir>`: every one from `<start_dir>` up to the filesystem root,
# ROOT-MOST FIRST, which is the order they are deep-merged in (an ancestor is
# the workspace scope, a descendant overrides it -- RFC-0033 "Config
# discovery").
#
# WHY THIS EXISTS AT ALL. RFC-0033 defines two scopes, a WORKSPACE file at the
# workspace root and an APP file beside the consumer, and says discovery walks
# "up to the workspace root". The Rust lane does exactly that: it starts from
# the package's SOURCE directory (`generate_from_package_xml`). The CMake lane
# passed the codegen OUTPUT directory, which lives in the BUILD tree -- so the
# walk went up through `build/`, and a workspace-scope config was unreachable
# from a CMake build in principle, whatever the build was for. Two lanes, one
# question, two answers.
#
# Issue 1470 is where that cost something: the metadata probe compiles the
# USER'S sources, so a type the board build bounds through a workspace config
# read as UNBOUNDED in the probe, the node's own TU refused on the poison
# template (`NROS_UNBOUNDED__<type>__field_<member>`), and every node in the
# workspace went `unprobeable`. The probe needs no special case -- it adds the
# real package directories, so asking the question from the SOURCE side makes
# it ask the same question the board build asks.
#
# The WORKSPACE scope is also the only scope that is order-free for a SHARED
# type: under `NROS_GEN_CACHE_DIR` a stock package like `std_msgs` is
# generated ONCE for the whole project, so caps attached to whichever consumer
# reached it first would depend on configure order, while an ancestor of every
# consumer cannot. That is the reason the decision in issue 1470 is "the
# workspace root", not "any package that declares caps".
function(_nros_codegen_config_chain _start_dir _out_var)
    set(_chain "")
    if(NOT _start_dir STREQUAL "")
        get_filename_component(_dir "${_start_dir}" ABSOLUTE)
        while(TRUE)
            if(EXISTS "${_dir}/nros-codegen.toml")
                list(PREPEND _chain "${_dir}/nros-codegen.toml")
            endif()
            get_filename_component(_parent "${_dir}" DIRECTORY)
            # `/` is its own parent, and a relative remnant resolves to empty:
            # either is the fixpoint that terminates the walk.
            if(_parent STREQUAL "" OR _parent STREQUAL _dir)
                break()
            endif()
            set(_dir "${_parent}")
        endwhile()
    endif()
    set(${_out_var} "${_chain}" PARENT_SCOPE)
endfunction()

# _nros_write_codegen_args_json(ARGS_FILE <path> PACKAGE <name> OUTPUT_DIR <dir>
#     ROS_EDITION <edition> [CODEGEN_CONFIG <path>] [CONFIG_SEARCH_DIR <dir>]
#     INTERFACE_FILES <files...> DEPS <pkgs...>)
#
# Build the `nros dev codegen --args-file` JSON and write it ONLY when the content
# changed (so a re-configure doesn't perturb the file mtime → the codegen
# add_custom_command / mtime check sees its outputs already up to date,
# essential for the workspace-shared codegen cache). `CODEGEN_CONFIG` is the
# optional RFC-0033 per-field capacity config; omit it to emit no such field.
#
# `CONFIG_SEARCH_DIR` is where DISCOVERY starts (issue 1470), defaulting to the
# calling directory scope's source dir -- which is the package or app whose
# CMakeLists drives this generation, for every caller, because a CMake function
# does not open a directory scope. The discovered chain is emitted as
# `codegen_config_chain` and, together with an explicit `CODEGEN_CONFIG` that
# exists, exported to the caller as `_NROS_CODEGEN_CONFIG_CHAIN`, so the
# generator can put those files in its build-graph inputs: a cap edit must
# re-emit, and only the caller has the edge to hang that on.
function(_nros_write_codegen_args_json)
    cmake_parse_arguments(_J ""
        "ARGS_FILE;PACKAGE;OUTPUT_DIR;ROS_EDITION;CODEGEN_CONFIG;CONFIG_SEARCH_DIR"
        "INTERFACE_FILES;DEPS" ${ARGN})
    if(NOT DEFINED _J_CONFIG_SEARCH_DIR OR _J_CONFIG_SEARCH_DIR STREQUAL "")
        set(_J_CONFIG_SEARCH_DIR "${CMAKE_CURRENT_SOURCE_DIR}")
    endif()
    _nros_codegen_config_chain("${_J_CONFIG_SEARCH_DIR}" _config_chain)
    # The freshness inputs the caller may hang an edge on: the discovered chain
    # (every entry EXISTS by construction) plus an explicit `CODEGEN_CONFIG`
    # only if it does. A path that does not exist must stay codegen's error to
    # report ("failed to read codegen config '<path>'", naming it) — as a build
    # dependency it would become `No rule to make target` on one lane and a
    # permanently-stale `IS_NEWER_THAN` on the other, neither of which says
    # what is wrong.
    set(_chain_deps ${_config_chain})
    if(DEFINED _J_CODEGEN_CONFIG AND NOT _J_CODEGEN_CONFIG STREQUAL ""
       AND EXISTS "${_J_CODEGEN_CONFIG}")
        list(APPEND _chain_deps "${_J_CODEGEN_CONFIG}")
    endif()
    set(_NROS_CODEGEN_CONFIG_CHAIN "${_chain_deps}" PARENT_SCOPE)
    set(_files_json "")
    set(_first TRUE)
    foreach(_f ${_J_INTERFACE_FILES})
        if(NOT _first)
            string(APPEND _files_json ",")
        endif()
        set(_first FALSE)
        string(APPEND _files_json "\n    \"${_f}\"")
    endforeach()
    set(_deps_json "")
    set(_first TRUE)
    foreach(_d ${_J_DEPS})
        if(NOT _first)
            string(APPEND _deps_json ",")
        endif()
        set(_first FALSE)
        string(APPEND _deps_json "\n    \"${_d}\"")
    endforeach()
    set(_cfg_json "")
    if(DEFINED _J_CODEGEN_CONFIG AND NOT _J_CODEGEN_CONFIG STREQUAL "")
        set(_cfg_json ",\n  \"codegen_config\": \"${_J_CODEGEN_CONFIG}\"")
    endif()
    # issue 1470 — the discovered chain, root-most first. Emitted only when
    # non-empty so a tree with no config writes byte-for-byte what it wrote
    # before (the content compare below is what keeps the shared codegen cache
    # from re-running on every configure).
    set(_chain_json "")
    if(_config_chain)
        set(_chain_json ",\n  \"codegen_config_chain\": [")
        set(_first TRUE)
        foreach(_c ${_config_chain})
            if(NOT _first)
                string(APPEND _chain_json ",")
            endif()
            set(_first FALSE)
            string(APPEND _chain_json "\n    \"${_c}\"")
        endforeach()
        string(APPEND _chain_json "\n  ]")
    endif()
    set(_content "{
  \"package_name\": \"${_J_PACKAGE}\",
  \"output_dir\": \"${_J_OUTPUT_DIR}\",
  \"interface_files\": [${_files_json}
  ],
  \"dependencies\": [${_deps_json}
  ],
  \"ros_edition\": \"${_J_ROS_EDITION}\"${_cfg_json}${_chain_json}
}
")
    set(_write TRUE)
    if(EXISTS "${_J_ARGS_FILE}")
        file(READ "${_J_ARGS_FILE}" _existing)
        if(_existing STREQUAL _content)
            set(_write FALSE)
        endif()
    endif()
    if(_write)
        file(WRITE "${_J_ARGS_FILE}" "${_content}")
    endif()
endfunction()

# nros_message_bounds_files(<output_dir> <json_var> <cmake_var>)
#
# phase-403 W6 — where codegen leaves the DERIVED per-type size bounds for the
# package generated into `<output_dir>`. Two files, one document:
#
#   <output_dir>/nros_message_bounds.json    the artifact
#   <output_dir>/nros_message_bounds.cmake   its CMake projection
#
# The `.cmake` file is a script you `include()`. It APPENDS to
# `NROS_MESSAGE_BOUND_PACKAGES` / `NROS_MESSAGE_BOUND_TYPES` and sets, per type:
#
#   NROS_MESSAGE_BOUND_<pkg>_msg_<Name>_STATE   bounded | unbounded | unresolved
#   NROS_MESSAGE_BOUND_<pkg>_msg_<Name>_TX      bytes, bounded only
#   NROS_MESSAGE_BOUND_<pkg>_msg_<Name>_RX      bytes, bounded only
#   NROS_MESSAGE_BOUND_<pkg>_msg_<Name>_REASON  why, unbounded/unresolved only
#
# A type with no bound sets NO `_TX`/`_RX` at all, so a consumer either reads a
# number codegen DERIVED or reads nothing — never a substituted default. That is
# the whole point: `NROS_ENTITY_MAX_LARGE_SUBSCRIBERS` and `NROS_SUBSCRIBER_LARGE_SIZE`
# were numbers a human produced by reading generated headers by eye.
#
# `include()` it at the scope you want the variables in — a CMake function scope
# does not leak. Fragments from several packages compose; each one de-duplicates
# the two lists it appends to.
#
# The names live here, in ONE place, because the emitter
# (`rosidl_codegen::bounds`) and every reader must agree on them.
function(nros_message_bounds_files _output_dir _json_var _cmake_var)
    set(${_json_var} "${_output_dir}/nros_message_bounds.json" PARENT_SCOPE)
    set(${_cmake_var} "${_output_dir}/nros_message_bounds.cmake" PARENT_SCOPE)
endfunction()

# nros_codegen_search_path(<out_var>)
#
# Issue 3146 -- THE interface search path a codegen call runs with, `:`-joined
# for the CLI's environment: the cmake variable's entries, then each entry of
# the exported value it does not already hold. The variable already carries the
# workspace's roots ahead of `$ENV{NROS_INTERFACE_SEARCH_PATH}` when a
# generated root or a `-D` set it (`cmake_root::interface_search_path_cmake`),
# so the exported value is appended at most once. The same answer, in the same
# order, as the CLI's `configure::interface_search_path_for`.
#
# With only one of the two set, the value is that one, spelled as before:
# the variable with `;` turned into `:`, or the exported value verbatim. Both
# set used to resolve to the exported value ALONE, so a workspace's own
# message packages were missing from codegen whenever a user exported the
# variable for something else.
function(nros_codegen_search_path _out)
    nros_configure_env_watch(NROS_INTERFACE_SEARCH_PATH)  # issue 2869
    set(_var "")
    if(DEFINED NROS_INTERFACE_SEARCH_PATH)
        set(_var "${NROS_INTERFACE_SEARCH_PATH}")
    endif()
    set(_env "")
    if(DEFINED ENV{NROS_INTERFACE_SEARCH_PATH})
        set(_env "$ENV{NROS_INTERFACE_SEARCH_PATH}")
    endif()
    if(_var STREQUAL "")
        set(${_out} "${_env}" PARENT_SCOPE)
        return()
    endif()
    string(REPLACE ":" ";" _entries "${_var}")
    if(NOT _env STREQUAL "")
        string(REPLACE ":" ";" _env_entries "${_env}")
        list(APPEND _entries ${_env_entries})
        list(REMOVE_ITEM _entries "")
        list(REMOVE_DUPLICATES _entries)
    endif()
    string(REPLACE ";" ":" _search "${_entries}")
    set(${_out} "${_search}" PARENT_SCOPE)
endfunction()

# nros_codegen_env_prefix(<out_var>)
#
# The command prefix every `nros dev codegen` invocation runs under, so a workspace
# interface search path set as a cmake VARIABLE reaches the CLI, which reads
# only the ENV (`load_index_with_fallback`). The value is
# `nros_codegen_search_path`'s: the variable's entries, then the exported
# value's (issue 3146). Empty when only the env carries one (the CLI reads it
# as it is) or there is none.
#
# It was injected into `resolve-deps` alone (phase 293 / issue #212), so the
# generation and the ament witness/record (RFC-0104 D5) ran without it: a
# dependency reachable only through the variable was missing from a
# dependent's ament fingerprint (issue 1780's search-path gap) and from the
# nested-type lookup its bounds are derived with. One prefix, every call site.
function(nros_codegen_env_prefix _out)
    set(_prefix "")
    if(DEFINED NROS_INTERFACE_SEARCH_PATH AND NOT NROS_INTERFACE_SEARCH_PATH STREQUAL "")
        nros_codegen_search_path(_search)
        set(_prefix "${CMAKE_COMMAND}" -E env "NROS_INTERFACE_SEARCH_PATH=${_search}")
    else()
        nros_configure_env_watch(NROS_INTERFACE_SEARCH_PATH)  # issue 2869
    endif()
    set(${_out} ${_prefix} PARENT_SCOPE)
endfunction()

# nros_codegen_ament_stale(<stale_var> TOOL <nros> LANGUAGE <c|cpp>
#                          ARGS_FILE <json> OUTPUT_DIR <dir>)
#
# RFC-0104 D5 / issue 1780 — "did the ament inputs this package was generated
# FROM move?", asked at configure by both cmake generators. Runs `nros dev codegen
# --ament-witness`: the CLI hashes the package's ament inputs (package.xml +
# interface files, over its dependency closure) and rewrites `<args>.ament.toml`
# ONLY when that hash moved, naming the moved package on stdout when the
# generated output's record (`<OUTPUT_DIR>/nros-generated.toml`) disagrees.
# <stale_var> is TRUE when the witness and that record differ (or there is a
# witness and no record yet); each caller ORs it into its configure-time
# "run codegen now" predicate.
#
# Why a content hash turned into a file, not the interface files' mtimes (which
# both lanes already list): `dpkg` installs a file with the mtime it carries in
# the `.deb` — the package's BUILD time, routinely older than a generated tree —
# and an overlay that starts to shadow a package changes which file is read
# without making any file newer. Measured (issue 1780's Resolution): an in-place
# change with a `.deb`-style mtime left both lanes' every edge reading current
# and the image byte-identical. The hash is computed by the CLI, never here, so
# the cargo road (`nros build`) and these two lanes share ONE spelling of "what
# was it generated from".
#
# Compared against the RECORD, never by mtime against the outputs: codegen
# writes only the files whose bytes changed, so a witness listed among a lane's
# generic INPUTS would stay newer than every untouched output forever and re-run
# codegen on every configure after the first move. The record is rewritten by
# every generation, so one regeneration settles it. For the same reason the
# witness is NOT a build-time DEPENDS: it only ever moves during a configure,
# which is where this acts on it.
#
# Runs on every configure (`nros build` always configures; so does a fixture's
# `cmake -S -B`). A bare `cmake --build` that triggers no reconfigure does not
# reach it — the same limit every other configure-time input here has.
function(nros_codegen_ament_stale _stale)
    cmake_parse_arguments(_W "" "TOOL;LANGUAGE;ARGS_FILE;OUTPUT_DIR" "" ${ARGN})
    string(REGEX REPLACE "\\.json$" "" _w_base "${_W_ARGS_FILE}")
    set(_witness "${_w_base}.ament.toml")
    # Issue 1018 -- a configure-time call of the tool re-runs when the tool moves.
    nros_codegen_tool_reconfigure("${_W_TOOL}")
    nros_codegen_env_prefix(_w_env)
    # The search path this witness was computed under, for a consumer that
    # recomputes it outside cmake (the Zephyr fixture runner's ninja path):
    # without it a workspace that sets the path as a cmake VARIABLE would hash
    # a different closure there and read as moved on every run.
    # Issue 3146 -- the value the codegen call itself runs with.
    nros_codegen_search_path(_w_search)
    set(_w_env_file "${_w_base}.ament.search-path")
    set(_w_env_was "")
    if(EXISTS "${_w_env_file}")
        file(READ "${_w_env_file}" _w_env_was)
    endif()
    if(NOT _w_env_was STREQUAL _w_search)
        file(WRITE "${_w_env_file}" "${_w_search}")
    endif()
    execute_process(
        COMMAND ${_w_env} "${_W_TOOL}" dev codegen --args-file "${_W_ARGS_FILE}"
                --language "${_W_LANGUAGE}" --ament-witness "${_witness}"
        RESULT_VARIABLE _w_rc
        OUTPUT_VARIABLE _w_out
        ERROR_VARIABLE _w_err
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _w_rc EQUAL 0)
        message(FATAL_ERROR
            "nros dev codegen --ament-witness failed (exit ${_w_rc}) for ${_W_ARGS_FILE}:\n"
            "  ${_w_out}\n  ${_w_err}")
    endif()
    if(_w_out)
        message(STATUS "nros: ${_w_out}")
    endif()
    # The witness and the record are the same `[generated.<pkg>]` document
    # (`Stamp::to_toml`), so the comparison is of CONTENT — no timestamp is
    # trusted at all. No witness: a package with no interface files, which has
    # nothing to hash. No record: generated before RFC-0104 D5 (or never).
    set(_record "${_W_OUTPUT_DIR}/nros-generated.toml")
    set(_is_stale FALSE)
    if(EXISTS "${_witness}")
        if(NOT EXISTS "${_record}")
            set(_is_stale TRUE)
        else()
            file(READ "${_witness}" _w_now)
            file(READ "${_record}" _w_was)
            if(NOT _w_now STREQUAL _w_was)
                set(_is_stale TRUE)
            endif()
        endif()
    endif()
    set(${_stale} ${_is_stale} PARENT_SCOPE)
endfunction()

# nros_codegen_run_stamp(<out_var> <args_file>)
#
# Issue 1803 — the file `nros_codegen_outputs_stale()` compares INPUT mtimes
# against: `<args>.ran.stamp`, beside the args file, TOUCHED after every
# successful codegen run (configure-time and build-time alike, via
# `nros_codegen_touch_run_stamp()` / the custom command's trailing `touch`).
#
# The outputs cannot play that role. Codegen is write-if-changed per file, so
# that an identical regeneration cascades no rebuild — which means that after
# any input move, every output whose bytes did not change keeps its OLD mtime
# and stays older than the moved input forever. "Any input newer than any
# output" then holds on every later configure: measured, the Zephyr lane
# re-ran codegen for `std_msgs` on every configure, and a predicate that is
# always true cannot be told apart from a correct one by watching it fire (it
# made both lanes look as if they caught issue 1780's in-place change). The
# stamp records WHEN codegen last ran, which is the question being asked.
function(nros_codegen_run_stamp _out _args_file)
    string(REGEX REPLACE "\\.json$" "" _rs_base "${_args_file}")
    set(${_out} "${_rs_base}.ran.stamp" PARENT_SCOPE)
endfunction()

# nros_codegen_touch_run_stamp(<args_file>) — record a successful codegen run.
function(nros_codegen_touch_run_stamp _args_file)
    nros_codegen_run_stamp(_rs_stamp "${_args_file}")
    file(TOUCH "${_rs_stamp}")
endfunction()

# nros_codegen_outputs_stale(<out_var> STAMP <run stamp>
#                            OUTPUTS <files…> INPUTS <files…>)
#
# THE configure-time "must codegen run now?" predicate: TRUE when any OUTPUT is
# missing, the run STAMP is missing, or any INPUT is newer than the STAMP —
# never than an output (issue 1803, see nros_codegen_run_stamp). A build dir
# from before the stamp regenerates once and then settles. It is the mtime
# half only; the emitted-codegen-VERSION half (issue 1360) is
# `nros_codegen_version_stale()`, which each caller ORs in.
#
# Two callers, which is why it is a function. The Zephyr lane runs ALL of its
# codegen at configure time through it. The canonical lane (issue 1647) runs
# codegen at configure time only when the message-bound FRAGMENT needs it,
# because the fragment is the one codegen output a configure READS: left as a
# build-time output only, a clean build dir composed "N of N fragments have not
# been written yet" on every configure pass of its first build, so the first
# `nros build` linked an image sized at the placeholder knobs and only the
# second was the fixed point.
function(nros_codegen_outputs_stale _out)
    cmake_parse_arguments(_S "" "STAMP" "OUTPUTS;INPUTS" ${ARGN})
    if(NOT _S_STAMP)
        # issue 1803.
        message(FATAL_ERROR "nros_codegen_outputs_stale: STAMP <file> is required")
    endif()
    set(_stale FALSE)
    if(NOT EXISTS "${_S_STAMP}")
        set(_stale TRUE)
    endif()
    foreach(_o IN LISTS _S_OUTPUTS)
        if(NOT EXISTS "${_o}")
            set(_stale TRUE)
            break()
        endif()
    endforeach()
    if(NOT _stale)
        foreach(_i IN LISTS _S_INPUTS)
            if("${_i}" IS_NEWER_THAN "${_S_STAMP}")
                set(_stale TRUE)
                break()
            endif()
        endforeach()
    endif()
    set(${_out} ${_stale} PARENT_SCOPE)
endfunction()

# _nros_predict_generated_outputs(<headers_var> <sources_var> <rs_var>
#     LANGUAGE C|CPP PACKAGE <name> OUTPUT_DIR <dir> INTERFACE_FILES <files...>)
#
# Predict the files `nros dev codegen` will emit for the given interfaces, returning
# three lists (headers / C sources / Rust FFI `.rs`) in the caller's scope.
# CPP: `<pkg>_<kind>_<name>.hpp` + a split `_types.rs`+`_exports.rs` pair per
# part (phase-306 W1: msg→1 pair, srv→request+response, action→goal+result+
# feedback) + the `<pkg>.hpp` umbrella + `mod.rs`. C (phase-492 W7, rosidl's
# names): `<kind>/<rosidl_snake>.{h,c}` + the `<pkg>.h` umbrella. Names are CamelCase→snake,
# package `-`→`_`. The canonical generator feeds these to add_custom_command
# OUTPUT (must match codegen exactly); the Zephyr generator concatenates them for
# its mtime "needs-regen" check.
function(_nros_predict_generated_outputs _hdr_var _src_var _rs_var)
    cmake_parse_arguments(_P "" "LANGUAGE;PACKAGE;OUTPUT_DIR" "INTERFACE_FILES" ${ARGN})
    set(_headers "")
    set(_sources "")
    set(_rs "")
    string(REPLACE "-" "_" _c_pkg "${_P_PACKAGE}")
    foreach(_file ${_P_INTERFACE_FILES})
        get_filename_component(_name "${_file}" NAME_WE)
        get_filename_component(_ext "${_file}" EXT)
        string(REGEX REPLACE "([a-z])([A-Z])" "\\1_\\2" _name_snake "${_name}")
        string(TOLOWER "${_name_snake}" _name_lower)
        if(_ext STREQUAL ".msg")
            set(_kind "msg")
        elseif(_ext STREQUAL ".srv")
            set(_kind "srv")
        elseif(_ext STREQUAL ".action")
            set(_kind "action")
        else()
            message(FATAL_ERROR "_nros_predict_generated_outputs: unknown interface extension '${_ext}' (${_file})")
        endif()
        set(_base "${_P_OUTPUT_DIR}/${_kind}/${_c_pkg}_${_kind}_${_name_lower}")
        # phase-492 W7 — C takes rosidl's file names: `<kind>/<rosidl_snake>.{h,c}`,
        # rosidl's `convert_camel_case_to_lower_case_underscore` (two passes;
        # `UInt8` -> `u_int8`, `Float32MultiArray` -> `float32_multi_array`), the
        # same rule as `rosidl_codegen::utils::to_rosidl_snake_case`.
        string(REGEX REPLACE "(.)([A-Z][a-z]+)" "\\1_\\2" _rosidl_snake "${_name}")
        string(REGEX REPLACE "([a-z0-9])([A-Z])" "\\1_\\2" _rosidl_snake "${_rosidl_snake}")
        string(TOLOWER "${_rosidl_snake}" _rosidl_snake)
        if(_P_LANGUAGE STREQUAL "CPP")
            list(APPEND _headers "${_base}.hpp")
            if(_kind STREQUAL "msg")
                set(_parts "${_base}")
            elseif(_kind STREQUAL "srv")
                set(_parts "${_base}_request" "${_base}_response")
            elseif(_kind STREQUAL "action")
                set(_parts "${_base}_goal" "${_base}_result" "${_base}_feedback")
            endif()
            foreach(_part ${_parts})
                list(APPEND _rs "${_part}_types.rs" "${_part}_exports.rs")
            endforeach()
        else()
            list(APPEND _headers "${_P_OUTPUT_DIR}/${_kind}/${_rosidl_snake}.h")
            list(APPEND _sources "${_P_OUTPUT_DIR}/${_kind}/${_rosidl_snake}.c")
        endif()
    endforeach()
    if(_P_LANGUAGE STREQUAL "CPP")
        list(APPEND _headers "${_P_OUTPUT_DIR}/${_P_PACKAGE}.hpp")
        list(APPEND _rs "${_P_OUTPUT_DIR}/mod.rs")
    else()
        list(APPEND _headers "${_P_OUTPUT_DIR}/${_P_PACKAGE}.h")
    endif()
    set(${_hdr_var} "${_headers}" PARENT_SCOPE)
    set(${_src_var} "${_sources}" PARENT_SCOPE)
    set(${_rs_var} "${_rs}" PARENT_SCOPE)
endfunction()

# _nros_resolve_rust_target(<out_var>)
#
# THE cargo target triple for everything this repo builds through a cmake custom
# command. Never empty — a host build resolves to the host triple, not to "no
# --target".
#
# WHY EXPLICIT-ALWAYS, INCLUDING ON THE HOST (phase-340 W3)
#
# `--target <host-triple>` and no `--target` at all are DIFFERENT cargo
# identities on the same machine. Measured on `nros-core`
# (`--no-default-features --features alloc,std`, `nros-relwithdebinfo`):
#
#   implicit host                        libnros_core-0f6269f7a00e4b29.rlib
#   --target x86_64-unknown-linux-gnu    libnros_core-842ac3b7840799eb.rlib
#
# Same triple, same features, same profile, two compilations. And the compiler
# cache does NOT paper over it: on a private cold sccache, building one spelling
# and then the other gave **0 hits / 7 misses** for `nros-core` and **0 hits /
# 62 misses** for `nros`, where an immediate repeat of the FIRST spelling
# scored 7 and 44 hits. Zero sharing, so this is duplicated CPU and not merely
# duplicated bytes.
#
# Corrosion always passes `--target` — hardcoded, because its whole artifact
# path model is `<target-dir>/<triple>/<profile>/` ("We always set `--target`,
# so that cargo always places artifacts into a directory with the target
# triple", Corrosion.cmake). It is an upstream dependency we do not fork, so
# corrosion's spelling is the fixed point and everything else normalises TO it.
# The alternative was rejected on cost, not taste.
#
# The normalisation is free in work done: `cargo --unit-graph` for `nros-c`
# (`std,rmw-zenoh`) reports 165 units and 160 distinct compilation signatures
# with EITHER spelling. The explicit form only relabels 37 of them from the host
# half to the target half. Its one measured cost is that cargo stops stripping
# debuginfo from the 128 build-graph units (`debuginfo` 0 → 1).
#
# WHY THE CACHE COPY AND NOT JUST `Rust_CARGO_TARGET`
#
# `Rust_CARGO_TARGET` is a NORMAL variable in the scope that called
# `find_package(Corrosion)`, and toolchain helpers publish it with
# `PARENT_SCOPE` — which does not cross an `add_subdirectory()` boundary. A
# generator that reads only the normal variable therefore sees it UNSET in some
# scopes and silently builds for the wrong machine; phase-155 is exactly that
# bug, host x86_64 objects landing in an ARM link. FindRust also writes
# `Rust_CARGO_TARGET_CACHED` as CACHE INTERNAL, and a cache entry is visible
# from every scope, so it is the reliable read.
#
# WHY THE MEMO SITS BELOW THE EXPLICIT TARGET AND NOT ABOVE IT (issue 0553)
#
# `_NROS_RUST_TARGET` is a permanent `CACHE INTERNAL` entry and nothing
# invalidates it, so the version of this function that short-circuited on it
# FIRST let whichever scope called it first decide for the whole build tree —
# forever, across every later reconfigure, because the memo lives in the cache
# rather than in a target dir that a clean rebuild would remove.
#
# `examples/workspaces/realtime-cpp/build-workspace-fixtures-nuttx` was
# configured host-first, so it answered `x86_64-unknown-linux-gnu` while its own
# cache plainly carried `Rust_CARGO_TARGET:STRING=armv7a-nuttx-eabihf`. Two
# distinct failures came out of that one stale string:
#
#   * the message FFI staticlib path is `<target-dir>/<triple>/<profile>/`, so
#     the glue was built and named under `x86_64-unknown-linux-gnu` and the ARM
#     link died on `libnano_ros_cpp_ffi_std_msgs.a: file format not recognized`;
#   * `nros_nuttx_include_root()` derives the NuttX arch from this triple, saw
#     a host triple, matched neither arm nor riscv, and fell back to the shared
#     tree — reintroducing issue 0551 in the one tree that had it worst.
#
# So: an EXPLICIT target always wins, and the memo is consulted only when
# nothing explicit is visible. That keeps what the memo is actually for (not
# re-running `rustc -vV` per call, and giving a scope that cannot see the normal
# variable a consistent answer) while making a stale one unreachable in any
# build that states its triple. Existing poisoned trees self-heal on the next
# configure; no cache wipe is needed.
#
# The corrosion copies stay BELOW the memo deliberately. `Rust_CARGO_TARGET_CACHED`
# was `x86_64-unknown-linux-gnu` in that very tree while the requested target was
# ARM, so promoting them above the memo would let a blind scope overwrite a good
# memo with corrosion's host copy — the same bug facing the other way.
function(_nros_resolve_rust_target _out)
    set(_t "")
    if(DEFINED Rust_CARGO_TARGET AND NOT Rust_CARGO_TARGET STREQUAL "")
        # A toolchain file or an in-scope find_package() said so. Wins outright.
        set(_t "${Rust_CARGO_TARGET}")
    elseif(DEFINED CACHE{Rust_CARGO_TARGET} AND NOT "$CACHE{Rust_CARGO_TARGET}" STREQUAL "")
        # `-DRust_CARGO_TARGET=…` on the configure line. A cache entry is visible
        # from every scope, so this is the reading that survives the
        # `add_subdirectory()` boundary the normal variable does not cross.
        set(_t "$CACHE{Rust_CARGO_TARGET}")
    elseif(DEFINED CACHE{_NROS_RUST_TARGET} AND NOT "$CACHE{_NROS_RUST_TARGET}" STREQUAL "")
        set(${_out} "$CACHE{_NROS_RUST_TARGET}" PARENT_SCOPE)
        return()
    elseif(DEFINED CACHE{Rust_CARGO_TARGET_CACHED} AND NOT "$CACHE{Rust_CARGO_TARGET_CACHED}" STREQUAL "")
        set(_t "$CACHE{Rust_CARGO_TARGET_CACHED}")
    elseif(DEFINED CACHE{_CORROSION_RUST_CARGO_TARGET} AND NOT "$CACHE{_CORROSION_RUST_CARGO_TARGET}" STREQUAL "")
        set(_t "$CACHE{_CORROSION_RUST_CARGO_TARGET}")
    endif()

    if(_t STREQUAL "")
        # No Corrosion in this configure (a pure C++ consumer can reach the
        # codegen path without it). Ask rustc for its own host triple.
        nros_rust_tool(_nros_rustc rustc)
        execute_process(
            COMMAND "${_nros_rustc}" -vV
            OUTPUT_VARIABLE _vv
            RESULT_VARIABLE _rc
            ERROR_QUIET
            OUTPUT_STRIP_TRAILING_WHITESPACE)
        if(_rc EQUAL 0 AND _vv MATCHES "host:[ \t]*([^\n\r]+)")
            string(STRIP "${CMAKE_MATCH_1}" _t)
        endif()
    endif()

    if(_t STREQUAL "")
        # Fail loudly rather than fall back to the implicit spelling: a silent
        # fallback is how this split became invisible in the first place.
        message(FATAL_ERROR
            "nano-ros: cannot determine the cargo target triple. Neither "
            "Rust_CARGO_TARGET nor Corrosion's cached copy is set, and "
            "`rustc -vV` did not report a host. Set -DRust_CARGO_TARGET=<triple>.")
    endif()

    # Rewritten on every resolution that got here, so the memo tracks the
    # authoritative answer instead of freezing the first one (issue 0553).
    set(_NROS_RUST_TARGET "${_t}" CACHE INTERNAL
        "cargo target triple for nano-ros' own cargo custom commands (phase-340 W3)")
    set(${_out} "${_t}" PARENT_SCOPE)
endfunction()

# _nros_ffi_cargo_args(<out_var> MANIFEST <path> TARGET_DIR <path> PROFILE <name>
#     RUST_TARGET <triple> [TARGET_IN_CONFIG] [BUILD_STD <comma-list>])
#
# Assemble the `cargo <args>` for building an FFI staticlib crate (everything
# AFTER the optional `+<toolchain>` prefix, which the caller prepends). Shared
# skeleton: `build --manifest-path … --target-dir …` plus, conditionally:
#   PROFILE     `dev` → no flag (cargo's default debug); `release` → --release;
#               anything else (e.g. nros-relwithdebinfo) → --profile <name>.
#   RUST_TARGET the triple. REQUIRED and non-empty — see below.
#   TARGET_IN_CONFIG
#               the crate's own `.cargo/config.toml` already sets
#               `[build] target`, so do NOT pass `--target` as well (cargo would
#               see it twice). RUST_TARGET is still required, because the
#               ARTIFACT still lands under `<target-dir>/<triple>/<profile>/`
#               and the caller has to spell that path.
#   BUILD_STD   non-empty → -Z build-std=<comma-list> (tier-2/3 embedded triples
#               that ship no precompiled std).
# Toolchain pinning differs per consumer (canonical `+<tc>` prefix + .cargo/
# config.toml; zephyr rust-toolchain.toml), so it stays in each generator.
#
# WHY AN EMPTY RUST_TARGET IS FATAL (phase-340 W3)
#
# It used to mean "host build — omit --target", and that made this helper the
# one place in the repo that could emit cargo's IMPLICIT host spelling. Implicit
# and explicit are different cargo identities on the same machine and share
# nothing, not even through sccache (0 hits / 62 misses, measured) — while
# corrosion, which builds the rest of the same cmake tree, always passes
# `--target`. So "no triple" is not a mode, it is an unanswered question, and
# `_nros_resolve_rust_target()` above answers it for every caller. Failing here
# is what keeps the next generator from quietly re-opening the split.
function(_nros_ffi_cargo_args _out)
    cmake_parse_arguments(_A "TARGET_IN_CONFIG" "MANIFEST;TARGET_DIR;PROFILE;RUST_TARGET;BUILD_STD" "" ${ARGN})
    set(_args build --manifest-path "${_A_MANIFEST}" --target-dir "${_A_TARGET_DIR}")
    if(_A_PROFILE STREQUAL "dev")
        # cargo's default profile — no flag
    elseif(_A_PROFILE STREQUAL "release")
        # profile-literal-ok: flag mapping — the dev/release/custom translation of the RESOLVED profile
        list(APPEND _args --release)
    elseif(_A_PROFILE)
        list(APPEND _args --profile ${_A_PROFILE})
    endif()
    # Truthiness guards (not `STREQUAL ""`): an omitted/empty one-value keyword
    # leaves _A_<K> UNDEFINED, and `_A_K STREQUAL ""` would then compare the
    # literal string "_A_K" (auto-deref of an unset var is the name) → non-empty
    # → branch fires with an empty value, emitting a bare `--target` / `-Z
    # build-std=`. `if(_A_K)` derefs and treats unset/empty as false.
    if(NOT _A_RUST_TARGET)
        # phase-340 W3.
        message(FATAL_ERROR
            "_nros_ffi_cargo_args: RUST_TARGET is required and must name a "
            "triple. Resolve it with _nros_resolve_rust_target() — a host "
            "build spells its triple explicitly here, like corrosion does.")
    endif()
    if(NOT _A_TARGET_IN_CONFIG)
        list(APPEND _args --target ${_A_RUST_TARGET})
    endif()
    if(_A_BUILD_STD)
        list(APPEND _args -Z "build-std=${_A_BUILD_STD}")
    endif()
    set(${_out} "${_args}" PARENT_SCOPE)
endfunction()


# _nros_is_zephyr(<out>)
#
# ONE answer to "am I configuring inside a Zephyr build?" (issue 0326).
#
# The naive `if(NROS_PLATFORM STREQUAL "zephyr")` is a trap.
# `nano_rosConfig.cmake` sets `NROS_PLATFORM` as a PLAIN, directory-scoped
# variable in whatever scope called `find_package(nano_ros)`, so every
# `add_subdirectory`'d node/component package that does not itself call
# `find_package` evaluates it UNSET — cmake then compares the literal string
# "NROS_PLATFORM" against "zephyr", the test is false, and the branch
# silently takes the non-Zephyr path. (`if(X)` truthiness is the safe idiom;
# a bare STREQUAL against a possibly-unset var is not.)
#
# Issue 0282 fixed ONE of six identical guards and, in doing so, introduced a
# second spelling of the check — so the tree carried two idioms across six
# sites. This helper is that second idiom, promoted to the single definition,
# and the `ZEPHYR_BASE` arm is why it is preferred over merely promoting
# `NROS_PLATFORM` to a cache var: it also covers a Zephyr build that never
# routed through nano_rosConfig's platform arm.
function(_nros_is_zephyr _out)
    if(TARGET app AND (DEFINED ZEPHYR_BASE OR NROS_PLATFORM STREQUAL "zephyr"))
        set(${_out} TRUE PARENT_SCOPE)
    else()
        set(${_out} FALSE PARENT_SCOPE)
    endif()
endfunction()

# _nros_zephyr_claim_app_program(<program> <who>)
#
# Issue 2746 -- a west build is ONE Zephyr image: one `app` target, linked
# whole-archive into one `zephyr.elf`, so it holds one `main`. Every road that
# puts a program into `app` (a `nano_ros_entry`, which every
# `nano_ros_add_executable` reaches, and a registered component's carrier)
# claims it here first. A second, DIFFERENT program is refused at configure,
# naming both, where it used to fail at link with `multiple definition of
# `main'`. The same program reached twice (a re-run, or one program by two
# roads) passes. GLOBAL, because `app` is: a package registered from its own
# subdirectory adds to the same image.
function(_nros_zephyr_claim_app_program _program _who)
    get_property(_prev GLOBAL PROPERTY _NROS_ZEPHYR_APP_PROGRAM)
    get_property(_prev_who GLOBAL PROPERTY _NROS_ZEPHYR_APP_PROGRAM_WHO)
    if(_prev AND NOT _prev STREQUAL "${_program}")
        message(FATAL_ERROR
            "${_who}: this Zephyr build already has the program `${_prev}` "
            "(${_prev_who}), and `${_program}` would be a second. Zephyr builds one "
            "program per package: a west build is one image with one `main`. Split "
            "the package, so each program is its own package and its own image. "
            "Building several programs from one Zephyr package, each as its own "
            "image, is planned.")
    endif()
    set_property(GLOBAL PROPERTY _NROS_ZEPHYR_APP_PROGRAM "${_program}")
    set_property(GLOBAL PROPERTY _NROS_ZEPHYR_APP_PROGRAM_WHO "${_who}")
endfunction()

# phase-400 W5.a — WHERE the per-build nros config headers land.
#
# `nros-{c,cpp}`'s build script writes them under `$CARGO_TARGET_DIR`, and every
# consumer below (three `zephyr_include_directories`, four `OBJECT_DEPENDS` file
# edges) used to spell that as the LITERAL `${CMAKE_BINARY_DIR}/nros-rust`. The
# two agree only because `nros_cargo_build()` happens to choose that path, so
# the literal is a copy of a decision made in another file — and the moment the
# cargo dir moves (W5's shared group) the include path points at a directory
# nothing populates. That is issue 0834's shape: a mirror no re-run repairs.
#
# So the writer publishes `NROS_GENERATED_HEADER_DIR` (`nros_resolve_cargo_dirs()`
# in zephyr/cmake/nros_cargo_build.cmake, resolved ONCE and cached like
# `nros_resolve_knobs()`) and the readers ask for it here. The fallback keeps
# every non-Zephyr caller — and any configure that reaches a consumer before the
# Zephyr module loads — on exactly the path they had.
#
# Note it is deliberately NOT the cargo target dir, which that same function
# resolves alongside it under a different name: W5.c shares the cargo dir across
# images, and these headers must stay per-image when it does.
#
# Only the ROOT workspace matters: these headers come from `nros-c` / `nros-cpp`,
# which are always members of the nros workspace, never of a generated one. The
# `nros-rust-ws-<name>` branch that issue 0616 added for foreign roots produces
# no headers and therefore needs no accessor.
function(_nros_generated_header_dir _out)
    if(NROS_GENERATED_HEADER_DIR)
        set(${_out} "${NROS_GENERATED_HEADER_DIR}" PARENT_SCOPE)
    else()
        set(${_out} "${CMAKE_BINARY_DIR}/nros-rust" PARENT_SCOPE)
    endif()
endfunction()

# ---------------------------------------------------------------------------
# nros_language_of_sources(<out_var> CONTEXT <who> SOURCES <files…>)
#                                                        (phase-469 S3)
#
# WHICH LANGUAGE COMPILES THIS SOURCE LIST — asked, not re-derived.
#
# The answer is `c`, `cpp`, `rust`, or EMPTY when the list settles nothing (no
# sources, or only files that carry no language: headers, assembly, a generator
# expression). The caller owns the default it applies to the empty answer, and
# must state it out loud — see the three call sites, which do not agree on it
# and never did.
#
# ## Why this is a CLI query and not a cmake table
#
# There were THREE independent copies of this inference — `_nros_infer_lang()`
# here in the verbs, an inline loop in `nano_ros_entry()`, and a third in
# `nano_ros_node_register()` — plus two more in Rust
# (`orchestration::workspace::language_from_sources`, `cmd::build`'s `has_cpp`).
# A cmake helper would have collapsed the three and left the Rust readers
# deriving the same answer from their own tables, which is the shape issue 1062
# already shipped once: two language readers disagreeing, "and the loser is a
# silent C". `nros_lang::Language::of_sources` is the one producer, reachable by
# both sides.
#
# The three copies did NOT agree, which is the concrete argument:
#
#   * `_nros_infer_lang` / `nano_ros_entry`: any C++ extension wins, else `c`.
#     A `.zig`, a `Cargo.toml`, a `.h` — all silently `c`.
#   * `nano_ros_node_register`: anything whose extension is not exactly `.c`
#     wins as `CPP`. The same three tokens — silently `cpp`.
#
# So one unmapped spelling was C to two readers and C++ to the third. The query
# REFUSES it instead, naming the path.
#
# ## Why the tool becomes a configure dependency
#
# Issue 1018's rule, and it applies for `rmw-dispatch`'s reason rather than for
# a generated file's: this query emits no file, but its answer is BAKED INTO
# `build.ninja` — the target's `LINKER_LANGUAGE`, which runtime umbrella it
# links, which entry pack renders its TU. That outlives the configure exactly
# the way generated code does, so `nros_codegen_tool_reconfigure()` is called
# here, ONCE, for every caller. `check-codegen-tool-reconfigure` sees the
# `codegen` verb in this file and demands it.
# ---------------------------------------------------------------------------
function(nros_language_of_sources _out)
    cmake_parse_arguments(_NLS "" "CONTEXT" "SOURCES" ${ARGN})
    if(NOT _NLS_CONTEXT)
        set(_NLS_CONTEXT "nano-ros")
    endif()
    # No sources settles nothing, and it needs no process to say so. The
    # callers' historical defaults for this case differ, so the answer must be
    # the EMPTY one rather than either of them.
    if(NOT _NLS_SOURCES)
        message(VERBOSE
            "nano-ros: ${_NLS_CONTEXT}: source language unresolved (no sources)")
        set(${_out} "" PARENT_SCOPE)
        return()
    endif()
    nros_resolve_cli(_nls_cli CONTEXT "${_NLS_CONTEXT}")
    set(_nls_args codegen source-language)
    foreach(_src IN LISTS _NLS_SOURCES)
        list(APPEND _nls_args --source "${_src}")
    endforeach()
    execute_process(
        COMMAND "${_nls_cli}" ${_nls_args}
        RESULT_VARIABLE _nls_rc
        OUTPUT_VARIABLE _nls_out
        ERROR_VARIABLE _nls_err
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    # The refusal direction. An unmapped spelling used to become `c` or `cpp`
    # depending on which copy read it; it is a configure FATAL_ERROR now.
    if(NOT _nls_rc EQUAL 0)
        message(FATAL_ERROR
            "${_NLS_CONTEXT}: `nros dev codegen source-language` could not name the "
            "language of these sources (rc=${_nls_rc}).\n"
            "  sources: ${_NLS_SOURCES}\n"
            "  ${_nls_err}\n"
            "State the language explicitly (LANG / LANGUAGE) if the list is "
            "correct.")
    endif()
    if(NOT _nls_out MATCHES "language=([A-Za-z0-9_]+)")
        message(FATAL_ERROR
            "${_NLS_CONTEXT}: `nros dev codegen source-language` reported no "
            "language:\n${_nls_out}")
    endif()
    # Reported at VERBOSE because "which language did this verb pick, and did it
    # read the list or fall back?" had no answer at all before — three copies,
    # none of which said anything. `cmake --log-level=VERBOSE` prints it; a
    # normal configure is unchanged.
    message(VERBOSE
        "nano-ros: ${_NLS_CONTEXT}: source language ${CMAKE_MATCH_1}")
    if(CMAKE_MATCH_1 STREQUAL "unresolved")
        set(${_out} "" PARENT_SCOPE)
    else()
        set(${_out} "${CMAKE_MATCH_1}" PARENT_SCOPE)
    endif()
    # Issue 1018 — the answer is baked into build.ninja, so a rebuilt `nros`
    # must re-run the configure that asked. One spelling, at the one call site.
    nros_codegen_tool_reconfigure("${_nls_cli}")
endfunction()


# _nros_resolve_codegen_tool(<cache_var_name>)
#
# Ensure the named cache var holds a valid path to the `nros` CLI (the codegen
# tool). Drops a stale cached path (one that no longer EXISTS — but not a
# generator-expression `$<…>` placeholder a cross-compile pre-set may use), then
# find_program on PATH + $NROS_HOME/bin + ~/.nros/bin, FATAL if absent, cache
# INTERNAL. Each generator runs its OWN pre-checks first (zephyr: west `-D`
# pre-set + Kconfig CONFIG_NROS_CODEGEN_TOOL; canonical: profile var) which may
# pre-populate the var — then calls this for the shared find/validate/cache. The
# cache-var name is a PARAMETER because the two trees use distinct names
# (`_NANO_ROS_CODEGEN_TOOL` vs `_NROS_ZEPHYR_CODEGEN_TOOL`, the latter read by
# nros_find_interfaces.cmake) — they must NOT be unified.
function(_nros_resolve_codegen_tool _cv)
    if(${_cv} AND NOT "${${_cv}}" MATCHES "^\\$<" AND NOT EXISTS "${${_cv}}")
        message(STATUS "Cached nros CLI no longer exists: ${${_cv}}; re-detecting")
        unset(${_cv} CACHE)
        unset(${_cv})
    endif()
    if(NOT ${_cv})
        # issue #219 — delegate the search to the shared resolver (OPTIONAL:
        # this function owns the richer FATAL text with the -D/Kconfig hints).
        nros_resolve_cli(_found OPTIONAL)
        if(_found)
            set(${_cv} "${_found}")
        endif()
        if(NOT ${_cv})
            # Phase 218: the CLI is built in-tree.
            message(FATAL_ERROR
                "nros (codegen tool) not found on PATH or in ~/.nros/bin. nano-ros "
                "builds the `nros` CLI in-tree from packages/cli/:\n"
                "  ./scripts/bootstrap.sh && source ./activate.sh   (contributors: just setup-cli)\n"
                "or pre-set the cache var: -D${_cv}=<path-to-nros> (Zephyr also "
                "accepts prj.conf CONFIG_NROS_CODEGEN_TOOL / west "
                "-D_NANO_ROS_CODEGEN_TOOL=<path>).")
        endif()
        message(STATUS "Found nros CLI: ${${_cv}}")
    endif()
    # Cache unconditionally — a caller pre-check may have set the var PLAIN (e.g.
    # zephyr's Kconfig CONFIG_NROS_CODEGEN_TOOL); persist it so a re-configure
    # doesn't lose it. Re-caching an already-cached value is a no-op.
    set(${_cv} "${${_cv}}" CACHE INTERNAL "Path to nros CLI" FORCE)
endfunction()

# _nros_resolve_interface_file(<target> <relpath> <out_var> [BUNDLED_PREFIX <p>])
#
# Resolve a ROS interface file in tiers, setting <out_var> (caller scope) to the
# path or NOTFOUND:
#   0. absolute <relpath> (pass through if it EXISTS)
#   1. local      ${CMAKE_CURRENT_SOURCE_DIR}/<relpath>
#   2. ament      <p>/share/<target>/<relpath> for each AMENT_PREFIX_PATH entry
#   3. bundled    <BUNDLED_PREFIX>/share/nano-ros/interfaces/<target>/<relpath>
#                 (only when BUNDLED_PREFIX is given)
# `CMAKE_CURRENT_SOURCE_DIR` is the consumer's directory scope (a function does
# not change it), matching the per-generator resolvers this replaces. The
# bundled tier is opt-in via the prefix so a tree without one simply skips it.
function(_nros_resolve_interface_file target relpath out_var)
    cmake_parse_arguments(_R "" "BUNDLED_PREFIX" "" ${ARGN})
    set(${out_var} "NOTFOUND" PARENT_SCOPE)
    if(IS_ABSOLUTE "${relpath}")
        if(EXISTS "${relpath}")
            set(${out_var} "${relpath}" PARENT_SCOPE)
        endif()
        return()
    endif()
    set(_local "${CMAKE_CURRENT_SOURCE_DIR}/${relpath}")
    if(EXISTS "${_local}")
        set(${out_var} "${_local}" PARENT_SCOPE)
        return()
    endif()
    if(DEFINED ENV{AMENT_PREFIX_PATH})
        string(REPLACE ":" ";" _ament_paths "$ENV{AMENT_PREFIX_PATH}")
        foreach(_prefix ${_ament_paths})
            set(_cand "${_prefix}/share/${target}/${relpath}")
            if(EXISTS "${_cand}")
                set(${out_var} "${_cand}" PARENT_SCOPE)
                return()
            endif()
        endforeach()
    endif()
    if(_R_BUNDLED_PREFIX)
        set(_cand "${_R_BUNDLED_PREFIX}/share/nano-ros/interfaces/${target}/${relpath}")
        if(EXISTS "${_cand}")
            set(${out_var} "${_cand}" PARENT_SCOPE)
            return()
        endif()
        # issue 0663 — tier 4, the SOURCE tree. The bundled tier above names an
        # INSTALLED layout (`share/nano-ros/interfaces/`), which a checkout does
        # not have: in-tree the same files ship at `packages/cli/interfaces/`.
        # So on a host with no ROS, `std_msgs/msg/String.msg` resolved nowhere
        # and every CycloneDDS fixture that generates interfaces through cmake
        # failed — while the files sat in the repo being searched. The compat
        # stub `_NrosFindRosMsgPackage.cmake` already knew this location; the
        # tier list did not.
        set(_cand "${_R_BUNDLED_PREFIX}/packages/cli/interfaces/${target}/${relpath}")
        if(EXISTS "${_cand}")
            set(${out_var} "${_cand}" PARENT_SCOPE)
            return()
        endif()
    endif()
endfunction()

# nros_find_interfaces([PACKAGE_XML <path>] [LANGUAGE C|CPP] [SKIP_INSTALL]
#                      [ROS_EDITION <e>])
#
# High-level package.xml-SSoT entry: read the consumer's package.xml, resolve
# the transitive interface closure via `nros dev codegen resolve-deps`, then
# `nros_generate_interfaces()` each resolved package in topological order. The
# generate call resolves to WHICHEVER generator the build loaded (canonical =
# standalone lib; zephyr = emit-into-`app`) — the function itself is
# platform-agnostic, which is why it lives in the shared core (Phase 246, was a
# near-identical copy in cmake/NanoRosGenerateInterfaces.cmake and
# zephyr/cmake/nros_find_interfaces.cmake).
#
# DEPRECATED for new code (Phase 210.E.4) — prefer nros_workspace_interfaces()
# for a workspace + upstream-shape find_package(<pkg>) per package. Kept for
# back-compat.
function(nros_find_interfaces)
    cmake_parse_arguments(_ARG "SKIP_INSTALL" "PACKAGE_XML;LANGUAGE;ROS_EDITION;CODEGEN_CONFIG" "" ${ARGN})

    if(NOT DEFINED _ARG_PACKAGE_XML OR _ARG_PACKAGE_XML STREQUAL "")
        set(_ARG_PACKAGE_XML "${CMAKE_CURRENT_SOURCE_DIR}/package.xml")
    endif()
    if(NOT EXISTS "${_ARG_PACKAGE_XML}")
        message(FATAL_ERROR "nros_find_interfaces: package.xml not found at ${_ARG_PACKAGE_XML}")
    endif()
    if(NOT DEFINED _ARG_LANGUAGE OR _ARG_LANGUAGE STREQUAL "")
        set(_ARG_LANGUAGE "CPP")
    endif()
    # phase-405 W3 — this used to default straight to the literal, skipping
    # NROS_ROS_EDITION entirely, so `nros_find_interfaces` ignored a
    # workspace's declared edition while its sibling nros_generate_interfaces
    # honoured it. One workspace, two editions, one build.
    _nros_resolve_ros_edition("${_ARG_ROS_EDITION}" _ARG_ROS_EDITION)

    # Codegen tool: each generator resolved it into its own cache var at include
    # time. Try the Zephyr var first, then the canonical — robust whichever
    # generator is loaded (the two names must stay distinct; see
    # _nros_resolve_codegen_tool).
    set(_codegen_tool "${_NROS_ZEPHYR_CODEGEN_TOOL}")
    if(NOT _codegen_tool)
        set(_codegen_tool "${_NANO_ROS_CODEGEN_TOOL}")
    endif()
    if(NOT _codegen_tool)
        message(FATAL_ERROR
            "nros_find_interfaces: nros CLI not resolved — include the "
            "nano-ros interface generator first (NanoRosGenerateInterfaces.cmake "
            "or zephyr/cmake/nros_generate_interfaces.cmake).")
    endif()

    # 1. Resolve the transitive interface closure (configure time). Emits a cmake
    #    script setting `_NROS_RESOLVED_PACKAGES` + per-pkg `_NROS_RESOLVED_<pkg>_FILES`.
    #    Phase 293 / issue #212 — thread the workspace interface search path
    #    (a cmake VAR at the workspace root; the CLI reads the ENV) into the
    #    child so `resolve-deps` sees workspace-local msg packages exactly like
    #    the cmake smart-stub does. A caller-exported ENV wins (matches the
    #    stub's env-beats-nothing layering): only inject when no env is set.
    nros_codegen_env_prefix(_resolve_env_prefix)
    set(_resolve_output "${CMAKE_CURRENT_BINARY_DIR}/_nros_resolved_deps.cmake")
    execute_process(
        COMMAND ${_resolve_env_prefix} "${_codegen_tool}" dev codegen resolve-deps
                --package-xml "${_ARG_PACKAGE_XML}"
                --output-cmake "${_resolve_output}"
        RESULT_VARIABLE _result
        ERROR_VARIABLE _stderr)
    if(NOT _result EQUAL 0)
        message(FATAL_ERROR "nros-codegen resolve-deps failed (exit ${_result}):\n${_stderr}")
    endif()
    include("${_resolve_output}")
    if(NOT _NROS_RESOLVED_PACKAGES)
        message(WARNING "nros_find_interfaces: no interface packages resolved from ${_ARG_PACKAGE_XML}")
        return()
    endif()

    # 2. Generate each resolved package in topo order. Pass ALL already-processed
    #    packages as DEPENDENCIES (a superset of the transitive closure) so the
    #    C++ FFI include!() chain sees every cross-package type; the C path
    #    ignores the surplus.
    #
    # Issue 0277 note: the mixed-subset diagnosis that lived here (two
    # superset archives on one link line) is obsolete by construction under
    # the per-package-crate design — any combination of interface archives
    # links; later find_interfaces calls with new pkgs just build more
    # per-pkg crates. The NROS_FIND_INTERFACES_RESOLVED property and its
    # warning are retired with the superset machinery.
    #    phase-306 W1 (issue 0253): every package builds its OWN FFI crate. The
    #    split types/exports closure (`_nros_collect_rs_closure`) guarantees a
    #    crate exports only its own `nros_cpp_*` symbols — dependency TYPES are
    #    included, dependency EXPORTS are not — so any combination of interface
    #    archives on one link line resolves cleanly. The former topo-last
    #    superset-archive routing (NO_FFI_CRATE) is retired.
    set(_all_preceding_pkgs "")
    foreach(_pkg ${_NROS_RESOLVED_PACKAGES})
        set(_skip "")
        if(_ARG_SKIP_INSTALL)
            set(_skip "SKIP_INSTALL")
        endif()
        # phase-403 -- forward the codegen config to each generated package.
        #
        # Without this a consumer cannot bound a STOCK ROS type. Config
        # discovery walks up from the .msg SOURCE, which for std_msgs is
        # /opt/ros/<distro>/share/std_msgs, so an nros-codegen.toml in the
        # consumer's own tree is never found. nros_generate_interfaces has
        # accepted CODEGEN_CONFIG since phase-246; nros_find_interfaces, which
        # is the entry point a consumer actually calls, did not pass it on --
        # so the cap mechanism worked and was unreachable from a real build.
        #
        # Measured on an island entry with two capped stock strings: 46 of 84
        # types bounded without this, 60 with it.
        set(_cfg)
        if(DEFINED _ARG_CODEGEN_CONFIG AND NOT _ARG_CODEGEN_CONFIG STREQUAL "")
            set(_cfg CODEGEN_CONFIG "${_ARG_CODEGEN_CONFIG}")
        endif()
        nros_generate_interfaces(${_pkg}
            ${_NROS_RESOLVED_${_pkg}_FILES}
            DEPENDENCIES ${_all_preceding_pkgs}
            LANGUAGE ${_ARG_LANGUAGE}
            ROS_EDITION ${_ARG_ROS_EDITION}
            ${_cfg}
            ${_skip})
        # Re-export per-package vars to the caller (canonical sets all of these;
        # the zephyr generator only sets GENERATED_RS_FILES — the rest re-export
        # empty, harmless).
        set(${_pkg}_INCLUDE_DIRS "${${_pkg}_INCLUDE_DIRS}" PARENT_SCOPE)
        set(${_pkg}_LIBRARIES "${${_pkg}_LIBRARIES}" PARENT_SCOPE)
        set(${_pkg}_GENERATED_HEADERS "${${_pkg}_GENERATED_HEADERS}" PARENT_SCOPE)
        set(${_pkg}_GENERATED_SOURCES "${${_pkg}_GENERATED_SOURCES}" PARENT_SCOPE)
        set(${_pkg}_GENERATED_RS_FILES "${${_pkg}_GENERATED_RS_FILES}" PARENT_SCOPE)
        list(APPEND _all_preceding_pkgs "${_pkg}")
    endforeach()

    # 3. phase-403 W8 (issue 0940) -- compose the bound inventories the generators
    #    just produced and DERIVE the size knobs from them.
    #
    #    This is the reader the inventory never had. Before it, the numbers were
    #    exported over three transports and every consumer downstream invented a
    #    substitute: `NROS_ENTITY_MAX_LARGE_SUBSCRIBERS` and `NROS_SUBSCRIBER_LARGE_SIZE`
    #    were read off generated C++ headers BY EYE -- headers that state an
    #    ESTIMATE, not a bound (W6).
    #
    #    HERE and not in `nros_generate_interfaces()` because the answer is a
    #    property of the whole linked closure: one package's largest type is not
    #    the image's. This function is the only place that knows the closure.
    #
    #    The result is written to one image-wide file. A consumer reads THAT,
    #    never these variables -- the readers run in other files at other points
    #    of the configure, where a function-scoped variable does not reach.
    #
    #    phase-403 step 1 -- and the ENTITY inventory is the second input, so
    #    the three PAYLOAD-CLASS knobs derive over the types this image actually
    #    RECEIVES rather than over everything it links. On the island that is
    #    the difference between a small class set by a `std_msgs/Float64MultiArray`
    #    nothing subscribes to and one set by the largest type that is.
    #
    #    ORDERING, stated rather than assumed. The entity inventory is composed
    #    by `nano_ros_entry()`, which runs LATER in a configure than this does --
    #    it has to, because it is the first point after every
    #    `nano_ros_node_register()`. So the fragment read here is the one the
    #    PREVIOUS configure wrote, which is exactly the lag the Zephyr knob
    #    resolver already has against this file.
    #
    #    Issue 0991 -- that lag used to be described here as closing itself
    #    through `CMAKE_CONFIGURE_DEPENDS` plus a write-if-changed producer. It
    #    never did (`build.ninja` is written AFTER the fragment), and the fixed
    #    point that did close it (a future-dated fragment) is deleted
    #    (phase-530 W7, RFC-0120 D5). Nothing here needs it:
    #
    #    * on the Zephyr road the knob resolver READ both fragments before this
    #      ran -- seeded by `nros configure` -- and this derivation is held to
    #      the bounds seed at the end of the configure (`nros_promise_check`
    #      below; the resolver registered the fragment);
    #    * on the CMake roads nothing reads the bounds fragment at configure
    #      time at all: the payload classes reach cargo through the sizing
    #      descriptor.
    #
    #    This function READS the entity fragment (the payload-class join below
    #    composes over it), but its output has a configure-time consumer only on
    #    Zephyr, where the loaders registered both fragments. So it registers
    #    nothing itself: a seeded fragment is held to its seed by
    #    `nros_promise_seeded`, and the entity fragment's flush consumers
    #    register themselves.
    nros_entity_inventory_knobs_file(_entity_knobs)
    # phase-439 W2 (RFC-0094 D1) -- prefer the resolve phase's answer over a
    # placeholder. Same reason as the Zephyr loader: this reader runs before the
    # producer, so on a clean build dir the placeholder is what costs the extra
    # configure. No-op when no resolve phase ran.
    nros_resolved_seed_entity_inventory("${_entity_knobs}")
    nros_entity_inventory_seed_knobs_file("${_entity_knobs}")
    set_property(DIRECTORY APPEND PROPERTY
        CMAKE_CONFIGURE_DEPENDS "${_entity_knobs}")
    nros_message_bounds_knobs_file(_bounds_knobs)
    # Where the Zephyr knob resolver read this file during
    # `find_package(Zephyr)`, the derivation below is held to what it read
    # (RFC-0120 D5): at the end of the configure, after the LAST producer call,
    # because an earlier call sees fewer tables and legitimately differs.
    nros_promise_snapshot("${_bounds_knobs}" _bounds_before)
    nros_derive_message_bound_knobs(
        OUTPUT_FILE "${_bounds_knobs}"
        ENTITY_INVENTORY "${_entity_knobs}")
    nros_promise_check("${_bounds_knobs}" "${_bounds_before}"
        LABEL "this image's derived message-bound sizes")
    # Issue 2504 -- this composed over the entity fragment as it stood, which on
    # a fresh build dir is a placeholder: the entity composer runs later in the
    # configure. Record where the answer went and what it read, so that composer
    # re-derives it once it has written the inventory
    # (`nros_entity_inventory_recompose_bounds`). Otherwise this configure leaves
    # a bounds answer over the placeholder, the next one moves it, and an
    # unseeded configure needs a third pass.
    set_property(GLOBAL PROPERTY NROS_MESSAGE_BOUNDS_COMPOSED_OUTPUT "${_bounds_knobs}")
    set_property(GLOBAL PROPERTY NROS_MESSAGE_BOUNDS_COMPOSED_OVER "${_entity_knobs}")
    set(NROS_MESSAGE_BOUNDS_STATUS "${NROS_MESSAGE_BOUNDS_STATUS}" PARENT_SCOPE)
    set(NROS_MESSAGE_BOUNDS_REASON "${NROS_MESSAGE_BOUNDS_REASON}" PARENT_SCOPE)
    set(NROS_MESSAGE_BOUNDS_BASIS "${NROS_MESSAGE_BOUNDS_BASIS}" PARENT_SCOPE)
    set(NROS_MESSAGE_BOUNDS_PAYLOAD_STATUS
        "${NROS_MESSAGE_BOUNDS_PAYLOAD_STATUS}" PARENT_SCOPE)
    set(NROS_MESSAGE_BOUNDS_PAYLOAD_REASON
        "${NROS_MESSAGE_BOUNDS_PAYLOAD_REASON}" PARENT_SCOPE)
endfunction()
