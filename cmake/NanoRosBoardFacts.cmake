# phase-351 W5 — deliver one deploy's resolved board FACTS + SITE config to the
# cargo invocations this configure owns.
#
# RFC-0072 §5 splits board information into A (board facts, in the board
# package) and B (site config, in the user's `[board_config.<board>]`). W1–W4 gave
# both a home and a validity domain. Delivery is this file.
#
# WHY THE INVOKER. Cargo discovers config from the invocation CWD upward, and
# Corrosion runs cargo from `workspace_toml_dir` — so a workspace MEMBER's own
# `.cargo/config.toml` is never read (phase-349 W2.0 measured it; that is why
# the `NROS_BOARD_TOML` row that wave wrote could not reach the members it was
# written for, and why phase-351 W6 retires it). The process environment does
# cross that boundary, and its owner is whoever spawns cargo.
#
# WHY VIA THE CLI. The resolution needs the board catalog, the deploy's site
# block, `{env:…}`/`{sdk.…}` interpolation and W4's netstack domain check. That
# is `nros dev image board-facts` — one implementation, shared with every other lane,
# rather than a second one in cmake that would drift (the `ws model-dims` seam).
#
# NOT `set(ENV{...})`. Issue 0460: that touches only the configure-time process,
# so a knob published that way reaches the C lane (which re-bakes its command)
# and NOT the cargo one. `corrosion_set_env_vars` attaches to the target's own
# build command, which is what actually runs cargo.

include_guard(GLOBAL)

# issue 0657 — `nros_corrosion_env_target`.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCorrosionEnv.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCliRows.cmake")  # issue 2200
# issue 1712 — the image's own `[image.<id>] env`, on the same targets.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosImageEnv.cmake")
# issue 1263 -- `nros_resolve_cli`, the one lookup for the CLI. The Zephyr lane
# calls `nros_resolve_board_facts()` before anything else has loaded it
# (zephyr/CMakeLists.txt, right after nros_cargo_build.cmake), so a
# `COMMAND nros_resolve_cli` guard would skip on exactly the lane that needs it.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCodegenCore.cmake")
# #6045 -- `nros_cmake_cc_rows`.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCrossCc.cmake")
# issue 1263 -- the checkout this file belongs to, for `--nano-ros-path`.
# Resolved here, at file scope: inside the function CMAKE_CURRENT_LIST_DIR
# names the CALLER. The CLI otherwise searches upward from the entry dir, which
# finds nothing for a downstream project whose nano-ros sits below it
# (third-party/nano-ros), and NROS_REPO_DIR is set only after the Zephyr lane
# has already asked.
get_filename_component(_nros_board_facts_repo "${CMAKE_CURRENT_LIST_DIR}/.." ABSOLUTE)
set(_NROS_BOARD_FACTS_REPO "${_nros_board_facts_repo}" CACHE INTERNAL
    "nano-ros checkout that owns NanoRosBoardFacts.cmake (issue 1263)")

