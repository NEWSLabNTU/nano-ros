# NanoRosCli.cmake -- `nros_resolve_cli`, the ONE lookup for the `nros` CLI
# (issues 0219 / 0325 / 1263).
#
# Split out of NanoRosCodegenCore.cmake by phase-481 W1: the Zephyr module's
# `module_ext_root` hook (`zephyr/modules/modules.cmake`) runs inside
# `find_package(Zephyr)`, before the application's `project()`, and needs the
# CLI to render the image's Kconfig fragment. It includes only this file;
# NanoRosCodegenCore.cmake includes it too, so there is still one function.

include_guard(GLOBAL)

# nros_resolve_cli(<out_var> [CONTEXT <caller-label>] [OPTIONAL])
#
# THE shared resolver for the `nros` CLI binary — issue 0219 retired the four
# divergent hand-written copies (NanoRosEntry, nano_ros_workspace_metadata,
# zephyr nros_system_generate, and the find half of
# `_nros_resolve_codegen_tool` in NanoRosCodegenCore.cmake). One documented precedence order:
#
#   1. `$ENV{NROS_CLI}` — explicit per-invocation override (must EXIST),
#      re-rooted onto this checkout when it names ANOTHER one (issue 1928).
#   2. The CLI built by the checkout these modules live in
#      (`<checkout>/packages/cli/target/release/nros`) — issue 1880. A linked
#      worktree inherits its parent shell's PATH, so the PATH rung found the
#      PARENT checkout's `nros`: an older binary that refused this tree's flags
#      (`unexpected argument '--image-env-out'`) or tripped the stale-binary
#      guard. The shell resolver `nros_cli_bin` (scripts/build/cargo.sh) has
#      had this rung, in this place, since phase-484 W2d; this is its twin. It
#      sits ahead of rung 3 because a build dir configured before the fix
#      cached the PATH answer. An installed SDK root has no
#      `packages/cli/target`, so the rung is silent there.
#   3. An already-resolved shared codegen-tool cache var
#      (`_NANO_ROS_CODEGEN_TOOL`, then `_NROS_ZEPHYR_CODEGEN_TOOL`) when it
#      holds a real path — one configure resolves the CLI once.
#   4. `find_program`: the environment PATH first (activate.sh wires the
#      in-tree CLI — the sweep-contract SSoT), THEN the provisioned store
#      (`$NROS_HOME/bin`, `~/.nros/bin`) as PATHS fallbacks. PATHS, never
#      HINTS: hints are searched BEFORE PATH, so a stale provisioned
#      `~/.nros/bin/nros` would shadow the in-tree CLI (the museum-CLI trap
#      the zephyr resolver's comment documented — now enforced everywhere).
#
# FATAL when absent unless OPTIONAL (then <out_var> = NOTFOUND). The
# find_program result is cached (`_NROS_CLI_RESOLVED`); a cached path that no
# longer exists is dropped and re-detected.

include("${CMAKE_CURRENT_LIST_DIR}/NanoRosStoreRoot.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCheckoutRoot.cmake")

# Issue 1880 — the checkout these modules belong to, captured at include time
# (a function's CMAKE_CURRENT_LIST_DIR is its caller's).
get_filename_component(_NROS_CLI_MODULE_CHECKOUT "${CMAKE_CURRENT_LIST_DIR}/.." ABSOLUTE)
set(_NROS_CLI_MODULE_CHECKOUT "${_NROS_CLI_MODULE_CHECKOUT}" CACHE INTERNAL
    "issue 1880 - the checkout NanoRosCli.cmake lives in")

# Issue 1928 — rung 1 through issue 1280's rule. A linked worktree inherits its
# parent shell's environment, so `$ENV{NROS_CLI}` naming the PARENT checkout's
# build made this checkout's configure run that checkout's (older) CLI. A value
# owned by ANOTHER checkout (deepest marker walk, `_nros_find_root` — the cmake
# spelling of the walk) is re-rooted onto the checkout these modules live in;
# one outside any checkout, or inside this one, is kept. Only when the module
# dir IS a checkout: an installed SDK has nothing to re-root onto. The shell
# twin is `nros_cli_bin` (scripts/build/cargo.sh), the Rust one
# `nros_tests::nros_cli_bin_path`; the rule is `scripts/lib/checkout-paths.sh`.
function(_nros_cli_reroot_foreign _value _out)
    set(${_out} "${_value}" PARENT_SCOPE)
    if(NOT IS_ABSOLUTE "${_value}")
        return()
    endif()
    get_filename_component(_here "${_NROS_CLI_MODULE_CHECKOUT}" REALPATH)
    _nros_find_root("${_here}" _here_root)
    if(NOT _here_root)
        return()
    endif()
    get_filename_component(_here_root "${_here_root}" REALPATH)
    if(NOT _here_root STREQUAL _here)
        return()
    endif()
    _nros_find_root("${_value}" _owner)
    if(NOT _owner)
        return()
    endif()
    get_filename_component(_owner_real "${_owner}" REALPATH)
    if(_owner_real STREQUAL _here)
        return()
    endif()
    file(RELATIVE_PATH _rel "${_owner}" "${_value}")
    set(${_out} "${_here}/${_rel}" PARENT_SCOPE)
