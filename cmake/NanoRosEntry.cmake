# cmake/NanoRosEntry.cmake — Phase 212.N.6
#
# Defines the C++ cmake fn `nano_ros_entry(NAME <name> SOURCES <files...>
#   [BOARD <board>] DEPLOY <target1> [<target2> ...])`.
#
# This is the rename of the pre-N.6 `nano_ros_application` per Phase
# 212.L.9 + 212.N — see `cmake/NanoRosNodeRegister.cmake` for the
# legacy alias (DEPRECATION shim that forwards here). Both names
# resolve so the in-tree caller migration (212.N.7 wave) can land
# incrementally without breaking the configure step.
#
# Semantics (= pre-N.6 `nano_ros_application` body):
#   * `NAME` (required) — exe target + Entry pkg entity name.
#   * `SOURCES` (required, multi-value) — sources passed to
#     `add_executable`.
#   * `DEPLOY` (required, multi-value) — `linux` (the host board) is always
#     allowed; `native` is refused naming `linux` (phase-500 W1).
#     Phase 235.B: a non-`linux` DEPLOY target is the embedded path and
#     REQUIRES a resolved Board — either an explicit `BOARD <key>` or one
#     derived from the Phase 215 `nano_ros_use_board(<name>)` import
#     (`NROS_BOARD_RUNNER`). Without a Board, a non-`linux` DEPLOY
#     rejects configure with FATAL_ERROR (the pre-235 native-only rule).
#   * `BOARD` (optional, single-value) — Phase 212.N.6 addition: the
#     codegen board key (`linux`, `zephyr`, `fvp-aemv8r-smp`, …) the
#     Entry pkg targets; flows to `nros dev codegen entry --board` and
#     selects the C++ Board adapter (`LinuxBoard` / `ZephyrBoard`).
#     Stored as the `NROS_BOARD` target property. Absent BOARD is
#     valid for host-native pkgs; for embedded DEPLOY it is auto-derived
#     from `NROS_BOARD_RUNNER` (Phase 235.B) when not passed explicitly.
#
# Side effect: appends an entry to the GLOBAL `NROS_APPLICATIONS_JSON`
# property and rewrites `${CMAKE_BINARY_DIR}/nros-metadata.json` via
# `_nros_metadata_emit()` (defined in NanoRosNodeRegister.cmake;
# we depend on it being included alongside this module).

if(DEFINED _NROS_ENTRY_INCLUDED)
    return()
endif()
set(_NROS_ENTRY_INCLUDED TRUE)

# phase-263 C2b — capture this module's dir GLOBALLY (cache) so the `nano_ros_entry`
# function can locate `cmake/templates/` no matter which subdirectory scope calls it.
# `_NROS_NODE_REGISTER_DIR` is only set in scopes that `include()` NanoRosNodeRegister
# directly (the standalone examples); a workspace entry pkg reaches us via the workspace
# guard, so that var is empty there.
set(_NROS_ENTRY_DIR "${CMAKE_CURRENT_LIST_DIR}" CACHE INTERNAL "nano_ros_entry module dir")

# Pull in the shared metadata-emit helper + GLOBAL property
# definitions. `NanoRosNodeRegister.cmake` is the SSoT for those
# (it predates this module). The include is guarded inside that file,
# so re-including is a no-op when callers already loaded it.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosDiagnostics.cmake")  # nros_reconfigure_remedy
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosFeatureImage.cmake")  # issue 2702
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosNodeRegister.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosHostBoard.cmake")  # phase-500 W1
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosLinkAppDependency.cmake")  # phase-518
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosEntryAgreement.cmake")  # issue 1894
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosDiagnostics.cmake")  # issue 2332
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCensusStep.cmake")  # phase-530 W6, Ruling R42
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCliRows.cmake")  # issue #6364
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRtRecord.cmake")  # GitHub #6662
# Shared helpers (nros_resolve_cli — issue 0219). include_guard'd.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCodegenCore.cmake")
# `nros_panic_policy_feature` — the ONE policy->feature mapping, shared with the
# workspace umbrella (phase-366). include_guard'd.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosFeatureSet.cmake")
# `nano_ros_support_library` / `nano_ros_link_support_libraries` — RFC-0065 D12,
# phase-383 W7.e/W7.f. Included HERE because this module is the seam BOTH the
# standalone path and the workspace-pkg guard (`_nros_import_once`) go through,
# so a support package's `CMakeLists.txt` can call the keyword wherever it sits.
# include_guard(GLOBAL)'d, and it defines only functions — no directory vars to
# lose when this include's frame pops (the `_NROS_ENTRY_DIR` hazard).
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosSupportLibrary.cmake")
# `_nros_resolve_entry_locator` — the ONE producer of the connect locator, shared
# with `NanoRosNodeRegister.cmake`'s RTOS carriers (issue 0946). Its literals are
# CACHE INTERNAL precisely so they survive being included from inside a function
# frame, which is how the node-register side reaches it.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosEntryLocator.cmake")
# Issue 2812 -- the RTOS heaps' per-node service term (`nano_ros_entry`).
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRtosServiceHeap.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosPlatformFamily.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRmwUserConfig.cmake")  # phase-206 W2
# Issue 1550 -- the domain agreement on this road (Kconfig vs the entry's
# system.toml vs the snippet). Functions only, include_guard'd.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosDomainAgreement.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosImageRmw.cmake")  # issue 2093
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCanImage.cmake")  # RFC-0132 D4

# --------------------------------------------------------------------------
# Platform-link wrappers (phase-287 W6). Defined HERE (not NanoRosBootstrap):
# the workspace guard path loads NanoRosEntry without Bootstrap, and both the
# C2 gate below and Bootstrap's `nano_ros_link` call these.
# --------------------------------------------------------------------------
# Idempotent wrapper around the platform overlay's `nros_platform_link_app`.
# The ament verb path runs the phase-263 C2 embedded link pass inside
# `nano_ros_entry` AND then calls `nano_ros_link` — on NuttX the second pass
# is fatal (`nros_nuttx_build_example` creates a named `<name>_build` custom
# target; duplicate = CMP0002 error), on other platforms it is silent
# duplication. A target property marks the first pass (phase-287 W6).
function(nros_platform_link_app_once target)
    get_property(_nros_linked TARGET ${target} PROPERTY _NROS_PLATFORM_LINK_DONE)
    if(_nros_linked)
        return()
    endif()
    set_property(TARGET ${target} PROPERTY _NROS_PLATFORM_LINK_DONE TRUE)
    nros_platform_link_app(${target})
endfunction()

# Deferred variant — runs the (once-guarded) platform link at END of the
# calling directory's scope. The ament shape links interface deps via
# `ament_target_dependencies(<t> std_msgs)` AFTER the `nano_ros_add_*` verb
# returns, but the NuttX board's `nros_platform_link_app` materialises the
# target's LINK_LIBRARIES / include closure into text files for the cargo
# cross-link AT CALL TIME — an immediate call sees no interface libs and the
# firmware compile dies with `std_msgs.h: No such file`. Deferring to scope
# end sees the fully-wired target; the once-guard collapses the gate's and
# `nano_ros_link`'s deferrals into one pass (phase-287 W6).
function(nros_platform_link_app_deferred target)
    # DEFER CALL arguments are re-evaluated when the deferred call runs (where
    # `${target}` no longer exists) — bake the value into the code string now.
    cmake_language(EVAL CODE
        "cmake_language(DEFER CALL nros_platform_link_app_once [[${target}]])")
endfunction()

# `nros_resolve_image_rmw` -- WHICH BACKEND this image is. It lived here as
# `_nros_entry_resolve_rmw` until issue 2093 gave it an asker outside this file
# (the message-bound derivation's backend-specific report lines), so it moved to
# a module both can include. include_guard'd, functions only.

# phase-463 W4 (issue 1419) -- the RTOS image's configure requires a census
# that still describes the code.
#
# WHY HERE. The census is what the CODE creates, observed by running the entry's
# own native binary (W2); the contract is what the image is DECLARED to create;
# and until W3 nothing compared them. The comparison has to happen where it can
# still refuse -- before a cross build turns a one-short subscriber pool into
# `ExecutorFull` at boot on a board with no wired console, which is the failure
# the safety island paid for on 2026-09-04.
#
# WHY ONLY FOR A NON-`linux` DEPLOY. The census PRODUCER is the native image.
# Asking a native configure for a fresh census would ask an artifact to precede
# the build that makes it. A cross configure has no such circularity: the native
# image is a separate build that already happened, or has not, and that is
# exactly what this reports.
#
# WHY IT NEVER BUILDS ANYTHING. A refusal names the command that produces a
# fresh census and stops. Shelling a host build from inside a cross configure is
# the cross-cutting compile issue 0641 refuses, and it would run on every
# configure of every fixture.
#
# HARD BY DEFAULT. `[census] on_missing` / `on_stale` in the bringup's
# `system.toml` decide. Both landed as `warn` so that no consumer broke on the
# day this merged; issue 1419 flipped the default to `refuse` once the
# unattended builds take a census before any cross configure
# (`scripts/build/census-prepass.sh`, run by `build-test-fixtures`, the
# workspace fixture builder and the Zephyr leaf lane). The refusal names
# `nros dev image entity-census take --image <bringup>:<image>`. `warn` is the
# opt-out, and it is loud: a CMake WARNING. A model with no contract is skipped
# with a note, since it has no contract-derived pool.
function(_nros_entry_require_fresh_census)
    cmake_parse_arguments(_RFC "" "NAME;MODEL;BRINGUP" "DEPLOY" ${ARGN})

    # `linux` alone is the producer's own configure -- see above.
    set(_cross FALSE)
    foreach(_t IN LISTS _RFC_DEPLOY)
        if(NOT _t STREQUAL "${NROS_HOST_DEPLOY}")
            set(_cross TRUE)
        endif()
    endforeach()
    if(NOT _cross)
        return()
    endif()
    if(_RFC_MODEL STREQUAL "" OR NOT EXISTS "${_RFC_MODEL}")
        return()
    endif()
    if(_RFC_BRINGUP STREQUAL "" OR NOT IS_DIRECTORY "${_RFC_BRINGUP}")
        return()
    endif()
    nros_resolve_cli(_rfc_cli OPTIONAL CONTEXT "nano_ros_entry census freshness")
    if(NOT _rfc_cli OR _rfc_cli STREQUAL "NOTFOUND")
        return()
    endif()

    # The workspace the census's recorded input paths are relative to. A
    # bringup lives at `<ws>/src/<pkg>` -- the same layout
    # `nros_cli_core::orchestration::workspace::Workspace::discover` walks --
    # so its grandparent is the root. A bringup somewhere else is not a
    # workspace this rule can name, and the census is left unchecked rather
    # than checked against the wrong root.
    # Issue 2435 -- normalized first: a hand-written entry spells its bringup
    # relative to itself (`${CMAKE_CURRENT_SOURCE_DIR}/../<bringup>`), and the
    # parent of an unnormalized path is `<entry>/..`, whose NAME is `..`, not
    # `src`.
    get_filename_component(_rfc_bringup_abs "${_RFC_BRINGUP}" ABSOLUTE)
    get_filename_component(_rfc_parent "${_rfc_bringup_abs}" DIRECTORY)
    get_filename_component(_rfc_parent_name "${_rfc_parent}" NAME)
    if(NOT _rfc_parent_name STREQUAL "src")
        return()
    endif()
    get_filename_component(_rfc_ws "${_rfc_parent}" DIRECTORY)

    # Issue 1419 -- WHERE the census is, asked of the CLI rather than spelled
    # here. It is keyed by the MODEL (beside it), because the census is written
    # by the NATIVE entry of this launch file, in another build directory and
    # under another entry name. This used to be
    # `${CMAKE_BINARY_DIR}/nros/census/${_RFC_NAME}.json` -- this cross build's
    # own dir and this cross entry's own name -- which no census run writes, so
    # every cross configure of a real workspace read "census missing" whatever
    # had been taken. Asked, not re-derived: the path is needed here only to
    # register it below, and a second spelling is how the two would drift.
    execute_process(
        COMMAND "${_rfc_cli}" dev image entity-census path --model "${_RFC_MODEL}"
        RESULT_VARIABLE _rfc_path_rc
        OUTPUT_VARIABLE _rfc_census
        ERROR_VARIABLE  _rfc_path_err
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _rfc_path_rc EQUAL 0 OR _rfc_census STREQUAL "")
        # A CLI that predates the verb. Not silent: the check below still runs
        # and names the path it read.
        message(STATUS "nano-ros: `nros dev image entity-census path` unavailable "
            "(${_rfc_path_err}); the census check reads its own default")
        set(_rfc_census "")
    endif()
    set(_rfc_args ws entity-census check --require-fresh
        --model     "${_RFC_MODEL}"
        --workspace "${_rfc_ws}"
        --entry     "${_RFC_NAME}")
    # NOT `--strict`. That is the merge queue's setting, and it turns an
    # `unobserved` row -- a node the census never ran -- into a refusal. On
    # this road the census may legitimately cover fewer nodes than the
    # contract while a workspace is being edited; the explicit
    # `just check entity-census` gate is where strict belongs.
    # Issue 2767 -- the normalized bringup, as `_rfc_ws` above: the CLI
    # derives the generated launch tree from this path's parents.
    if(EXISTS "${_rfc_bringup_abs}/system.toml")
        list(APPEND _rfc_args --system-toml "${_rfc_bringup_abs}/system.toml")
    endif()
    set(_rfc_inventory "${CMAKE_BINARY_DIR}/nros/entity_inventory.json")
    if(EXISTS "${_rfc_inventory}")
        list(APPEND _rfc_args --inventory "${_rfc_inventory}")
    endif()
    # The contract is NOT spelled here. The model's own `meta.inputs` names the
    # `*.contract.yaml` the resolver folded in, and the CLI reads it from
    # there; re-deriving `<stem>.contract.yaml` in cmake would be a second
    # spelling of a rule that already has one.

    # issue 1018 -- a configure that READS an artifact depends on it. Through
    # the census's DIGEST and the census step (phase-530 W6, Ruling R42): the
    # step re-takes the census during every build -- the host sibling's
    # recorded build step and a census run, never a re-plan -- and the digest
    # moves only when the entities did, so a body edit re-runs no configure
    # and an added endpoint exactly one. (It named the census FILE, which
    # re-ran on every re-take, and nothing re-took it during a build.)
    nros_census_step(CLI "${_rfc_cli}" MODEL "${_RFC_MODEL}" WORKSPACE "${_rfc_ws}")

    execute_process(
        COMMAND "${_rfc_cli}" ${_rfc_args}
        WORKING_DIRECTORY "${_rfc_ws}"
        RESULT_VARIABLE _rfc_rc
        OUTPUT_VARIABLE  _rfc_out
        ERROR_VARIABLE   _rfc_err)
    if(NOT _rfc_rc EQUAL 0)
        nros_cli_failure(_rfc_why "${_rfc_rc}" "${_rfc_err}")
        message(FATAL_ERROR
            "nano_ros_entry(${_RFC_NAME}): `nros dev image entity-census check` failed, "
            "${_rfc_why}\n${_rfc_out}\n"
            "If it says so: the census and the contract disagree, or the census no "
            "longer describes the code.")
    endif()
    string(STRIP "${_rfc_out}" _rfc_out)
    if(_rfc_out MATCHES "\\(WARNING, \\[census\\]")
        # Issue 1419 -- the `warn` opt-out. A warning that reads as a STATUS
        # line among hundreds is the state the issue is about: this image's
        # pools come from a contract nothing compared with the code.
        message(WARNING "nano_ros_entry(${_RFC_NAME}): ${_rfc_out}")
    elseif(_rfc_out MATCHES " [1-9][0-9]* warning\\(s\\)")
        message(STATUS "nano-ros: ${_rfc_out}")
    elseif(NOT _rfc_out STREQUAL "")
        # Issue 2332 -- a clean check (or "no contract") is how a correct
        # build works, not something to act on: shown under `nros build -v`.
        nros_message_detail("nano-ros: ${_rfc_out}")
    endif()
