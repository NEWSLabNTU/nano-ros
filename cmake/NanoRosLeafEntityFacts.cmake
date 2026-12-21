# NanoRosLeafEntityFacts.cmake — issue 1142 (phase-412 W5): a STANDALONE CMake
# leaf sizes its pools from its own declaration instead of a guess.
#
# THE GAP THIS CLOSED. A copy-out project (`find_package(nano_ros)` +
# `nano_ros_add_executable`) has no bringup and no SystemModel, so the model
# roads never reach it, it is not a Zephyr image, and it is not a cargo leaf.
# Its pools were sized from `if hosted { 32 } else { 8 }`, a guess by
# construction; issue 1028 measured what a wrong guess on a sibling path costs
# (142,336 B of `.bss` on an image with zero queryables).
#
# THE ANSWER IS RFC-0098 D3/D8: the leaf states its board in `system.toml`,
# and a component the host cannot probe DECLARES its entities there --
# `entities = [...]` in the `EntityDecl::parse` grammar, or `"census"` (issue
# 1556). This module is the CMake side of reading that.
#
# NOTHING IS DERIVED HERE. Since phase-486 the declaration reaches the
# consumers through ONE carrier, the leaf's SIZING DESCRIPTOR
# (`nros dev image sizing-descriptor --from-leaf`, phase-457 W0.b), which applies the
# model road's own counting rules and states the node count and the runtime's
# service families (`[image] model_nodes`, `infra_families`). The
# `nros ws entity-facts --leaf` verb and the `NROS_DECLARED_*` fold it fed are
# retired: a second carrier of one fact is how two roads come to size one image
# two ways.
#
# A DEFAULT, NEVER AN OVERRIDE. The consuming build scripts read the descriptor
# as a DEFAULT: an image that states `ZPICO_MAX_QUERYABLES` still wins, and the
# zenoh build refuses a stated value below the derived FLOOR rather than
# silently lowering the pool (`check_queryable_override`).

include_guard(GLOBAL)

include("${CMAKE_CURRENT_LIST_DIR}/NanoRosEntityFacts.cmake")
# phase-457 W0.b — `nros_sizing_descriptor_from_leaf`. Included at FILE scope and
# not inside the function: `CMAKE_CURRENT_LIST_DIR` inside a function frame is a
# footgun this tree has already paid for (a plain `set(_X_DIR
# ${CMAKE_CURRENT_LIST_DIR})` in a function broke every freertos workspace
# member's `configure_file`), and the sibling include one line up is the pattern
# that works. Both modules are `include_guard(GLOBAL)`, so this costs nothing.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosSizingDescriptor.cmake")
# Issue 2086 -- `nros_leaf_census_take`, shared with the Zephyr module.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosLeafCensus.cmake")
# phase-530 W7 -- `nros_entity_inventory_knobs_file` and the promise module,
# for the leaf's entity seed below.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosEntityInventory.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosPromise.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosSystemInclude.cmake")  # issue 2587
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCliRows.cmake")  # issue #6364