endfunction()

function(nros_resolve_cli _out)
    cmake_parse_arguments(_RC "OPTIONAL" "CONTEXT" "" ${ARGN})
    if(NOT _RC_CONTEXT)
        set(_RC_CONTEXT "nano-ros")
    endif()
    if(DEFINED ENV{NROS_CLI} AND NOT "$ENV{NROS_CLI}" STREQUAL "")
        _nros_cli_reroot_foreign("$ENV{NROS_CLI}" _env_cli)
        if(EXISTS "${_env_cli}")
            set(${_out} "${_env_cli}" PARENT_SCOPE)
            return()
        endif()
    endif()
    # host-tool-path-ok: rung 2, the checkout's own CLI (issue 1880).
    set(_own "${_NROS_CLI_MODULE_CHECKOUT}/packages/cli/target/release/nros")
    if(EXISTS "${_own}" AND NOT IS_DIRECTORY "${_own}")
        set(${_out} "${_own}" PARENT_SCOPE)
        return()
    endif()
    foreach(_cv _NANO_ROS_CODEGEN_TOOL _NROS_ZEPHYR_CODEGEN_TOOL)
        if(DEFINED CACHE{${_cv}} AND ${_cv}
           AND NOT "${${_cv}}" MATCHES "^\\$<" AND EXISTS "${${_cv}}")
            set(${_out} "${${_cv}}" PARENT_SCOPE)
            return()
        endif()
    endforeach()
    if(_NROS_CLI_RESOLVED AND NOT EXISTS "${_NROS_CLI_RESOLVED}")
        message(STATUS "Cached nros CLI no longer exists: ${_NROS_CLI_RESOLVED}; re-detecting")
        unset(_NROS_CLI_RESOLVED CACHE)
    endif()
    # ONE store (RFC-0103 D6): with `$NROS_HOME` set, `~/.nros/bin` is a
    # different store's front and is not searched.
    nros_store_root(_nros_store)
    set(_paths "${_nros_store}/bin")
    # host-tool-path-ok: rung 4 of THIS resolver (PATH, then the store).
    find_program(_NROS_CLI_RESOLVED NAMES nros PATHS ${_paths}
        DOC "nros CLI (shared resolver — issue 0219)")
    if(_NROS_CLI_RESOLVED)
        set(${_out} "${_NROS_CLI_RESOLVED}" PARENT_SCOPE)
        return()
    endif()
    if(_RC_OPTIONAL)
        set(${_out} "NOTFOUND" PARENT_SCOPE)
        return()
    endif()
    # Phase 218: the CLI is built in-tree.
    message(FATAL_ERROR
        "${_RC_CONTEXT}: `nros` CLI not found on PATH or in the provisioned "
        "store. nano-ros builds it in-tree from packages/cli/:\n"
        "  ./scripts/bootstrap.sh && source ./activate.sh   (contributors: just setup-cli)\n"
        "or set $NROS_CLI to an explicit binary.")
endfunction()