endfunction()

# _nros_entry_bake_domain() -- the entry's domain, resolved and baked as
# NROS_ENTRY_DOMAIN_ID. A MACRO, run in `nano_ros_entry`'s scope, so it reads
# the caller's parsed `_NRA_*` arguments and sets `_nra_domain` there. One
# spelling for every platform that bakes one: the embedded boards and, since
# issue 2714, the host (`posix`).
macro(_nros_entry_bake_domain)
    # phase-287 W6 — bake the domain the same way; portable sources read
    # NROS_ENTRY_DOMAIN_ID.
    #
    # Issue 1946 — two producers, and they may not disagree. `DOMAIN_ID` is
    # the image's own `domain_id` (`[image.<id>]`, its defaults, then
    # `[system]`), which `nros build` writes into the generated call; a
    # `-DNROS_DOMAIN_ID` is the configure-wide spelling a hand-written
    # entry or a test pass. Before this only the second reached the
    # session, so a domain the image STATED was dropped without a word —
    # and on a DDS image the domain is the bus. Either alone is used; both
    # must name the same domain, because ranking them only decides which
    # one is silently lost.
    if(DEFINED _NRA_DOMAIN_ID AND NOT _NRA_DOMAIN_ID STREQUAL "")
        set(_nra_domain "${_NRA_DOMAIN_ID}")
        if(DEFINED NROS_DOMAIN_ID AND NOT NROS_DOMAIN_ID STREQUAL ""
           AND NOT NROS_DOMAIN_ID STREQUAL _NRA_DOMAIN_ID)
            # issue 1946.
            message(FATAL_ERROR
                "nano_ros_add_executable(${_NRA_NAME}): the image states domain "
                "${_NRA_DOMAIN_ID} (system.toml) but -DNROS_DOMAIN_ID=${NROS_DOMAIN_ID} "
                "names another. Change one so they agree, or drop the -D "
                "(`cmake -U NROS_DOMAIN_ID <build-dir>` clears a cached one).")
        endif()
    endif()
    # GitHub #3856 (issue 2564). A hand-written entry that names its
    # BRINGUP and IMAGE has stated which image it is, so that image's domain
    # is the one `nros build` would write as DOMAIN_ID. Asked of the same
    # reader, and held to the same agreement rule as DOMAIN_ID.
    if("${_nra_domain}" STREQUAL "" AND _NRA_BRINGUP AND NOT "${_NRA_IMAGE}" STREQUAL "")
        get_filename_component(_nra_bringup_abs "${_NRA_BRINGUP}" ABSOLUTE
            BASE_DIR "${CMAKE_CURRENT_SOURCE_DIR}")
        nros_image_domain_id(_nra_domain DIR "${_nra_bringup_abs}" IMAGE "${_NRA_IMAGE}"
            CONTEXT "nano_ros_add_executable(${_NRA_NAME}): the domain of image `${_NRA_IMAGE}`")
        if(NOT "${_nra_domain}" STREQUAL ""
           AND DEFINED NROS_DOMAIN_ID AND NOT NROS_DOMAIN_ID STREQUAL ""
           AND NOT NROS_DOMAIN_ID STREQUAL _nra_domain)
            message(FATAL_ERROR
                "nano_ros_add_executable(${_NRA_NAME}): image `${_NRA_IMAGE}` states domain "
                "${_nra_domain} (${_nra_bringup_abs}/system.toml) but "
                "-DNROS_DOMAIN_ID=${NROS_DOMAIN_ID} names another. Change one so they "
                "agree, or drop the -D (`cmake -U NROS_DOMAIN_ID <build-dir>` clears a "
                "cached one).")
        endif()
    endif()
    if(NOT "${_nra_domain}" STREQUAL "")
        # Settled above.
    elseif(DEFINED NROS_DOMAIN_ID AND NOT NROS_DOMAIN_ID STREQUAL "")
        set(_nra_domain "${NROS_DOMAIN_ID}")
    else()
        # An `add_subdirectory(<nano-ros>)` leaf: its system.toml was read
        # in nano-ros's scope, which publishes the domain (already agreed
        # with any -D) as a GLOBAL property — issue 1946.
        get_property(_nra_domain GLOBAL PROPERTY NROS_TOP_LEAF_DOMAIN_ID)
    endif()
    if(NOT "${_nra_domain}" STREQUAL "")
        target_compile_definitions(${_NRA_NAME} PRIVATE
            "NROS_ENTRY_DOMAIN_ID=${_nra_domain}")
    endif()
endmacro()