# Issue 2043 — the program a HOST census build of a leaf runs, written as
# `<build>/nros/census-program.txt` at generate time:
#
#     executable=<target>=<path of its binary>
#     source=<a directory of the project, nano-ros's own excluded>
#
# A standalone leaf names its program with `nano_ros_add_executable` in its own
# `CMakeLists.txt`, which `nros dev image entity-census take --leaf` reads. A ported
# ament workspace does not: its executables are `ament_auto_add_executable` /
# `add_executable` calls in packages that sit outside the leaf directory (the
# workspace's `src/`). So the census build states them itself, and the package
# directories it lists are what the census is stale against.
#
# Armed only in the host census build (`NROS_LEAF_CENSUS_HOST`), which is the
# build the verb reads it from.
function(_nros_census_program_walk dir skip)
    get_property(_src DIRECTORY "${dir}" PROPERTY SOURCE_DIR)
    file(REAL_PATH "${_src}" _src)
    # nano-ros itself, and the nano-ros packages a port's `find_package`
    # brings in (`nros-diagnostic-updater`), are not the program: the binary
    # digest already covers what they compile into it. The leaf's own tree is,
    # always, even when the leaf sits inside a nano-ros checkout (an in-tree
    # fixture under `packages/testing`).
    file(REAL_PATH "${CMAKE_SOURCE_DIR}" _leaf)
    string(FIND "${_src}/" "${_leaf}/" _in_leaf)
    if(NOT _in_leaf EQUAL 0 AND (_src STREQUAL skip OR _src MATCHES "^${skip}/packages/"))
        return()
    endif()
    get_property(_tgts DIRECTORY "${dir}" PROPERTY BUILDSYSTEM_TARGETS)
    # Issue 2899 -- a workspace package the owned-entry census build added
    # for the entry (`_NROS_CENSUS_DEP_DIRS`) is part of the program's sources
    # and never one of its programs: the census runs the entry's executables.
    get_property(_dep_dirs GLOBAL PROPERTY _NROS_CENSUS_DEP_DIRS)
    if(_src IN_LIST _dep_dirs)
        set(_tgts "")
    endif()
    foreach(_t IN LISTS _tgts)
        get_target_property(_type ${_t} TYPE)
        if(_type STREQUAL "EXECUTABLE")
            set_property(GLOBAL APPEND PROPERTY _NROS_CENSUS_PROGRAM_LINES
                "executable=${_t}=$<TARGET_FILE:${_t}>")
        endif()
    endforeach()
    set_property(GLOBAL APPEND PROPERTY _NROS_CENSUS_PROGRAM_LINES "source=${_src}")
    get_property(_subs DIRECTORY "${dir}" PROPERTY SUBDIRECTORIES)
    foreach(_s IN LISTS _subs)
        _nros_census_program_walk("${_s}" "${skip}")
    endforeach()
endfunction()

function(_nros_census_program_write)
    get_property(_skip GLOBAL PROPERTY _NROS_CENSUS_PROGRAM_SKIP)
    set_property(GLOBAL PROPERTY _NROS_CENSUS_PROGRAM_LINES "")
    _nros_census_program_walk("${CMAKE_SOURCE_DIR}" "${_skip}")
    get_property(_lines GLOBAL PROPERTY _NROS_CENSUS_PROGRAM_LINES)
    list(JOIN _lines "\n" _text)
    file(GENERATE OUTPUT "${CMAKE_BINARY_DIR}/nros/census-program.txt"
        CONTENT "${_text}\n")
endfunction()

function(_nros_census_program_arm)
    get_property(_armed GLOBAL PROPERTY _NROS_CENSUS_PROGRAM_ARMED)
    if(_armed OR "$ENV{NROS_LEAF_CENSUS_HOST}" STREQUAL "")
        return()
    endif()
    set_property(GLOBAL PROPERTY _NROS_CENSUS_PROGRAM_ARMED TRUE)
    # nano-ros's own directory (and so every target under it) is not the
    # program: on the add_subdirectory road it is a subdirectory of the leaf.
    file(REAL_PATH "${NROS_REPO_DIR}" _skip)
    set_property(GLOBAL PROPERTY _NROS_CENSUS_PROGRAM_SKIP "${_skip}")
    cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}" CALL _nros_census_program_write)
endfunction()