# nros_codegen_tool_reconfigure(<tool>)
#
# issue 1018 — make a CONFIGURE-TIME emitter re-run when the tool that emits is
# rebuilt.
#
# The build-time generator states the edge outright: its codegen
# `add_custom_command` carries `DEPENDS … "${_NANO_ROS_CODEGEN_TOOL}"`, so a
# newer `nros` re-emits (and CMake's `restat = 1` plus codegen's
# write-if-changed keep an emitter-identical rebuild from cascading downstream —
# measured, the command re-runs once and nothing else rebuilds).
#
# A configure-time emitter has no such edge available: `execute_process()` runs
# during configure, so its freshness is decided by whether a configure happens
# AT ALL. The Zephyr interfaces generator even carries the right predicate
# already — an `IS_NEWER_THAN` loop that names the tool — but it is dead on an
# incremental build, because nothing makes `build.ninja` stale when the tool
# moves. Measured in this checkout: `zephyr-workspace/build-rust-talker-zenoh`'s
# RERUN_CMAKE edge lists 3592 inputs and NOT ONE is under `packages/cli`.
#
# `nano_ros_entry()` learned this as issue 0182 and registered the binary right
# there, in its own function. That fixed the site, not the class: the three
# sibling configure-time emitters (this Zephyr interfaces lane,
# `nros_system_generate()`, the ESP-IDF shim's `codegen-system`) kept nothing,
# and a Zephyr image inherits freshness only if it ALSO happens to call
# `nano_ros_entry()` — which no single-example image does. So an image that
# generates its interfaces at configure time and does not use an entry package
# keeps museum generated code after a `nros` rebuild, silently.
#
# WHY THE BINARY AND NOT `nros codegen-fingerprint`
#
# The fingerprint (RFC-0061 / phase-318 W1) is the better key where it applies:
# it hashes what the EMITTERS produce for a compiled-in corpus, so 41 distinct
# `nros` binaries map to 9 fingerprints and 78 % of `just setup-cli` rebuilds
# would cost nothing. But its corpus covers the MESSAGE/SERVICE/ACTION emitters
# only — not `codegen entry`, not `codegen-system` — so keying those two on it
# would report FRESH for a real change to their emitters. One key for all four
# sites, and it is the conservative one. Narrowing the interfaces site onto the
# fingerprint is a follow-up that needs a producer for the fingerprint value
# outside the build dir (a configure cannot write its own configure input
# without a first configure to write it).
#
# The widening this costs was measured before it landed: of the 7 Zephyr build
# dirs in this checkout, 3 reach a configure-time emitter and all 3 already
# carry the CLI as a configure dependency via `nano_ros_entry()`; the other 4
# reach no configure-time emitter and gain nothing, because this registers at
# the emitter's own call site. Zero build dirs gain a reconfigure. What changes
# is that the freshness stops being an accident of which other function the
# image happened to call.
#
# Deduplicated because a single directory legitimately reaches several emitters.
function(nros_codegen_tool_reconfigure _tool)
    if(_tool STREQUAL "" OR NOT EXISTS "${_tool}")
        return()
    endif()
    # A `cmake -P` script has no configure to re-run.
    if(CMAKE_SCRIPT_MODE_FILE)
        return()
    endif()
    get_property(_nctr_deps DIRECTORY PROPERTY CMAKE_CONFIGURE_DEPENDS)
    if(NOT "${_tool}" IN_LIST _nctr_deps)
        set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_tool}")
    endif()
endfunction()

