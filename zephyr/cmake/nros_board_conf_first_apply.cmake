# nros_board_conf_first_apply.cmake -- #6107, #6121: included by Zephyr in
# place of the board's `pre_dt_board.cmake` (see nros_board_conf_first.cmake),
# after configuration_files.cmake and before dts.cmake and kconfig.cmake.
# SPDX-License-Identifier: MIT OR Apache-2.0
include("${CMAKE_CURRENT_LIST_DIR}/nros_board_conf_first.cmake")

if(NOT "${NROS_BOARD_CONF_FILE}" STREQUAL "")
    foreach(_nros_bcf IN LISTS NROS_BOARD_CONF_FILE)
        if(NOT IS_ABSOLUTE "${_nros_bcf}" OR NOT EXISTS "${_nros_bcf}"
           OR IS_DIRECTORY "${_nros_bcf}")
            message(FATAL_ERROR
                "nano-ros: NROS_BOARD_CONF_FILE names `${_nros_bcf}`, which is not "
                "an existing conf file (full value: ${NROS_BOARD_CONF_FILE}).")
        endif()
    endforeach()
    _nros_board_conf_first_wrap_watch()
    set(NROS_BOARD_CONF_FIRST_SETTING TRUE)
    _nros_board_conf_first_merge(CONF_FILE "${NROS_BOARD_CONF_FILE}" "${CONF_FILE}")
    unset(NROS_BOARD_CONF_FIRST_SETTING)
    message(STATUS "nano-ros: board package conf ${NROS_BOARD_CONF_FILE} merges "
        "first, ahead of the application's conf files")
endif()
set_property(GLOBAL PROPERTY NROS_BOARD_CONF_FIRST_APPLIED "${NROS_BOARD_CONF_FILE}")

# #6121 -- the board package's devicetree overlay, the same way: ahead of the
# application's discovered DTC_OVERLAY_FILE (its `boards/<board>.overlay` or
# `app.overlay`), which dts.cmake applies before EXTRA_DTC_OVERLAY_FILE. As an
# extra it was applied after the application's and won.
if(NOT "${NROS_BOARD_DTC_OVERLAY_FILE}" STREQUAL "")
    foreach(_nros_bdo IN LISTS NROS_BOARD_DTC_OVERLAY_FILE)
        if(NOT IS_ABSOLUTE "${_nros_bdo}" OR NOT EXISTS "${_nros_bdo}"
           OR IS_DIRECTORY "${_nros_bdo}")
            message(FATAL_ERROR
                "nano-ros: NROS_BOARD_DTC_OVERLAY_FILE names `${_nros_bdo}`, which is "
                "not an existing overlay (full value: ${NROS_BOARD_DTC_OVERLAY_FILE}).")
        endif()
    endforeach()
    _nros_board_conf_first_wrap_watch()
    set(NROS_BOARD_CONF_FIRST_SETTING TRUE)
    _nros_board_conf_first_merge(DTC_OVERLAY_FILE "${NROS_BOARD_DTC_OVERLAY_FILE}"
        "${DTC_OVERLAY_FILE}")
    unset(NROS_BOARD_CONF_FIRST_SETTING)
    message(STATUS "nano-ros: board package overlay ${NROS_BOARD_DTC_OVERLAY_FILE} applies "
        "first, ahead of the application's overlays")
endif()
set_property(GLOBAL PROPERTY NROS_BOARD_DTC_OVERLAY_FIRST_APPLIED
    "${NROS_BOARD_DTC_OVERLAY_FILE}")

# The step this file stands in for: the board's own `pre_dt_board.cmake`.
if(DEFINED NROS_ZEPHYR_PRE_DT_BOARD AND NOT "${NROS_ZEPHYR_PRE_DT_BOARD}" STREQUAL "")
    string(CONFIGURE "${NROS_ZEPHYR_PRE_DT_BOARD}" _nros_pdb)
    string(CONFIGURE "${_nros_pdb}" _nros_pdb)
    include(${_nros_pdb})
endif()