# nros_record_leaf_entity_facts(<leaf-dir>)
#
# Write the sizing descriptor for what a standalone leaf's `system.toml`
# DECLARES. Call after `nano_ros_read_leaf_system()`, from the arm that already
# knows the leaf directory. (The name predates phase-486, when this also folded
# `NROS_DECLARED_*` facts.)
#
# SOFT ON EVERY ABSENCE: no `system.toml`, no CLI, a CLI that refuses -- each
# means "this configure has no leaf descriptor", the state every standalone
# leaf was already in. Except a census leaf whose census cannot answer, which
# has nothing else to size from and is FATAL (issue 1556).
#
# THE ONE THING IT IS LOUD ABOUT is a leaf that declares NOTHING, because that
# is the case a reader can act on and the case that otherwise looks identical
# to success. It names the file to edit and the key to add.
function(nros_record_leaf_entity_facts _dir)
    if(_dir STREQUAL "" OR NOT EXISTS "${_dir}/system.toml")
        return()
    endif()
    # `nros_resolve_cli` and NOT `_NANO_ROS_CODEGEN_TOOL` directly: this runs at
    # `find_package(nano_ros)` time, BEFORE the import that defines that cache
    # variable, so reading it here would find nothing on the very road this
    # module exists for. The shared resolver is the one that answers this early
    # (`nano_ros_read_leaf_system` is reached the same way, two lines up).
    if(NOT COMMAND nros_resolve_cli)
        return()
    endif()
    nros_resolve_cli(_nros OPTIONAL
        CONTEXT "nros_record_leaf_entity_facts (${_dir}/system.toml)")
    if(NOT _nros OR _nros STREQUAL "NOTFOUND" OR NOT EXISTS "${_nros}")
        return()
    endif()

    # Once per leaf directory. A configure can reach `find_package(nano_ros)`
    # several times (the verbs re-enter it), and folding the same declaration
    # twice is harmless only because the accumulator takes a MAX — relying on
    # that would be relying on an accident.
    string(MAKE_C_IDENTIFIER "NROS_LEAF_ENTITY_FACTS_MEMO__${_dir}" _memo)
    get_property(_seen GLOBAL PROPERTY ${_memo})
    if(_seen)
        return()
    endif()
    set_property(GLOBAL PROPERTY ${_memo} TRUE)

    # Issue 1556 -- `entities = "census"`: the leaf's entities are what its
    # program creates, read from its census. RFC-0120 D4 -- so are those of a
    # C/C++ cross leaf that states no `entities`. Asked of the CLI's one rule,
    # not grepped here: whether a failure below may degrade to the fallback
    # budget is a property of the leaf, and the CLI is what knows it.
    nros_leaf_census_source(_nros_leaf_census_word "${_nros}" "${_dir}")
    set(_nros_leaf_census_optin FALSE)
    if(_nros_leaf_census_word STREQUAL "census")
        set(_nros_leaf_census_optin TRUE)
    endif()

    if(_nros_leaf_census_optin)
        nros_leaf_census_take("${_nros}" "${_dir}")
    endif()
    if(_nros_leaf_census_optin)
        _nros_census_program_arm()
        # This configure read the census, so it depends on it -- through the
        # census's DIGEST and the build edge that refreshes it (phase-530 W6,
        # RFC-0120 D7): an added endpoint re-configures once, a body edit
        # never. (It named the census file itself, which re-ran on every
        # re-take.)
        nros_census_step(CLI "${_nros}" LEAF "${_dir}")
    endif()

    # phase-486 -- the leaf's facts reach its consumers through its SIZING
    # DESCRIPTOR only (phase-457 W0.b gave this road one; issues 1407 / 1378).
    # `nros ws entity-facts --leaf` and the fold it fed carried the last
    # `NROS_DECLARED_*` facts of this road -- the node count (retired in W9) and
    # the service families (retired with the verb) -- and the descriptor states
    # both (`[image] model_nodes`, `infra_families`).
    #
    # A census leaf has no other statement to fall back on, so a census that
    # cannot answer is FATAL here (issue 1556), as it was on the verb.
    #
    # The top-level `project()` is the entry name: a standalone leaf's runs
    # before its `find_package(nano_ros)`, so this is the name every other
    # per-entry artifact in this build dir is keyed by. `CMAKE_PROJECT_NAME`
    # and not `PROJECT_NAME`, because on the add_subdirectory road this runs
    # inside nano-ros's own `project()` (issue 2043).
    set(_nros_leaf_required "")
    if(_nros_leaf_census_optin)
        set(_nros_leaf_required REQUIRED)
    endif()
    #
    # phase-530 W7 (RFC-0120 D5, Ruling R37) -- and the leaf's ENTITY fragment,
    # from the same declaration, here: before everything that consumes it this
    # configure (the payload-class join in `nros_find_interfaces()` composes
    # over it; the entity-facts flush hands its counts to cargo). It is this leaf's seed -- what `west-leaf-sizing`
    # is for a Zephyr C/C++ leaf, the one composer both call -- so the readers
    # read it and the composer that reads only `nros-metadata.json`, which
    # cannot see a census, stands down rather than overwrite it.
    nros_entity_inventory_knobs_file(_nros_leaf_entity_frag)
    nros_sizing_descriptor_from_leaf(_nros_leaf_descriptor ${_nros_leaf_required}
        CLI       "${_nros}"
        LEAF      "${_dir}"
        ENTRY     "${CMAKE_PROJECT_NAME}"
        BUILD_DIR "${CMAKE_BINARY_DIR}"
        ENTITY_CMAKE "${_nros_leaf_entity_frag}")
    if(NOT "${_nros_leaf_descriptor_ENTITY_FRAGMENT}" STREQUAL "")
        set(_nros_leaf_basis "system.toml declaration")
        if(_nros_leaf_census_optin)
            set(_nros_leaf_basis "census")
        endif()
        nros_promise_seeded("${_nros_leaf_entity_frag}"
            "the leaf's ${_nros_leaf_basis} (`sizing-descriptor --from-leaf`)")
        set_property(GLOBAL PROPERTY NROS_ENTITY_INVENTORY_LEAF_SIZED "${_nros_leaf_basis}")
        message(STATUS
            "nano-ros: entity inventory from ${_dir}/system.toml's ${_nros_leaf_basis}, "
            "before every reader -- ${_nros_leaf_entity_frag}")
    endif()
    if(_nros_leaf_descriptor)
        # History: phase-457 W0.b, issue 1378.
        message(STATUS
            "nano-ros: sizing descriptor written from ${_dir}/system.toml — "
            "${_nros_leaf_descriptor}")
    elseif(_nros_leaf_census_optin)
        # This IS the host census build (`nros dev image entity-census take --leaf`),
        # which is not sized by the census it produces.
        # History: issue 1556.
        message(STATUS
            "nano-ros: ${_dir} -- host census build; pools at the hosted defaults")
    else()
        # The leaf declares no entities. Say what the reader can do about it,
        # and say that the fallback is what decided (issue 0973's rule).
        # History: issue 1142; RFC-0098 D8.
        message(STATUS
            "nano-ros: ${_dir}/system.toml declares no entities, so the queryable "
            "table keeps the backend's FALLBACK budget. To size it "
            "from the declaration, add `entities = [...]` to its `[[component]]` "
            "— e.g. entities = [\"publisher:std_msgs/msg/String:/chatter\", \"timer\"]; "
            "the runtime's own service families are "
            "`[system] features` and `node_interfaces`.")
    endif()
    # A configure re-runs when the declaration changes. `nano_ros_read_leaf_system`
    # already registers this file, but that is its dependency and not ours: a
    # module that stops being included must take its own edge with it.
    nros_system_toml_watch("${_dir}/system.toml" nros_leaf_entity_facts)