# nros_resolve_board_facts([BOARD <name>] [DEPLOY <name>] [WORKSPACE <dir>])
#
# Resolve into `NROS_BOARD_FACTS_ENV` (a `KEY=VALUE;…` list) in the CALLER's
# scope, memoised per (board, deploy) so the verb runs once per distinct
# question rather than once per caller.
#
# Exactly one BOARD is active per configure — the board module is selected by
# `if/elseif` on `NROS_BOARD` and the toolchain file must precede
# `project()`. DEPLOY is NOT bound that way: one configure can carry several
# entry leaves, each naming its own deploy in its `package.xml` export tuple,
# so the memo is keyed on both rather than assuming one answer (issue 0755).
function(nros_resolve_board_facts)
    cmake_parse_arguments(_A "" "BOARD;DEPLOY;WORKSPACE" "" ${ARGN})

    set(_board "${_A_BOARD}")
    if(_board STREQUAL "")
        set(_board "${NROS_BOARD}")
    endif()
    # Issue 2751 -- a host census build of an OWNED entry configures the
    # package alone (`entity-census take`, `-DNROS_LEAF_BOARD=linux`). A leaf's
    # census turns that into `NROS_BOARD` through its `system.toml`; an owned
    # package has none, so nothing named the board and the entry verb's host
    # deploy (`linux`) was asked for as an IMAGE in a dir that declares none.
    # The board the configure states answers instead: with `--board`, a dir
    # with no `system.toml` resolves that board's descriptor facts.
    if(_board STREQUAL "" AND DEFINED NROS_LEAF_BOARD)
        set(_board "${NROS_LEAF_BOARD}")
    endif()

    # issue 0755 — the caller that knows the deploy is the entry verb, which
    # already resolved it (explicit `DEPLOY`, else the package.xml tuple
    # `find_package(nano_ros)` parsed into `NROS_DEPLOY`). Forwarding it is
    # what keeps a multi-deploy `system.toml` from becoming an AMBIGUITY
    # refusal — which this file used to turn into a silent skip, dropping the
    # sched task/sizing facts out of the image with a STATUS line at best (a
    # configure error since issue 0941).
    set(_deploy "${_A_DEPLOY}")
    # phase-484 W2b — a standalone leaf's `NROS_DEPLOY` is its PLATFORM token
    # (`threadx`, `freertos`), and `board-facts --deploy` matches the KEYS of
    # the leaf's `[image.*]`/`[deploy.*]` tables (`threadx-linux`). Forwarding
    # the platform made every C/C++ leaf an "no [image.threadx]" refusal,
    # which this file soft-skipped (until issue 0941) — latent until W2b moved FREERTOS_PORT and
    # THREADX_CONFIG_DIR off the repo-wide export and onto exactly this
    # delivery, at which point `zpico-sys` panicked on every such leaf. The
    # leaf's resolved image id names the right row.
    if(_deploy STREQUAL "" AND DEFINED NROS_LEAF_IMAGE_ID)
        set(_deploy "${NROS_LEAF_IMAGE_ID}")
    endif()
    # Issue 2199 — the Zephyr lane names its image `NROS_IMAGE` (`-DNROS_IMAGE`,
    # or a generated application's `set(NROS_IMAGE ...)`), the variable the
    # module hook renders the image from and `NanoRosRmwUserConfig` /
    # `nros_cargo_build` already read. Not forwarding it made a leaf's
    # `-DNROS_IMAGE=xiao_cdc` resolve the board of its DEFAULT image instead.
    if(_deploy STREQUAL "" AND DEFINED NROS_IMAGE AND NOT NROS_IMAGE STREQUAL "")
        set(_deploy "${NROS_IMAGE}")
    endif()
    if(_deploy STREQUAL "" AND DEFINED NROS_DEPLOY)
        set(_deploy "${NROS_DEPLOY}")
    endif()

    # GitHub #5419 -- a board-only bringup's native configure is a HOST build of
    # its components, not one of its images (`nano_ros_workspace` records
    # that). Every consumer reaches the facts through this function, so asking
    # here answers all of them with the host board's facts. The CLI refuses a
    # host build that also names an image, so one is never silently matched.
    get_property(_nros_bf_host_build GLOBAL PROPERTY NROS_BOARD_FACTS_HOST_BUILD)

    # One cache entry per question asked. `_` is not legal in a cache name
    # position for arbitrary board/deploy spellings, so sanitise.
    # A host build is its own question, so it gets its own memo; every other
    # key keeps its spelling (a test seeds the memo by name).
    set(_nros_bf_memo_key "NROS_BOARD_FACTS_ENV__${_board}__${_deploy}")
    if(_nros_bf_host_build)
        string(APPEND _nros_bf_memo_key "__host_build")
    endif()
    string(MAKE_C_IDENTIFIER "${_nros_bf_memo_key}" _memo)
    # issue 1263 -- only a RESOLVED answer outlives the configure that found it.
    # A failure ("no CLI", no workspace, the CLI refusing) describes the build
    # environment of one configure, not the board, and these used to be cached
    # too: with the lookup fixed, every build dir configured before still got
    # an empty answer here, before any check ran, and said nothing. A cached
    # failure from an older configure is dropped; this run's failures live in a
    # GLOBAL property, so the several callers of one configure still ask once.
    # phase-484 W2b — and a RESOLVED answer no longer outlives it either. The
    # cached one had no freshness input: it survived a rebuilt `nros` and an
    # edited `nros-board.toml` across every reconfigure, so a board fact added
    # to the descriptor never reached the build (measured: FREERTOS_PORT absent
    # from a workspace C image whose descriptor stated it). One CLI call per
    # (board, deploy) per configure is what the memo is for; a cache entry an
    # older checkout wrote is dropped on sight.
    if(DEFINED CACHE{${_memo}})
        unset(${_memo} CACHE)
    endif()
    get_property(_memo_hit GLOBAL PROPERTY ${_memo}__VALUE SET)
    if(_memo_hit)
        get_property(_memo_val GLOBAL PROPERTY ${_memo}__VALUE)
        set(NROS_BOARD_FACTS_ENV "${_memo_val}" PARENT_SCOPE)
        return()
    endif()
    get_property(_tried GLOBAL PROPERTY ${_memo} SET)
    if(_tried)
        set(NROS_BOARD_FACTS_ENV "" PARENT_SCOPE)
        return()
    endif()

    # Where to resolve FROM, most specific first. `APPLICATION_SOURCE_DIR` is
    # the Zephyr arm: that lane never sets `NROS_BOARD` (it names boards the
    # Zephyr way), but its application dir IS an entry leaf, and `nros ws
    # board-facts` resolves an entry's board from the bringup image that claims
    # it (`leaf_system::for_entry`, phase-445 W5 — it was the entry's retired
    # `[package.metadata.nros.entry] deploy`). Without this the Zephyr lane
    # resolved nothing at all.
    #
    # Issue 1827 — `NROS_BRINGUP_DIR` (set by `nros build`) comes before the
    # workspace: the workspace answers only while it has ONE bringup, and the
    # verb refuses a second as ambiguous (a configure error since issue 0941).
    #
    # Issue 2229 — `NROS_IMAGE_SYSTEM_DIR` comes first of all: it is half of
    # one statement (`-DNROS_IMAGE_SYSTEM_DIR=<bringup> -DNROS_IMAGE=<id>`, what
    # a generated west application and the workspace west fixtures write), and
    # since issue 2199 `NROS_IMAGE` is forwarded above as `--deploy`. Asking
    # that image of any other dir asks the wrong question: the application dir
    # holds no `system.toml` and no `Cargo.toml`, so the verb read a manifest
    # that does not exist, and every such configure stopped. Resolved against
    # `APPLICATION_SOURCE_DIR`, as `nros_image_kconfig.cmake` resolves it.
    set(_nros_bf_image_dir "")
    if(DEFINED NROS_IMAGE_SYSTEM_DIR AND NOT NROS_IMAGE_SYSTEM_DIR STREQUAL "")
        set(_nros_bf_base "${APPLICATION_SOURCE_DIR}")
        if(_nros_bf_base STREQUAL "")
            set(_nros_bf_base "${CMAKE_SOURCE_DIR}")
        endif()
        get_filename_component(_nros_bf_image_dir "${NROS_IMAGE_SYSTEM_DIR}" ABSOLUTE
            BASE_DIR "${_nros_bf_base}")
    endif()
    set(_ws "${_A_WORKSPACE}")
    foreach(_cand "${_nros_bf_image_dir}" "${NROS_BRINGUP_DIR}" "${NROS_WORKSPACE_DIR}" "${APPLICATION_SOURCE_DIR}" "${CMAKE_SOURCE_DIR}")
        if(_ws STREQUAL "" AND NOT _cand STREQUAL "")
            set(_ws "${_cand}")
        endif()
    endforeach()

    # issue 1263 -- ask the shared resolver, not one cache name. The CLI lives
    # under `_NROS_ZEPHYR_CODEGEN_TOOL` on the Zephyr lane and
    # `_NANO_ROS_CODEGEN_TOOL` elsewhere (NanoRosImageAgreement.cmake records
    # why a check knowing only one "would silently do nothing on the lane it
    # was written for"), and on Zephyr neither is set yet when this runs, so
    # every Zephyr image printed the line below and skipped its board facts.
    nros_resolve_cli(_nros OPTIONAL CONTEXT "nros_resolve_board_facts")
    if(NOT _nros OR NOT EXISTS "${_nros}")
        # Issue 0941 — without the CLI nothing can say whether this configure
        # has facts to carry. One that states a deployment (a `system.toml` in
        # scope) or names a board does, and skipping it is the silent half-build
        # this function used to produce; a guest project with neither has none.
        file(GLOB _nros_bf_sys "${_ws}/system.toml" "${_ws}/src/*/system.toml")
        if(_nros_bf_sys OR NOT _board STREQUAL "")
            message(FATAL_ERROR
                "nano-ros: board facts cannot be resolved for ${_ws} — no nros CLI "
                "(build it with `./scripts/bootstrap.sh`; contributors: "
                "`just setup-cli`).")
        endif()
        message(STATUS
            "nano-ros: board facts — none for this configure (no nros CLI, and "
            "${_ws} states no deployment and names no board).")
        set_property(GLOBAL PROPERTY ${_memo} "")
        set(NROS_BOARD_FACTS_ENV "" PARENT_SCOPE)
        return()
    endif()

    # No `--board` when the lane does not know one: the verb then resolves the
    # dir's own deploy, which is exactly right for an entry leaf and for a
    # single-deploy workspace, and reports an ambiguity rather than guessing.
    set(_args ws board-facts "${_ws}" --nano-ros-path "${_NROS_BOARD_FACTS_REPO}")
    if(NOT _board STREQUAL "")
        list(APPEND _args --board "${_board}")
    endif()
    if(NOT _deploy STREQUAL "")
        list(APPEND _args --deploy "${_deploy}")
    endif()
    if(_nros_bf_host_build)
        list(APPEND _args --host-build)
    endif()

    execute_process(
        COMMAND "${_nros}" ${_args}
        OUTPUT_VARIABLE _out
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)

    # Issue 0941 — the VERB decides whether this configure has facts to carry:
    # "nothing to carry" is exit 0 with no output and its reason on stderr, and
    # every nonzero exit is an error. So there is no list of skippable messages
    # here any more. The two earlier hardenings (`21be9c0684`, `5d9abbd376`)
    # each broke a lane because they matched the verb's error TEXT; the
    # inverted rule that replaced them stayed silent on everything else,
    # including twelve unreachable site blocks (issue 0940), and since
    # phase-484 W2b a cross image that skips here dies later in `zpico-sys`
    # on a missing `FREERTOS_PORT`.
    if(NOT _rc EQUAL 0)
        set(_nros_bf_asked "")
        if(NOT _board STREQUAL "")
            string(APPEND _nros_bf_asked " --board ${_board}")
        endif()
        if(NOT _deploy STREQUAL "")
            string(APPEND _nros_bf_asked " --deploy ${_deploy}")
        endif()
        if(_nros_bf_host_build)
            string(APPEND _nros_bf_asked " --host-build")
        endif()
        nros_cli_failure(_nros_bf_why "${_rc}" "${_err}")
        message(FATAL_ERROR
            "nano-ros: board facts for ${_ws}${_nros_bf_asked} could not be "
            "resolved (`nros dev image board-facts`), ${_nros_bf_why}")
    endif()
    if(_out STREQUAL "")
        string(REGEX REPLACE "\n+" " " _why "${_err}")
        message(STATUS "nano-ros: board facts — none for this configure: ${_why}")
        set_property(GLOBAL PROPERTY ${_memo} "")
        set(NROS_BOARD_FACTS_ENV "" PARENT_SCOPE)
        return()
    endif()

    # Issue 2200 -- split line by line, never through a cmake list. The answer
    # IS a list (one `KEY=VALUE` env entry each, for `corrosion_set_env_vars`),
    # so a value holding a `;` cannot be carried at all: it would arrive as two
    # entries, the second a bare tail cargo never sees. Refused, naming it.
    nros_cli_rows(_row "${_out}" REQUIRE "^[A-Za-z_][A-Za-z0-9_]*="
        CONTEXT "`nros dev image board-facts` for ${_ws}")
    set(_lines "")
    foreach(_i IN LISTS _row_INDICES)
        set(_l "${_row_${_i}}")
        # An UNBALANCED bracket is the other thing a list cannot carry: list
        # splitting honours bracket nesting, so it would swallow the entries
        # after it. A balanced pair is harmless.
        string(REGEX REPLACE "[^[]" "" _open "${_l}")
        string(REGEX REPLACE "[^]]" "" _close "${_l}")
        string(LENGTH "${_open}" _open)
        string(LENGTH "${_close}" _close)
        if(_l MATCHES ";" OR NOT _open EQUAL _close)
            # issue 2200.
            message(FATAL_ERROR
                "nano-ros: board facts for ${_ws}: `${_l}` holds a `;` or an unbalanced "
                "bracket, which a cmake list cannot carry as one env entry. Split or rewrite that row.")
        endif()
        list(APPEND _lines "${_l}")
    endforeach()
    set_property(GLOBAL PROPERTY ${_memo}__VALUE "${_lines}")
    # Issue 2204 — the question that resolved, so a later check asks it of the
    # same deploy (`nros_check_zephyr_rust_target`).
    set_property(GLOBAL PROPERTY NROS_BOARD_FACTS_RESOLVED_CMD "${_nros};${_args}")
    set(NROS_BOARD_FACTS_ENV "${_lines}" PARENT_SCOPE)
    list(LENGTH _lines _n)
    message(STATUS "nano-ros: board facts from ${_ws} — ${_n} value(s) delivered to cargo")