function(nano_ros_entry)
    # Phase 219.D — LAUNCH + ARGS + LANG keyword args.
    # R1 / W4.2 — MODEL <system_model.yaml>: the canonical resolved-model
    # input (RFC-0052); mutually exclusive with LAUNCH.
    # phase-405 W1 — LOCATOR and ARGS are GONE. Each had zero users and carried
    # live-looking code that could never run; dropping them from the parse turns
    # such a call into an UNPARSED_ARGUMENTS error rather than a line that
    # silently does nothing.
    #
    # LAUNCH_ARGS went with them and came BACK (issue 1136, phase-433 W0). The
    # survey that retired it excluded generated CMakeLists "since those are tool
    # output rather than a caller's choice" — and the generator is the only
    # caller that runs in CI. `cmake_root.rs` emits `LAUNCH_ARGS host=robot1`
    # for every arg-bound image, so the removal turned two words into positional
    # SOURCES and every workspace fixture configure died on `Cannot find source
    # file: LAUNCH_ARGS`. It was never dead: it selects the `[[model]]` variant
    # (`--arg` below), which is the ONLY difference between the robot1 and
    # robot2 images — without it both resolve the whole system and become one
    # program.
    #
    # phase-405 W4 — MODEL is GONE. Zero callers passed it, authored OR
    # generated, and it named a resolved artifact directly while BRINGUP+LAUNCH
    # name the INPUT that produces one (phase-330 W4.a). `_NRA_MODEL` is now
    # written only by the launch resolution below, so there is one way in.
    #
    # LAUNCH stays PARSED but is no longer required: 18 generated CMakeLists
    # pass a real launch file, and a generator should be explicit. What changes
    # is that a HUMAN need not write it — every one of the nine authored entries
    # said `LAUNCH default`, which is what BRINGUP alone now means.
    #
    # HOST is kept solely to fail loudly for a pre-phase-326 caller.
    cmake_parse_arguments(_NRA
        "TYPED"
        "NAME;BOARD;LAUNCH;LANG;HOST;BRINGUP;PANIC;DOMAIN_ID;IMAGE;LOCATOR;IMAGE_NET"
        "SOURCES;DEPLOY;LAUNCH_ARGS"
        ${ARGN})

    # Issue 1894 — a DEPLOY/BOARD a CMakeLists wrote must agree with the leaf
    # system.toml. Skipped when `nano_ros_add_executable` already checked what
    # ITS caller wrote and is forwarding resolved values.
    if(NOT _NROS_ENTRY_KEYWORDS_CHECKED)
        nros_entry_keywords_agree("nano_ros_entry(${_NRA_NAME})"
            DEPLOY ${_NRA_DEPLOY} BOARD ${_NRA_BOARD})
    endif()

    # BRINGUP with no LAUNCH means this bringup's default launch. Conditional on
    # BRINGUP on purpose: defaulting unconditionally would turn an entry with
    # nothing at all — a typo, a half-written CMakeLists — from the error below
    # into a silently accepted launch-addressed entry.
    # Issue 2557: an entry of another bringup than this configure's SYSTEM must
    # not build against that SYSTEM's capability axes.
    nros_entry_axes_agree("nano_ros_entry(${_NRA_NAME})" BRINGUP "${_NRA_BRINGUP}")
    if(_NRA_BRINGUP AND NOT _NRA_LAUNCH)
        set(_NRA_LAUNCH "default")
    endif()
    # phase-326 (issue 0364) — the bake-time host partition is gone with
    # `<node machine=>` (ROS 1 syntax). HOST stays PARSED so an old caller
    # fails here with guidance instead of the keyword silently joining
    # SOURCES via UNPARSED_ARGUMENTS.
    #
    # The guidance used to say "point MODEL at the per-host SystemModel" —
    # and phase-330 W4.a / phase-405 W4 took MODEL out of this grammar, so the
    # remedy sent the reader to a keyword nothing parses (issue 1554, which
    # gated it). Same answer as the sibling in `nano_ros_add_executable`.
    if(_NRA_HOST)
        # phase-326 / issue 0364.
        message(FATAL_ERROR
            "nano_ros_entry(${_NRA_NAME}): HOST was removed — "
            "multi-host partitions at RESOLVE time now. Name the "
            "INPUT and the binding instead: `BRINGUP <dir> LAUNCH "
            "<multihost.launch.xml> LAUNCH_ARGS host=${_NRA_HOST}`, with a "
            "matching `[[model]]` declaration in the bringup's system.toml.")
    endif()
    foreach(_req NAME DEPLOY)
        if(NOT _NRA_${_req})
            message(FATAL_ERROR
                "nano_ros_entry: ${_req} required")
        endif()
    endforeach()
    # SOURCES becomes optional when LAUNCH present — the generated TU
    # carries `int main()`. Standalone single-Node entry still needs
    # SOURCES (the caller provides their own `main`).
    if(NOT _NRA_LAUNCH AND NOT _NRA_SOURCES)
        message(FATAL_ERROR
            "nano_ros_entry: SOURCES required when LAUNCH is absent "
            "(single-Node self-bringup mode).")
    endif()
    # Phase 235.B — derive the board key from the Phase 215 board import.
    # `nano_ros_use_board(<name>)` caches `NROS_BOARD_RUNNER`
    # (armfvp / qemu / native / …). When the caller didn't pass an
    # explicit BOARD and an *embedded* board was imported (runner is set
    # and not "native"), default the codegen board key to "zephyr" — the
    # single metadata-driven embedded adapter (RFC-0032 §8a). Everything
    # board-specific (Zephyr BOARD id, DTS overlay, default RMW, runner)
    # already came from board.cmake at the `nano_ros_use_board` call, so
    # the C++ adapter needs only native-vs-Zephyr granularity here.
    if(NOT _NRA_BOARD AND DEFINED NROS_BOARD_RUNNER
       AND NOT "${NROS_BOARD_RUNNER}" STREQUAL ""
       AND NOT "${NROS_BOARD_RUNNER}" STREQUAL "native")
        set(_NRA_BOARD "zephyr")
        message(STATUS
            "nano_ros_entry(${_NRA_NAME}): embedded board imported "
            "(runner=${NROS_BOARD_RUNNER}) — codegen board key => zephyr "
            "(nros::board::ZephyrBoard).")
    endif()
    # phase-482 W3 — `zephyr` is a deploy token that IS its board. A leaf whose
    # `system.toml` says `[image.zephyr] board = "zephyr"` reaches here as
    # DEPLOY zephyr with no BOARD, because `nros dev image leaf-system` reports such a
    # board as naming no separate provider (cmake/NanoRosPackageXml.cmake).
    # The gate below then refused the one deploy whose board needs no naming,
    # so `nano_ros_add_executable` could not build a Zephyr leaf at all (the
    # in-tree Zephyr leaves avoid it by registering components instead).
    # Only inside a Zephyr configure: a HOST configure naming DEPLOY zephyr is
    # still the misuse the gate exists for (cmake_node_register_misuse).
    _nros_is_zephyr(_nra_deploy_in_zephyr)
    if(NOT _NRA_BOARD AND "zephyr" IN_LIST _NRA_DEPLOY AND _nra_deploy_in_zephyr)
        set(_NRA_BOARD "zephyr")
    endif()

    # DEPLOY gate. `linux` (the host board) is always allowed; `native` is
    # refused naming it (phase-500 W1). Any other DEPLOY target is the
    # embedded path (Phase 235.B) and REQUIRES a resolved BOARD — either
    # passed explicitly or derived above from the Phase 215 import. Without
    # one, fail loudly (the pre-235 host-only rule).
    nros_refuse_retired_deploy("nano_ros_entry(${_NRA_NAME})" ${_NRA_DEPLOY} ${_NRA_BOARD})
    foreach(_t IN LISTS _NRA_DEPLOY)
        if(NOT _t STREQUAL "${NROS_HOST_DEPLOY}" AND NOT _NRA_BOARD)
            message(FATAL_ERROR
                "nano_ros_entry: DEPLOY target '${_t}' rejected — "
                "embedded Entry pkgs need a Board. Either import a board "
                "via `nano_ros_use_board(<name>)` (sets NROS_BOARD_RUNNER) "
                "or pass `BOARD <key>` (e.g. zephyr). Host pkgs use "
                "`DEPLOY linux`.")
        endif()
    endforeach()

    # phase-366 — resolved AFTER the argument gates above, not before them.
    #
    # This block ends the configure with a FATAL_ERROR when no nros-c/nros-cpp
    # Rust target is importable, which is the right answer for a real entry and
    # the WRONG one to reach first: a malformed call (embedded DEPLOY with no
    # Board, missing DEPLOY, ...) has no Rust target either, so running this
    # early replaced every one of those diagnostics with a complaint about the
    # panic policy. `cmake_node_register_misuse` caught exactly that — it asserts
    # the embedded-deploy rejection and got "PANIC platform cannot be applied"
    # instead. Validate the call, then act on it.
    # ---- phase-366 M4 / RFC-0077 — this image's ending -------------------
    #
    # `PANIC platform|halt|own`. Applied to the `nros-c`/`nros-cpp` staticlib
    # with `corrosion_set_features()`, which APPENDS, so it reaches the archive
    # even though the crate was imported earlier with its base feature set.
    #
    # It has to be the ENTRY that says this, and it has to be applied after the
    # entry is declared. `nros_feature_set()`'s per-platform table runs at import
    # time from globals and structurally cannot answer the question: "does
    # anything else already supply the handler?" is a property of the link step,
    # not of the RTOS. The same platform gives opposite answers for a
    # Zephyr-hosted C/C++ image (the `zephyr` crate supplies it, so `own`) and a
    # bare one linking `libnros_c.a` (nothing does, so `platform`).
    #
    # phase-366 M5/R2 — absent PANIC now means `platform`, and the per-platform
    # table no longer appends `panic-halt` (those four rows are gone). So an
    # entry that says nothing gets the board's ending, which is the same default
    # `nros::main!()` gives a Rust entry.
    #
    # This carries the behaviour change RFC-0077 called out rather than shipping
    # silently: an embedded C/C++ image used to halt on panic because the table
    # said so, and now ends the way its board ends — printing where the port
    # prints, `k_panic()` on Zephyr, exiting QEMU on the ThreadX RV64 board. An
    # image that wants the old behaviour says `PANIC halt`.
    # issue 0719 — ONE applier, shared with the image paths that cannot call
    # this function (board seams, the ESP-IDF component shim). Everything that
    # used to be inline here — the default, the mapper, cross-entry conflict
    # detection, the externally-applied-lane check (#0689), the four target
    # spellings, and the fail-loud — lives in `nros_apply_panic_policy`, because
    # two of those paths had hand-copied HALF of it.
    nros_apply_panic_policy("${_NRA_PANIC}" "nano_ros_entry(${_NRA_NAME})")

    # Phase 241.D3-rev — infer LANG from the sources when not given.
    # The C and C++ umbrellas are now DISTINCT staticlibs (`libnros_c.a` vs
    # `libnros_cpp.a`, one `std` each), so a C binary must link NanoRos (nros_c)
    # and a C++ binary NanoRosCpp (nros_cpp) — NEVER both, or `std`/compiler-builtins
    # collide. LANG used to default to `cpp`; harmless when NanoRosCpp was an ALIAS of
    # NanoRos, but post-single-runtime that dragged a second Rust staticlib into every
    # C example.
    #
    # phase-469 S3 — the inference is ASKED, not spelled here. This block was
    # one of THREE copies of `\\.(cpp|cxx|cc|C)$` ⇒ cpp, else c; the third
    # (`nano_ros_node_register`) fell through the other way, so an unmapped
    # spelling was C to this site and C++ to that one. `nros dev codegen
    # source-language` is the one producer, and it REFUSES a spelling it does
    # not know instead of picking a side.
    #
    # THE TWO DEFAULTS BELOW ARE THIS SITE'S, AND THEY DIFFER FROM THE VERBS':
    #   * no SOURCES at all — a LAUNCH/MODEL-generated entry — keeps the
    #     historical `cpp`, because the generated carrier TU is C++ and there is
    #     nothing to read a language from.
    #   * SOURCES that settle nothing (headers only) reads `c`, which is what
    #     the old fallthrough produced for exactly that input.
    if(NOT _NRA_LANG)
        if(_NRA_SOURCES)
            nros_language_of_sources(_NRA_LANG
                CONTEXT "nano_ros_entry(${_NRA_NAME})"
                SOURCES ${_NRA_SOURCES})
            if(NOT _NRA_LANG)
                set(_NRA_LANG c)
            endif()
        else()
            set(_NRA_LANG cpp)
        endif()
        message(VERBOSE
            "nano-ros: nano_ros_entry(${_NRA_NAME}): entry language ${_NRA_LANG}")
    endif()

    # Issue 1936 — a C++ image on a cross GCC below the floor is refused HERE,
    # the first point that knows the image is C++. The cross-toolchain module
    # records the fact (and words it) when it resolves the compiler; a C entry
    # keeps that module's warning only. `_NRA_LANG` is always settled by now
    # (a sourceless LAUNCH entry defaults to cpp above).
    if(_NRA_LANG STREQUAL "cpp")
        get_property(_nra_below_floor GLOBAL PROPERTY _NROS_CT_BELOW_FLOOR)
        if(NOT "${_nra_below_floor}" STREQUAL "")
            message(FATAL_ERROR
                "nano_ros_entry(${_NRA_NAME}): a C++ image cannot build here.\n"
                "  ${_nra_below_floor}")
        endif()
    endif()

    # Phase 219.D — LAUNCH-aware fast path: shell `nros dev codegen entry`
    # at configure time, append the generated TU + auto-link sidecar.
    set(_sources_for_exe ${_NRA_SOURCES})
    if(_NRA_LAUNCH)
        # phase-296 R-code.1 — the launch-XML bake is REMOVED; the canonical
        # input is a play_launch-resolved SystemModel.
        if(_NRA_LAUNCH)
            # phase-330 W7 — the INPUT-ADDRESSED spelling: the entry names its
            # launch file (+ BRINGUP dir + optional LAUNCH_ARGS k=v bindings);
            # the model is a build artifact the entry never names. The mapping
            # rule lives ONCE in nros_orchestration_ir::model_location, reached
            # through `nros dev image model-path` — NOT re-implemented here (the
            # second-spelling drift class). This is not the phase-296-deleted
            # parse path: nothing parses launch XML at configure; the launch
            # file ADDRESSES the resolver output the build layer produced.
            if(NOT _NRA_BRINGUP)
                message(FATAL_ERROR
                    "nano_ros_entry: LAUNCH requires BRINGUP <dir> (the bringup "
                    "package directory holding system.toml + launch/).")
            endif()
            set(_nra_mp_args --bringup-dir "${_NRA_BRINGUP}")
            if(NOT _NRA_LAUNCH STREQUAL "default")
                list(APPEND _nra_mp_args --launch "${_NRA_LAUNCH}")
            endif()
            # The arg-bound variant selector. Each `k=v` must match a
            # `[[model]]` declaration in the bringup's system.toml (phase-330
            # W4.0); `nros dev image model-path` refuses an undeclared binding rather
            # than deriving a name nothing produces.
            foreach(_kv IN LISTS _NRA_LAUNCH_ARGS)
                list(APPEND _nra_mp_args --arg "${_kv}")
            endforeach()
            # The board picks the per-target model when one launch serves
            # images on several scheduling targets (`nros configure` resolves one
            # model per target then).
            if(_NRA_BOARD)
                list(APPEND _nra_mp_args --board "${_NRA_BOARD}")
            endif()
            nros_resolve_cli(_nra_mp_tool CONTEXT "nano_ros_entry LAUNCH")
            execute_process(
                COMMAND "${_nra_mp_tool}" dev image model-path ${_nra_mp_args}
                OUTPUT_VARIABLE _NRA_MODEL
                OUTPUT_STRIP_TRAILING_WHITESPACE
                RESULT_VARIABLE _nra_mp_rc
                ERROR_VARIABLE _nra_mp_err)
            if(NOT _nra_mp_rc EQUAL 0)
                nros_cli_failure(_nra_mp_why "${_nra_mp_rc}" "${_nra_mp_err}")
                message(FATAL_ERROR
                    "nano_ros_entry: `nros dev image model-path` failed for LAUNCH "
                    "'${_NRA_LAUNCH}' (bringup ${_NRA_BRINGUP}), ${_nra_mp_why}")
            endif()
            # Issue 1575 -- `nros dev image model-path` NAMES where the model belongs; it
            # does not say one is there. Before `nros configure` it answers with the
            # source-tree rung (`<bringup>/config/system_model.yaml`), which no
            # producer writes, and every consumer below then read "no model"
            # as "nothing to do": the entity facts and the census returned
            # early, and the codegen's own sched task derivation found no file and
            # derived ZERO sched tasks. The image booted single-executor, which
            # proves nothing about sched tasks -- issue 1551's investigation was
            # misled by exactly that boot. A missing model is a refusal here,
            # not a fallback. The opt-out is explicit and names what it gives
            # up; nothing in the tree sets it.
            if(NOT EXISTS "${_NRA_MODEL}")
                if(NROS_ALLOW_UNSYNCED_MODEL OR "$ENV{NROS_ALLOW_UNSYNCED_MODEL}")
                    message(WARNING
                        "nano_ros_entry(${_NRA_NAME}): no SystemModel at ${_NRA_MODEL} "
                        "and NROS_ALLOW_UNSYNCED_MODEL is set -- the image gets no "
                        "entity facts, no census check and no model-sized pools.")
                else()
                    # Ruling R53: a command that re-runs cmake on this dir.
                    nros_reconfigure_remedy(_cfg _again ALTERNATIVE _alt)
                    if("${_cfg}" STREQUAL "")
                        set(_cfg "`nros configure`")
                    endif()
                    if(NOT "${_alt}" STREQUAL "")
                        set(_alt "  ${_alt}\n")
                    endif()
                    # phase-330 W4.a (the model is a build artifact); issue 1575 (configuring
                    # without it derived no sched tasks and sized no pools, silently).
                    message(FATAL_ERROR
                        "nano_ros_entry(${_NRA_NAME}): the SystemModel for bringup "
                        "${_NRA_BRINGUP} (launch '${_NRA_LAUNCH}') does not exist:\n"
                        "  ${_NRA_MODEL}\n"
                        "It is a BUILD ARTIFACT that only `nros configure` writes "
                        "— run it in the workspace, then configure "
                        "this build again:\n"
                        "  ${_cfg}\n"
                        "  ${_again}\n"
                        "${_alt}"
                        "Configuring without it used to derive no sched tasks and size no "
                        "pools, silently. To configure anyway, knowing "
                        "that, pass -DNROS_ALLOW_UNSYNCED_MODEL=ON.")
                endif()
            endif()
            # Re-resolve when the USER'S inputs change. DEDUPED: several
            # entries share one bringup (workspaces/c has 7), and a duplicate
            # CMAKE_CONFIGURE_DEPENDS entry becomes a duplicate OUTPUT on the
            # generated missing-inputs phony rule — pinned ninja 1.13 hard-
            # errors "defined as an output multiple times" (1.10 tolerated it).
            # NORMALIZED paths: each entry spells the shared bringup via its
            # own ${CMAKE_CURRENT_SOURCE_DIR}/../…, so string-dedupe alone
            # still emits N distinct spellings of ONE file — which ninja
            # normalizes into duplicate outputs on the missing-inputs phony
            # rule (pinned 1.13 hard-errors; 1.10 tolerated it).
            file(REAL_PATH "${_NRA_BRINGUP}/system.toml" _nra_dep_toml)
            get_property(_nra_cfg_deps DIRECTORY PROPERTY CMAKE_CONFIGURE_DEPENDS)
            if(NOT "${_nra_dep_toml}" IN_LIST _nra_cfg_deps)
                set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS
                    "${_nra_dep_toml}")
            endif()
            if(NOT _NRA_LAUNCH STREQUAL "default")
                file(REAL_PATH "${_NRA_BRINGUP}/launch/${_NRA_LAUNCH}" _nra_dep_launch)
                get_property(_nra_cfg_deps DIRECTORY PROPERTY CMAKE_CONFIGURE_DEPENDS)
                if(NOT "${_nra_dep_launch}" IN_LIST _nra_cfg_deps)
                    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS
                        "${_nra_dep_launch}")
                endif()
            endif()
            set(_NRA_LAUNCH "")
        endif()
        if(NOT _NRA_LANG)
            set(_NRA_LANG cpp)
        endif()
        if(NOT (_NRA_LANG STREQUAL "cpp" OR _NRA_LANG STREQUAL "c"))
            message(FATAL_ERROR
                "nano_ros_entry: LANG '${_NRA_LANG}' rejected — "
                "expected 'cpp' (default) or 'c'.")
        endif()
        # Phase 240.2b (RFC-0043) — TYPED routes each launch node to the real
        # executor via its component object (`--typed`), reading the cmake
        # metadata for each node's C++ class + header. C++ only; the metadata
        # must already list every component, so the node pkgs' add_subdirectory
        # has to precede the entry's (it links them anyway).
        # Phase 257 (W0-A) — TYPED now supports LANG c too: the generated C TU
        # routes each node to the real executor via its `RCLC_C_COMPONENT`
        # factory/configure seam + `nros_board_native_run_components`.
        # `_NRA_MODEL` is `nros dev image model-path`'s answer and is used AS GIVEN.
        # Phase-484 W6d: a second ladder used to re-route it here
        # (`$NROS_MODEL_DIR/<name>`, then `${CMAKE_BINARY_DIR}/nros/<name>`) —
        # a mirror of `nros_orchestration_ir::model_location`, which already
        # searches `$NROS_MODEL_DIR` (this process's env reaches the verb), and
        # a rung nothing writes. Worse, it ran AFTER the verb's `model_gate`
        # check (phase-460 W1), so a re-routed model was one the gate never saw.

        # phase-392 W5.c recorded the entity figures this entry DECLARES here
        # (`nros_record_entity_facts`); phase-486 retired that with the last
        # `NROS_DECLARED_*` fact it folded. The sizing descriptor states them.
        include("${_NROS_ENTRY_DIR}/NanoRosEntityFacts.cmake")

        # phase-463 W4 -- and, for a cross image, whether the CODE agrees with
        # the contract those figures came from. See the function's header.
        _nros_entry_require_fresh_census(
            NAME    "${_NRA_NAME}"
            MODEL   "${_NRA_MODEL}"
            BRINGUP "${_NRA_BRINGUP}"
            DEPLOY  ${_NRA_DEPLOY})

        _nros_entry_invoke_codegen(
            NAME      "${_NRA_NAME}"
            LANG      "${_NRA_LANG}"
            LAUNCH    "${_NRA_LAUNCH}"
            MODEL     "${_NRA_MODEL}"
            BOARD     "${_NRA_BOARD}"
            BRINGUP   "${_NRA_BRINGUP}"
            IMAGE     "${_NRA_IMAGE}"
            ARGS_LIST ""
            TYPED     "${_NRA_TYPED}"
            OUT_VAR_GEN     _gen_tu
            OUT_VAR_LINKLIB _link_libs_cmake)
        list(APPEND _sources_for_exe "${_gen_tu}")
    endif()
    if(_NRA_LANG STREQUAL "c")
        set(_lang_tag "c")
    else()
        set(_lang_tag "cpp")
    endif()

    # phase-263 C2d — Zephyr build model. Unlike FreeRTOS/NuttX/ThreadX (add_executable +
    # `nros_platform_link_app`), a Zephyr app is the `app` target that the entry
    # CMakeLists' `find_package(Zephyr)` created. `nano_ros_entry` is the C/C++ analog of
    # zephyr-lang-rust's `rust_cargo_application()`: after find_package it wires the
    # generated entry TU into `app`, rather than building its own executable.
    set(_nra_is_zephyr FALSE)
    # issue 0326 — shared predicate.
    _nros_is_zephyr(_nra_zephyr_detected)
    if(_nra_zephyr_detected)
        set(_nra_is_zephyr TRUE)
    endif()

    if(_nra_is_zephyr)
        if(NOT TARGET app)
            message(FATAL_ERROR
                "nano_ros_entry(BOARD zephyr …): no Zephyr `app` target. A Zephyr workspace "
                "entry CMakeLists must call `find_package(Zephyr REQUIRED HINTS "
                "$ENV{ZEPHYR_BASE})` BEFORE project() so the `app` target exists.")
        endif()
        # Issue 1550 -- the ENTRY road's domain check. `nros_system_generate`
        # has refused a Kconfig/system.toml disagreement since issue 1423, but
        # an entry built with `nano_ros_add_executable` never reaches it: the
        # leaf's system.toml was read (`nano_ros_read_leaf_system`, which
        # prints its domain_id) and compared with nothing, and a transport
        # snippet that stated no domain left the image on Kconfig's 0.
        set(_nra_sys_file "")
        if(NROS_LEAF_SYSTEM)
            set(_nra_sys_file "${CMAKE_CURRENT_SOURCE_DIR}/system.toml")
        endif()
        nros_check_domain_agreement(
            SYSTEM_DOMAIN "${NROS_LEAF_DOMAIN_ID}"
            SYSTEM_FILE "${_nra_sys_file}"
            CONTEXT "nano_ros_entry(${_NRA_NAME})")
        # The generated entry TU defines `int main(void)` (board_is_zephyr shape). It MUST
        # go directly into `app`: Zephyr links `libapp.a` whole-archive (so `main` is pulled
        # as a strong symbol, overriding Zephyr's weak default `main`), and the TU inherits
        # `app`'s include set — incl. the per-build `<nros/nros_{,cpp_}config_generated.h>`
        # storage-size headers the Zephyr module emits into
        # the cargo target dir's `nros-{c,cpp}-generated` via
        # `zephyr_include_directories` — and `app`'s `nros_cpp_cargo_build` ordering, for
        # free. (A separate static lib does NOT get whole-archived → `main` silently dropped.)
        # Issue 2746 -- one program per Zephyr image.
        _nros_zephyr_claim_app_program("${_NRA_NAME}" "nano_ros_entry(${_NRA_NAME})")
        target_sources(app PRIVATE ${_sources_for_exe})
        # phase-518 — `app` belongs to the application's root directory, so
        # sources added from a package's own directory (a ported workspace's
        # `src/<pkg>/CMakeLists.txt`) lose that directory's
        # `include_directories()` / `add_compile_definitions()` /
        # `add_compile_options()`: ros2/demos `manual_composition.cpp` could not
        # find its package's `composition/client_component.hpp`. They go onto
        # the sources themselves, in `app`'s directory. The root directory's
        # own settings already apply there, so nothing is copied for it.
        get_target_property(_nra_app_dir app SOURCE_DIR)
        if(NOT CMAKE_CURRENT_SOURCE_DIR STREQUAL _nra_app_dir)
            foreach(_nra_prop INCLUDE_DIRECTORIES COMPILE_DEFINITIONS COMPILE_OPTIONS)
                get_property(_nra_vals DIRECTORY PROPERTY ${_nra_prop})
                # phase-518 W4 — but never position-independent code. A source
                # property comes AFTER Zephyr's own `-fno-pic` on the command
                # line, so a package's `-fPIC` (Nav2's `nav2_package()` adds it
                # to the whole directory) won there, and Zephyr's linker script
                # discards the `.got` that code reads every global through:
                # "`_GLOBAL_OFFSET_TABLE_` ... defined in discarded section".
                # The kernel image is one static link; nothing in it is PIC.
                if(_nra_prop STREQUAL "COMPILE_OPTIONS")
                    list(FILTER _nra_vals EXCLUDE REGEX "^-f(PIC|pic|PIE|pie)$")
                endif()
                if(_nra_vals)
                    set_property(SOURCE ${_sources_for_exe} TARGET_DIRECTORY app
                        APPEND PROPERTY ${_nra_prop} ${_nra_vals})
                endif()
            endforeach()
        endif()
        # The node component libs are linked by the sidecar (below) to ${_NRA_NAME}; carry
        # them in a placeholder static lib (Zephyr needs a real target for the sidecar's
        # `target_link_libraries`) and link it into `app`, so the component archives reach
        # `app`'s final link and resolve the `__nros_c_component_*` seams the TU references.
        set(_nra_app_stub "${CMAKE_CURRENT_BINARY_DIR}/${_NRA_NAME}_zephyr_components_stub.c")
        # The typedef keeps the TU non-empty: ISO C forbids an empty one, and a
        # ported package built `-Wpedantic -Werror` refused it (phase-518 W4).
        # CONFIGURE writes only on a content change, so an old stub is replaced
        # without re-staling an unchanged one.
        file(CONFIGURE OUTPUT "${_nra_app_stub}" CONTENT
            "/* phase-263 C2d — placeholder so the auto-link sidecar has a real target;\n   the node component libs link PRIVATE here and propagate to `app`. */\ntypedef int nros_zephyr_components_stub_t;\n")
        add_library(${_NRA_NAME} STATIC "${_nra_app_stub}")
        target_link_libraries(app PRIVATE ${_NRA_NAME})
        # phase-482 W3 — say so on the placeholder, so a dependency the user
        # names for `${_NRA_NAME}` (`ament_target_dependencies(<name> …)`) can
        # be routed to `app`, where the sources it is for are compiled. Linked
        # to the placeholder instead, a header-only dependency such as
        # `diagnostic_updater` never reaches those sources' include path.
        set_property(TARGET ${_NRA_NAME} PROPERTY NROS_SOURCES_IN_TARGET app)
    elseif(NOT TARGET ${_NRA_NAME})
        # phase-518 — the image itself: past the ament surface's
        # `add_executable` wrapper, which routes a stock CMakeLists' executable
        # HERE (NanoRosAmentSurface.cmake).
        set(_NROS_IN_IMAGE_ADD_EXECUTABLE TRUE)
        add_executable(${_NRA_NAME} ${_sources_for_exe})
        # Phase 257 (W0-A) — a TYPED C entry drives the `nros_cpp_*` runtime
        # (`nros_board_native_run_components`, `nros_cpp_node_create`), which lives
        # in the C++ umbrella, so it links NanoRosCpp like a C++ entry — NOT the
        # C-only NanoRos. A legacy (non-typed) C entry keeps NanoRos.
        # issue 0425 — the C++ umbrella wins whenever it exists: it BUNDLES
        # nros-c, so a legacy C entry's `nros_*` calls still resolve and the
        # executable links exactly ONE Rust staticlib, which is the "NEVER both"
        # rule above. A pure-C workspace has no `NanoRosCpp` target and keeps
        # `NanoRos` unchanged.
        if(TARGET NanoRos::NanoRosCpp)
            nros_link_app_dependency(${_NRA_NAME} NanoRos::NanoRosCpp)
        elseif(TARGET NanoRos::NanoRos)
            nros_link_app_dependency(${_NRA_NAME} NanoRos::NanoRos)
        endif()
    else()
        # Target may have been declared by a sibling call (e.g. the
        # user supplied an empty SOURCES + LAUNCH/MODEL). Ensure the
        # generated TU still ends up on the target.
        if(_NRA_LAUNCH)
            target_sources(${_NRA_NAME} PRIVATE "${_gen_tu}")
        endif()
    endif()

    # Phase 219.J — auto-link every Node-pkg static lib the launch XML /
    # SystemModel named. The sidecar `<bin>/<exe>_link_libs.cmake` is
    # emitted by the same CLI invocation as the generated TU; it carries
    # one `target_link_libraries(<exe> PRIVATE <pkg>_<exec>_component)`
    # call per unique `(pkg, exec)` pair. RFC-0052 W4.3: the MODEL arm
    # emits the same sidecar (plan_from_model resolves the components), so
    # it must be included on the MODEL path too — otherwise a TYPED entry's
    # generated TU never sees the component class headers those libs carry
    # (their PUBLIC include dirs) and fails with `<pkg>/<Class>.hpp: No
    # such file`.
    if((_NRA_LAUNCH OR _NRA_MODEL) AND _link_libs_cmake)
        include("${_link_libs_cmake}")
    endif()

    # phase-544 W2 (issue 2273) -- a component archive that calls a Zephyr
    # kernel service (`k_busy_wait`, `k_sleep`, ...) must be followed by
    # `libkernel.a` on the link line. Zephyr whole-archives `app` and its own
    # libraries, names `libkernel.a` once, and only THEN the archives `app`
    # reaches through the placeholder above, so ld's single pass had already
    # left the kernel behind: `undefined reference to z_impl_k_busy_wait` from
    # `violation-cpp`'s handler on mps2/an385. native_sim never showed it.
    # The edge is a property of each component ARCHIVE (it calls the kernel),
    # so it goes on the archive: CMake places a static library's dependencies
    # after it. Naming the kernel on the placeholder instead was measured NOT
    # to work: the components arrive through `<pkg>_<exec>_component`
    # INTERFACE wrappers, and the closure put `libkernel.a` ahead of them.
    if(_nra_is_zephyr AND TARGET kernel AND TARGET ${_NRA_NAME})
        get_target_property(_nra_comp_links ${_NRA_NAME} LINK_LIBRARIES)
        set(_nra_comp_archives "")
        foreach(_nra_c IN LISTS _nra_comp_links)
            if(NOT TARGET ${_nra_c})
                continue()
            endif()
            get_target_property(_nra_c_type ${_nra_c} TYPE)
            if(_nra_c_type STREQUAL "STATIC_LIBRARY")
                list(APPEND _nra_comp_archives ${_nra_c})
            elseif(_nra_c_type STREQUAL "INTERFACE_LIBRARY")
                get_target_property(_nra_c_inner ${_nra_c} INTERFACE_LINK_LIBRARIES)
                foreach(_nra_i IN LISTS _nra_c_inner)
                    if(TARGET ${_nra_i})
                        get_target_property(_nra_i_type ${_nra_i} TYPE)
                        if(_nra_i_type STREQUAL "STATIC_LIBRARY")
                            list(APPEND _nra_comp_archives ${_nra_i})
                        endif()
                    endif()
                endforeach()
            endif()
        endforeach()
        list(REMOVE_DUPLICATES _nra_comp_archives)
        foreach(_nra_a IN LISTS _nra_comp_archives)
            get_target_property(_nra_a_imported ${_nra_a} IMPORTED)
            # The property, not `target_link_libraries(... INTERFACE ...)`:
            # a stock package that linked its archive with the PLAIN
            # signature (phase-518's ament ports do) refuses a keyword call.
            if(NOT _nra_a_imported)
                set_property(TARGET ${_nra_a} APPEND PROPERTY
                    INTERFACE_LINK_LIBRARIES kernel)
            endif()
        endforeach()
    endif()

    # Issue 1598 put each spawned sched task's RTOS task stack in `.bss`, declared by the
    # generated entry. On FreeRTOS those stacks used to come out of heap_4, so
    # the heap default still budgeted for them and the bytes were reserved
    # twice: realtime-cpp's `demo_bringup:freertos` overflowed RAM by 151,024
    # bytes with a 3 MiB `ucHeap` beside two 256 KiB `__nros_sched_task_stack_*`.
    # The sidecar states the moved total; the kernel's DEFAULT heap subtracts
    # it (`FreeRTOSConfig.h`), so the move is a move and not a second
    # reservation. An explicit `NROS_MEMORY_HEAP_BYTES` is a size someone chose
    # and is left alone. On `freertos_config`, because every TU that includes
    # `FreeRTOSConfig.h` must agree on `configTOTAL_HEAP_SIZE` (issue 1197).
    if(TARGET ${_NRA_NAME} AND TARGET freertos_config)
        get_target_property(_nra_sched_task_bss ${_NRA_NAME} NROS_SCHED_TASK_STACKS_BSS_BYTES)
        if(_nra_sched_task_bss)
            # Whole KiB, rounded DOWN, so the heap never shrinks by more than
            # actually moved.
            math(EXPR _nra_sched_task_bss_kb "${_nra_sched_task_bss} / 1024")
            get_property(_nra_prev GLOBAL PROPERTY _NROS_FREERTOS_SCHED_TASK_STACKS_IN_BSS_KB)
            if(_nra_prev AND NOT _nra_prev STREQUAL _nra_sched_task_bss_kb)
                message(FATAL_ERROR
                    "nano_ros_entry(${_NRA_NAME}): this configure already "
                    "sized the shared FreeRTOS kernel's heap for an entry whose "
                    "sched task stacks moved ${_nra_prev} KiB to .bss; this one moves "
                    "${_nra_sched_task_bss_kb} KiB. One kernel has one heap, so two "
                    "sched-task entries need two build directories.")
            endif()
            if(NOT _nra_prev)
                set_property(GLOBAL PROPERTY
                    _NROS_FREERTOS_SCHED_TASK_STACKS_IN_BSS_KB "${_nra_sched_task_bss_kb}")
                nros_freertos_config_define(
                    "NROS_FREERTOS_SCHED_TASK_STACKS_IN_BSS_KB=${_nra_sched_task_bss_kb}")
            endif()
        endif()
    endif()

    # Issue 2812 -- the FreeRTOS heap and the ThreadX byte pool were measured
    # on one-node images; each further parameter-serving node and lifecycle
    # machine this image's inventory counts adds its servers' buffer pairs.
    # Nothing is defined for a one-node image, which compiles as before.
    nros_entity_inventory_knobs_file(_nra_service_heap_fragment)
    nros_rtos_service_heap_apply(${_NRA_NAME} "${_nra_service_heap_fragment}")

    # Issue 2017 (RFC-0108 D6) -- a sched-task entry is a LEVEL image, and its
    # kernel must not time-slice a level against an equal-priority task in the
    # middle of a callback. `configUSE_TIME_SLICING` is compiled into the
    # kernel, so the entry's sidecar states the fact (`NROS_LEVEL_IMAGE`) and
    # this hands it to every TU that includes `FreeRTOSConfig.h`, which turns
    # slicing off (on `freertos_config`, issue 1197's carrier). A single-executor
    # entry states nothing and keeps the kernel default. One configure builds
    # one kernel: a level entry beside a single-executor one in the same build
    # directory gives both the level kernel, which the single-executor one runs on
    # unchanged (its tasks block; slicing only rotated equal priorities).
    if(TARGET ${_NRA_NAME} AND TARGET freertos_config)
        get_target_property(_nra_level_image ${_NRA_NAME} NROS_LEVEL_IMAGE)
        if(_nra_level_image)
            get_property(_nra_level_done GLOBAL PROPERTY _NROS_FREERTOS_LEVEL_IMAGE)
            if(NOT _nra_level_done)
                set_property(GLOBAL PROPERTY _NROS_FREERTOS_LEVEL_IMAGE 1)
                nros_freertos_config_define("NROS_FREERTOS_LEVEL_IMAGE=1")
            endif()
        endif()
    endif()

    # phase-263 C2c — on Zephyr the generated entry TU is compiled INTO `app` (not into
    # ${_NRA_NAME}), and a TYPED C++ entry `#include`s each node's component CLASS header
    # (`<pkg>/<Class>.hpp`). The sidecar above linked the component libs PRIVATE to the
    # ${_NRA_NAME} placeholder, so their PUBLIC include dirs do NOT reach `app`. Propagate
    # each linked component's interface include dirs onto `app` so the entry TU finds the
    # class headers. (Native/embedded entries compile the TU into ${_NRA_NAME}/the exe, which
    # links the components directly, so they already see these includes.)
    if(_nra_is_zephyr AND TARGET app AND TARGET ${_NRA_NAME})
        get_target_property(_nra_comp_libs ${_NRA_NAME} LINK_LIBRARIES)
        if(_nra_comp_libs)
            foreach(_nra_comp ${_nra_comp_libs})
                if(TARGET ${_nra_comp})
                    target_include_directories(app PRIVATE
                        $<TARGET_PROPERTY:${_nra_comp},INTERFACE_INCLUDE_DIRECTORIES>)
                endif()
            endforeach()
        endif()
    endif()

    # Phase 249 P4a (issue 0057) — wire the strong `nros_app_register_backends()`
    # for native (host) C/C++ entries. `nros_cpp_init` / `rclc_support_init`
    # call that symbol unconditionally, and P4a removed its weak default — the only
    # def is the one `nano_ros_link_rmw()` (via `nros_platform_link_app`) generates.
    # The `nano_ros_node_register` native carrier (244.C4) calls it, but the
    # LAUNCH-based `nano_ros_entry` path created the exe here, so that carrier's
    # `NOT TARGET` guard skips it — leaving a workspace native C/C++ Entry with an
    # undefined `nros_app_register_backends` at link (the cpp/mixed workspace fixture
    # link failure). The Rust workspace Entry is cargo-built (linkme, no
    # `nros_cpp_init`) so it is exempt; embedded Entries take the board link path.
    # `nano_ros_link_rmw` is idempotent (single accumulated stub), so this is safe
    # even when a node-register call also wired the same target.
    if(TARGET ${_NRA_NAME}
       AND NROS_PLATFORM STREQUAL "posix"
       AND COMMAND nros_platform_link_app
       AND ("${NROS_HOST_DEPLOY}" IN_LIST _NRA_DEPLOY))
        nros_platform_link_app_deferred(${_NRA_NAME})
    endif()

    # phase-206 W2 — bake this bringup's own RMW config, on the ENTRY path.
    #
    # The sibling wiring is `nros_system_generate` (the Zephyr 212.H.1 shim).
    # Both are needed and neither covers the other: NO in-tree example calls the
    # shim -- its only callers are the `multi_pkg_workspace_zephyr` and
    # `zephyr_self_pkg` test fixtures -- while a real workspace/west image comes
    # through HERE. Wiring only the shim left the mechanism reachable from the
    # fixtures and from nothing a user builds.
    #
    # THE INCLUDE GOES ON THE BACKEND TARGET, not on the entry. `session.cpp` is
    # the TU that reads the generated header, and it compiles into
    # `nros_rmw_<backend>` -- a different target from the executable. Attaching
    # the directory to the entry alone would configure cleanly, compile cleanly,
    # and bake nothing into the image; that is the failure mode this whole work
    # item exists to stop being possible. The entry gets it too, for a C++ entry
    # that includes the header itself.
    #
    # Guarded on the target EXISTING because a consumer that finds NanoRos as an
    # installed package has an IMPORTED backend it cannot recompile. That case
    # gets a warning rather than silence -- a config that does not apply must not
    # look like one that did.
    if(_NRA_BRINGUP)
        nros_resolve_image_rmw(_nra_rmw)

        if(_nra_rmw)
            set(_nra_cfg_dir "${CMAKE_BINARY_DIR}/nros-rmw-user-config")
            nros_bake_rmw_user_config(
                BRINGUP "${_NRA_BRINGUP}"
                IMAGE   "${_NRA_IMAGE}"
                BACKEND "${_nra_rmw}"
                OUT_DIR "${_nra_cfg_dir}"
                RESULT  _nra_cfg_header)
            if(_nra_cfg_header)
                # ZEPHYR FIRST: the backend TUs are compiled into the Zephyr
                # MODULE library (`zephyr_library_sources` in
                # zephyr/cmake/nros_rmw_<backend>.cmake), so there is no
                # `nros_rmw_<backend>` target to hang an include on and the
                # branch below is dead there. Measured on
                # `build-ws-cpp-entry-cyclonedds`: the bake fired, the header
                # was byte-identical to the SSoT, Cyclone linked (`ddsi_`
                # x14283) -- and the ELF carried none of the user's bytes,
                # because `session.cpp` never saw the directory.
                #
                # `zephyr_include_directories` is what the sibling wiring
                # (`nros_system_generate`) uses for exactly this reason.
                if(COMMAND zephyr_include_directories)
                    zephyr_include_directories("${_nra_cfg_dir}")
                    message(STATUS
                        "nano-ros: ${_nra_rmw} user config reaches the Zephyr "
                        "module library (entry ${_NRA_NAME})")
                elseif(TARGET nros_rmw_${_nra_rmw})
                    target_include_directories(nros_rmw_${_nra_rmw}
                        PRIVATE "${_nra_cfg_dir}")
                    message(STATUS
                        "nano-ros: ${_nra_rmw} user config reaches "
                        "nros_rmw_${_nra_rmw} (entry ${_NRA_NAME})")
                else()
                    message(WARNING
                        "nano_ros_entry(${_NRA_NAME}): ${_NRA_BRINGUP} ships an "
                        "${_nra_rmw} config, but target nros_rmw_${_nra_rmw} is "
                        "not in this build tree (an imported/installed backend "
                        "cannot be recompiled), so the config CANNOT take "
                        "effect. Build the backend from source, or set "
                        "CYCLONEDDS_URI at run time on a hosted target.")
                endif()
                if(TARGET ${_NRA_NAME})
                    target_include_directories(${_NRA_NAME}
                        PRIVATE "${_nra_cfg_dir}")
                endif()
            endif()
        endif()
    endif()

    # phase-263 C2b — bake the connect locator BEFORE the embedded link pass. On NuttX the
    # board overlay's `nros_platform_link_app` FERRIES the target's COMPILE_DEFINITIONS into the
    # cargo cc-rs kernel build AT CONFIGURE TIME, so `NROS_ENTRY_LOCATOR` must already be on the
    # target when the link pass runs — otherwise the entry TU bakes the `<rclcpp/detail/main.hpp>` default
    # (tcp/127.0.0.1:7447) and never connects to the host router. (FreeRTOS/ThreadX link at BUILD
    # time, so their order is immaterial — but setting it here is correct for them too; the later
    # block then only does the FreeRTOS app-config TU + header-mirror ordering.) Zephyr is exempt
    # (Kconfig locator). Precedence: -DNROS_ENTRY_LOCATOR cache > per-board default
    # (threadx-linux dials host loopback; QEMU boards dial the slirp host 10.0.2.2).
    # Whether THIS entry targets the active board. Two spellings (phase-287 W5):
    #   * workspace system.toml deploy targets are NAMED BY BOARD — the active
    #     `NROS_BOARD` appears in the entry's DEPLOY list (phase-263 C2);
    #   * the RFC-0048 `package.xml <export><nano_ros deploy=…/>` tuple carries
    #     the deploy/PLATFORM token ("freertos", …) in DEPLOY while the board
    #     rides the `board=` attr — there the active platform matches instead.
    # Normalize legacy/variant platform spellings to the deploy token before
    # comparing (`threadx_linux` / `threadx_riscv64` → `threadx`,
    # `freertos_armcm3` → `freertos`, `nuttx_armv7a` → `nuttx`) — the just
    # recipes still pass `-DNROS_PLATFORM=threadx_linux`, which the root
    # maps to the threadx module but would never equal the tuple's `threadx`.
    nros_platform_family(_nra_platform_norm "${NROS_PLATFORM}")
    # issue 0735 — the board-name test is ONE of the three arms, not a gate over
    # all of them. It used to open `if(DEFINED NROS_BOARD)`, which makes a
    # board NAME the precondition for being a board. That is a proxy for "this
    # is an embedded build", and it is exactly inverted for RFC-0064: a board
    # arriving through an integration shell contributes NO files to this tree
    # and therefore has no `NROS_BOARD` to define — that is the design (the
    # FreeRTOS platform module's board-less mode exists for it; ESP-IDF's shell
    # is 146 lines with no board name at all).
    #
    # So every shell-integrated entry answered FALSE and silently lost all
    # three dependent blocks below: the `NROS_ENTRY_LOCATOR` + domain bake (the
    # entry connects nowhere), `nros_platform_link_app_deferred()` (NO platform
    # link — no family C glue, no `freertos_platform` on the target), and the
    # FreeRTOS `NROS_APP_CONFIG` TU (network + task sizing fall back to
    # defaults). Configure succeeded, the build succeeded, the image was wrong.
    #
    # Dropping the outer guard cannot change any in-tree board's answer: every
    # one of them defines `NROS_BOARD`, and with it unset the first clause
    # is simply false. All three dependent blocks independently require a
    # non-posix platform, so the host lane is untouched either way.
    set(_nra_board_active FALSE)
    if(("${NROS_BOARD}" IN_LIST _NRA_DEPLOY)
       OR ("${NROS_PLATFORM}" IN_LIST _NRA_DEPLOY)
       OR ("${_nra_platform_norm}" IN_LIST _NRA_DEPLOY))
        set(_nra_board_active TRUE)
    endif()

    set(_nra_locator "")
    set(_nra_domain "")
    if(TARGET ${_NRA_NAME}
       AND NOT NROS_PLATFORM STREQUAL "posix"
       AND NOT _nra_is_zephyr
       AND _nra_board_active)
        # issue 0946 — ONE producer. This ladder used to be spelled out here AND
        # again, with different values, in NanoRosNodeRegister.cmake's three RTOS
        # carriers. Both are now rungs of `_nros_resolve_entry_locator()`, which
        # preserves each lane's own answers rather than merging them (they cite
        # different networks; see NanoRosEntryLocator.cmake).
        # Phase-535 W3 — the image's own locator and network, which the
        # generated root emits per entry (`LOCATOR` / `IMAGE_NET`): the pair
        # images of one bringup share this configure. Set in THIS function's
        # scope, so they shadow the configure-wide values for this entry only;
        # the resolver and `nros_image_net` read them from here.
        set(_nros_image_locator "${_NRA_LOCATOR}")
        if(_NRA_IMAGE_NET)
            set(NROS_IMAGE_NET "${_NRA_IMAGE_NET}")
        endif()
        _nros_resolve_entry_locator(entry
            "${NROS_PLATFORM}" "${NROS_BOARD}" _nra_locator)
        nros_locator_c_define(_nra_loc_def NROS_ENTRY_LOCATOR "${_nra_locator}")
        target_compile_definitions(${_NRA_NAME} PRIVATE "${_nra_loc_def}")
        # Issue 2555 — the image's network, as a C string, for a board whose
        # start reads it at run time (`<nros/board.h>`'s
        # `nros_board_image_config_t`, filled by the board's per-entry
        # `main`). Per ENTRY, from the shadow above: the runtime archive is one
        # per configure and cannot tell two images apart.
        nros_image_net(_nra_image_net)
        if(NOT "${_nra_image_net}" STREQUAL "")
            nros_locator_c_define(_nra_net_def NROS_IMAGE_NET "${_nra_image_net}")
            target_compile_definitions(${_NRA_NAME} PRIVATE "${_nra_net_def}")
        endif()
        # RFC-0132 D4 -- the image's CAN frame device, on a host-stack board
        # (`freertos-posix`, `threadx-linux`); a no-op on any other stack.
        set(_nra_can_board "${NROS_BOARD}")
        if(_nra_can_board STREQUAL "")
            set(_nra_can_board "${_NRA_BOARD}")
        endif()
        if(NOT _nra_can_board STREQUAL "")
            nros_entry_can_image(${_NRA_NAME} "${_nra_can_board}")
            # Issue 2788 -- a board with no CAN backend: the fail-loud defaults.
            nros_entry_can_defaults(${_NRA_NAME} "${_nra_can_board}")
        endif()
        _nros_entry_bake_domain()
    endif()

    # Issue 2714 -- the HOST bakes what the image STATES, too. It used to bake
    # nothing (the block above excludes posix), so a `linux` image dropped its
    # system.toml `domain_id` / `locator` and joined domain 0. Only stated
    # values, never the lane defaults the block above resolves a locator from:
    # an unstated one leaves the baked rung empty, so `$NROS_LOCATOR` and then
    # the linked backend's own default speak. Either way the environment
    # outranks the bake, in the one resolver the runners reach.
    if(TARGET ${_NRA_NAME} AND NROS_PLATFORM STREQUAL "posix")
        if(NOT "${_NRA_LOCATOR}" STREQUAL "")
            nros_locator_c_define(_nra_loc_def NROS_ENTRY_LOCATOR "${_NRA_LOCATOR}")
            target_compile_definitions(${_NRA_NAME} PRIVATE "${_nra_loc_def}")
        endif()
        _nros_entry_bake_domain()
        # A STATED domain, so `<rclc/detail/entry_config.h>` passes a stated
        # 0 as the C ABI's explicit zero and a differing `$ROS_DOMAIN_ID` is
        # reported as overriding it.
        if(NOT "${_nra_domain}" STREQUAL "")
            target_compile_definitions(${_NRA_NAME} PRIVATE NROS_ENTRY_DOMAIN_STATED)
        endif()
        # RFC-0132 D4 (phase-560 W9.e) -- the image's CAN frame device, handed
        # to the `socketcan` backend's `open(NULL)`. The image's own network
        # shadows the configure's in this scope, as on the block above.
        if(_NRA_IMAGE_NET)
            set(NROS_IMAGE_NET "${_NRA_IMAGE_NET}")
        endif()
        set(_nra_can_board "${NROS_BOARD}")
        if(_nra_can_board STREQUAL "")
            set(_nra_can_board "${_NRA_BOARD}")
        endif()
        if(_nra_can_board STREQUAL "")
            set(_nra_can_board "linux")
        endif()
        nros_entry_can_image(${_NRA_NAME} "${_nra_can_board}")
    endif()

    # Issue 1050 defect (3) — bake the RMW SELECTOR, and do it OUTSIDE the block
    # above.
    #
    # The locator and domain bakes are gated on a non-posix, non-Zephyr, active
    # board, because a locator is an embedded-deployment fact. The selector is
    # not: the case it exists for is a HOSTED one. A Rust backend compiled into
    # `libnros_cpp.a` registers itself from an `.init_array` ctor, which runs
    # before `main` and therefore before the image's own generated
    # `nros_app_register_backends()`. So on hosted POSIX the registry can hold a
    # backend the image never declared, and — until this — the image had no way
    # to say which one it meant.
    #
    # `NROS_RMW` is exactly the registry's vocabulary: each backend
    # registers under the same four names this variable takes
    # (`nros_rmw_cffi_register_named("zenoh"/"cyclonedds"/"xrce"/"uorb", …)`).
    # `check-entry-rmw-vocabulary` holds the two sides together, because a
    # selector that names no registered backend is a hard error rather than a
    # fallback — a drift here would turn a working image into one that cannot
    # open a session.
    if(TARGET ${_NRA_NAME} AND NROS_RMW)
        target_compile_definitions(${_NRA_NAME} PRIVATE
            "NROS_ENTRY_RMW=\"${NROS_RMW}\"")
    endif()

    # phase-263 C2 (issue 0097) — embedded LAUNCH Entry link pass. The standalone
    # `nano_ros_node_register` carrier calls `nros_platform_link_app` for the embedded
    # boards (startup source + app_define + linker script + kernel/netstack umbrella +
    # RMW stub), but the LAUNCH path builds the exe HERE. The active platform module
    # (selected by the workspace-root `NROS_PLATFORM` + `NROS_BOARD`) loaded the
    # board overlay, so `nros_platform_link_app` does the correct per-board work. Gated on
    # `NROS_BOARD IN_LIST DEPLOY` so only the entry matching the active board links.
    if(TARGET ${_NRA_NAME}
       AND NOT NROS_PLATFORM STREQUAL "posix"
       AND NOT _nra_is_zephyr
       AND COMMAND nros_platform_link_app
       AND _nra_board_active)
        nros_platform_link_app_deferred(${_NRA_NAME})
    endif()

    # phase-263 C2a (issue 0097) — two wirings the embedded LAUNCH Entry needs that the
    # `nano_ros_node_register` carrier already does, but the LAUNCH path (exe built HERE)
    # was missing. Both gated identically to the link pass (embedded + active board in
    # DEPLOY), so a posix configure / a non-matching board entry is untouched.
    #
    #  (1) Baked connect locator. The generated TU calls the locator-LESS
    #      `<Board>::run_components(&setup)` overload, which reads the compile-time
    #      `NROS_ENTRY_LOCATOR` macro. Its header default is "" → backend discovery, which
    #      finds no router over the nsos POSIX-connect shim (threadx-linux host-sim) or
    #      QEMU slirp, so `nros::init` fails and `run_components` returns before the spin
    #      (no publish). Define the macro on the target. Precedence:
    #      `-DNROS_ENTRY_LOCATOR=…` cache override > per-board default
    #      (threadx-linux dials the host loopback — nsos `connect()` reaches it with NO
    #      veth bridge / root; QEMU boards dial the slirp host 10.0.2.2). The C2a /
    #      rtos_e2e fixture threads the per-fixture port via the cache var, mirroring the
    #      carrier's `-DNROS_THREADX_LOCATOR`.
    #
    #  (2) Header-mirror ordering. The generated `.cpp` TU includes
    #      <nros/nros_{,cpp_}config_generated.h> (the *_OPAQUE_U64S sizes). On a FRESH
    #      embedded build it can compile BEFORE Corrosion mirrors the per-build header,
    #      reading the in-tree stub (`*_OPAQUE_U64S undeclared`) — issues 0088/0090. Add
    #      the same edges the carrier uses: `add_dependencies` on the mirror targets + a
    #      HARD file-level OBJECT_DEPENDS on the mirrored header(s).
    if(TARGET ${_NRA_NAME}
       AND NOT NROS_PLATFORM STREQUAL "posix"
       AND _nra_board_active)
        # (1) locator — baked earlier (BEFORE the link pass, for the NuttX configure-time
        # COMPILE_DEFINITIONS ferry). `_nra_locator` is in scope here. Zephyr is EXEMPT (its
        # locator threads via the `CONFIG_NROS_LOCATOR` Kconfig), so the earlier block left
        # `_nra_locator` empty for it; the FreeRTOS `NROS_APP_CONFIG` TU below is board-startup-only
        # and likewise skipped on Zephyr.
        if(NOT _nra_is_zephyr)
            # (1b) phase-263 C2b — FreeRTOS `NROS_APP_CONFIG` TU. The board's `startup.c`
            # reads `NROS_APP_CONFIG` (LAN9118/lwIP bring-up + FreeRTOS task prio/stacks);
            # unlike ThreadX (whose `nros_platform_link_app` bakes its own app config) the
            # FreeRTOS platform link does NOT, so the `nano_ros_node_register` carrier
            # generates it from `templates/freertos_app_config.c.in`. The LAUNCH path builds
            # the exe here, so generate + attach the same TU (only LOCATOR + DOMAIN vary; the
            # network/scheduling fields are board defaults).
            #
            # issue 0946 — this block used to close with "Mirrors
            # NanoRosNodeRegister.cmake freertos branch; keep in sync". That
            # instruction is gone because the thing it asked a human to sync is
            # gone: the locator now has ONE producer
            # (`_nros_resolve_entry_locator`, gated by
            # `check-entry-locator-ssot`), and the two lanes' values are
            # DELIBERATELY different rungs of it rather than a duplication
            # anyone has to keep equal. What remains shared with the carrier is
            # the TEMPLATE, `templates/freertos_app_config.c.in`, which is one
            # file both paths `configure_file()` — a shared file needs no sync
            # note.
            # Issue 2336 -- a ThreadX entry whose image states its own network
            # gets its own `NROS_APP_CONFIG` TU, written here where the image's
            # `NROS_IMAGE_NET` shadows the configure's. The board file's shared
            # TU is the configure-wide one, so before this every image of a
            # shared configure linked the last image's address.
            if(_nra_platform_norm STREQUAL "threadx"
               AND NOT "${_NRA_IMAGE_NET}" STREQUAL ""
               AND COMMAND nros_threadx_app_config_def)
                set(_nra_tx_board "${NROS_BOARD}")
                if(_nra_tx_board STREQUAL "")
                    set(_nra_tx_board "${_NRA_BOARD}")
                endif()
                set(_nra_tx_appcfg
                    "${CMAKE_CURRENT_BINARY_DIR}/${_NRA_NAME}_nros_app_config_def.c")
                nros_threadx_app_config_def("${_nra_tx_board}" "${_nra_tx_appcfg}")
                target_sources(${_NRA_NAME} PRIVATE "${_nra_tx_appcfg}")
                set_property(TARGET ${_NRA_NAME} PROPERTY NROS_OWN_APP_CONFIG TRUE)
            endif()
            if(_nra_platform_norm STREQUAL "freertos")
                # The `@NROS_ENTRY_LOCATOR@` substitution the template reads —
                # an assignment FROM the resolved value, not a second producer.
                set(NROS_ENTRY_LOCATOR "${_nra_locator}")
                # Issue 1946 — the domain baked above, not a literal 0.
                if("${_nra_domain}" STREQUAL "")
                    set(NROS_ENTRY_APP_DOMAIN_ID 0)
                else()
                    set(NROS_ENTRY_APP_DOMAIN_ID "${_nra_domain}")
                endif()
                # phase-484 W4b / phase-497 W2 — the board's `[board.net]`
                # with the image's own network over it. A test pair's members
                # differ because each states its own `host` in system.toml
                # (identical IP+MAC seeds → identical ZIDs → the router sees
                # one peer and delivery silently dies).
                _nros_freertos_entry_network(NROS_ENTRY_NETWORK_C "${_NRA_BOARD}")
                _nros_freertos_entry_app_stack(NROS_ENTRY_APP_STACK_BYTES)
                set(_nra_appcfg "${CMAKE_CURRENT_BINARY_DIR}/${_NRA_NAME}_nros_app_config_def.c")
                configure_file(
                    "${_NROS_ENTRY_DIR}/templates/freertos_app_config.c.in"
                    "${_nra_appcfg}" @ONLY)
                target_sources(${_NRA_NAME} PRIVATE "${_nra_appcfg}")
                # issue 2400 W2 -- CHECK the stack just baked against the
                # image's measured floor (never lowers it; warns if unmeasured).
                nros_stack_floor_freertos_check(${_NRA_NAME}
                    "${NROS_ENTRY_APP_STACK_BYTES}" "${_NRA_BRINGUP}"
                    # Issue 2784 -- and each sched task, from the plan the
                    # entry's codegen wrote beside the TU.
                    SCHED_TASKS "${CMAKE_CURRENT_BINARY_DIR}/nros_priority_plan.json")
            endif()
        endif()

        # (2) header-mirror ordering for the generated TU (all embedded boards, incl. Zephyr)
        if(_gen_tu)
            if(COMMAND _nros_node_register_config_header_deps)
                _nros_node_register_config_header_deps(${_NRA_NAME})
            endif()
            nros_config_header_object_depends(${_NRA_NAME} "${_gen_tu}")
        endif()
    endif()

    # Issue 0114 — the header-mirror race (issues 0088/0090) ALSO hits the NATIVE
    # (posix) C/C++ cmake fixtures, which the embedded-only block above skips. An
    # example like cpp `safety-listener` compiles `main.cpp` (→ <rclcpp/rclcpp.hpp> →
    # <rclc/detail/nros_generated.h> → the `*_OPAQUE_U64S` sizes) BEFORE Corrosion's
    # `nros_{c,cpp}_config_header` mirror custom command runs. The mirror dir is on
    # the include path AHEAD of the in-tree stub, but the mirrored file does not
    # exist yet, so the compile falls through to the stub (`#error` /
    # `*_OPAQUE_U64S undeclared` → cascade `Subscription has no member storage_`).
    # `add_dependencies` alone orders the TARGET but not each TU (issues 0088/0090),
    # and the embedded block only guards the generated TU — so here set a HARD
    # file-level `OBJECT_DEPENDS` on EVERY source of the entry (incl. the user
    # `main.cpp`) pointing at the mirrored header(s).
    if(TARGET ${_NRA_NAME} AND NROS_PLATFORM STREQUAL "posix")
        # issue 0740 — a LOCAL stamp, not the cross-directory mirror path:
        # `add_dependencies` orders the TARGET; it does not give this
        # directory's .o rule a prerequisite it can BUILD, so under Makefiles a
        # clean consumer build dies with "No rule to make target". The stamp
        # carries the same content edge.
        get_target_property(_nra_srcs ${_NRA_NAME} SOURCES)
        if(NOT _nra_srcs)
            set(_nra_srcs "")
        endif()
        nros_config_header_object_depends(${_NRA_NAME} ${_nra_srcs})
    endif()

    # Phase 212.N.6 — stash the BOARD selection on the target so the
    # later N.4 / N.5 codegen planner can read it. Empty when caller
    # didn't pass BOARD.
    if(DEFINED _NRA_BOARD)
        set_target_properties(${_NRA_NAME} PROPERTIES
            NROS_BOARD "${_NRA_BOARD}")
    endif()

    _nros_json_strlist(_sources_json ${_sources_for_exe})
    _nros_json_strlist(_deploy_json  ${_NRA_DEPLOY})
    get_property(_acc GLOBAL PROPERTY NROS_APPLICATIONS_JSON)
    if(_acc)
        set(_sep ",")
    else()
        set(_sep "")
    endif()
    set(_entry
"${_sep}\n    {\"name\": \"${_NRA_NAME}\", \"sources\": [${_sources_json}], \
\"deploy\": [${_deploy_json}], \"pkg_dir\": \"${CMAKE_CURRENT_SOURCE_DIR}\", \
\"lang\": \"${_lang_tag}\"}")
    set_property(GLOBAL APPEND_STRING PROPERTY NROS_APPLICATIONS_JSON "${_entry}")
    _nros_metadata_emit()

    # phase-383 W7.e — RFC-0065 D12: under D4 the entry package is GENERATED, so
    # a user has no `CMakeLists.txt` here to add a link line to. The entry is the
    # image, therefore the entry is the consumer of every support package this
    # configure declared. Registering unconditionally is safe and deliberate:
    # `_nano_ros_support_flush()` returns immediately when no support library
    # exists, and the attach itself is deferred to the end of the top-level
    # scope, so the support package may be read before OR after this one.
    if(TARGET ${_NRA_NAME} AND COMMAND nano_ros_link_support_libraries)
        nano_ros_link_support_libraries(${_NRA_NAME})
    endif()