endfunction()

# nros_record_owned_entity_facts(BRINGUP <dir> [NAME <bringup>] IMAGE <id> PACKAGE <dir>
#                                WORKSPACE <dir>)
#
# Issue 2904 -- the HOST image of an owned C/C++ entry. The host build is the
# census's own producer, so no census sizes it, and before this nothing did:
# an XRCE build kept its header's four service-server slots while the program
# made two nodes managed (ten lifecycle servers). This writes the sizing
# descriptor from what its bringup declares, before every reader: the service
# families its features turn on, and N state machines on at least N nodes where
# it states `[lifecycle] managed_nodes = N`. Without that count the descriptor
# refuses the node count, which only the program knows, and each reader prices
# it in the large direction. The generated cmake root calls it for a bringup
# that states the count or serves the parameter or lifecycle services, which is
# every one that does not turn them off (#7439).
function(nros_record_owned_declared_facts)
    cmake_parse_arguments(_o "" "BRINGUP;IMAGE;PACKAGE" "" ${ARGN})
    nros_resolve_cli(_nros CONTEXT "nros_record_owned_declared_facts (${_o_IMAGE})")
    get_filename_component(_pkg_name "${_o_PACKAGE}" NAME)
    include("${CMAKE_CURRENT_FUNCTION_LIST_DIR}/NanoRosSizingDescriptor.cmake")
    nros_sizing_descriptor_from_leaf(_desc
        CLI       "${_nros}"
        LEAF      "${_o_BRINGUP}"
        IMAGE     "${_o_IMAGE}"
        ENTRY     "${_pkg_name}"
        BUILD_DIR "${CMAKE_BINARY_DIR}")
    if(NOT "${_desc}" STREQUAL "")
        message(STATUS
            "nano-ros: `${_o_IMAGE}` sizes its owned entry `${_pkg_name}` from its bringup's "
            "declaration -- ${_desc}")
    endif()