endfunction()

# nros_board_facts_env(<target>)
#
# Attach the resolved facts to a Corrosion target's cargo invocation. Sibling of
# `nros_cargo_profile_env`, and called from the same places for the same reason:
# the crate cannot read them from anywhere else.
function(nros_board_facts_env _target)
    # Issue 1712 — the image rung rides the board rung's call sites: this is
    # the one helper every Corrosion import must call
    # (`check-board-facts-delivery`), so a cargo target that gets the board
    # gets the image too. Before the early return, because an image may state
    # rows on a board with no facts to carry.
    nros_image_env_attach("${_target}")
    nros_image_compact_log_link("${_target}")
    nros_resolve_board_facts()
    # #6045 -- and cc-rs's C toolchain, CMake's own, on every cross image:
    # before the early return, because a board with no facts still has a
    # toolchain file.
    _nros_resolve_rust_target(_nros_cc_triple)
    nros_cmake_cc_rows(_nros_cc_rows "${_nros_cc_triple}")
    if(_nros_cc_rows)
        if(NOT COMMAND corrosion_set_env_vars)
            message(FATAL_ERROR "nros_board_facts_env(${_target}): Corrosion not loaded")
        endif()
        nros_corrosion_env_target("${_target}" _nros_cc_target)
        corrosion_set_env_vars(${_nros_cc_target} ${_nros_cc_rows})
    endif()
    if(NROS_BOARD_FACTS_ENV STREQUAL "")
        return()
    endif()
    if(NOT COMMAND corrosion_set_env_vars)
        message(FATAL_ERROR "nros_board_facts_env(${_target}): Corrosion not loaded")
    endif()
    # issue 0657 — attach to the target the cargo command actually READS.
    # Corrosion 0.6 makes `<crate>` (INTERFACE, carries the env genex) and
    # `<crate>-static` (IMPORTED, just names the .a); `set_property` succeeds on
    # both and only the first is consumed. Every call site here passed the
    # `-static` spelling, so this wave's whole point — the board rung reaching
    # cargo — was landing on a property nothing reads.
    nros_corrosion_env_target("${_target}" _target)
    corrosion_set_env_vars(${_target} ${NROS_BOARD_FACTS_ENV})