endfunction()

# ---------------------------------------------------------------------------
# Helper — resolve a `nros` CLI binary, shell `nros dev codegen entry`, and
# slurp the depfile into `CMAKE_CONFIGURE_DEPENDS`.
#
# Inputs (single-value kw):
#   NAME      — Entry exe target name (used to build the sidecar path).
#   LANG      — "cpp" (default) or "c".
#   LAUNCH    — `<bringup>:<file>.launch.xml` spec.
#   BOARD     — optional board key (empty => CLI defaults to native).
#   ARGS_LIST — semicolon-separated `k=v` pairs; relayed to the CLI.
#
# Outputs (PARENT_SCOPE):
#   <OUT_VAR_GEN>     — path of the generated TU (to add to SOURCES).
#   <OUT_VAR_LINKLIB> — path of the sidecar `.cmake` carrying the
#                       `target_link_libraries(<NAME> PRIVATE …)` call.
# ---------------------------------------------------------------------------
function(_nros_entry_invoke_codegen)
    cmake_parse_arguments(_NRX
        ""
        "NAME;LANG;LAUNCH;MODEL;BOARD;BRINGUP;IMAGE;TYPED;OUT_VAR_GEN;OUT_VAR_LINKLIB"
        "ARGS_LIST"
        ${ARGN})

    # Resolve the nros CLI binary: NROS_CLI_BIN cache override, else the
    # shared resolver (issue 0219 — env NROS_CLI, the shared codegen-tool
    # cache, then PATH before the provisioned-store fallback; FATAL with the
    # setup-cli guidance when absent).
    set(_nros_bin "")
    if(NROS_CLI_BIN)
        set(_nros_bin "${NROS_CLI_BIN}")
    else()
        nros_resolve_cli(_nros_bin CONTEXT "nano_ros_entry(LAUNCH …)")
    endif()

    # Workspace root: walk up from the Entry-pkg dir until we hit a
    # `package.xml`-bearing sibling that's NOT the Entry pkg itself.
    # Practically: the caller workspace-root is two levels up
    # (`src/<entry_pkg>/CMakeLists.txt` → `..` → `..`). Falls back to
    # CMAKE_SOURCE_DIR if the assumed layout doesn't hold.
    get_filename_component(_pkg_parent "${CMAKE_CURRENT_SOURCE_DIR}" DIRECTORY)
    get_filename_component(_pkg_grandparent "${_pkg_parent}" DIRECTORY)
    if(EXISTS "${_pkg_grandparent}/CMakeLists.txt" OR EXISTS "${_pkg_grandparent}/Cargo.toml")
        set(_ws_root "${_pkg_grandparent}")
    else()
        set(_ws_root "${CMAKE_SOURCE_DIR}")
    endif()

    # phase-432 W3.2 — ASK the pack which extension its TU gets; do not derive
    # it here.
    #
    # phase-263 C2 (issue 0097) is the rule being applied: an embedded C entry's
    # generated TU is C++, because it drives the C++ board runner
    # (`ThreadxBoard::run_components`) and calls each C node through its
    # `extern "C"` seam. Native C stays `.c`.
    #
    # This block used to APPLY that rule itself, as
    # `LANG c AND NROS_PLATFORM != "posix"`, while the CLI's dispatch
    # applied it as `board_family(plan.board).is_embedded()`. Two derivations of
    # one decision, on DIFFERENT inputs — a platform label here, the board key
    # there. They agree on every combination the tree exercises today; nothing
    # made them agree, and the failure if they ever stopped would be a C++ TU
    # written into a `.c` file, or the reverse.
    #
    # The answer now has one producer. This line used to add "and
    # `check-entry-extension-ssot` refuses a second one" — THERE IS NO SUCH
    # GATE, in this tree or its history (phase-469 S3 measured it: the name
    # appeared exactly once, here). What actually holds the producer single is
    # `check-entry-pack-conformance` on the pack side (a language variant with
    # no pack, a pack missing `extension`/`c_family`) and the unit tests in
    # `codegen/entry/pack.rs`; nothing textual refuses a second derivation, so
    # a reviewer is what stands between this and one.
    #
    # NOTE THIS IS THE OPPOSITE DIRECTION from `nros dev codegen source-language`
    # (phase-469 S3), and the two are not inverses: this asks "what extension
    # does LANGUAGE get on BOARD" — a C entry gets `.cpp` on a board with no C
    # runner — while that one asks "which language is this SOURCE". Collapsing
    # them would make the routing rule unexpressible.
    set(_ext "")
    execute_process(
        COMMAND "${_nros_bin}" dev codegen entry-pack
                --lang "${_NRX_LANG}" --board "${_NRX_BOARD}"
        OUTPUT_VARIABLE _pack_info
        ERROR_VARIABLE  _pack_err
        RESULT_VARIABLE _pack_rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _pack_rc EQUAL 0)
        message(FATAL_ERROR
            "nano_ros_entry: `nros dev codegen entry-pack --lang ${_NRX_LANG} "
            "--board ${_NRX_BOARD}` failed (rc=${_pack_rc}).\n${_pack_err}")
    endif()
    if(NOT _pack_info MATCHES "extension=([A-Za-z0-9_]+)")
        message(FATAL_ERROR
            "nano_ros_entry: entry-pack reported no extension:\n${_pack_info}")
    endif()
    set(_ext "${CMAKE_MATCH_1}")

    # Per-target output paths under the build dir. Sidecars share the
    # current dir to keep the relative location simple for the
    # `include()` call back in `nano_ros_entry`.
    set(_gen_path
        "${CMAKE_CURRENT_BINARY_DIR}/${_NRX_NAME}_nros_main_generated.${_ext}")
    # Issue 2784 -- the priority plan `codegen entry` writes beside the TU,
    # for a stack-floor check configured before this entry (Zephyr's).
    set_property(GLOBAL PROPERTY NROS_ENTRY_PRIORITY_PLAN
        "${CMAKE_CURRENT_BINARY_DIR}/nros_priority_plan.json")
    set(_depfile_path
        "${CMAKE_CURRENT_BINARY_DIR}/${_NRX_NAME}_nros_main_generated.d")
    set(_link_libs_path
        "${CMAKE_CURRENT_BINARY_DIR}/${_NRX_NAME}_link_libs.cmake")

    set(_cli_args
        codegen entry
        --lang "${_NRX_LANG}"
        --workspace "${_ws_root}"
        --out "${_gen_path}"
        --depfile "${_depfile_path}"
        --emit-link-libs "${_NRX_NAME}=${_link_libs_path}")
    # R-code.1 — MODEL (resolved SystemModel) is the ONLY input; the
    # launch-XML bake was removed (phase-296 R4).
    if(_NRX_LAUNCH)
        message(FATAL_ERROR
            "nano_ros_entry: the LAUNCH keyword was removed — "
            "resolve a SystemModel (play_launch resolve … -o "
            "<bringup>/config/system_model.yaml) and pass MODEL instead")
    endif()
    if(_NRX_MODEL)
        list(APPEND _cli_args --model "${_NRX_MODEL}")
    else()
        message(FATAL_ERROR "nano_ros_entry codegen: MODEL required")
    endif()
    if(_NRX_BOARD)
        list(APPEND _cli_args --board "${_NRX_BOARD}")
    endif()
    # RFC-0151 D4 -- the bringup whose `system.toml` holds the image's
    # `[lints]` table, which levels the real-time findings this entry prints.
    if(NOT "${_NRX_BRINGUP}" STREQUAL "")
        get_filename_component(_nrx_lints_bringup "${_NRX_BRINGUP}" ABSOLUTE
            BASE_DIR "${CMAKE_CURRENT_SOURCE_DIR}")
        list(APPEND _cli_args --bringup-dir "${_nrx_lints_bringup}")
    endif()
    # Issue 2700 -- the image this configure builds: its own `features` and
    # `node_interfaces` decide which runtime services the entry registers, the
    # list its sizing descriptor states too.
    _nros_feature_image_arg(_nrx_image_arg)
    list(APPEND _cli_args ${_nrx_image_arg})
    # Issue 1508 - a DERIVED sched task table is allocated out of the priority pool
    # the IMAGE's Kconfig resolves (RFC-0079 section 4.1), not the Kconfig
    # defaults. On a Zephyr build `find_package(Zephyr)` has already run
    # Kconfig, so `DOTCONFIG` names this image's `.config`; nowhere else is it
    # set, and without it the CLI keeps the defaults projection. A Kconfig
    # fragment edit re-runs this configure (Zephyr lists its Kconfig inputs in
    # CMAKE_CONFIGURE_DEPENDS; measured: 32 -> 20 moved the table 8/9 -> 6/7).
    if(DEFINED DOTCONFIG AND EXISTS "${DOTCONFIG}")
        list(APPEND _cli_args --dotconfig "${DOTCONFIG}")
    endif()
    # Phase 240.2b — typed executor Entry: pass the cmake metadata so the
    # codegen can map each launch `(pkg, exec)` to its C++ class + header.
    if(_NRX_TYPED)
        list(APPEND _cli_args
            --typed
            --metadata "${CMAKE_BINARY_DIR}/nros-metadata.json")
    endif()
    # RFC-0109 D8 (phase-514 W3) — a zenoh image's bringup may ship its own
    # session config in zenoh's language, `<bringup>/rmw/zenoh.json5` (the
    # document `rmw_zenoh` reads from ZENOH_SESSION_CONFIG_URI). The CLI lowers
    # it to zenoh-pico session properties and the entry bakes them; CMake parses
    # nothing. Editing the file must re-configure, so it is a configure
    # dependency (the museum-binary class, issue 0196).
    #
    # WHICH file is the CLI's answer (`nros_rmw_user_config_file`: an image's
    # or the bringup's `rmw_config`, else the backend's conventional file —
    # RFC-0109 D6, phase-514 W3b); only a `session-json5` one is lowered here.
    if(_NRX_BRINGUP)
        nros_resolve_image_rmw(_nrx_rmw)
        nros_rmw_user_config_file(_nrx_rmw_cfg
            BRINGUP "${_NRX_BRINGUP}" BACKEND "${_nrx_rmw}" IMAGE "${_NRX_IMAGE}")
        if(_nrx_rmw_cfg AND _nrx_rmw_cfg_FORMAT STREQUAL "session-json5")
            list(APPEND _cli_args --rmw-config "${_nrx_rmw_cfg}")
        endif()
    endif()
    if(_NRX_ARGS_LIST)
        # The cmake list uses `;` separators; the CLI expects `,`.
        string(REPLACE ";" "," _cli_args_csv "${_NRX_ARGS_LIST}")
        list(APPEND _cli_args --args "${_cli_args_csv}")
    endif()

    execute_process(
        COMMAND "${_nros_bin}" ${_cli_args}
        WORKING_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}"
        RESULT_VARIABLE _rc
        OUTPUT_VARIABLE _stdout
        ERROR_VARIABLE  _stderr)
    if(NOT _rc EQUAL 0)
        message(FATAL_ERROR
            "nano_ros_entry(LAUNCH \"${_NRX_LAUNCH}\"): "
            "`nros dev codegen entry` failed (rc=${_rc}).\n"
            "  CLI: ${_nros_bin} ${_cli_args}\n"
            "  stdout: ${_stdout}\n"
            "  stderr: ${_stderr}")
    endif()
    # GitHub #6662 -- record where that run put its real-time levels, named as
    # the CLI names them: `nros/rt/` beside the TU, under `--image` when this
    # configure passed one, else the TU's file stem.
    if(_nrx_image_arg)
        list(GET _nrx_image_arg 1 _nrx_rt_image)
    else()
        get_filename_component(_nrx_rt_image "${_gen_path}" NAME_WLE)
    endif()
    nros_rt_record_entry("${CMAKE_CURRENT_BINARY_DIR}/nros/rt" "${_nrx_rt_image}")
    # Issue 1508 - on SUCCESS the CLI's stderr is what this build's operator is
    # meant to read: the derived-schedule degradations and refusals (issue
    # 1427's "fail-loud" record), and which priority plan the derived table was
    # allocated from. Captured and dropped, none of it reached anyone.
    string(STRIP "${_stderr}" _nrx_stderr)
    if(NOT _nrx_stderr STREQUAL "")
        message(STATUS "nano_ros_entry(${_NRX_NAME}): ${_nrx_stderr}")
    endif()

    # phase-403 W9 (issue 0965) — compose this image's ENTITY inventory.
    #
    # HERE and not in `nano_ros_node_register()` because the answer is a
    # property of the whole IMAGE: `NROS_EXECUTOR_MAX_CBS` sizes ONE executor
    # and an image has one. Same reason `nros_derive_message_bound_knobs` runs
    # at the end of `nros_find_interfaces()` rather than per package.
    #
    # And here specifically because this is the first point in a configure that
    # is guaranteed to be AFTER every `nano_ros_node_register()`: the entry is
    # declared last, which is exactly what the `--metadata` argument two blocks
    # up already relies on.
    #
    # Never fatal on absence. The knobs file is a promise on a clean tree, and
    # every image built before this wave has no `ENTITIES` at all — those keep
    # their configured `MAX_CBS` and are unaffected.
    #
    # Issue 0991, phase-530 W4 (RFC-0120 D5) -- and because it is composed
    # HERE, the Zephyr knob resolver already read it during
    # `find_package(Zephyr)`, and the payload-class join at the end of each
    # `nros_find_interfaces()` composed the bounds over it (that join's output
    # has a configure-time consumer only on Zephyr). This composition is HELD
    # to the answer `nros configure` seeded, on every road, whether or not a
    # reader ran first: equal continues, different fails the configure naming
    # both files, or naming the registration configure could not see. An
    # unseeded read is held to the same end check, never re-converged
    # (cmake/NanoRosPromise.cmake).
    include("${_NROS_ENTRY_DIR}/NanoRosEntityInventory.cmake")
    include("${_NROS_ENTRY_DIR}/NanoRosPromise.cmake")
    nros_entity_inventory_knobs_file(_entity_knobs_path)
    nros_promise_snapshot("${_entity_knobs_path}" _entity_knobs_before)
    # phase-412 -- MODEL joins METADATA as a SECOND source of the wiring, and
    # the verb takes the larger of the two per component and per kind.
    #
    # Neither source is complete, which is why it is a max and not a
    # replacement. The `ENTITIES` lists in metadata are hand-maintained with
    # nothing comparing them to the code, and on the safety island one of them
    # declared six subscriptions for a node that creates seven -- every pool
    # derived from it was short by one, and the eleventh subscription failed at
    # boot with a transport error naming nothing. The MODEL's
    # `structure.topics` comes from the contract sidecar the resolver folds in,
    # so it states the wiring the launch tree cannot; but its schema has no
    # timer entity, and the island runs four, so a model-only count is short by
    # four callbacks. The verb ABSTAINS on a model that describes no wiring
    # (`EntityInventory::from_model` returns None), so passing this for an image
    # with no contract changes nothing -- which is still most of the tree
    # (issue 0973; measured 2026-09-06, 109 of 114 resolvable models).
    # Issue 1694 -- the COLCON workspace whose probe sidecars floor the
    # contract, and the one issue 1594's registration observation reads below.
    # Not `_ws_root`: that is the entry package's grandparent, and for a
    # GENERATED entry (RFC-0065 D8) it lands in `build/<coord>/`, which has no
    # `src/`, so both consumers silently skipped the workspace -- issue 0949's
    # class, whose fix published the right root as `NROS_WORKSPACE_DIR`.
    #
    # phase-439 W7 -- and a GENERATED west application publishes no
    # `NROS_WORKSPACE_DIR` (it never calls `nano_ros_workspace()`), so this
    # fell to `_ws_root` there, every probe sidecar went unread, and the floor
    # stage 3.5 applies to the same image was missing here. The bringup names
    # the workspace by the layout `_nros_entry_require_fresh_census` already
    # reads it by: a bringup at `<ws>/src/<pkg>` is in `<ws>`. Not published as
    # `NROS_WORKSPACE_DIR`, which board facts would then resolve from instead
    # of the application.
    set(_nrx_bringup_ws "")
    if(NOT "${_NRX_BRINGUP}" STREQUAL "")
        # Issue 2435 -- normalized first, as `_nros_entry_require_fresh_census`
        # does: `<entry>/../<bringup>` has the parent `<entry>/..`, whose NAME
        # is `..`, so a hand-written entry composed its inventory without the
        # workspace (and without the model) and the promise check refused.
        get_filename_component(_nrx_bp_abs "${_NRX_BRINGUP}" ABSOLUTE)
        get_filename_component(_nrx_bp "${_nrx_bp_abs}" DIRECTORY)
        get_filename_component(_nrx_bp_name "${_nrx_bp}" NAME)
        if(_nrx_bp_name STREQUAL "src")
            get_filename_component(_nrx_bringup_ws "${_nrx_bp}" DIRECTORY)
        endif()
    endif()
    if(DEFINED NROS_WORKSPACE_DIR AND IS_DIRECTORY "${NROS_WORKSPACE_DIR}/src")
        set(_nrx_colcon_ws "${NROS_WORKSPACE_DIR}")
    elseif(NOT _nrx_bringup_ws STREQUAL "" AND IS_DIRECTORY "${_nrx_bringup_ws}/src")
        set(_nrx_colcon_ws "${_nrx_bringup_ws}")
    else()
        set(_nrx_colcon_ws "${_ws_root}")
    endif()
    # phase-530 W7 -- a leaf whose own declaration already wrote this image's
    # fragment before every reader (`nros_record_leaf_entity_facts`, the seed)
    # is composed once; the entry stands down as the node-register composer
    # does, rather than become a second composer of one answer.
    get_property(_nrx_leaf_sized GLOBAL PROPERTY NROS_ENTITY_INVENTORY_LEAF_SIZED)
    if("${_nrx_leaf_sized}" STREQUAL "")
        nros_derive_entity_inventory_knobs(CLI "${_nros_bin}" MODEL "${_NRX_MODEL}"
            WORKSPACE "${_nrx_colcon_ws}")
        nros_entity_inventory_recompose_bounds("${_entity_knobs_path}")  # issue 2504
    else()
        message(STATUS "nano_ros_entry(${_NRX_NAME}): entity inventory from the leaf's "
            "${_nrx_leaf_sized}, written before every reader; composing nothing")
    endif()
    nros_promise_check("${_entity_knobs_path}" "${_entity_knobs_before}"
        LABEL "this image's entity inventory")
    # The runtime-interface axes the inventory DERIVES rather than the image
    # declares: a contract with monitor rows arms a `/diagnostics` reporter, so
    # a descriptor-registry backend (Cyclone) needs `DiagnosticArray`'s
    # descriptor generated into the image. The nano-ros directory ran its call
    # before this entry existed, so the derived axes are added here, on that
    # road; the Zephyr module adds its own at the end of the application.
    include("${_NROS_ENTRY_DIR}/NanoRosRuntimeInterfaceTypes.cmake")
    nros_runtime_interface_derived_types(INVENTORY "${_entity_knobs_path}")
    # issue 1084 -- the same model, for the COMPILER rather than the pools. Each
    # `nano_ros_node_register()` claimed an include dir and scheduled a deferred
    # render; the render needs a model, and this call is the only point in a
    # configure that knows which one. The deferred calls run at the end of the
    # top-level directory, i.e. after this.
    _nros_declared_qos_record_model("${_NRX_MODEL}")

    # phase-454 W14 (RFC-0100 D4) — the SECOND descriptor producer, on the road
    # that had none.
    #
    # The same model, a third time, for the artifact the other two carriers are
    # being retired in favour of. W11 measured that a cmake entry writes no
    # descriptor at all, so every D5 derivation was inert here; the producer
    # states what its inputs support and refuses per field on a missing input
    # (issue 1393 closed the road-wide refusals W14 began with — see
    # `nros_sizing_descriptor_from_model`).
    #
    # HERE and not in `nano_ros_node_register`, for the same reason the entity
    # inventory composes here: an entry is declared LAST in a configure by
    # design, so this is the first point guaranteed to be after every
    # registration and after the model is resolved.
    #
    # WRITE then READ, in that order and both unconditional. The read registers
    # BOTH the descriptor and the CLI in `CMAKE_CONFIGURE_DEPENDS` (issue 1018)
    # even when no file exists, so an image that has none today picks one up on
    # the sync or re-resolve that creates one.
    #
    # phase-457 W0 (issue 1407) — and the METADATA, the same file the entity
    # inventory composed twenty lines up. The two producers of this schema read
    # ONE component population or they describe two different images: the
    # contract names the nodes somebody authored a sidecar for, the metadata
    # names every component `nano_ros_node_register()` compiled in, and the node
    # table has to hold the second.
    include("${_NROS_ENTRY_DIR}/NanoRosSizingDescriptor.cmake")
    nros_resolve_image_rmw(_nrx_rmw)
    nros_entity_inventory_metadata_file(_nrx_metadata)
    nros_sizing_descriptor_from_model(_nrx_sizing_descriptor
        CLI       "${_nros_bin}"
        MODEL     "${_NRX_MODEL}"
        ENTRY     "${_NRX_NAME}"
        BUILD_DIR "${CMAKE_BINARY_DIR}"
        METADATA  "${_nrx_metadata}"
        WORKSPACE "${_nrx_colcon_ws}"
        RMW       "${_nrx_rmw}"
        # Issue 1970 -- the sched tasks `codegen entry` resolved above, so a board
        # whose runner sizes each sched task's executor gets one `[[sched_task]]` row each.
        SCHED_TASK_RECORD "${CMAKE_CURRENT_BINARY_DIR}/nros_priority_plan.json")
    nros_sizing_descriptor_path(_nrx_sizing_path "${CMAKE_BINARY_DIR}" "${_NRX_NAME}")
    nros_sizing_descriptor_read("${_nrx_sizing_path}")
    # Issues 1653/1661 -- the Cyclone facts reach `nros_rmw_cyclonedds` ONCE,
    # from the RUNTIME's descriptor, at the deferred entity-facts flush
    # (`nros_sizing_descriptor_apply_cyclonedds`), never per entry: the target
    # is shared by every entry of this configure (RFC-0100 D12).
    # Issue 1407 -- the Zephyr WEST road names it to cargo through the module's
    # knob resolver, which ran before this entry existed. Detected by the
    # resolver's own presence: only the Zephyr module defines it.
    if(COMMAND nros_set_cargo_env_from_kconfig)
        nros_sizing_descriptor_record_for_west()
    endif()

    # issue 1033 — tell the deferred non-entry composer to stand down. An entry
    # composes HERE, after its own registrations, which is the earliest correct
    # point; the deferred one exists only for images that never call this verb.
    set_property(GLOBAL PROPERTY NROS_ENTITY_INVENTORY_COMPOSED TRUE)

    # #182 — the generated TU is a function of the CODEGEN TOOL too, not just
    # its inputs: a `nros` rebuild that changes the emitter (e.g. the fd32a0f75
    # group-split fallback, the phase-281 sched task seams) must re-run this
    # configure-time codegen, or an existing build dir keeps linking a museum
    # TU while every source-level dep looks current (the #147 resolver probe
    # reads the toolchain dep graph and is equally blind to the tool). Depend
    # on the CLI binary itself: its mtime change → cmake re-configure →
    # `nros dev codegen entry` re-runs.
    #
    # issue 1018 — this WAS four lines of `set_property` here, and it was the
    # only configure-time emitter in the tree that had them. Same rule, shared
    # spelling, so the sibling emitters cannot drift back out of it.
    nros_codegen_tool_reconfigure("${_nros_bin}")

    # CONFIGURE_DEPENDS from the depfile so any change to the launch
    # XML, any package.xml the pkg-index walked, or the bringup's
    # `system.toml` re-runs cmake configure.
    if(EXISTS "${_depfile_path}")
        file(READ "${_depfile_path}" _dep_text)
        # Strip the `<target>: \` prefix.
        string(REGEX REPLACE "^[^:]*:" "" _dep_text "${_dep_text}")
        # Split on backslash-newline and whitespace; cmake list semantics
        # tokenise on `;`, so we first normalise whitespace runs to a
        # single space, then turn each space + path into a list entry
        # by replacing space with `;` after backslash removal.
        string(REPLACE "\\\n" " " _dep_text "${_dep_text}")
        string(REPLACE "\n" " " _dep_text "${_dep_text}")
        # Collapse runs of whitespace.
        string(REGEX REPLACE "[ \t]+" " " _dep_text "${_dep_text}")
        string(STRIP "${_dep_text}" _dep_text)
        # Convert space-separated paths to a cmake list.
        string(REPLACE " " ";" _dep_list "${_dep_text}")
        foreach(_dep IN LISTS _dep_list)
            if(_dep AND EXISTS "${_dep}")
                # Canonicalize before appending: two entries that share one
                # input (e.g. linux_robot1_entry/robot2 both baking the same
                # multihost MODEL) reference it via different `../` spellings
                # relative to their own CMAKE_CURRENT_SOURCE_DIR. Ninja
                # aggregates every directory's CMAKE_CONFIGURE_DEPENDS into one
                # phony and rejects the same file declared as an output twice
                # ("defined as an output multiple times") unless the spellings
                # are identical. REALPATH collapses them to one canonical path.
                get_filename_component(_dep_real "${_dep}" REALPATH)
                set_property(DIRECTORY APPEND PROPERTY
                    CMAKE_CONFIGURE_DEPENDS "${_dep_real}")
            endif()
        endforeach()
    endif()

    set(${_NRX_OUT_VAR_GEN}     "${_gen_path}"       PARENT_SCOPE)
    set(${_NRX_OUT_VAR_LINKLIB} "${_link_libs_path}" PARENT_SCOPE)
endfunction()