endfunction()

# Issue 2433 (maintainer ruling 2026-11-11) -- an image whose program is an
# OWNED C/C++ entry (RFC-0071 D19) on a cross board has no launch and no
# model, so nothing on the workspace road sizes it. It is sized the way a
# standalone C/C++ leaf is: by the CENSUS of that entry, a host build of its
# package run once (`nros dev image entity-census take --image`, which keeps
# a current census and returns at once), read into this configure's sizing
# descriptor and entity fragment before every reader. The generated cmake root
# calls this, once, for the owned entry its images build.
function(nros_record_owned_entity_facts)
    cmake_parse_arguments(_o "" "BRINGUP;NAME;IMAGE;PACKAGE;WORKSPACE" "" ${ARGN})
    # The host census build is the producer; it is not sized by itself.
    if(DEFINED ENV{NROS_LEAF_CENSUS_HOST} AND NOT "$ENV{NROS_LEAF_CENSUS_HOST}" STREQUAL "")
        return()
    endif()
    nros_resolve_cli(_nros CONTEXT "nros_record_owned_entity_facts (${_o_IMAGE})")
    # Issue 2862 -- the bringup's NAME (its package's), which keys the census
    # and qualifies the image; a bringup's directory may be named otherwise
    # (`src/test_bringup/unit_test` holding `unit_test_bringup`).
    if(NOT "${_o_NAME}" STREQUAL "")
        set(_bringup_name "${_o_NAME}")
    else()
        get_filename_component(_bringup_name "${_o_BRINGUP}" NAME)
    endif()
    get_filename_component(_pkg_name "${_o_PACKAGE}" NAME)
    if(NOT NROS_LEAF_CENSUS_TAKE STREQUAL "OFF")
        execute_process(
            COMMAND "${_nros}" dev image entity-census take
                    --image "${_bringup_name}:${_o_IMAGE}" --workspace "${_o_WORKSPACE}"
            RESULT_VARIABLE _rc
            ERROR_VARIABLE _err)
        if(NOT _rc EQUAL 0)
            nros_cli_failure(_why "${_rc}" "${_err}")
            message(FATAL_ERROR
                "nano-ros: `${_bringup_name}:${_o_IMAGE}` builds the owned entry "
                "`${_pkg_name}`, which is sized by its census, and the census could not "
                "be taken, ${_why}")
        endif()
    endif()
    set(_census "${_o_WORKSPACE}/build/nros/census/owned/${_bringup_name}/${_o_IMAGE}.census.json")
    # phase-583 (RFC-0071 D20) -- an entry that builds several programs has a
    # census per program instead, listed in `<image>.programs`; the CLI folds
    # them (`sizing-descriptor --owned-entry`). Both shapes are the CLI's
    # layout (`owned_census_path`, `owned_programs_path`,
    # `owned_program_census_path`), read here and nowhere else.
    set(_programs_file
        "${_o_WORKSPACE}/build/nros/census/owned/${_bringup_name}/${_o_IMAGE}.programs")
    set(_censuses "${_census}")
    if(EXISTS "${_programs_file}")
        file(STRINGS "${_programs_file}" _programs)
        set(_censuses "")
        foreach(_p IN LISTS _programs)
            list(APPEND _censuses
                "${_o_WORKSPACE}/build/nros/census/owned/${_bringup_name}/${_o_IMAGE}/${_p}.census.json")
        endforeach()
        set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_programs_file}")
    endif()
    set(_census_missing FALSE)
    foreach(_c IN LISTS _censuses)
        if(NOT EXISTS "${_c}")
            set(_census_missing TRUE)
        endif()
    endforeach()
    include("${CMAKE_CURRENT_FUNCTION_LIST_DIR}/NanoRosEntityInventory.cmake")
    include("${CMAKE_CURRENT_FUNCTION_LIST_DIR}/NanoRosPromise.cmake")
    include("${CMAKE_CURRENT_FUNCTION_LIST_DIR}/NanoRosSizingDescriptor.cmake")
    # `[census] on_missing = "warn"`: the take warned and wrote no census, so
    # this image builds without census sizing, as an owned entry did before
    # issue 2433. Issue 2806 -- its descriptor is still written, refusing each
    # count the census would have stated with the take's reason, so the
    # defaults are listed (`nros build --explain-sizing`) rather than silent.
    # No entity fragment: there is no inventory to write one from.
    if(_census_missing)
        message(WARNING
            "nano-ros: `${_bringup_name}:${_o_IMAGE}` builds the owned entry `${_pkg_name}` "
            "with no census (its bringup's `[census] on_missing` is \"warn\"), so its pools "
            "stay at their defaults; its sizing descriptor refuses each one, naming why")
        nros_sizing_descriptor_from_leaf(_desc REQUIRED CENSUS_NOT_TAKEN
            CLI          "${_nros}"
            LEAF         "${_o_BRINGUP}"
            IMAGE        "${_o_IMAGE}"
            OWNED_ENTRY  "${_o_PACKAGE}"
            WORKSPACE    "${_o_WORKSPACE}"
            ENTRY        "${_pkg_name}"
            BUILD_DIR    "${CMAKE_BINARY_DIR}")
        return()
    endif()
    nros_entity_inventory_knobs_file(_frag)
    nros_sizing_descriptor_from_leaf(_desc REQUIRED
        CLI          "${_nros}"
        LEAF         "${_o_BRINGUP}"
        IMAGE        "${_o_IMAGE}"
        OWNED_ENTRY  "${_o_PACKAGE}"
        WORKSPACE    "${_o_WORKSPACE}"
        ENTRY        "${_pkg_name}"
        BUILD_DIR    "${CMAKE_BINARY_DIR}"
        ENTITY_CMAKE "${_frag}")
    if(NOT "${_desc_ENTITY_FRAGMENT}" STREQUAL "")
        nros_promise_seeded("${_frag}"
            "the owned entry `${_pkg_name}`'s census (`sizing-descriptor --owned-entry`)")
        set_property(GLOBAL PROPERTY NROS_ENTITY_INVENTORY_LEAF_SIZED "census")
        message(STATUS
            "nano-ros: entity inventory of `${_bringup_name}:${_o_IMAGE}` from the census "
            "of its owned entry `${_pkg_name}`, before every reader -- ${_frag}")
    endif()
    # A configure re-reads the census when it changes: its digest, as the leaf
    # road depends on it.
    foreach(_c IN LISTS _censuses)
        string(REGEX REPLACE "\\.json$" ".digest" _digest "${_c}")
        if(EXISTS "${_digest}")
            set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_digest}")
        endif()
    endforeach()
endfunction()