endfunction()

# nros_board_facts_env_deferred(<target>)
#
# issue 1541 — `nros_board_facts_env`, scheduled for the END of the top-level
# scope, once per target. For a Corrosion import that runs BEFORE the configure
# knows its deploy: nros-c's and nros-cpp's `CMakeLists.txt` are added by the
# root project during `nano_ros_workspace()`, while `NROS_DEPLOY` (which
# `nros_resolve_board_facts` forwards, issue 0755) is parsed later, by the
# entry's `find_package(nano_ros)`. Resolving inline would ask the question
# with half its inputs and memoise the answer.
#
# Same shape as `nros_entity_facts_env_deferred` (NanoRosEntityFacts.cmake),
# and for the same two measured reasons: DEFER to `CMAKE_SOURCE_DIR`, not the
# current directory, and carry the targets in a GLOBAL property because a
# deferred CALL argument arrives empty.
function(nros_board_facts_env_deferred _target)
    get_property(_queued GLOBAL PROPERTY NROS_BOARD_FACTS_TARGETS)
    if("${_target}" IN_LIST _queued)
        return()
    endif()
    set_property(GLOBAL APPEND PROPERTY NROS_BOARD_FACTS_TARGETS "${_target}")
    get_property(_scheduled GLOBAL PROPERTY NROS_BOARD_FACTS_FLUSH_SCHEDULED)
    if(_scheduled)
        return()
    endif()
    set_property(GLOBAL PROPERTY NROS_BOARD_FACTS_FLUSH_SCHEDULED TRUE)
    cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}"
        CALL _nros_board_facts_flush)
