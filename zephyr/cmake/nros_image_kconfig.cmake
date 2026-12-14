# nros_image_kconfig.cmake — phase-481 W1 (RFC-0098 D10/D11): an image's
# configuration, stated once in `system.toml`, rendered into the Zephyr build.
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Reached from `zephyr/modules/modules.cmake` (the module's `module_ext_root`
# hook), inside `find_package(Zephyr)`, before Kconfig runs. Three deliveries:
#
# 1. KCONFIG. `nros dev image leaf-system --kconfig-out` renders the image's RMW
#    choice, the package's language API, the deploy endpoint and every
#    `[image.<id>] env` row that has a Kconfig symbol into
#    `<build>/nros/<image>.conf`, and this puts that file LAST in the CACHE value
#    of `EXTRA_CONF_FILE`.
#
#    Why the cache, and why last. Zephyr reads the variable with
#    `zephyr_get(EXTRA_CONF_FILE … MERGE REVERSE)`, which concatenates the
#    scopes local, ENV, snippets, cache (then sysbuild) and keeps the LAST copy
#    of a duplicate. A value appended to the LOCAL variable therefore merges
#    BEFORE a command-line `-DEXTRA_CONF_FILE` — phase-481 W0 measured exactly
#    that on the workspace road, where `nros build` passes the image's own
#    `prj-zenoh.conf` that way, and it merged after the fragment. Last in the
#    cache is last of every conf FILE, so the fragment beats the leaf's
#    `prj.conf`/`prj-<rmw>.conf`, the image's `os_config` files and a snippet, and
#    still loses to the per-run `-DCONFIG_*` values a harness passes (those
#    merge after every file). The fragment sits in a SUBDIRECTORY because a
#    `*.conf` at the top of the build dir merges after `-DCONFIG_*` too.
#
#    The user's own cache entries are kept, in order; only an earlier rendering
#    of ours (anything under `<build>/nros/` ending `.conf`) is dropped first, so
#    a re-configure, an image switch, or a leaf that stopped stating anything
#    leaves no stale entry. The LOCAL variable is untouched: this runs in a
#    function, where `set(CACHE … FORCE)` cannot unbind the caller's copy.
#
# 2. CARGO. Rows no Kconfig symbol carries go to issue 1712's unforced
#    `--config` `[env]` file (`<build>/nros/<image>-env.toml`), recorded as the
#    GLOBAL property `NROS_IMAGE_ENV_CONFIG` that `NanoRosImageEnv.cmake` reads
#    (so `nros_cargo_build()` passes it) and as the cache variable
#    `NROS_IMAGE_ENV_CARGO_FLAGS`, which the patched zephyr-lang-rust
#    `rust_cargo_application` puts on the Rust lane's cargo command
#    (`scripts/zephyr/cargo-features-patch.sh`).
#
# 3. THE KNOB LADDER. A `cmake -E env K=V` row OVERWRITES an inherited value, so
#    a knob the Zephyr cmake lane forwards itself (a derived inventory value,
#    say) would outrank the unforced `[env]` row. Each such row is therefore
#    also recorded as `NROS_IMAGE_ENV_ROW_<KEY>` (keys in `NROS_IMAGE_ENV_ROWS`)
#    and `_nros_resolve_knob` resolves it as rung `image`: below an exported
#    variable, above a derived or default value — the same number cargo and the
#    C defines read (issue 0135).
#
# 4. THE IMAGE'S OWN FRAGMENTS (phase-481 W3). A single-package leaf's image
#    names the Zephyr-native fragment its RMW needs (`conf = ["prj-xrce.conf"]`:
#    TCP, POSIX, heap sizing -- facts about Zephyr, not nano-ros). They join the
#    cache value AHEAD of the caller's own `EXTRA_CONF_FILE` entries and the
#    rendering, so a plain `west build -- -DNROS_IMAGE=zephyr_xrce` gets them
#    with no `CONF_FILE` to assemble, a board tail passed as an extra still
#    overrides them, and a fragment the caller already names is left where it
#    is. A bringup's `os_config` is `nros build`'s to pass (RFC-0085 D4), never added
#    here.
#
# 5. THE KNOBS (phase-484 W5b, RFC-0103 D2a/D2b). The module's knob section
#    defines every registry knob WITHOUT a prompt and `osource`s
#    `<build>/nros/Kconfig.from-system-toml` first; this hook always writes it.
#    For a project with a `system.toml`, `--kconfig-defaults-out` renders the
#    image's knob values (and every `-DNROS_OVERRIDE_<ID>=<v>`, the transient
#    channel) as prompt-less `default`s, and those rows leave the fragment.
#    With no prompt anywhere a `prj.conf` knob line or a `-DCONFIG_<knob>` is a
#    Kconfig error -- refused here first, because Kconfig's own message names
#    only the module's definition (M3), never system.toml. For a GUEST (no
#    system.toml) the file is a copy of `zephyr/Kconfig.knob-prompts`, which
#    gives every knob back its prompt: prj.conf, menuconfig and `-DCONFIG_*`
#    work exactly as before.
#
# 6. `nros configure` (phase-530 W4, RFC-0120 D5). Before any of the above
#    reads a derived fact, the hook runs `nros configure` for the image this
#    host configure builds -- the leaf, or the image that owns a generated
#    workspace application (RFC-0085 D14's walk-up) -- and asks
#    `nros locate configured` where its answer is. Configure writes the census,
#    the resolve and the seeds the module's early readers read, so no reader
#    sees a placeholder and the late producers are held to the seeds (promise
#    checks, `cmake/NanoRosPromise.cmake`). It is a QUERY caller: it never runs
#    `nros build`, and a current stamp makes it a digest comparison, which is
#    what it costs under `nros build` (configured already). Skipped inside the
#    census's own host build (`NROS_LEAF_CENSUS_HOST`), which is the producer.
#
# 7. THE MODULE-KCONFIG STAMP (issue 1699, RFC-0120 D6 case 4). A `*.conf` in
#    the application build dir whose only content is a comment naming the
#    digest of the module's `zephyr/Kconfig` and of `Kconfig.from-system-toml`.
#    Zephyr's `.cmake.dotconfig.checksum` covers every `*.conf` there, so a
#    changed default regenerates `.config` -- in THIS pass, because the hook
#    runs before Kconfig (it ran after Kconfig in `zephyr/CMakeLists.txt`,
#    which cost an extra configure through the fixed point).
#
# For an application with no `system.toml` the hook writes the guest prompts
# and the stamp, and drops a stale rendering of its own from the cache;
# nothing else.
#
# WHICH system.toml, and which image:
#   * a single-package leaf: `${APPLICATION_SOURCE_DIR}/system.toml`;
#     `-DNROS_IMAGE=<id>` picks one of several images (the leaf's own rule —
#     one image, or `[system] default_images` — applies otherwise);
#   * a generated workspace application: it states `NROS_IMAGE_SYSTEM_DIR` (the
#     bringup), `NROS_IMAGE` and `NROS_IMAGE_LANGUAGE` before
#     `find_package(Zephyr)` (`nros build`, `builder/west_app.rs`).

include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosCli.cmake")
# Issue 2200 -- reads the CLI's rows without passing them through a list.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosCliRows.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosSystemInclude.cmake")  # issue 2587
# phase-484 W5b -- the Kconfig knob ids and symbols (`NROS_KNOB_KCONFIG_*`).
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosKnobRegistry.cmake")
# phase-581 W3 -- and the out-of-tree packages' rows, from `nros configure`.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosKnobPackages.cmake")
# phase-530 W4 -- `nros_configured_locate`, which publishes where configure put
# this image's answer for the module's readers.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosResolved.cmake")
# `nros_ros_edition_agree` -- the image's declared edition (Ruling R34).
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosRosEdition.cmake")
# phase-530 W5 -- `nros_configure_hook`, the one `nros configure` call every
# hooked host makes (RFC-0120 D5).
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosConfigureHook.cmake")
# Issue 2395 -- `nros_message_detail`, for the reason a configure is skipped.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosDiagnostics.cmake")
# The zenoh POSIX pools' derived Kconfig defaults (`nros_zpico_pthread_pool_kconfig`).
include("${CMAKE_CURRENT_LIST_DIR}/nros_zpico_pthread_pools.cmake")

# The module root, captured at FILE scope (inside a function
# `CMAKE_CURRENT_LIST_DIR` names the caller's file).
get_filename_component(_NROS_IMAGE_KCONFIG_ROOT "${CMAKE_CURRENT_LIST_DIR}/../.." ABSOLUTE)
set(_NROS_IMAGE_KCONFIG_ROOT "${_NROS_IMAGE_KCONFIG_ROOT}" CACHE INTERNAL
    "the nano-ros module root the module_ext_root hook renders against (phase-481 W1)")

# phase-484 W8 — the spelling a project writes a knob in, for a refusal to name:
# `[image.<image>.knobs.<table>] <name> = <value>`. A Kconfig bool's `y`/`n` is
# TOML's `true`/`false`; anything else is carried as written.
function(_nros_image_knob_spelling _out _image _id _val)
    set(_v "${_val}")
    if(_v STREQUAL "y")
        set(_v "true")
    elseif(_v STREQUAL "n")
        set(_v "false")
    endif()
    set(${_out}
        "`[image.${_image}.knobs.${NROS_KNOB_IMAGE_TABLE_${_id}}] ${NROS_KNOB_IMAGE_NAME_${_id}} = ${_v}`"
        PARENT_SCOPE)
endfunction()

# _nros_image_consume_overrides(<ids_var>) -- issue 2363.
#
# The `-DNROS_OVERRIDE_<ID>=<v>` cache entries this configure carries: their IDs
# in <ids_var>, each value in `_override_val_<ID>` (both in the caller's scope),
# and every entry removed from the cache. Removing them is what makes an
# override TRANSIENT (RFC-0103 D2): CMake caches every `-D`, so a row that
# stopped passing one kept it on every incremental re-configure of the same
# build dir, and only a wipe dropped it. Now the next configure applies exactly
# the overrides its own command line passes. A function of its own so
# `tests/zephyr-transient-overrides-tests.sh` can drive it on a probe project.
function(_nros_image_consume_overrides ids_var)
    get_cmake_property(_cache_vars CACHE_VARIABLES)
    set(_ids "")
    foreach(_v IN LISTS _cache_vars)
        if(_v MATCHES "^NROS_OVERRIDE_(.+)$")
            set(_id "${CMAKE_MATCH_1}")
            list(APPEND _ids "${_id}")
            set(_override_val_${_id} "$CACHE{${_v}}" PARENT_SCOPE)
            unset(${_v} CACHE)
        endif()
    endforeach()
    set(${ids_var} "${_ids}" PARENT_SCOPE)
endfunction()

# _nros_image_kconfig_drop_stale_cli(<symbols> <why-prefix>) -- issue 2906.
# Zephyr's spelling of "set on the command line" (`kconfig.cmake`) is the cache
# entry `CONFIG_<SYM>` on the configure that passes it and `CLI_CONFIG_<SYM>` on
# every re-configure after, for the life of the build dir. This hook runs
# before `kconfig.cmake` moves the first into the second, so here a
# `CONFIG_<SYM>` is THIS configure's command line and a `CLI_CONFIG_<SYM>`
# alone is an EARLIER one's -- possibly a tree's from before the symbol was
# retired or became a system.toml knob, which nothing current passes. Such an
# entry is removed from the cache with a warning naming where it came from;
# refusing it instead wedged every build dir configured before a retirement
# until its cache was hand-edited (measured: 23 of 28 Zephyr 3.7 dirs after
# phase-581 W6). A value this configure passes is left for the refusals.
# <why-prefix> names, per symbol, the variable holding what to set instead.
function(_nros_image_kconfig_drop_stale_cli symbols why_prefix)
    foreach(_sym IN LISTS symbols)
        if(DEFINED CACHE{CLI_CONFIG_${_sym}} AND NOT DEFINED CACHE{CONFIG_${_sym}})
            set(_val "$CACHE{CLI_CONFIG_${_sym}}")
            unset(CLI_CONFIG_${_sym} CACHE)
            message(WARNING
                "nano-ros: dropped CLI_CONFIG_${_sym}=${_val} from this build dir's "
                "CMakeCache.txt: an earlier configure passed -DCONFIG_${_sym}, and "
                "Zephyr re-applies it on every configure after. This configure did not "
                "pass it, so it no longer applies. ${${why_prefix}${_sym}}")
        endif()
    endforeach()
endfunction()

# _nros_image_kconfig_refuse_retired(<overrides> <files>) -- RFC-0140 D4,
# phase-581 W5. A RETIRED Kconfig symbol (a conf line in <files>, or a
# `-DCONFIG_<symbol>` / Zephyr's `CLI_CONFIG_<symbol>` cache entry) and a
# retired `-DNROS_OVERRIDE_<ID>` (<overrides> holds this configure's IDs) are
# refused naming the new spelling and, for a unit change, the factor -- in a
# project with a system.toml and in a guest without one. Without this a guest
# met Zephyr's own undefined-symbol error, which names no replacement (W0's M6).
function(_nros_image_kconfig_refuse_retired overrides files)
    _nros_image_kconfig_retired_findings(_found "${overrides}" "${files}")
    if(NOT _found STREQUAL "")
        # Issue 2906 -- the refused -D is removed from the cache first: the
        # configure stops before `kconfig.cmake` would consume it, so a kept
        # entry made every later configure refuse a value nobody passed again.
        foreach(_sym IN LISTS NROS_KNOB_RETIRED_KCONFIG)
            unset(CONFIG_${_sym} CACHE)
        endforeach()
        message(FATAL_ERROR "nano-ros: a retired nano-ros setting is set:${_found}")
    endif()
endfunction()

# _nros_image_kconfig_retired_findings(<out> <overrides> <files>) -- the
# refusals above as text, one `\n  `-led line each, "" for none; a function of
# its own so `tests/zephyr-transient-overrides-tests.sh` checks every retired
# spelling in one probe.
function(_nros_image_kconfig_retired_findings out overrides files)
    set(_found "")
    foreach(_id IN LISTS overrides)
        if("NROS_OVERRIDE_${_id}" IN_LIST NROS_KNOB_RETIRED_OVERRIDES)
            string(APPEND _found "\n  ${NROS_KNOB_RETIRED_OVERRIDE_MSG_NROS_OVERRIDE_${_id}}")
        endif()
    endforeach()
    list(REMOVE_DUPLICATES files)
    foreach(_f IN LISTS files)
        if(NOT EXISTS "${_f}" OR IS_DIRECTORY "${_f}")
            continue()
        endif()
        file(STRINGS "${_f}" _lines REGEX "^[ \t]*CONFIG_[A-Za-z0-9_]+[ \t]*=")
        foreach(_l IN LISTS _lines)
            if(_l MATCHES "^[ \t]*CONFIG_([A-Za-z0-9_]+)[ \t]*=")
                if("${CMAKE_MATCH_1}" IN_LIST NROS_KNOB_RETIRED_KCONFIG)
                    string(APPEND _found
                        "\n  ${_f}: ${NROS_KNOB_RETIRED_KCONFIG_MSG_${CMAKE_MATCH_1}}")
                endif()
            endif()
        endforeach()
    endforeach()
    # A cache-only `CLI_CONFIG_<SYM>` was dropped by
    # _nros_image_kconfig_drop_stale_cli before this runs (issue 2906).
    foreach(_sym IN LISTS NROS_KNOB_RETIRED_KCONFIG)
        if(DEFINED CACHE{CONFIG_${_sym}} OR DEFINED CACHE{CLI_CONFIG_${_sym}})
            string(APPEND _found
                "\n  -DCONFIG_${_sym}: ${NROS_KNOB_RETIRED_KCONFIG_MSG_${_sym}}")
        endif()
    endforeach()
    set(${out} "${_found}" PARENT_SCOPE)
endfunction()

function(nros_image_kconfig_hook)
    # Issue 2189 -- what this hook rendered, for `nros_system_generate()`: it
    # runs later, knows the bringup and the image its bake resolves, and is the
    # only place that can see the two disagree. Empty until an image renders.
    set_property(GLOBAL PROPERTY NROS_IMAGE_RENDERED_DIR "")
    set_property(GLOBAL PROPERTY NROS_IMAGE_RENDERED_IMAGE "")
    if(DEFINED APPLICATION_BINARY_DIR)
        set(_bin "${APPLICATION_BINARY_DIR}")
    else()
        set(_bin "${CMAKE_BINARY_DIR}")
    endif()
    set(_nros_dir "${_bin}/nros")

    # phase-484 W5b -- the knob file the module's Kconfig `osource`s, at the
    # path Kconfig spells it: `$(KCONFIG_BINARY_DIR)/../nros/…`, where
    # `kconfig.cmake` defaults KCONFIG_BINARY_DIR to `<this binary dir>/Kconfig`
    # on 3.7 and 4.4 (it has not been included yet; a caller may preset it).
    if(DEFINED KCONFIG_BINARY_DIR AND NOT KCONFIG_BINARY_DIR STREQUAL "")
        set(_kbin "${KCONFIG_BINARY_DIR}")
    else()
        set(_kbin "${CMAKE_CURRENT_BINARY_DIR}/Kconfig")
    endif()
    get_filename_component(_kgen "${_kbin}/../nros/Kconfig.from-system-toml" ABSOLUTE)
    # phase-581 W3 (RFC-0140 D5) -- the out-of-tree packages' knobs, beside it.
    get_filename_component(_kpkg "${_kbin}/../nros/Kconfig.packages" ABSOLUTE)
    # Every `-DNROS_OVERRIDE_<ID>=<v>` on the configure line (cache entries).
    #
    # Issue 2363 -- TRANSIENT means this configure's, so each is CONSUMED: its
    # value is kept for this configure (`_override_val_<ID>`) and its cache entry
    # removed at once. CMake caches every `-D`, so without this a row that
    # stopped passing an override kept it on every incremental re-configure of
    # the same build dir, and nothing short of a wipe dropped it. A later
    # configure therefore applies exactly the overrides its own command line
    # passes. This hook runs once per configure (modules.cmake), so nothing
    # later in the same configure reads the cache entry.
    _nros_image_consume_overrides(_overrides)
    # RFC-0140 D4 -- a retired symbol or override, before anything renders.
    _nros_image_kconfig_named_confs(_retired_scan)
    if(DEFINED APPLICATION_CONFIG_DIR AND NOT APPLICATION_CONFIG_DIR STREQUAL "")
        list(APPEND _retired_scan "${APPLICATION_CONFIG_DIR}/prj.conf")
    else()
        list(APPEND _retired_scan "${APPLICATION_SOURCE_DIR}/prj.conf")
    endif()
    if(DEFINED CACHE{EXTRA_CONF_FILE})
        list(APPEND _retired_scan $CACHE{EXTRA_CONF_FILE})
    endif()
    _nros_image_kconfig_drop_stale_cli("${NROS_KNOB_RETIRED_KCONFIG}"
        NROS_KNOB_RETIRED_KCONFIG_MSG_)
    _nros_image_kconfig_refuse_retired("${_overrides}" "${_retired_scan}")

    # Drop an earlier rendering of ours from the cache value, whatever happens
    # below. A path that no longer exists would otherwise fail Kconfig.
    # phase-481 W3 -- and the image's own `os_config` fragments an earlier configure
    # inserted (recorded in NROS_IMAGE_CONF_FILES), so an image switch leaves
    # none of the previous image's behind.
    set(_user "")
    set(_had_ours FALSE)
    if(DEFINED CACHE{EXTRA_CONF_FILE})
        set(_cached "$CACHE{EXTRA_CONF_FILE}")
        foreach(_f IN LISTS _cached)
            get_filename_component(_fdir "${_f}" DIRECTORY)
            if(_fdir STREQUAL _nros_dir AND _f MATCHES "\\.conf$")
                set(_had_ours TRUE)
            elseif(_f IN_LIST NROS_IMAGE_CONF_FILES)
                set(_had_ours TRUE)
            else()
                list(APPEND _user "${_f}")
            endif()
        endforeach()
    endif()

    # Clear what an earlier configure recorded for the ladder and the cargo lanes.
    foreach(_k IN LISTS NROS_IMAGE_ENV_ROWS)
        unset(NROS_IMAGE_ENV_ROW_${_k} CACHE)
    endforeach()
    set(NROS_IMAGE_ENV_ROWS "" CACHE INTERNAL
        "phase-481 W1: [image.<id>] env rows with no Kconfig symbol")
    set(NROS_IMAGE_ENV_CARGO_FLAGS "" CACHE INTERNAL
        "phase-481 W1: the image env --config flag for the Rust lane's cargo")
    set_property(GLOBAL PROPERTY NROS_IMAGE_ENV_CONFIG "")

    set(_args "")
    if(DEFINED NROS_IMAGE_SYSTEM_DIR AND NOT NROS_IMAGE_SYSTEM_DIR STREQUAL "")
        get_filename_component(_dir "${NROS_IMAGE_SYSTEM_DIR}" ABSOLUTE
            BASE_DIR "${APPLICATION_SOURCE_DIR}")
        if(NOT DEFINED NROS_IMAGE OR NROS_IMAGE STREQUAL "")
            message(FATAL_ERROR
                "nano-ros: NROS_IMAGE_SYSTEM_DIR=${NROS_IMAGE_SYSTEM_DIR} names a bringup "
                "but no NROS_IMAGE: pass -DNROS_IMAGE=<id> with it, as a generated application does")
        endif()
    elseif(EXISTS "${APPLICATION_SOURCE_DIR}/system.toml")
        set(_dir "${APPLICATION_SOURCE_DIR}")
    else()
        set(NROS_IMAGE_CONF_FILES "" CACHE INTERNAL
            "phase-481 W3: the image conf fragments the module hook added to EXTRA_CONF_FILE")
        if(_had_ours)
            _nros_image_kconfig_set_cache("${_user}")
        endif()
        # phase-484 W5b -- a GUEST: every knob gets its prompt back, so its conf
        # files and `-DCONFIG_*` stay its one source. The override channel is a
        # system.toml project's; a guest already has -DCONFIG_*.
        if(_overrides)
            list(TRANSFORM _overrides PREPEND "-DNROS_OVERRIDE_")
            string(REPLACE ";" " " _overrides "${_overrides}")
            message(FATAL_ERROR
                "nano-ros: ${_overrides}: this application has no system.toml, so its knobs "
                "keep their Kconfig prompts -- set them in prj.conf or with -DCONFIG_<symbol> "
                "(-DNROS_OVERRIDE_<ID> overrides only a system.toml image's value)")
        endif()
        configure_file("${_NROS_IMAGE_KCONFIG_ROOT}/zephyr/Kconfig.knob-prompts" "${_kgen}"
            COPYONLY)
        # A guest resolves nothing, so no derived pools: drop an earlier file.
        get_filename_component(_kpools "${_kgen}" DIRECTORY)
        nros_zpico_pthread_pool_kconfig("" "${_kpools}/Kconfig.pthread-pools")
        # A guest has no package knobs here (RFC-0140 D5); drop an earlier
        # system.toml configure's.
        file(REMOVE "${_kpkg}")
        _nros_image_kconfig_stamp("${_NROS_IMAGE_KCONFIG_ROOT}/zephyr/Kconfig" "${_kgen}" "${_bin}")
        # Issue 2157 -- a hand-written entry is a guest here, and its board's
        # snippets arrive as `-DNROS_BOARD_SNIPPETS` from `nros build`.
        _nros_image_kconfig_merge_snippets("" "")
        return()
    endif()
    if(NOT EXISTS "${_dir}/system.toml")
        # History: phase-481 W1.
        message(FATAL_ERROR
            "nano-ros: NROS_IMAGE_SYSTEM_DIR=${_dir} holds no system.toml: point it at "
            "the bringup directory that has one")
    endif()
    if(DEFINED NROS_IMAGE_LANGUAGE AND NOT NROS_IMAGE_LANGUAGE STREQUAL "")
        list(APPEND _args --language "${NROS_IMAGE_LANGUAGE}")
    endif()
    # #6563 -- the sibling form: this application builds its own directory and
    # names another package's system.toml as its image. The API row is the
    # ENTRY's language, so name the entry when the system dir has a build file
    # of its own (its language would be rendered instead, e.g. a self-pkg's
    # `Cargo.toml` beside a C entry). A system dir with no build file states
    # no API row today; that stays as it is.
    get_filename_component(_nros_entry_real "${CMAKE_SOURCE_DIR}" REALPATH)
    get_filename_component(_nros_dir_real "${_dir}" REALPATH)
    if(NOT _nros_entry_real STREQUAL _nros_dir_real
       AND (EXISTS "${_dir}/Cargo.toml" OR EXISTS "${_dir}/CMakeLists.txt"))
        list(APPEND _args --entry-dir "${CMAKE_SOURCE_DIR}")
    endif()

    nros_resolve_cli(_nros CONTEXT
        "nano-ros Zephyr module: rendering ${_dir}/system.toml (phase-481 W1)")

    # The image id names the files; ask for it when the caller did not choose.
    set(_image "")
    if(DEFINED NROS_IMAGE AND NOT NROS_IMAGE STREQUAL "")
        set(_image "${NROS_IMAGE}")
    else()
        execute_process(
            COMMAND "${_nros}" dev image leaf-system "${_dir}"
                    --nano-ros-path "${_NROS_IMAGE_KCONFIG_ROOT}"
            OUTPUT_VARIABLE _out ERROR_VARIABLE _err RESULT_VARIABLE _rc
            OUTPUT_STRIP_TRAILING_WHITESPACE)
        if(NOT _rc EQUAL 0)
            nros_cli_failure(_why "${_rc}" "${_err}")
            message(FATAL_ERROR "nano-ros: ${_dir}/system.toml: ${_why}\n"
                "(a leaf with several images builds the one `-DNROS_IMAGE=<id>` names)")
        endif()
        if(_out MATCHES "(^|\n)NROS_LEAF_IMAGE=([^\n]*)")
            set(_image "${CMAKE_MATCH_2}")
        endif()
    endif()
    if(_image STREQUAL "")
        message(FATAL_ERROR "nano-ros: ${_dir}/system.toml: no image to render")
    endif()
    list(PREPEND _args --image "${_image}")
    # phase-524 W3 -- the board facts (`nros_resolve_board_facts`, which runs
    # later in this configure from zephyr/CMakeLists.txt) must ask for THIS
    # image's row. It reads `NROS_LEAF_IMAGE_ID`, which nothing on the Zephyr
    # leaf road set, so it asked with no `--deploy`: right while every image of
    # a leaf names one board, and an "images resolve DIFFERENTLY" configure
    # error the moment one names another (measured: a C talker leaf with a
    # `nucleo-f767zi-zephyr` image beside its `zephyr` ones, even with
    # `-DNROS_IMAGE` given). Re-set on every configure, so it never outlives
    # the image choice that made it.
    set(NROS_LEAF_IMAGE_ID "${_image}" CACHE INTERNAL
        "the image this Zephyr leaf configure renders (phase-524 W3)")

    # phase-484 W5b -- a `-DCONFIG_<knob>` would be Kconfig's "not directly
    # user-configurable" error, naming neither system.toml nor the override
    # channel (M3). Zephyr caches it as `CONFIG_<SYM>` on the configure that
    # passes it and as `CLI_CONFIG_<SYM>` on every re-configure after.
    # Issue 2906 -- a `CLI_CONFIG_<SYM>` alone is an earlier configure's, likely
    # from before the symbol became a knob; it is dropped, not refused.
    set(_knob_syms "")
    foreach(_id IN LISTS NROS_KNOB_KCONFIG_IDS)
        set(_sym "${NROS_KNOB_KCONFIG_SYMBOL_${_id}}")
        list(APPEND _knob_syms "${_sym}")
        set(_knob_why_${_sym}
            "Set it in ${_dir}/system.toml, or -DNROS_OVERRIDE_${_id}=<v> for one build.")
    endforeach()
    _nros_image_kconfig_drop_stale_cli("${_knob_syms}" _knob_why_)
    set(_cli_knobs "")
    foreach(_id IN LISTS NROS_KNOB_KCONFIG_IDS)
        set(_sym "${NROS_KNOB_KCONFIG_SYMBOL_${_id}}")
        if(DEFINED CACHE{CONFIG_${_sym}} OR DEFINED CACHE{CLI_CONFIG_${_sym}})
            if(DEFINED CACHE{CONFIG_${_sym}})
                set(_val "$CACHE{CONFIG_${_sym}}")
            else()
                set(_val "$CACHE{CLI_CONFIG_${_sym}}")
            endif()
            _nros_image_knob_spelling(_spell "${_image}" "${_id}" "${_val}")
            string(APPEND _cli_knobs
                "\n  -DCONFIG_${_sym}=${_val}  ->  -DNROS_OVERRIDE_${_id}=${_val} for this "
                "build, or ${_spell} in system.toml")
        endif()
    endforeach()
    if(NOT _cli_knobs STREQUAL "")
        # Issue 2906 -- as for a retired symbol: the refused -D does not stay
        # cached to refuse every later configure.
        foreach(_sym IN LISTS _knob_syms)
            unset(CONFIG_${_sym} CACHE)
        endforeach()
        # History: RFC-0103 D2a, phase-484 W5b.
        message(FATAL_ERROR
            "nano-ros: ${_dir}/system.toml is this image's one source of its nano-ros "
            "knobs, and those Kconfig symbols have no prompt, so the "
            "command line cannot set them as CONFIG_*:${_cli_knobs}\n"
            "Zephyr re-applies a cached -DCONFIG_* on every later configure: remove it "
            "with -UCONFIG_<SYM> -UCLI_CONFIG_<SYM> (or a pristine build), and set the "
            "knob in system.toml instead.")
    endif()
    set(_override_args "")
    foreach(_id IN LISTS _overrides)
        list(APPEND _override_args --override "${_id}=${_override_val_${_id}}")
    endforeach()
    if(_overrides)
        string(REPLACE ";" ", " _ov "${_overrides}")
        # History: RFC-0103 D2, issue 2363.
        message(STATUS "nano-ros: image `${_image}` knob override(s) from the command line: "
            "${_ov} (transient: this configure only)")
    endif()

    # phase-530 W4 (RFC-0120 D5) -- configure the image HERE, before Kconfig:
    # the rendering below states the parameter store's axis from the census
    # (issue 2086, which configure takes now), the module's readers read the
    # seeds, and both must be current before the first of them.
    set(_generated FALSE)
    set(_ws "")
    set(_qualified "")
    set(_ws_err "")
    if(DEFINED NROS_IMAGE_SYSTEM_DIR AND NOT NROS_IMAGE_SYSTEM_DIR STREQUAL "")
        set(_generated TRUE)
    endif()
    if(_generated OR (DEFINED NROS_OWNED_ENTRY AND NOT NROS_OWNED_ENTRY STREQUAL ""))
        _nros_image_kconfig_workspace(_ws _qualified _ws_err "${_nros}" "${_dir}" "${_image}")
    endif()
    _nros_image_kconfig_configure("${_nros}" "${_dir}" "${_image}" ${_generated}
        "${_ws}" "${_qualified}" "${_ws_err}")
    # Issue 2862 -- an OWNED C/C++ entry sized by its census (`nros build`
    # names it, `-DNROS_OWNED_ENTRY=<package>`, when the cmake road's own
    # predicate holds): the census facts, descriptor and entity fragment the
    # cmake road's generated root records (issue 2433), recorded here, before
    # Kconfig and every reader.
    set(_owned_frag "")
    if(DEFINED NROS_OWNED_ENTRY AND NOT NROS_OWNED_ENTRY STREQUAL "")
        _nros_image_kconfig_owned_entry(_owned_frag "${_dir}" "${_image}"
            "${_ws}" "${_qualified}" "${_ws_err}")
    endif()

    # Issue 2179 -- the Zephyr board this build was given, so the image's
    # board package contributes its snippets and conf files only when it
    # describes that board. `boards.cmake` has not run yet (it follows the
    # module hooks), so read BOARD the way its `zephyr_check_cache(BOARD)`
    # will: the variable (local or cache), the environment, then the value a
    # previous configure cached.
    set(_west_board "")
    if(DEFINED BOARD AND NOT "${BOARD}" STREQUAL "")
        set(_west_board "${BOARD}")
    elseif(DEFINED ENV{BOARD} AND NOT "$ENV{BOARD}" STREQUAL "")
        set(_west_board "$ENV{BOARD}")
    elseif(DEFINED CACHE{CACHED_BOARD})
        set(_west_board "$CACHE{CACHED_BOARD}")
    endif()
    if(NOT _west_board STREQUAL "")
        list(APPEND _args --west-board "${_west_board}")
    endif()

    set(_frag "${_nros_dir}/${_image}.conf")
    set(_env "${_nros_dir}/${_image}-env.toml")
    set(_leaf_args dev image leaf-system "${_dir}"
        --nano-ros-path "${_NROS_IMAGE_KCONFIG_ROOT}"
        ${_args} --kconfig-out "${_frag}" --image-env-out "${_env}"
        --kconfig-defaults-out "${_kgen}" --kconfig-packages-out "${_kpkg}"
        ${_override_args})
    # Issue 2957 (gap 2) -- the CLI's arguments, one per line, beside what it
    # renders. The island snapshot records them, so a lane with no west
    # workspace can render the same files with this tree's CLI and compare.
    string(REPLACE ";" "\n" _leaf_argv "${_leaf_args}")
    file(WRITE "${_nros_dir}/leaf-system.argv" "${_leaf_argv}\n")
    execute_process(
        COMMAND "${_nros}" ${_leaf_args}
        OUTPUT_VARIABLE _out ERROR_VARIABLE _err RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    # A configure re-runs when the file changes, and when the CLI that rendered
    # it is rebuilt (issue 1018) — the fragment is baked into `.config`.
    nros_system_toml_watch("${_dir}/system.toml" nros_image_kconfig)
    nros_codegen_tool_reconfigure("${_nros}")
    if(NOT _rc EQUAL 0)
        nros_cli_failure(_why "${_rc}" "${_err}")
        message(FATAL_ERROR "nano-ros: ${_dir}/system.toml [image.${_image}]: ${_why}")
    endif()
    # The zenoh POSIX pools, from the counts configure resolved above, beside
    # the knob file (`zephyr/Kconfig` sources both before its own defaults).
    # Before the stamp, which digests it too.
    nros_resolved_entity_fragment(_resolved_frag)
    if(_resolved_frag STREQUAL "" AND NOT _owned_frag STREQUAL "")
        set(_resolved_frag "${_owned_frag}")
    endif()
    if(_resolved_frag STREQUAL "" AND NOT _generated)
        _nros_image_kconfig_leaf_counts(_resolved_frag "${_nros}" "${_dir}" "${_image}"
            "${_nros_dir}")
    endif()
    get_filename_component(_kpools "${_kgen}" DIRECTORY)
    nros_zpico_pthread_pool_kconfig("${_resolved_frag}" "${_kpools}/Kconfig.pthread-pools" "${_kgen}")
    _nros_image_kconfig_stamp("${_NROS_IMAGE_KCONFIG_ROOT}/zephyr/Kconfig" "${_kgen}" "${_bin}")
    get_filename_component(_rendered_dir "${_dir}" REALPATH)
    set_property(GLOBAL PROPERTY NROS_IMAGE_RENDERED_DIR "${_rendered_dir}")
    set_property(GLOBAL PROPERTY NROS_IMAGE_RENDERED_IMAGE "${_image}")

    # Issue 2200 -- the rows, read by one function the gate can call
    # (`check cmake-cli-rows`), since a configure that drops one says nothing.
    _nros_image_kconfig_leaf_rows("${_out}" "${_dir}" "${_image}" "${_west_board}")
    # phase-581 W8 (RFC-0140 D6) -- an RMW that is its own Zephyr module joins
    # the build here, before Kconfig and the module loop read the list.
    if(NOT _zephyr_module STREQUAL "")
        _nros_image_kconfig_add_module("${_zephyr_module}" "${_image}")
        foreach(_v IN LISTS _nros_module_vars)
            set(${_v} "${${_v}}" PARENT_SCOPE)
        endforeach()
    endif()
    # Ruling R34 (issue 2087's rule on this road) -- the image's declared
    # `ros_edition` is the edition this application builds: every generator
    # and the runtime crate resolve `NROS_ROS_EDITION`
    # (`_nros_resolve_ros_edition`), and `nros configure` seeded the bound
    # tables for it. Set in the application's scope, which this hook runs in,
    # so a later configure sees only what the user stated; a `-D` naming
    # another edition is refused.
    if(NOT "${_ros_edition}" STREQUAL "")
        nros_ros_edition_agree("${_ros_edition}" "${NROS_ROS_EDITION}"
            "${_dir}/system.toml" "${_image}")
        set(NROS_ROS_EDITION "${_ros_edition}" PARENT_SCOPE)
        message(STATUS "nano-ros: image `${_image}` ROS edition `${_ros_edition}` "
            "from ${_dir}/system.toml")
    endif()
    if(NOT _kconfig STREQUAL "" AND EXISTS "${_kconfig}")
        _nros_image_kconfig_drop_cli_overridden("${_kconfig}")
    endif()

    # phase-481 W3 -- the image's Zephyr-native fragments (`[image.<id>] os_config`
    # of a single-package leaf; the CLI answers nothing for a bringup, whose
    # `os_config` `nros build` passes itself). They go FIRST in the cache value:
    # before the user's own entries -- a board tail a harness passes as
    # `-DEXTRA_CONF_FILE` must still override them, exactly as it did when the
    # same file sat in `CONF_FILE` ahead of it -- and before the rendering. A
    # fragment the build already names (in `CONF_FILE`, or among the user's
    # extras) is left where the caller put it, so a harness that lists it
    # explicitly gets byte-for-byte the merge order it asked for.
    # phase-481 W5 -- a 4.x RMW snippet (`-S nros-<rmw>`) also chooses the RMW,
    # and merges BEFORE this rendering, so one naming a different RMW than the
    # image used to lose without a word. Refused instead, naming both.
    if(NOT _kconfig STREQUAL "" AND EXISTS "${_kconfig}")
        file(STRINGS "${_kconfig}" _rmw_line REGEX "^CONFIG_NROS_RMW_[A-Z]+=y$")
        if(_rmw_line MATCHES "^CONFIG_NROS_RMW_([A-Z]+)=y$")
            set(_snippets "")
            if(DEFINED CACHE{SNIPPET})
                list(APPEND _snippets $CACHE{SNIPPET})
            endif()
            if(DEFINED SNIPPET)
                list(APPEND _snippets ${SNIPPET})
            endif()
            if(DEFINED ENV{SNIPPET})
                list(APPEND _snippets $ENV{SNIPPET})
            endif()
            _nros_image_kconfig_check_snippets(
                "${CMAKE_MATCH_1}" "${_snippets}" "${_dir}/system.toml" "${_image}")
        endif()
    endif()

    _nros_image_kconfig_merge_snippets("${_board_snippets}" "${_image}")
    # #6107 -- the board package's conf files go AHEAD of the
    # application's CONF_FILE (the module's `pre_dt_board` step,
    # nros_board_conf_first.cmake), never into EXTRA_CONF_FILE, where they
    # merged after the leaf's own `prj.conf` / `boards/<board>.conf` and won.
    if(NOT _board_conf STREQUAL "")
        set(NROS_BOARD_CONF_FILE "${_board_conf}" PARENT_SCOPE)
    endif()
    _nros_image_kconfig_merge_overlays("${_board_overlays}" "${_image}")
    if(NOT _board_overlays STREQUAL "")
        set(NROS_BOARD_DTC_OVERLAY_FILE "${_board_overlays}" PARENT_SCOPE)
    endif()

    _nros_image_kconfig_named_confs(_named)
    # phase-484 W5b -- a knob assigned in a conf file this image merges is a
    # Kconfig error too (no prompt); refuse it here, naming the file, the line
    # and where the value belongs. The files the build names, the image's own
    # `os_config`, and Zephyr's default `prj.conf` when no CONF_FILE is given; a
    # board fragment or a snippet still meets Kconfig's error as the backstop.
    set(_scan ${_named} ${_user} ${_board_conf} ${_image_conf})
    if(NOT DEFINED CACHE{CONF_FILE} AND NOT DEFINED CONF_FILE)
        if(DEFINED APPLICATION_CONFIG_DIR AND NOT APPLICATION_CONFIG_DIR STREQUAL "")
            list(APPEND _scan "${APPLICATION_CONFIG_DIR}/prj.conf")
        else()
            list(APPEND _scan "${APPLICATION_SOURCE_DIR}/prj.conf")
        endif()
    endif()
    _nros_image_kconfig_refuse_conf_knobs("${_scan}" "${_dir}/system.toml" "${_image}")
    if(NOT _rmw_member STREQUAL "")
        _nros_image_kconfig_refuse_rmw_member("${_rmw_member}" "${_rmw_members}"
            "${_scan}" "${_dir}/system.toml" "${_image}")
    endif()
    set(_inserted "")
    foreach(_c IN LISTS _image_conf)
        if(NOT _c IN_LIST _named AND NOT _c IN_LIST _user)
            list(APPEND _inserted "${_c}")
        endif()
    endforeach()
    set(NROS_IMAGE_CONF_FILES "${_inserted}" CACHE INTERNAL
        "phase-481 W3: the image conf fragments the module hook added to EXTRA_CONF_FILE")
    if(NOT _inserted STREQUAL "")
        message(STATUS
            "nano-ros: image `${_image}` conf -> ${_inserted} "
            "(ahead of the caller's EXTRA_CONF_FILE)")
    endif()
    set(_new ${_inserted} ${_user})
    if(NOT _kconfig STREQUAL "")
        list(APPEND _new "${_kconfig}")
        # History: RFC-0098 D11.
        message(STATUS
            "nano-ros: image `${_image}` from ${_dir}/system.toml -> ${_kconfig} "
            "(last of EXTRA_CONF_FILE)")
    endif()
    if(_had_ours OR NOT _kconfig STREQUAL "" OR NOT _inserted STREQUAL "")
        _nros_image_kconfig_set_cache("${_new}")
    endif()

    if(NOT _envcfg STREQUAL "")
        set_property(GLOBAL PROPERTY NROS_IMAGE_ENV_CONFIG "${_envcfg}")
        set(NROS_IMAGE_ENV_CARGO_FLAGS "--config=${_envcfg}" CACHE INTERNAL
            "phase-481 W1: the image env --config flag for the Rust lane's cargo")
        # History: issue 1712.
        message(STATUS
            "nano-ros: image `${_image}` env rows with no Kconfig symbol (${_keys}) -> "
            "every cargo command gets --config ${_envcfg}")
    endif()
endfunction()

# _nros_image_kconfig_configure(<cli> <system-dir> <image> <generated> <ws> <qualified> <err>)
# -- phase-530 W4
#
# Run `nros configure` for the image this host configure builds, through the
# ONE helper every hooked host calls (`nros_configure_hook`,
# cmake/NanoRosConfigureHook.cmake -- phase-530 W5 factored it out of here, so
# the CMake roads cannot spell it differently). It publishes where the answer
# is (`NROS_CONFIGURED_RESOLVED_DIR`) and marks this configure current
# (`NROS_CONFIGURED_CURRENT`), and is a no-op under `NROS_LEAF_CENSUS_HOST`.
#
# The PROJECT is the leaf itself (a `system.toml` beside the application), or
# -- RFC-0085 D14's walk-up -- the colcon workspace that owns a generated
# application's bringup (`<ws>/src/<bringup>`). Only a GENERATED application
# walks up (<generated>: it stated NROS_IMAGE_SYSTEM_DIR, a property of the
# consumer): a standalone leaf that happens to sit in some `src/` directory
# (`~/ros_ws/src/my_leaf/`) is its own project (Ruling R31). The IMAGE is the
# one this configure renders: `-DNROS_IMAGE`, else the leaf's own
# `default_images` -- the image `nros build` builds.
#
# Issue 2395 -- a generated application whose bringup is in no workspace (a
# flat layout: packages beside each other at a root that a Cargo `[workspace]`
# declares) has no project `nros configure` can take. The bringup alone is not
# one (its `<depend>`s and its entry are siblings), and configure refuses the
# flat root ("no `src/<pkg>/package.xml`"). So the hook does not configure it,
# says why, and the image's readers take the unseeded path.
#
# Issue 2862 -- WHICH workspace, and the image's qualified name, are the
# image facts' answer (<ws>, <qualified>; `_nros_image_kconfig_workspace`),
# never re-derived here: "the bringup's parent is named `src`" missed a
# bringup nested below `src/` (`<ws>/src/test_bringup/<b>`), so its image was
# never configured and every reader ran unseeded. <err> says why there is no
# workspace.
function(_nros_image_kconfig_configure _nros _dir _image _generated _ws _qualified _err)
    set(_project "${_dir}")
    set(_configure_image "${_image}")
    if(_generated)
        if(NOT _ws STREQUAL "")
            set(_project "${_ws}")
            # Qualified: two bringups of one workspace may name the same image
            # (`<b1>:fvp`, `<b2>:fvp`), and the workspace configure refuses
            # the bare id.
            set(_configure_image "${_qualified}")
        else()
            message(STATUS
                "nano-ros: `nros configure` not run for image `${_image}`: ${_err}; its "
                "readers are unseeded")
            nros_message_detail("nano-ros: a flat workspace (packages beside its bringup, "
                "no src/) is not one `nros configure` can take")
            return()
        endif()
    endif()
    nros_configure_hook(DIR "${_dir}" IMAGE "${_configure_image}" PROJECT "${_project}"
        CLI "${_nros}" ROAD "the Zephyr module hook")
endfunction()

# _nros_image_kconfig_workspace(<ws> <qualified> <err> <cli> <bringup-dir> <image>)
# -- issue 2862
#
# The workspace a generated or owned image's bringup belongs to, and the
# image's qualified name (`<bringup>:<image>`), from the image facts
# (`nros dev image facts`, RFC-0085 D2): the same planning that answers the
# image's board, rmw and entry, whose root is `model_location::workspace_root`.
# ONE call per configure; both readers below take its answer. <ws> is empty,
# and <err> says why, when the facts have no workspace for the bringup.
function(_nros_image_kconfig_workspace _out_ws _out_qualified _out_err _nros _dir _image)
    execute_process(
        COMMAND "${_nros}" dev image facts "${_image}" --workspace "${_dir}"
                --nano-ros-path "${_NROS_IMAGE_KCONFIG_ROOT}" --cmake
        OUTPUT_VARIABLE _o ERROR_VARIABLE _e RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    set(_ws "")
    set(_q "")
    if(_rc EQUAL 0)
        if(_o MATCHES "set\\(NROS_IMAGE_WORKSPACE \"([^\"]*)\"\\)")
            set(_ws "${CMAKE_MATCH_1}")
        endif()
        if(_o MATCHES "set\\(NROS_IMAGE_QUALIFIED \"([^\"]*)\"\\)")
            set(_q "${CMAKE_MATCH_1}")
        endif()
    endif()
    string(STRIP "${_e}" _e)
    if(NOT _rc EQUAL 0)
        # Issue 6364: an exec failure has no stderr; say the result.
        nros_cli_failure(_e "${_rc}" "${_e}")
    elseif(_ws STREQUAL "" AND _e STREQUAL "")
        set(_e "the image facts named no workspace")
    endif()
    set(${_out_ws} "${_ws}" PARENT_SCOPE)
    set(${_out_qualified} "${_q}" PARENT_SCOPE)
    set(${_out_err} "${_e}" PARENT_SCOPE)
endfunction()

# _nros_image_kconfig_owned_entry(<out> <bringup> <image> <ws> <qualified> <err>)
# -- issue 2862
#
# The west road's half of issue 2433. An owned C/C++ entry with no model is
# sized by the census of its own program; on the cmake road the generated root
# calls `nros_record_owned_entity_facts` before any package is added. A west
# owned entry IS the application, so nothing generated precedes it: this hook
# is the earliest point, and it calls the SAME function. It then records the
# descriptor that function wrote as the one this configure names to cargo
# (`nros_sizing_descriptor_record_for_west`, the entry road's recorder), since
# the entry's own `nano_ros_entry()` has no model to write one from. <out> is
# the entity fragment, for the pool defaults below; empty when the census was
# not taken (`[census] on_missing = "warn"`).
function(_nros_image_kconfig_owned_entry _out _dir _image _ws _qualified _err)
    set(${_out} "" PARENT_SCOPE)
    string(REGEX REPLACE ":.*$" "" _bringup "${_qualified}")
    if(_ws STREQUAL "")
        message(FATAL_ERROR
            "nano-ros: image `${_image}` builds the owned entry ${NROS_OWNED_ENTRY}, sized by "
            "its census, and its workspace is not known: ${_err}")
    endif()
    get_filename_component(_pkg "${NROS_OWNED_ENTRY}" ABSOLUTE)
    include("${_NROS_IMAGE_KCONFIG_ROOT}/cmake/NanoRosLeafEntityFacts.cmake")
    nros_record_owned_entity_facts(
        BRINGUP   "${_dir}"
        NAME      "${_bringup}"
        IMAGE     "${_image}"
        PACKAGE   "${_pkg}"
        WORKSPACE "${_ws}")
    nros_sizing_descriptor_record_for_west()
    nros_entity_inventory_knobs_file(_frag)
    if(EXISTS "${_frag}")
        set(${_out} "${_frag}" PARENT_SCOPE)
    endif()
endfunction()

# _nros_image_kconfig_leaf_counts(<out> <cli> <leaf> <image> <nros-dir>)
#
# The entity counts of a STANDALONE leaf whose resolve projected none, for the
# zenoh pools' Kconfig defaults above; <out> is the fragment, or empty.
#
# `nros configure` refuses a leaf whose launch tree states no contract, and
# that is right for it: the leaf states its entities another way -- a Rust
# leaf through its probe sidecars, a C/C++ leaf through `[[component]]
# entities` or its census -- and `nros dev image west-leaf-sizing` composes those.
# The cargo build asks that verb for the knobs (`_nros_west_leaf_sizing`, after
# Kconfig); the pool defaults are read BY Kconfig, so this asks the same verb
# first. Without it the pools kept the module's defaults on every such leaf
# while the build's floor check, reading the verb's counts, refused them.
#
# Into a directory of its own, so it writes nothing a later reader of this
# configure takes as its seed. A leaf the verb finds nothing for (no basis)
# gets no fragment, and the pools keep the module's defaults, as for a guest.
function(_nros_image_kconfig_leaf_counts _out _cli _leaf _image _nros_dir)
    set(${_out} "" PARENT_SCOPE)
    set(_d "${_nros_dir}/pthread-pool-counts")
    file(MAKE_DIRECTORY "${_d}")
    file(REMOVE "${_d}/counts.cmake")
    nros_codegen_tool_reconfigure("${_cli}")
    execute_process(
        COMMAND "${_cli}" dev image west-leaf-sizing --leaf "${_leaf}" --build-dir "${_d}"
                --output-cmake "${_d}/counts.cmake"
                --nano-ros-path "${_NROS_IMAGE_KCONFIG_ROOT}" --image "${_image}"
        OUTPUT_VARIABLE _o ERROR_VARIABLE _e RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _rc EQUAL 0)
        nros_cli_failure(_why "${_rc}" "${_e}")
        message(FATAL_ERROR
            "nano-ros: `nros dev image west-leaf-sizing` failed for ${_leaf} [image.${_image}], "
            "which the zenoh pthread pool defaults are derived from, ${_why}")
    endif()
    set(_basis "")
    nros_cli_rows(_row "${_o}")
    foreach(_i IN LISTS _row_INDICES)
        set(_line "${_row_${_i}}")
        if(_line MATCHES "^input (.+)$")
            set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${CMAKE_MATCH_1}")
        elseif(_line MATCHES "^basis (.+)$")
            set(_basis "${CMAKE_MATCH_1}")
        endif()
    endforeach()
    if(NOT _basis STREQUAL "" AND EXISTS "${_d}/counts.cmake")
        set(${_out} "${_d}/counts.cmake" PARENT_SCOPE)
    endif()
endfunction()

# _nros_image_kconfig_stamp(<kconfig> <kconfig-from-system-toml> <bin>)
#
# Issue 1699, RFC-0120 D6 case 4 -- a `configdefault` in the module's Kconfig,
# or a default `Kconfig.from-system-toml` renders, must reach an EXISTING build
# dir, not only a fresh one.
#
# Zephyr regenerates `.config` from the conf fragments only when their checksum
# changes (`cmake/modules/kconfig.cmake`, `.cmake.dotconfig.checksum`).
# Otherwise it feeds the OLD `.config` back in as the input, and every value
# there counts as a user choice that a new Kconfig default never overrides
# (issue 1674: `NET_SOCKETS_POLL_MAX` raised to 8 in a fresh configure while
# every existing dir kept 3). Neither Kconfig file is one of those fragments.
#
# The checksum DOES cover every `*.conf` in the application build dir (Zephyr's
# "extra configuration files dropped in by anyone else" glob). So this writes
# one there whose only content is a COMMENT naming the digests. It assigns
# nothing; when a digest moves the file moves, the checksum moves, and `.config`
# is regenerated from the fragments -- in THIS configure, since the hook runs
# before Kconfig (from `zephyr/CMakeLists.txt`, after Kconfig, it cost one more
# configure through the fixed point). Write-if-changed. Menuconfig edits in
# that build dir are reset, as any conf-fragment edit resets them.
function(_nros_image_kconfig_stamp _kconfig _kgen _bin)
    set(_stamp "${_bin}/nros-module-kconfig.conf")
    file(SHA256 "${_kconfig}" _d1)
    set(_text "# nano-ros zephyr/Kconfig digest (issue 1699): ${_d1}\n")
    if(EXISTS "${_kgen}")
        file(SHA256 "${_kgen}" _d2)
        string(APPEND _text
            "# nano-ros Kconfig.from-system-toml digest (RFC-0120 D6): ${_d2}\n")
    endif()
    get_filename_component(_kpools "${_kgen}" DIRECTORY)
    if(EXISTS "${_kpools}/Kconfig.pthread-pools")
        file(SHA256 "${_kpools}/Kconfig.pthread-pools" _d3)
        string(APPEND _text "# nano-ros Kconfig.pthread-pools digest: ${_d3}\n")
    endif()
    # phase-581 W3 -- and the out-of-tree packages' knobs, sourced beside it.
    get_filename_component(_kdir "${_kgen}" DIRECTORY)
    if(EXISTS "${_kdir}/Kconfig.packages")
        file(SHA256 "${_kdir}/Kconfig.packages" _d4)
        string(APPEND _text
            "# nano-ros Kconfig.packages digest (RFC-0140 D5): ${_d4}\n")
    endif()
    set(_old "")
    if(EXISTS "${_stamp}")
        file(READ "${_stamp}" _old)
    endif()
    if(NOT _old STREQUAL _text)
        file(MAKE_DIRECTORY "${_bin}")
        file(WRITE "${_stamp}" "${_text}")
    endif()
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_kconfig}")
endfunction()

# _nros_image_kconfig_leaf_rows(<cli-stdout> <dir> <image> <west-board>)
#
# Issue 2200 -- read `nros dev image leaf-system`'s rows into the hook's
# `_kconfig`, `_envcfg`, `_image_conf`, `_board_snippets`, `_board_overlays` and
# `_keys` (caller scope),
# recording the image env rows in the cache as before. Split out of the hook
# so `packages/testing/nros-tests/tests/cmake_cli_rows.sh` reads a real
# board-plus-leaf answer through THIS code: the defect it pins (a board
# `prj.conf` plus an `os_config` fragment, `;`-joined, cut to the board's
# alone) produced a configure that succeeded and an image with no zenoh link.
function(_nros_image_kconfig_leaf_rows _out _dir _image _west_board)
    set(_kconfig "")
    set(_envcfg "")
    set(_keys "")
    set(_image_conf "")
    set(_board_conf "")
    set(_board_snippets "")
    set(_board_overlays "")
    set(_ros_edition "")
    set(_zephyr_module "")
    set(_rmw_member "")
    set(_rmw_members "")
    # Line by line, never through a cmake list: NROS_LEAF_CONF and
    # NROS_LEAF_SNIPPET are `;`-joined, and the list spelling cut each at its
    # first `;`, so a board `prj.conf` cost the leaf its `os_config`.
    nros_cli_rows(_row "${_out}" REQUIRE "^NROS_LEAF_[A-Z0-9_]+="
        CONTEXT "`nros dev image leaf-system` for ${_dir}/system.toml [image.${_image}]")
    foreach(_i IN LISTS _row_INDICES)
        set(_l "${_row_${_i}}")
        if(_l MATCHES "^NROS_LEAF_KCONFIG=(.*)$")
            set(_kconfig "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_IMAGE_ENV=(.*)$")
            set(_envcfg "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_CONF=(.*)$")
            set(_image_conf "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_BOARD_CONF=(.*)$")
            # #6107 -- the board package's own fragments, merged ahead of
            # the application's CONF_FILE (nros_board_conf_first.cmake).
            set(_board_conf "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_SNIPPET=(.*)$")
            set(_board_snippets "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_DTC_OVERLAY=(.*)$")
            set(_board_overlays "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_ROS_EDITION=(.*)$")
            set(_ros_edition "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_ZEPHYR_MODULE=(.*)$")
            # phase-581 W8 -- the image's RMW is its own Zephyr module.
            set(_zephyr_module "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_ZEPHYR_RMW_MEMBER=(.*)$")
            set(_rmw_member "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_ZEPHYR_RMW_MEMBERS=(.*)$")
            set(_rmw_members "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_BOARD_NOT_APPLIED=(.+)$")
            message(STATUS
                "nano-ros: image `${_image}` names a board package for "
                "${CMAKE_MATCH_1}; this build is for ${_west_board}, so its "
                "snippets and conf files are not applied")
        elseif(_l MATCHES "^NROS_LEAF_ROS_ARGS_INPUT=(.*)$")
            # Issue 2073 -- a parameter file whose text the image env bakes.
            set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_KCONFIG_INPUT=(.*)$")
            # Issue 2372 -- a file the Kconfig fragment is rendered from beside
            # `system.toml`: the image's RMW descriptor, whose
            # `[rmw.zephyr] module_backend` picks the RMW choice.
            set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^NROS_LEAF_IMAGE_ENV_ROW=([A-Za-z0-9_]+)=(.*)$")
            list(APPEND _keys "${CMAKE_MATCH_1}")
            set(NROS_IMAGE_ENV_ROW_${CMAKE_MATCH_1} "${CMAKE_MATCH_2}" CACHE INTERNAL
                "phase-481 W1: [image.${_image}] env row with no Kconfig symbol")
        endif()
    endforeach()
    set(NROS_IMAGE_ENV_ROWS "${_keys}" CACHE INTERNAL
        "phase-481 W1: [image.<id>] env rows with no Kconfig symbol")
    # Issue 2200 -- every element must be a whole path to a file. The CLI
    # checked each one exists; a fragment of a path here means the list was
    # mangled on the way, and a mangled list is a conf file silently missing
    # from the image.
    foreach(_row IN ITEMS NROS_LEAF_CONF NROS_LEAF_BOARD_CONF)
        if(_row STREQUAL "NROS_LEAF_CONF")
            set(_list "${_image_conf}")
        else()
            set(_list "${_board_conf}")
        endif()
        foreach(_c IN LISTS _list)
            if(NOT IS_ABSOLUTE "${_c}" OR NOT EXISTS "${_c}" OR IS_DIRECTORY "${_c}")
                message(FATAL_ERROR
                    "nano-ros: ${_dir}/system.toml [image.${_image}]: ${_row} names "
                    "`${_c}`, which is not an existing conf file (full value: ${_list}). "
                    "Correct the name, or create the file.")
            endif()
        endforeach()
    endforeach()
    set(_kconfig "${_kconfig}" PARENT_SCOPE)
    set(_envcfg "${_envcfg}" PARENT_SCOPE)
    set(_image_conf "${_image_conf}" PARENT_SCOPE)
    set(_board_conf "${_board_conf}" PARENT_SCOPE)
    set(_board_snippets "${_board_snippets}" PARENT_SCOPE)
    set(_board_overlays "${_board_overlays}" PARENT_SCOPE)
    set(_ros_edition "${_ros_edition}" PARENT_SCOPE)
    set(_zephyr_module "${_zephyr_module}" PARENT_SCOPE)
    set(_rmw_member "${_rmw_member}" PARENT_SCOPE)
    set(_rmw_members "${_rmw_members}" PARENT_SCOPE)
    set(_keys "${_keys}" PARENT_SCOPE)
endfunction()

# _nros_image_kconfig_add_module(<module root> <image>) -- phase-581 W8
# (RFC-0140 D6). The image's RMW is a backend that is its own Zephyr module
# (`[rmw.zephyr] module` in its nros-rmw.toml), so that module joins this
# build: no line in the leaf, no `-DZEPHYR_EXTRA_MODULES` from the caller.
#
# This hook runs INSIDE `zephyr_module.cmake`, after `zephyr_module.py` has
# listed the modules and before the loop that reads its output
# (`zephyr_modules_txt`) into `ZEPHYR_<NAME>_MODULE_DIR`/`_CMAKE_DIR`; Kconfig
# and the module subdirectories come later still. So adding the root to
# `ZEPHYR_EXTRA_MODULES` here would be read by nothing. Instead the hook runs
# Zephyr's own `zephyr_module.py` again, with the same arguments plus this root
# in `--extra-modules`, which rewrites `Kconfig.modules`, `zephyr_modules.txt`
# and `zephyr_settings.txt` exactly as a `-DZEPHYR_EXTRA_MODULES` would have,
# and re-reads the module list and any NEW setting value (a board, DTS, SoC or
# snippet root the module brings) for the caller. Measured on 3.7 and 4.4
# (phase-581 W8, docs/roadmap/data/phase-581-w8-measure.md): the module's
# CMake runs and its Kconfig is sourced. A module root that is already in the
# list (a west project, or the caller's own `-DZEPHYR_EXTRA_MODULES`) is left
# alone. A module that declares its own `module_ext_root` is refused: the
# loop that includes the ext roots' `modules/modules.cmake` is already running.
#
# A MACRO, so the values land in the hook function's scope; the hook forwards
# every name in `_nros_module_vars` to its caller (the application scope).
macro(_nros_image_kconfig_add_module _am_root _am_image)
    set(_nros_module_vars "")
    get_filename_component(_am_real "${_am_root}" REALPATH)
    set(_am_have FALSE)
    foreach(_am_m IN LISTS zephyr_modules_txt)
        if(_am_m MATCHES "^\".*\":\"(.*)\":\".*\"$")
            get_filename_component(_am_p "${CMAKE_MATCH_1}" REALPATH)
            if(_am_p STREQUAL _am_real)
                set(_am_have TRUE)
            endif()
        endif()
    endforeach()
    if(_am_have)
        message(STATUS "nano-ros: image `${_am_image}`'s RMW module ${_am_root} is already "
            "in this build's module list")
    elseif(NOT DEFINED kconfig_modules_file OR NOT DEFINED cmake_modules_file)
        message(FATAL_ERROR
            "nano-ros: image `${_am_image}`'s RMW is its own Zephyr module (${_am_root}), "
            "but this hook is not running inside Zephyr's module discovery, so it cannot "
            "add it. Pass -DZEPHYR_EXTRA_MODULES=${_am_root}")
    else()
        execute_process(
            COMMAND ${PYTHON_EXECUTABLE} ${ZEPHYR_BASE}/scripts/zephyr_module.py
                    --zephyr-base=${ZEPHYR_BASE}
                    ${ZEPHYR_MODULES_ARG}
                    --extra-modules ${EXTRA_ZEPHYR_MODULES} ${_am_root}
                    --kconfig-out ${kconfig_modules_file}
                    --cmake-out ${cmake_modules_file}
                    --sysbuild-kconfig-out ${kconfig_sysbuild_file}
                    --sysbuild-cmake-out ${cmake_sysbuild_file}
                    --settings-out ${zephyr_settings_file}
            WORKING_DIRECTORY ${ZEPHYR_BASE}
            ERROR_VARIABLE _am_err RESULT_VARIABLE _am_rc)
        if(NOT _am_rc EQUAL 0)
            nros_cli_failure(_am_why "${_am_rc}" "${_am_err}")
            message(FATAL_ERROR
                "nano-ros: image `${_am_image}`: Zephyr could not take ${_am_root} as a "
                "module (the RMW package's `[rmw.zephyr] module`), ${_am_why}")
        endif()
        file(STRINGS ${cmake_modules_file} zephyr_modules_txt ENCODING UTF-8)
        set(ZEPHYR_MODULE_NAMES "")
        foreach(_am_m IN LISTS zephyr_modules_txt)
            string(REGEX REPLACE "\"(.*)\":\".*\":\".*\"" "\\1" _am_name "${_am_m}")
            list(APPEND ZEPHYR_MODULE_NAMES ${_am_name})
        endforeach()
        list(APPEND _nros_module_vars zephyr_modules_txt ZEPHYR_MODULE_NAMES)
        if(EXISTS ${zephyr_settings_file})
            file(STRINGS ${zephyr_settings_file} _am_settings ENCODING UTF-8 REGEX "^[^#]")
            foreach(_am_s IN LISTS _am_settings)
                string(REGEX REPLACE "\"(.*)\":\".*\"" "\\1" _am_key "${_am_s}")
                string(REGEX REPLACE "\".*\":\"(.*)\"" "\\1" _am_value "${_am_s}")
                if(NOT "${_am_value}" IN_LIST ${_am_key})
                    if(_am_key STREQUAL "MODULE_EXT_ROOT")
                        message(FATAL_ERROR
                            "nano-ros: image `${_am_image}`: the RMW module ${_am_root} "
                            "declares a `module_ext_root` (${_am_value}), which a module "
                            "added by the nano-ros hook cannot have: Zephyr is already "
                            "including the ext roots. Pass it with "
                            "-DZEPHYR_EXTRA_MODULES=${_am_root} instead")
                    endif()
                    list(APPEND ${_am_key} "${_am_value}")
                    list(APPEND _nros_module_vars ${_am_key})
                endif()
            endforeach()
        endif()
        list(REMOVE_DUPLICATES _nros_module_vars)
        # History: phase-581 W8.
        message(STATUS "nano-ros: image `${_am_image}`'s RMW is its own Zephyr module -> "
            "${_am_root} added to this build's modules")
    endif()
endmacro()

# _nros_image_kconfig_refuse_rmw_member(<member> <members> <files> <system.toml> <image>)
# -- phase-581 W8 (RFC-0140 D6). The image's `rmw` selects <member> of
# `choice NROS_RMW_BACKEND` through the rendered fragment, which merges last; a
# conf file (or a `-DCONFIG_*`) assigning ANOTHER member is overridden with no
# word, because Kconfig takes the last assignment of a choice silently (W0's
# M5, measured on 3.7 and 4.4). Refused instead, naming the file, the line and
# where the RMW is chosen. <members> are the `NROS_RMW_*` choice members the
# CLI's provider scan knows (`;`-list); any other `CONFIG_NROS_RMW_*` symbol is
# not a member and is not read here.
function(_nros_image_kconfig_refuse_rmw_member member members files sys image)
    set(_found "")
    list(REMOVE_DUPLICATES files)
    foreach(_f IN LISTS files)
        if(NOT EXISTS "${_f}" OR IS_DIRECTORY "${_f}")
            continue()
        endif()
        file(STRINGS "${_f}" _lines REGEX "^[ \t]*CONFIG_NROS_RMW_[A-Z0-9_]+[ \t]*=[ \t]*y")
        foreach(_l IN LISTS _lines)
            if(_l MATCHES "^[ \t]*CONFIG_(NROS_RMW_[A-Z0-9_]+)[ \t]*=")
                set(_sym "${CMAKE_MATCH_1}")
                if("${_sym}" IN_LIST members AND NOT _sym STREQUAL member)
                    string(APPEND _found "\n  ${_f}: `${_l}`")
                endif()
            endif()
        endforeach()
    endforeach()
    foreach(_sym IN LISTS members)
        if(_sym STREQUAL member)
            continue()
        endif()
        foreach(_c CONFIG_${_sym} CLI_CONFIG_${_sym})
            if(DEFINED CACHE{${_c}} AND "$CACHE{${_c}}" MATCHES "^[yY]")
                string(APPEND _found "\n  -D${_c}=$CACHE{${_c}} on the command line")
            endif()
        endforeach()
    endforeach()
    if(NOT _found STREQUAL "")
        # History: phase-581 W8.
        message(FATAL_ERROR
            "nano-ros: image `${image}` selects ${member} (its `rmw` in ${sys}), and a "
            "conf assigns another member of the RMW choice:${_found}\n"
            "Kconfig would keep whichever came last with no warning. The image's `rmw` "
            "chooses the backend: delete the line, or change `rmw` in system.toml.")
    endif()
endfunction()

# phase-484 W5b -- refuse a registry knob assigned in any of `files` (a project
# with a system.toml). The symbol has no prompt, so Kconfig would refuse the
# line anyway, but its message names the module's Kconfig, not where the value
# belongs.
# Issue 2157 -- add the BOARD's snippets to SNIPPET: `board` (what
# `nros dev image leaf-system` printed for a rendered image) plus
# `-DNROS_BOARD_SNIPPETS`, which `nros build` passes for every west image so a
# hand-written entry (a guest here) gets them too. e.g. `nros-nsos`, native_sim's
# host-socket network.
#
# `snippets.cmake` runs after this hook, so a name added here is applied exactly
# as `-S <name>` is, with or without CONF_FILE -- which a board conf file is not
# (it is discovered only when CONF_FILE is unset). Merged with every snippet the
# caller gave, never replacing one. The value goes to the cache AND the
# application's scope, so `zephyr_check_cache(SNIPPET)` reads the same list
# whichever it consults, and a re-configure computes the same list again. The
# names added last time are dropped first, so a board that stops naming one
# stops getting it, with no pristine build: Zephyr's own `CACHED_SNIPPET` is
# moved for the names the hook owns (issue 2179). A MACRO, so `PARENT_SCOPE` is the hook's caller: the
# application's directory scope.
macro(_nros_image_kconfig_merge_snippets _ms_board _ms_image)
    set(_ms_want ${_ms_board})
    if(DEFINED CACHE{NROS_BOARD_SNIPPETS})
        list(APPEND _ms_want $CACHE{NROS_BOARD_SNIPPETS})
    endif()
    set(_ms_caller "")
    foreach(_ms_src IN ITEMS LOCAL CACHE ENV)
        set(_ms_v "")
        set(_ms_have FALSE)
        if(_ms_src STREQUAL "LOCAL" AND DEFINED SNIPPET)
            set(_ms_v "${SNIPPET}")
            set(_ms_have TRUE)
        elseif(_ms_src STREQUAL "CACHE" AND DEFINED CACHE{SNIPPET})
            set(_ms_v "$CACHE{SNIPPET}")
            set(_ms_have TRUE)
        elseif(_ms_src STREQUAL "ENV" AND DEFINED ENV{SNIPPET})
            set(_ms_v "$ENV{SNIPPET}")
            set(_ms_have TRUE)
        endif()
        if(_ms_have)
            string(REPLACE " " ";" _ms_v "${_ms_v}")
            foreach(_ms_s IN LISTS _ms_v)
                if(NOT _ms_s STREQUAL "" AND NOT _ms_s IN_LIST NROS_IMAGE_SNIPPETS
                   AND NOT _ms_s IN_LIST _ms_caller)
                    list(APPEND _ms_caller "${_ms_s}")
                endif()
            endforeach()
        endif()
    endforeach()
    set(_ms_added "")
    foreach(_ms_s IN LISTS _ms_want)
        if(NOT _ms_s IN_LIST _ms_caller AND NOT _ms_s IN_LIST _ms_added)
            list(APPEND _ms_added "${_ms_s}")
        endif()
    endforeach()
    set(_ms_prev "${NROS_IMAGE_SNIPPETS}")
    set(NROS_IMAGE_SNIPPETS "${_ms_added}" CACHE INTERNAL
        "issue 2157: the board snippets the module hook added to SNIPPET")
    if(NOT _ms_added STREQUAL "" OR NOT _ms_prev STREQUAL "")
        set(_ms_all ${_ms_caller} ${_ms_added})
        if(_ms_all STREQUAL "")
            unset(SNIPPET CACHE)
            unset(SNIPPET PARENT_SCOPE)
        else()
            set(SNIPPET "${_ms_all}" CACHE STRING "Selected snippet" FORCE)
            set(SNIPPET "${_ms_all}" PARENT_SCOPE)
        endif()
        # Issue 2179 -- `snippets.cmake`'s `zephyr_check_cache(SNIPPET)` takes
        # `CACHED_SNIPPET` (the previous configure's list) over SNIPPET, so a
        # name this hook added once stayed in the build dir after the board
        # stopped naming it -- the configure that dropped it re-read it from
        # there, and a dir that once failed on a snippet kept failing until a
        # pristine build. The names the hook owns move in that list too: last
        # time's dropped, this time's added; the caller's own stay as Zephyr
        # cached them.
        if(DEFINED CACHE{CACHED_SNIPPET})
            set(_ms_cached "")
            foreach(_ms_s IN LISTS CACHED_SNIPPET)
                if(NOT _ms_s IN_LIST _ms_prev AND NOT _ms_s IN_LIST _ms_cached)
                    list(APPEND _ms_cached "${_ms_s}")
                endif()
            endforeach()
            foreach(_ms_s IN LISTS _ms_added)
                if(NOT _ms_s IN_LIST _ms_cached)
                    list(APPEND _ms_cached "${_ms_s}")
                endif()
            endforeach()
            if(_ms_cached STREQUAL "")
                unset(CACHED_SNIPPET CACHE)
            else()
                set(CACHED_SNIPPET "${_ms_cached}" CACHE STRING "Selected snippet" FORCE)
            endif()
        endif()
    endif()
    if(NOT _ms_added STREQUAL "")
        if("${_ms_image}" STREQUAL "")
            message(STATUS "nano-ros: board snippet(s) ${_ms_added} "
                "(the board's `[board.zephyr] snippets`)")
        else()
            message(STATUS "nano-ros: image `${_ms_image}` -> board snippet(s) ${_ms_added} "
                "(the board's `[board.zephyr] snippets`)")
        endif()
    endif()
endmacro()

function(_nros_image_kconfig_refuse_conf_knobs files system image)
    # Issue 2786 -- the capability symbols the node-interface selection owns.
    # The build sets each one from the image's effective feature list
    # (`node_interfaces` folded into `features`): `nros build` as a
    # command-line Kconfig value, a leaf through its rendered fragment, both
    # merged after every conf file, so a fragment assigning one was dropped
    # without a word. Refused instead,
    # naming the key that owns it. Mirrors
    # `nros_orchestration_ir::node_interfaces::STOCK`, which
    # tests/zephyr-conf-capability-refusal-tests.sh reads back.
    set(_node_interface_syms
        NROS_CAPABILITY_PARAM_SERVICES NROS_CAPABILITY_ROSOUT NROS_CAPABILITY_SIM_TIME)
    set(_syms "")
    foreach(_id IN LISTS NROS_KNOB_KCONFIG_IDS)
        list(APPEND _syms "${NROS_KNOB_KCONFIG_SYMBOL_${_id}}")
        set(_id_of_${NROS_KNOB_KCONFIG_SYMBOL_${_id}} "${_id}")
    endforeach()
    set(_found "")
    list(REMOVE_DUPLICATES files)
    foreach(_f IN LISTS files)
        if(NOT EXISTS "${_f}" OR IS_DIRECTORY "${_f}")
            continue()
        endif()
        # Issue #6101 -- `# CONFIG_X is not set` is Kconfig's own spelling of
        # `CONFIG_X=n`, so it is an assignment too, refused the same way.
        file(STRINGS "${_f}" _lines REGEX
            "^[ \t]*(CONFIG_[A-Za-z0-9_]+[ \t]*=|#[ \t]*CONFIG_[A-Za-z0-9_]+[ \t]+is[ \t]+not[ \t]+set[ \t]*$)")
        foreach(_l IN LISTS _lines)
            set(_sym "")
            if(_l MATCHES "^[ \t]*CONFIG_([A-Za-z0-9_]+)[ \t]*=[ \t]*(.*)$")
                set(_sym "${CMAKE_MATCH_1}")
                set(_val "${CMAKE_MATCH_2}")
                set(_as "CONFIG_${_sym}=${_val}")
            elseif(_l MATCHES "^[ \t]*#[ \t]*CONFIG_([A-Za-z0-9_]+)[ \t]+is[ \t]+not[ \t]+set[ \t]*$")
                set(_sym "${CMAKE_MATCH_1}")
                set(_val "n")
                set(_as "# CONFIG_${_sym} is not set")
            endif()
            if(NOT _sym STREQUAL "")
                # Issue 2786 first: a node-interface capability is also a
                # registry row (phase-581 W9), and `node_interfaces` is what owns it.
                if(_sym IN_LIST _node_interface_syms)
                    string(REGEX REPLACE "^NROS_CAPABILITY_" "" _axis "${_sym}")
                    string(TOLOWER "${_axis}" _axis)
                    string(APPEND _found
                        "\n  ${_f}: ${_as}  ->  `node_interfaces` in "
                        "system.toml owns it ([image.${image}] node_interfaces = "
                        "\"stock\" | \"none\"; the stock set is param_services, rosout "
                        "and sim_time), with the `${_axis}` entry of `features`; the build "
                        "sets this symbol from them, merged after every conf file")
                elseif(_sym MATCHES "^NROS_CAN_UDP(_PEER|_PORT|_LOCAL_PORT)?$")
                    # RFC-0132, phase-478 I53 amendment (A5): renderings of
                    # the image's one `[image.<id>.can]` row.
                    string(APPEND _found
                        "\n  ${_f}: ${_as}  ->  `[image.${image}.can] driver = \"udp\"` "
                        "with `peer`, `port` and `local_port` in system.toml, the one "
                        "home of the CAN frame driver's udp target")
                elseif(_sym IN_LIST _syms)
                    set(_id "${_id_of_${_sym}}")
                    _nros_image_knob_spelling(_spell "${image}" "${_id}" "${_val}")
                    string(APPEND _found
                        "\n  ${_f}: ${_as}  ->  ${_spell} in system.toml, "
                        "or -DNROS_OVERRIDE_${_id}=${_val} for one build")
                endif()
            endif()
        endforeach()
    endforeach()
    if(NOT _found STREQUAL "")
        # History: RFC-0103 D2a, phase-484 W5b.
        message(FATAL_ERROR
            "nano-ros: ${system} is this image's one source of its nano-ros knobs; "
            "a conf file cannot set those Kconfig symbols (a registry knob has no "
            "prompt; a node-interface capability is set from system.toml after "
            "every conf file):${_found}\nSet them in system.toml instead.")
    endif()
endfunction()

# phase-481 W5 -- refuse an `nros-<rmw>` snippet that names a different RMW
# than the image. `rmw` is the rendered symbol's suffix (`ZENOH`, `XRCE`,
# `CYCLONEDDS`); `snippets` is every snippet the build was given. A snippet
# that AGREES is redundant and allowed; an app with no system.toml never gets
# here, so the snippets still choose the RMW for it.
function(_nros_image_kconfig_check_snippets rmw snippets system image)
    foreach(_s IN LISTS snippets)
        # Issue 2157 -- only an RMW's snippet chooses the RMW. `nros-nsos` (a
        # board's network) is an `nros-` snippet too, and was refused as "selects
        # NSOS" when this matched every one.
        if(_s MATCHES "^nros-(zenoh|xrce|cyclonedds)$")
            string(TOUPPER "${CMAKE_MATCH_1}" _snip_rmw)
            if(NOT _snip_rmw STREQUAL rmw)
                string(TOLOWER "${rmw}" _img_rmw)
                # History: phase-481 W5.
                message(FATAL_ERROR
                    "nano-ros: `-S ${_s}` selects ${_snip_rmw}, but ${system} "
                    "[image.${image}] has rmw = \"${_img_rmw}\", and the image wins "
                    "(it merges after the snippet). Drop the snippet, or build the image "
                    "for that RMW (`-DNROS_IMAGE=<id>`).")
            endif()
        endif()
    endforeach()
endfunction()

# A rendered row whose symbol the cmake/west command line also sets
# (`-DCONFIG_<SYM>=…`) is DEAD: Zephyr merges the command-line values after
# every conf file, this rendering included, so the row can never be what the
# image bakes. Left in, it is an image stating one thing and running another,
# which issue 1550's domain check refuses by name -- measured: the tier-2 west
# fixtures re-domain every Cyclone image (`-DCONFIG_NROS_DOMAIN_ID=33`) while
# the bringup's `system.toml` says `domain_id = 0`, and once issue 1721 rendered
# that row `build-ws-cpp-entry-cyclonedds` stopped configuring. So the row is
# commented out with the reason, and the command line stays the one statement.
#
# Zephyr's own spelling of "set on the command line" (`kconfig.cmake`): the
# cache entry `CONFIG_<SYM>` on the configure that passes it, `CLI_CONFIG_<SYM>`
# on every re-configure after.
function(_nros_image_kconfig_drop_cli_overridden frag)
    file(STRINGS "${frag}" _lines)
    set(_out "")
    set(_dropped "")
    foreach(_l IN LISTS _lines)
        if(_l MATCHES "^(CONFIG_[A-Za-z0-9_]+)=")
            set(_sym "${CMAKE_MATCH_1}")
            if(DEFINED CACHE{${_sym}} OR DEFINED CACHE{CLI_${_sym}})
                string(APPEND _out
                    "# ${_l}\n"
                    "#   ^ not rendered: -D${_sym} on the command line states it, "
                    "and a command-line value merges after every conf file\n")
                list(APPEND _dropped "${_sym}")
                continue()
            endif()
        endif()
        string(APPEND _out "${_l}\n")
    endforeach()
    if(_dropped)
        file(WRITE "${frag}" "${_out}")
        string(REPLACE ";" ", " _dropped "${_dropped}")
        message(STATUS
            "nano-ros: ${frag}: ${_dropped} left to the command line's -D "
            "(a rendered row there would be overridden, i.e. dead)")
    endif()
endfunction()

# The conf files the caller already names, as absolute paths: every
# `CONF_FILE` entry (cache, else local -- the scopes Zephyr's own
# `zephyr_get(CONF_FILE SYSBUILD LOCAL)` reads next), a relative one resolved
# against the application config dir as Zephyr resolves it.
function(_nros_image_kconfig_named_confs _out)
    if(DEFINED CACHE{CONF_FILE})
        set(_cf "$CACHE{CONF_FILE}")
    elseif(DEFINED CONF_FILE)
        set(_cf "${CONF_FILE}")
    else()
        set(_cf "")
    endif()
    if(DEFINED APPLICATION_CONFIG_DIR AND NOT APPLICATION_CONFIG_DIR STREQUAL "")
        set(_base "${APPLICATION_CONFIG_DIR}")
    else()
        set(_base "${APPLICATION_SOURCE_DIR}")
    endif()
    string(REPLACE " " ";" _cf "${_cf}")
    set(_abs "")
    foreach(_f IN LISTS _cf)
        if(NOT _f STREQUAL "")
            get_filename_component(_a "${_f}" ABSOLUTE BASE_DIR "${_base}")
            list(APPEND _abs "${_a}")
        endif()
    endforeach()
    set(${_out} "${_abs}" PARENT_SCOPE)
endfunction()

# phase-524 W3 -- the BOARD package's devicetree overlay (what
# `nros dev image leaf-system` printed as `NROS_LEAF_DTC_OVERLAY`). #6121: it
# goes AHEAD of the application's discovered overlays, as
# NROS_BOARD_DTC_OVERLAY_FILE (the hook exports it; the module's `pre_dt_board`
# step prepends it to DTC_OVERLAY_FILE, nros_board_conf_first.cmake), so the
# application overrides its board. It used to head EXTRA_DTC_OVERLAY_FILE,
# which dts.cmake applies AFTER the application's overlays, so the board won.
# This drops what an earlier configure added to the cache value
# (`NROS_IMAGE_DTC_OVERLAYS`), so an existing build dir stops applying the
# board overlay twice, with no pristine build -- the rule the snippet merge
# follows (issue 2179).
function(_nros_image_kconfig_merge_overlays _mo_board _mo_image)
    set(_mo_prev "")
    if(DEFINED CACHE{NROS_IMAGE_DTC_OVERLAYS})
        set(_mo_prev "$CACHE{NROS_IMAGE_DTC_OVERLAYS}")
    endif()
    set(NROS_IMAGE_DTC_OVERLAYS "" CACHE INTERNAL
        "phase-524 W3: the board overlays the module hook added to EXTRA_DTC_OVERLAY_FILE (none since #6121)")
    if(NOT _mo_prev STREQUAL "")
        set(_mo_user "")
        if(DEFINED CACHE{EXTRA_DTC_OVERLAY_FILE})
            foreach(_mo_f IN LISTS CACHE{EXTRA_DTC_OVERLAY_FILE})
                if(NOT _mo_f IN_LIST _mo_prev)
                    list(APPEND _mo_user "${_mo_f}")
                endif()
            endforeach()
        endif()
        if(_mo_user STREQUAL "")
            unset(EXTRA_DTC_OVERLAY_FILE CACHE)
        else()
            set(EXTRA_DTC_OVERLAY_FILE "${_mo_user}" CACHE STRING
                "Extra devicetree overlays" FORCE)
        endif()
    endif()
    if(NOT _mo_board STREQUAL "")
        message(STATUS
            "nano-ros: image `${_mo_image}` board overlay -> ${_mo_board} "
            "(ahead of the application's overlays)")
    endif()
endfunction()

# Write the cache value of EXTRA_CONF_FILE, or remove it when nothing is left.
function(_nros_image_kconfig_set_cache _value)
    if(_value STREQUAL "")
        unset(EXTRA_CONF_FILE CACHE)
    else()
        set(EXTRA_CONF_FILE "${_value}" CACHE STRING
            "Extra Kconfig fragments; nano-ros appends the image's rendering last (RFC-0098 D11)"
            FORCE)
    endif()
endfunction()
