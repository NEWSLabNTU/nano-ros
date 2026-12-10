# nros_board_conf_first.cmake -- #6107: a board package's Kconfig
# fragments merge FIRST, so the application's own conf files override them.
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Zephyr merges Kconfig fragments last-wins, in this order (kconfig.cmake,
# 3.7 and 4.4 alike):
#
#   board defconfig, board extensions, CONF_FILE, shields, EXTRA_CONF_FILE
#
# CONF_FILE is what the application states: its `prj.conf` and its discovered
# `boards/<board>.conf` / `socs/*`. A board package's `prj.conf` and
# `boards/<flat>.conf` used to arrive as EXTRA_CONF_FILE, so they merged AFTER
# the application and won: an application stating `MAIN_STACK_SIZE=16384` got
# the board's 131072. The board is a default the application refines, so its
# files belong AHEAD of CONF_FILE -- and no variable a caller can set puts a
# file there.
#
# The seam: `zephyr_default.cmake` includes `${pre_dt_board}` (the board's
# `pre_dt_board.cmake`, OPTIONAL) AFTER configuration_files.cmake has
# discovered CONF_FILE and BEFORE kconfig.cmake reads it, and it expands the
# variable only when it reaches that entry. The module's `module_ext_root`
# hook runs earlier, in the same scope, so `nros_board_conf_first_install()`
# points `pre_dt_board` at `nros_board_conf_first_apply.cmake`, which prepends
# the board package's files to the CONF_FILE that kconfig.cmake reads and then
# includes the board's own `pre_dt_board.cmake` exactly as Zephyr would have.
#
# Only the NORMAL variable is changed. The cached CONF_FILE stays what
# discovery wrote, so issue 2374's marker (`nros_discovered_config.cmake`,
# which compares the cache) still sees a discovered value and keeps discovery
# live on the next configure.
#
# Where the files come from: `NROS_BOARD_CONF_FILE`, a list of absolute paths,
# set by every road that applies a board package --
#   * `nros build` passes `-DNROS_BOARD_CONF_FILE=...` (empty when none);
#   * `nano_ros_use_board()` sets it in the application's scope;
#   * the module hook sets it for a standalone leaf (`NROS_LEAF_BOARD_CONF`).
#
# The board package's devicetree overlay goes the same way (#6121):
# `NROS_BOARD_DTC_OVERLAY_FILE`, prepended to the DTC_OVERLAY_FILE that
# configuration_files.cmake discovered (the application's `boards/<board>.overlay`
# or `app.overlay`), which dts.cmake applies before EXTRA_DTC_OVERLAY_FILE. The
# step runs before dts.cmake as well as kconfig.cmake. Same three roads, same
# variable shape.
#
# Fail closed: a board conf or overlay list that never reached Zephyr is a
# configure error (`nros_board_conf_first_check()`, from the module's
# CMakeLists.txt, after Kconfig), never an image silently built without its
# board.
include_guard(GLOBAL)

set(_NROS_BOARD_CONF_FIRST_DIR "${CMAKE_CURRENT_LIST_DIR}" CACHE INTERNAL
    "#6107: where nros_board_conf_first_apply.cmake lives")

# Called from `zephyr/modules/modules.cmake` at the application's directory
# scope (a macro, so `pre_dt_board` is set there).
macro(nros_board_conf_first_install)
    if(NOT DEFINED pre_dt_board)
        # A Zephyr line without the hook: say so if a board conf needs it.
        if(NOT "${NROS_BOARD_CONF_FILE}${NROS_BOARD_DTC_OVERLAY_FILE}" STREQUAL "")
            message(FATAL_ERROR
                "nano-ros: this Zephyr has no `pre_dt_board` step, so the board "
                "package's files (${NROS_BOARD_CONF_FILE} ${NROS_BOARD_DTC_OVERLAY_FILE}) "
                "cannot be merged ahead of the application's. Pass them as the first "
                "entries of -DCONF_FILE / -DDTC_OVERLAY_FILE instead.")
        endif()
    elseif(NOT "${pre_dt_board}" MATCHES "nros_board_conf_first_apply\\.cmake")
        set(NROS_ZEPHYR_PRE_DT_BOARD "${pre_dt_board}")
        set(pre_dt_board "${_NROS_BOARD_CONF_FIRST_DIR}/nros_board_conf_first_apply.cmake")
    endif()
endmacro()

# _nros_board_conf_first_merge(<out> <board confs> <conf file>) -- the
# CONF_FILE kconfig.cmake should read: the board's files, then the
# application's, with a board file the application already names left where
# the application put it. Split out so the test can call it directly.
function(_nros_board_conf_first_merge _out _board _conf)
    string(REPLACE " " ";" _conf "${_conf}")
    set(_head "")
    foreach(_f IN LISTS _board)
        if(NOT _f IN_LIST _conf AND NOT _f IN_LIST _head)
            list(APPEND _head "${_f}")
        endif()
    endforeach()
    set(${_out} ${_head} ${_conf} PARENT_SCOPE)
endfunction()

# Zephyr watches CONF_FILE (and DTC_OVERLAY_FILE) once configuration_files.cmake
# has set it (`zephyr_boilerplate_watch`) and prints "This is too late to make
# changes! The change was ignored." on any later set. That is true for a set
# from the application's CMakeLists after find_package(Zephyr), and FALSE for
# this step's: kconfig.cmake (and dts.cmake) have not read the variable yet,
# so the change is used. A warning that says the board's files were ignored
# while they were not is worse than none, so the step quiets the watch for its
# own set only (`NROS_BOARD_CONF_FIRST_SETTING`) and hands every other set to
# Zephyr's callback unchanged.
function(_nros_board_conf_first_wrap_watch)
    get_property(_done GLOBAL PROPERTY NROS_BOARD_CONF_FIRST_WATCH_WRAPPED)
    if(_done OR NOT COMMAND zephyr_variable_set_too_late)
        return()
    endif()
    set_property(GLOBAL PROPERTY NROS_BOARD_CONF_FIRST_WATCH_WRAPPED TRUE)
    # Redefining a command keeps the previous one as `_<name>`.
    function(zephyr_variable_set_too_late variable access value current_list_file)
        if(NROS_BOARD_CONF_FIRST_SETTING)
            return()
        endif()
        _zephyr_variable_set_too_late("${variable}" "${access}" "${value}"
            "${current_list_file}")
    endfunction()
endfunction()

# Called from the module's CMakeLists.txt, after Kconfig.
function(nros_board_conf_first_check)
    if(NOT "${NROS_BOARD_CONF_FILE}" STREQUAL "")
        get_property(_applied GLOBAL PROPERTY NROS_BOARD_CONF_FIRST_APPLIED)
        if(NOT _applied STREQUAL "${NROS_BOARD_CONF_FILE}")
            message(FATAL_ERROR
                "nano-ros: the board package's conf files (${NROS_BOARD_CONF_FILE}) "
                "were not merged ahead of the application's CONF_FILE (merged: "
                "`${_applied}`). Something replaced Zephyr's `pre_dt_board` step "
                "after the nano-ros module set it.")
        endif()
    endif()
    if(NOT "${NROS_BOARD_DTC_OVERLAY_FILE}" STREQUAL "")
        get_property(_applied GLOBAL PROPERTY NROS_BOARD_DTC_OVERLAY_FIRST_APPLIED)
        if(NOT _applied STREQUAL "${NROS_BOARD_DTC_OVERLAY_FILE}")
            message(FATAL_ERROR
                "nano-ros: the board package's devicetree overlay "
                "(${NROS_BOARD_DTC_OVERLAY_FILE}) was not applied ahead of the "
                "application's DTC_OVERLAY_FILE (applied: `${_applied}`). Something "
                "replaced Zephyr's `pre_dt_board` step after the nano-ros module set it.")
        endif()
    endif()
endfunction()