endfunction()

function(_nros_board_facts_flush)
    get_property(_targets GLOBAL PROPERTY NROS_BOARD_FACTS_TARGETS)
    foreach(_t IN LISTS _targets)
        if(TARGET "${_t}")
            nros_board_facts_env("${_t}")
        endif()
    endforeach()
endfunction()

# nros_board_c_flags(<target> <INTERFACE|PUBLIC|PRIVATE>)
#
# #6046 -- the board's C include directories and defines, on a CMake target.
# `nros dev image board-facts` delivers `[board.c] include_dirs` / `defines`
# (then the project's `[board_config.<board>]` ones) as the NROS_INCLUDE_DIRS
# and NROS_DEFINES rows, separated by ASCII 31 (a byte neither a path nor a
# define value holds). The cc-rs half of the image reads the same two rows
# (`nros_cc_flags::board_c_flags`), so a vendor header the kernel includes
# resolves the same way in both halves, from one statement on the board.
#
# A row holding `;` never gets here: a cmake list cannot carry it, and
# `nros_resolve_board_facts` refuses it by name (issue 2200).
function(nros_board_c_flags _target _scope)
    nros_resolve_board_facts()
    nros_board_c_split("${NROS_BOARD_FACTS_ENV}" _dirs _defs)
    if(_dirs)
        target_include_directories(${_target} ${_scope} ${_dirs})
        message(STATUS "nano-ros: board C include dirs -> ${_target}: ${_dirs}")
    endif()
    if(_defs)
        target_compile_definitions(${_target} ${_scope} ${_defs})
        message(STATUS "nano-ros: board C defines -> ${_target}: ${_defs}")
    endif()
