# Find module for magic_enum -- GitHub #7467, for ported C++ packages.
#
# Upstream magic_enum 0.9.5, the version ROS Humble ships, unchanged and never
# copied into nano-ros: the store tree of `[source.magic-enum]`
# (`nros setup --source magic-enum`), located through `nros_locate_source`.
# Module mode is searched before config mode, so a host with
# ros-humble-magic-enum installed still gets the pinned copy.
#
# Defines what Humble's `magic_enumConfig.cmake` defines, the
# `magic_enum::magic_enum` INTERFACE target, with both include spellings:
# `<magic_enum.hpp>` (ROS installs the headers flat) and
# `<magic_enum/magic_enum.hpp>` (upstream's own layout).
#
# magic_enum needs a full C++ standard library (<array>, <functional>,
# <string_view>, <optional>). Measured: it builds with host g++/clang++ and
# with arm-none-eabi against newlib's libstdc++, and not under -ffreestanding,
# Zephyr's minimal libcpp or the rv-virt ThreadX board's shim. There this
# module REFUSES at configure time, naming the target and the remedy. Elsewhere
# the compiler is ASKED, as FindEigen3.cmake does.

include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosLocate.cmake")

if(NOT TARGET magic_enum::magic_enum)
    nros_locate_source(_nme_dir magic-enum)
    set(_nme_why "")
    if(NOT _nme_dir OR NOT EXISTS "${_nme_dir}/include/magic_enum/magic_enum.hpp")
        set(_nme_why "its source is not provisioned. Run: nros setup --source magic-enum")
    elseif(DEFINED CONFIG_CPP AND CONFIG_CPP AND NOT CONFIG_GLIBCXX_LIBCPP)
        # Zephyr: its C++ flags live on the kernel's interface, which a
        # try_compile does not see, so the Kconfig answers.
        set(_nme_why "this Zephyr image builds C++ against Zephyr's minimal libcpp, which has no <array> or <string_view>. Select the full libstdc++: CONFIG_GLIBCXX_LIBCPP=y in prj.conf")
    else()
        if(NOT DEFINED NROS_MAGIC_ENUM_USABLE)
            include(CheckCXXSourceCompiles)
            include(CMakePushCheckState)
            cmake_push_check_state(RESET)
            set(CMAKE_REQUIRED_INCLUDES "${_nme_dir}/include/magic_enum")
            set(CMAKE_REQUIRED_QUIET TRUE)
            set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)
            check_cxx_source_compiles("
#include <magic_enum.hpp>
enum class NrosMagicEnumProbe { A, B };
int main() { return magic_enum::enum_name(NrosMagicEnumProbe::B).size() == 1 ? 0 : 1; }" _nme_compiles)
            cmake_pop_check_state()
            set(NROS_MAGIC_ENUM_USABLE "${_nme_compiles}" CACHE INTERNAL
                "magic_enum 0.9.5 compiles for this toolchain")
            unset(_nme_compiles CACHE)
        endif()
        if(NOT NROS_MAGIC_ENUM_USABLE)
            set(_nme_why "<magic_enum.hpp> does not compile with this toolchain (${CMAKE_CXX_COMPILER}, flags `${CMAKE_CXX_FLAGS}`). magic_enum needs a full C++ standard library: build this package without -ffreestanding, against the toolchain's libstdc++")
        endif()
    endif()

    if(NOT _nme_why STREQUAL "")
        set(magic_enum_FOUND FALSE)
        set(_nme_target "${CMAKE_SYSTEM_NAME}")
        if(DEFINED BOARD)
            string(APPEND _nme_target " board ${BOARD}")
        endif()
        if(DEFINED NROS_PLATFORM)
            string(APPEND _nme_target " (nano-ros platform ${NROS_PLATFORM})")
        endif()
        if(magic_enum_FIND_REQUIRED)
            message(FATAL_ERROR "nano-ros: magic_enum is not available for ${_nme_target}: ${_nme_why}")
        elseif(NOT magic_enum_FIND_QUIETLY)
            message(STATUS "nano-ros: magic_enum not available for ${_nme_target}: ${_nme_why}")
        endif()
        return()
    endif()

    add_library(magic_enum::magic_enum INTERFACE IMPORTED GLOBAL)
    set_target_properties(magic_enum::magic_enum PROPERTIES
        INTERFACE_INCLUDE_DIRECTORIES "${_nme_dir}/include/magic_enum;${_nme_dir}/include")
endif()

set(magic_enum_VERSION "0.9.5")
if(magic_enum_FIND_VERSION AND magic_enum_VERSION VERSION_LESS magic_enum_FIND_VERSION)
    set(magic_enum_FOUND FALSE)
    set(_nme_msg "nano-ros: magic_enum ${magic_enum_VERSION} is older than the ${magic_enum_FIND_VERSION} this package asks for")
    if(magic_enum_FIND_REQUIRED)
        message(FATAL_ERROR "${_nme_msg}")
    elseif(NOT magic_enum_FIND_QUIETLY)
        message(STATUS "${_nme_msg}")
    endif()
    return()
endif()
set(magic_enum_FOUND TRUE)