# nros_seed_cargo_lock(<dir> REPO <nano-ros root> TOOL <nros> [RESULT <var>])
#
# Hold a cargo root this configure GENERATES to the registry pin set
# (RFC-0104 D3). Such a root is no locked root and no user leaf, so nothing
# else seeds it: unseeded, cargo resolves its graph against the crates.io index
# on every fresh build dir, which takes it off the pins (#7241 measured the C++
# message glue on `byteorder 1.5.1` against a pinned 1.5.0), needs the network,
# and holds cargo's package-cache lock while it does.
#
# Two steps, every configure:
#   1. `nros dev lock seed` writes the pins into `<dir>/Cargo.lock`, realigning
#      one an earlier build resolved off them.
#   2. `cargo metadata --offline` completes it: the seed holds registry
#      versions only, and cargo must still add the root's path packages and
#      drop pins it does not use. Offline, so a package the pins do not hold
#      fails here instead of being fetched.
# Both done, `<var>` is TRUE and the caller builds the root `--locked`: from
# then on a lock that would have to move is a refusal, not a silent fetch.
# Either step failing (an install prefix without the pin set, a dependency the
# pins lack) leaves `<var>` FALSE and the root resolving unseeded, as before,
# with a WARNING that names the root and the reason.
function(nros_seed_cargo_lock dir)
    cmake_parse_arguments(_SL "" "REPO;TOOL;RESULT" "" ${ARGN})
    set(_ok FALSE)
    set(_why "no `nros` CLI to seed with")
    if(_SL_TOOL AND EXISTS "${_SL_TOOL}")
        # A configure-time emitter: a rebuilt `nros` must re-run it (issue 1018).
        nros_codegen_tool_reconfigure("${_SL_TOOL}")
        # One configure at a time per root, held until this function returns.
        # Two configures can reach the same generated root at once (the
        # metadata probe project is shared by every image a parallel
        # `nros build` configures; issue 2827). Unserialised, both saw no lock
        # and both seeded; the first completed its lock and started its
        # `--locked` build, and the second then wrote the raw pin set over it,
        # so that build failed with "cannot update the lock file". Under the
        # lock the second finds the first's completed lock on the pins and
        # leaves it unwritten.
        file(MAKE_DIRECTORY "${dir}")
        file(LOCK "${dir}/.nros-lock-seed.lock" GUARD FUNCTION TIMEOUT 900
             RESULT_VARIABLE _lock_rc)
        if(NOT _lock_rc EQUAL 0)
            message(FATAL_ERROR
                "nano-ros: could not take the seed lock for ${dir}: ${_lock_rc}")
        endif()
        # A lock already on the pins is left alone, unwritten: a generated root
        # can be shared between build dirs (the image crate's), and reseeding it
        # would put a raw, not yet completed lock under a sibling's `--locked`
        # build for a moment.
        #
        # "Already on the pins" means COMPLETE for this root as well (GitHub
        # #7550). The completion below prunes every pin the root's graph does
        # not use, so a shared root completed for one member (the image's
        # nros-c) holds no pin for a package only a later member reaches (its
        # nros-cpp: zerocopy). `dev lock check` reads the packages present and
        # passes; cargo then resolved the new member's packages fresh, against
        # the index, off the pins: `zerocopy 0.8.66` against a pinned 0.8.50,
        # silently where the cargo cache held it and as an UNSEEDED fallback
        # where it did not. So a lock that would have to move to resolve this
        # root (`--locked` refuses) is reseeded like a drifted one.
        include("${CMAKE_CURRENT_FUNCTION_LIST_DIR}/NanoRosRustTool.cmake")
        nros_rust_tool(_cargo cargo)
        set(_rc 1)
        if(EXISTS "${dir}/Cargo.lock")
            execute_process(
                COMMAND "${_SL_TOOL}" dev lock check "${dir}" --nano-ros-path "${_SL_REPO}"
                WORKING_DIRECTORY "${dir}"
                RESULT_VARIABLE _rc OUTPUT_QUIET ERROR_QUIET)
            if(_rc EQUAL 0)
                execute_process(
                    COMMAND "${_cargo}" metadata --offline --locked --format-version 1
                            --manifest-path "${dir}/Cargo.toml"
                    WORKING_DIRECTORY "${dir}"
                    RESULT_VARIABLE _rc OUTPUT_QUIET ERROR_QUIET)
            endif()
        endif()
    endif()
    set(_prev "")
    if(_SL_TOOL AND EXISTS "${_SL_TOOL}" AND NOT _rc EQUAL 0)
        # A lock that is here and not BOTH on the pins and complete is seeded
        # again from the FULL pin set (GitHub #7550). `dev lock seed` leaves a
        # present lock in place and only moves its drifted entries, so a lock
        # pruned to an earlier member set kept no pin for what a new member
        # reaches. The old lock is set aside, not deleted: if the reseeded one
        # cannot be completed either, it comes back and the root resolves as
        # it did before.
        if(EXISTS "${dir}/Cargo.lock")
            set(_prev "${dir}/Cargo.lock.nros-prev")
            file(RENAME "${dir}/Cargo.lock" "${_prev}")
        endif()
        execute_process(
            COMMAND "${_SL_TOOL}" dev lock seed "${dir}" --nano-ros-path "${_SL_REPO}"
            WORKING_DIRECTORY "${dir}"
            RESULT_VARIABLE _rc OUTPUT_QUIET ERROR_VARIABLE _err)
        set(_why "${_err}")
    endif()
    if(_SL_TOOL AND EXISTS "${_SL_TOOL}" AND _rc EQUAL 0)
        # Complete it, in both cases. Cargo writes the lock only when the
        # resolution changes, so a lock that is already complete stays untouched.
        #
        # FROM THE ROOT'S OWN DIRECTORY, which is where its build runs cargo
        # (the glue's custom command and Corrosion both use it). Cargo finds
        # its config files by the working directory, not by --manifest-path,
        # and a workspace's `.cargo/config.toml` (written by `nros configure`)
        # carries `[patch]` rows. A patch the graph does not use is still
        # recorded in the lock, as `[[patch.unused]]`. Completed from cmake's
        # own working directory, outside the workspace, the lock lacked them,
        # and the `--locked` build refused to add them (#7243, seen on the
        # metadata probe's glue crate in a copied-out template).
        execute_process(
            COMMAND "${_cargo}" metadata --offline --format-version 1
                    --manifest-path "${dir}/Cargo.toml"
            WORKING_DIRECTORY "${dir}"
            RESULT_VARIABLE _rc OUTPUT_QUIET ERROR_VARIABLE _err)
        if(_rc EQUAL 0)
            set(_ok TRUE)
        else()
            set(_why "the seeded lock does not resolve offline: ${_err}")
        endif()
    endif()
    if(_prev)
        if(_ok)
            file(REMOVE "${_prev}")
        else()
            file(RENAME "${_prev}" "${dir}/Cargo.lock")
        endif()
    endif()
    if(NOT _ok)
        string(STRIP "${_why}" _why)
        # Loud (#7241): an unseeded root resolves against the index, off the
        # pins and online, and nothing downstream says so.
        message(WARNING
            "nano-ros: ${dir} builds UNSEEDED: its Cargo.lock could not be held "
            "to the registry pins (${_why}), so cargo resolves it against the "
            "crates.io index, off the pins and online.")
    endif()
    if(_SL_RESULT)
        set(${_SL_RESULT} ${_ok} PARENT_SCOPE)
    endif()
endfunction()