endfunction()

# nros_board_c_split(<facts rows> <out dirs> <out defines>)
#
# The two `[board.c]` rows of a board-facts list, as cmake lists. Pure (no
# target), so `tests/cmake-board-c-toolchain-tests.sh` runs it in script mode.
function(nros_board_c_split _facts _out_dirs _out_defs)
    string(ASCII 31 _us)
    set(_dirs "")
    set(_defs "")
    foreach(_row IN LISTS _facts)
        if(_row MATCHES "^NROS_INCLUDE_DIRS=(.*)$")
            string(REPLACE "${_us}" ";" _dirs "${CMAKE_MATCH_1}")
            list(REMOVE_ITEM _dirs "")
        elseif(_row MATCHES "^NROS_DEFINES=(.*)$")
            string(REPLACE "${_us}" ";" _defs "${CMAKE_MATCH_1}")
            list(REMOVE_ITEM _defs "")
        endif()
    endforeach()
    set(${_out_dirs} "${_dirs}" PARENT_SCOPE)
    set(${_out_defs} "${_defs}" PARENT_SCOPE)
endfunction()

# nros_board_c_flags_deferred(<target> <scope>)
#
# `nros_board_c_flags` at the end of the top-level scope, once per target, for
# the reason `nros_board_facts_env_deferred` gives: the platform module runs
# before the configure knows its deploy.
function(nros_board_c_flags_deferred _target _scope)
    set_property(GLOBAL APPEND PROPERTY NROS_BOARD_C_TARGETS "${_target}|${_scope}")
    get_property(_scheduled GLOBAL PROPERTY NROS_BOARD_C_FLUSH_SCHEDULED)
    if(_scheduled)
        return()
    endif()
    set_property(GLOBAL PROPERTY NROS_BOARD_C_FLUSH_SCHEDULED TRUE)
    cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}"
        CALL _nros_board_c_flags_flush)
endfunction()

function(_nros_board_c_flags_flush)
    get_property(_queued GLOBAL PROPERTY NROS_BOARD_C_TARGETS)
    list(REMOVE_DUPLICATES _queued)
    foreach(_q IN LISTS _queued)
        string(REPLACE "|" ";" _q "${_q}")
        list(GET _q 0 _t)
        list(GET _q 1 _scope)
        if(TARGET "${_t}")
            nros_board_c_flags("${_t}" "${_scope}")
        endif()
    endforeach()
endfunction()

