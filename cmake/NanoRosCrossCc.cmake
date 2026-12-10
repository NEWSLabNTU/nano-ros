# #6045 -- the C toolchain cc-rs uses for a cross image, from the one CMake
# resolved.
#
# cargo's build scripts compile C through cc-rs (zenoh-pico in zpico-sys,
# nros-c's stubs, the platform shims). With no `CC_<triple>`, cc-rs falls back
# to its own default for the triple -- `arm-none-eabi-gcc` and newlib for
# `armv7r-none-eabihf` -- while CMake built everything else with the board's
# toolchain file. On a TI Arm Clang board that linked two C libraries'
# conventions (`__assert_func`, `__errno` undefined), and the board had to
# restate its compiler in its descriptor's `[env]`.
#
# The Zephyr road has handed cc-rs CMake's compiler since issue 2177
# (`nros_cross_cc_env` in zephyr/cmake/nros_cargo_build.cmake); this is the
# same rule for every cmake road, and that function now calls it.
#
# Rows: `CC_<t>`, `CXX_<t>` (when CMake has a C++ compiler) and `AR_<t>`, the
# triple's `-` spelled `_` as cc-rs reads it. Deliberately NOT `CFLAGS_<t>`:
# that row is the image's `[arch.*]` profile, written forced by its one carrier
# (issue 2692), and a second producer here would replace it silently. A host
# build (not cross-compiling) gets no rows: cc-rs's host default is the host
# compiler CMake found too.
include_guard(GLOBAL)

# nros_cmake_cc_rows(<out> <triple>)
function(nros_cmake_cc_rows _out _triple)
    set(_rows "")
    if(_triple AND CMAKE_CROSSCOMPILING AND CMAKE_C_COMPILER)
        string(REPLACE "-" "_" _t "${_triple}")
        list(APPEND _rows "CC_${_t}=${CMAKE_C_COMPILER}")
        if(CMAKE_CXX_COMPILER)
            list(APPEND _rows "CXX_${_t}=${CMAKE_CXX_COMPILER}")
        endif()
        if(CMAKE_AR)
            list(APPEND _rows "AR_${_t}=${CMAKE_AR}")
        endif()
    endif()
    set(${_out} "${_rows}" PARENT_SCOPE)
endfunction()