# nros_check_zephyr_rust_target()
#
# Issue 2204 — refuse a board descriptor whose `[board.zephyr] rust_target`
# disagrees with the triple zephyr-lang-rust compiles this Rust image for.
#
# The descriptor's triple is what `nros setup` installs and the preflight checks
# for; zephyr-lang-rust derives the real one from the Kconfig at build time, in
# `_rust_map_target`. Asking THAT function (not a copy of its table) is what
# makes this the triple the build uses. It disagreed silently on an RP2350: the
# descriptor said `thumbv8m.main-none-eabihf`, Zephyr built
# `thumbv8m.main-none-eabi` because `CONFIG_FP_HARDABI` was off.
#
# Deferred to the end of the top-level scope (zephyr/CMakeLists.txt): by then
# zephyr-lang-rust's module has defined `_rust_map_target` whatever the module
# order, and the image's `CONFIG_*` are in that scope. A C image (no
# `CONFIG_RUST`) and a configure that resolved no board facts make no claim.
function(nros_check_zephyr_rust_target)
    if(NOT CONFIG_RUST OR NOT COMMAND _rust_map_target)
        return()
    endif()
    get_property(_cmd GLOBAL PROPERTY NROS_BOARD_FACTS_RESOLVED_CMD)
    if("${_cmd}" STREQUAL "")
        return()
    endif()
    _rust_map_target()
    if("${RUST_TARGET}" STREQUAL "")
        return()
    endif()
    # Issue 2211 — and the board `-b` named: an image naming the `zephyr`
    # family is built for that concrete board, whose triple is the one to check.
    set(_zb "")
    if(DEFINED BOARD AND NOT "${BOARD}" STREQUAL "")
        set(_zb --zephyr-board "${BOARD}${BOARD_QUALIFIERS}")
    endif()
    execute_process(
        COMMAND ${_cmd} --rust-target "${RUST_TARGET}" ${_zb}
        OUTPUT_VARIABLE _out
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc)
    if(NOT _rc EQUAL 0)
        nros_cli_failure(_why "${_rc}" "${_err}")
        message(FATAL_ERROR
            "nano-ros: the board-facts check of Rust target ${RUST_TARGET} failed, ${_why}")
    endif()
endfunction()

# nros_check_zephyr_api_linked()
#
# #6486 -- refuse an image that selects the Rust API (`CONFIG_NROS_RUST_API`,
# the `NROS_API` choice's default, and what the FVP and S32Z board confs set)
# but builds no Rust application. The nros module's C platform layer calls into
# the Rust half (the heap: `nros_zephyr_heap_capacity` and its siblings), and
# with the Rust API that half is the app's own `rust_cargo_application()`
# staticlib. A C app that imports such a board (`nano_ros_use_board()`) and
# states no API of its own got neither, and failed at the LINK with three
# undefined heap symbols that named no cause: the board-import FVP fixture did,
# from 288a726b60 on, wherever the FVP was installed. Asked at the end of the
# top-level scope, where the app's `rust_cargo_application()` (target
# `librustapp`) has run whatever the order.
function(nros_check_zephyr_api_linked)
    if(NOT CONFIG_NROS OR NOT CONFIG_NROS_RUST_API OR TARGET librustapp)
        return()
    endif()
    message(FATAL_ERROR
        "nano-ros: this image selects the Rust API (CONFIG_NROS_RUST_API) but "
        "builds no Rust application, so nothing links the nano-ros runtime.\n"
        "  A Rust app calls rust_cargo_application() in its CMakeLists.txt.\n"
        "  A C or C++ app states its own API in its prj.conf: "
        "CONFIG_NROS_C_API=y or CONFIG_NROS_CPP_API=y. A board conf may select "
        "the Rust API (the FVP and S32Z ones do); the app's prj.conf merges "
        "after it and wins.")
endfunction()

# nros_check_zephyr_rust_cargo_patch()
#
# Issue 2185 -- refuse a Rust image whose west workspace never got nano-ros's
# Zephyr patch set. Everything this file resolves for the Rust lane reaches
# zephyr-lang-rust's cargo command through ONE line, the
# `${NROS_BOARD_FACTS_ENV}` that `scripts/zephyr/cargo-features-patch.sh`
# writes into the module's `CMakeLists.txt` under a `# nano-ros: board facts`
# comment. A workspace made with plain `west init` / `west update` has no such
# line, and on native_sim the image still links and boots on every crate's
# defaults, so the book's own road shipped it with both tracks green. Asked of
# the module directory Zephyr itself resolved (`ZEPHYR_LANG_RUST_MODULE_DIR`),
# so it holds for every road: `nros build`, a plain `west build`, a fixture.
# A C image (no `CONFIG_RUST`) makes no claim.
function(nros_check_zephyr_rust_cargo_patch)
    if(NOT CONFIG_RUST OR NOT DEFINED ZEPHYR_LANG_RUST_MODULE_DIR)
        return()
    endif()
    set(_f "${ZEPHYR_LANG_RUST_MODULE_DIR}/CMakeLists.txt")
    if(NOT EXISTS "${_f}")
        return()
    endif()
    # Each hunk whose absence a build would NOT notice: no board facts builds
    # every crate on its defaults (issue 2185); no staticlib-only command
    # builds the rlib too and cargo silently drops LTO (issue 2407). A
    # workspace patched before a hunk existed lacks just that one, so each is
    # asked separately.
    set(_missing "")
    foreach(_hunk IN ITEMS
            "# nano-ros: board facts|board facts, derived knobs and C cross compiler (issue 2185)"
            "# nano-ros: staticlib only|release LTO, which cargo drops for a crate that also emits an rlib (issue 2407)")
        string(REPLACE "|" ";" _parts "${_hunk}")
        list(GET _parts 0 _line)
        list(GET _parts 1 _why)
        file(STRINGS "${_f}" _marker REGEX "${_line}")
        if(NOT _marker)
            string(APPEND _missing "\n    `${_line}`: without it the image loses its ${_why}")
        endif()
    endforeach()
    if(_missing STREQUAL "")
        return()
    endif()
    # The workspace is ZEPHYR_BASE's parent, as `nros_zephyr_ws_candidates`
    # has it. The board is the image's own board word, the `NROS_BOARD` fact
    # `nros_resolve_board_facts()` resolved just before this: a descriptor
    # `names` entry, the spelling the book and `nros board list` use. The
    # `-b` spelling (`native_sim/native/64`) also resolves in `nros setup
    # board`, through `[board.zephyr] west_board`, but a reader who copies it
    # into a doc gets it refused by `check-book-board-names`. It stays the
    # fallback for a configure with no facts.
    set(_board "${BOARD}${BOARD_QUALIFIERS}")
    foreach(_fact IN LISTS NROS_BOARD_FACTS_ENV)
        if(_fact MATCHES "^NROS_BOARD=(.+)$")
            set(_board "${CMAKE_MATCH_1}")
            break()
        endif()
    endforeach()
    get_filename_component(_ws "${ZEPHYR_BASE}" DIRECTORY)
    # Issue 3090 (D3) -- a zephyr-lang-rust OUTSIDE the west workspace is a
    # project's own copy (a board's `{ path = ... }` module, passed last). The
    # workspace's patch set cannot reach it, so the remedy names the copy and
    # the scripts that write these hunks, never the workspace.
    file(REAL_PATH "${ZEPHYR_LANG_RUST_MODULE_DIR}" _lang)
    file(REAL_PATH "${_ws}/modules/lang/rust" _ws_lang)
    if(NOT _lang STREQUAL _ws_lang)
        set(_s "${_NROS_BOARD_FACTS_REPO}/scripts/zephyr")
        message(FATAL_ERROR
            "nano-ros: this is a Rust image, and the zephyr-lang-rust it uses, "
            "${ZEPHYR_LANG_RUST_MODULE_DIR}, is missing nano-ros patch hunks. "
            "${_f} lacks:${_missing}\n"
            "That copy is outside the west workspace (a board's `{ path = ... }` "
            "module), so it is the project's to patch. The hunks come from "
            "these scripts, each run with a directory whose `modules/lang/rust` "
            "is the copy:\n"
            "    ${_s}/cargo-features-patch.sh\n"
            "    ${_s}/zephyr-lang-rust-gpio-patch.sh\n"
            "    ${_s}/zephyr-lang-rust-bindgen-include-patch.sh\n"
            "Or drop the copy and build with the workspace's, which "
            "`nros setup board ${_board} --zephyr-workspace ${_ws}` patches.")
    endif()
    message(FATAL_ERROR
        "nano-ros: this is a Rust image, and zephyr-lang-rust in this west "
        "workspace is missing nano-ros patch hunks. ${_f} lacks:${_missing}\n"
        "The image would still link and boot, which is why this refuses. "
        "Apply nano-ros's Zephyr patch set to the workspace (it is idempotent "
        "and adds only what is missing), then configure again:\n"
        "    nros setup board ${_board} --zephyr-workspace ${_ws}")
endfunction()
