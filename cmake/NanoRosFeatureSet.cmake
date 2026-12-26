# phase-314 — the ONE place the runtime's cargo feature list is computed.
#
# Before this, the list was assembled independently in three sites — nros-c,
# nros-cpp and the workspace umbrella in NanoRosRuntimeCrate. They did not
# agree: two hardcoded `ros-humble` while only the umbrella honoured the
# configured edition, the umbrella had no `NROS_BOARD` input so it could not
# split threadx-linux (std) from rv-virt-threadx (no_std), and the capabilities
# existed on the direct paths only.
#
# The failures that produced were all SILENT:
#
#  * a consumer hook (`NROS_EXTRA_CPP_FEATURES`) added to one assembly did
#    nothing on the others — the phase-308 metadata probe linked a
#    libnros_cpp.a with no `nros_cpp_metadata_dump` in it (issue 0304);
#  * a non-humble build compiles the runtime as humble while codegen bakes
#    other type_hashes, which links, boots and fails to interoperate.
#
# See issue 0311 and docs/roadmap/phase-314-feature-set-ssot.md.

include_guard(GLOBAL)

# phase-347 W3 — `NROS_RMW_KNOWN` / `nros_rmw_is_known()`, derived from the
# per-backend `nros-rmw.toml` descriptors (RFC-0071).
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRosEdition.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRmwDispatch.cmake")
# issue 1512 — `NROS_BOARD` -> the bare-metal platform feature. Bare metal is
# the one platform whose `nros-platform/platform-*` name is board-specific, so
# the ladder below resolves it rather than spelling it.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosBareMetalPlatform.cmake")
# GitHub #7073 -- the image's trace knobs, read as cargo will see them.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosImageEnv.cmake")

# nros_platform_hosted_cxx_runtime(<out> <platform>)
#
# TRUE when a binary for `<platform>` can link the toolchain's C++ runtime
# (`stdc++`). The Cyclone RMW wrapper is C++, so a C application linking
# `NanoRos::NanoRos` needs it propagated through the INTERFACE or the link fails
# on `operator new` — but a bare-metal ThreadX image has no `libstdc++` to link
# and the flag is fatal there.
#
# issue 0835 — this exists because the test was written inline, TWICE, as
# `NROS_PLATFORM STREQUAL "threadx"`. That is a platform LABEL standing in
# for a property, which is the defect RFC-0064 records and phase-338 W5.a already
# fixed one layer down (the ThreadX tier derives from `_cross`, not from the
# board name). It also silently DEPENDED on six example leaves misreporting their
# platform: `examples/rv-virt-threadx/rust/*/CMakeLists.txt` each carried
# `set(NROS_PLATFORM threadx)`, shadowing the `-DNROS_PLATFORM=
# threadx_riscv64` their own build passes. Those leaves now report honestly, so a
# test on the bare label would have stopped matching — silently, and the failure
# would have been a link error on a platform nobody was editing.
#
# THE LIST IS EXACTLY TODAY'S RULE, and that is deliberate: this change must not
# remove `stdc++` from any link that currently has it. Two derivations were
# considered and both would have:
#
#  * `CMAKE_SYSTEM_NAME STREQUAL "Generic"` — `freertos` is also a Generic cross
#    target, also builds Cyclone fixtures, and today DOES link `stdc++`.
#  * "any bare-metal ThreadX", i.e. adding `threadx_riscv64` — MEASURED from the
#    generated ninja files: `examples/rv-virt-threadx/c/talker/
#    build-cyclonedds` carries `-lstdc++` and its rust sibling does not. The c/cpp
#    leaves are exactly the case the comment at the call site describes (a C
#    driver linking the C++ Cyclone wrapper), so taking it away is the direction
#    that breaks.
#
# So bare `threadx` stays the only entry. The visible consequence is that the six
# `examples/rv-virt-threadx/rust/*` leaves, which used to reach this by
# MISREPORTING their platform, now take the same branch their c/cpp siblings on
# the identical board and toolchain already take, and gain `-lstdc++`. Adding a
# library to a link that does not reference it is benign with GNU ld, and those
# siblings prove it resolves for `riscv-none-elf`. NOT build-verified in the
# branch that made this change: a fresh worktree has no `nros configure` output, so
# corrosion cannot read `nros-patch.toml` and the leaf will not configure there.
#
# The generalisation — derive from a property instead of listing a label — is
# still the right end state and is what RFC-0064 and phase-338 W5.a argue for.
# What it needs first is a measurement nobody has taken: whether freertos-cross
# actually wants the `stdc++` it currently gets.
function(nros_platform_hosted_cxx_runtime out platform)
    set(_freestanding threadx)
    if(platform IN_LIST _freestanding)
        set(${out} FALSE PARENT_SCOPE)
    else()
        set(${out} TRUE PARENT_SCOPE)
    endif()
endfunction()

# nros_feature_set(<out>
#     CRATE        <c|cpp>               which crate's feature vocabulary
#     EDITION      <humble|iron|jazzy>   default: NROS_ROS_EDITION, else humble
#     RMW          <zenoh|xrce|cyclonedds|uorb|none>
#     PLATFORM     <posix|freertos|threadx|baremetal|…>  (nuttx REFUSES:
#                                        its runtime is the FFI crate's, not Corrosion's)
#                                        (the threadx tier now derives from
#                                        CMAKE_CROSSCOMPILING, not board identity);
#                                        kept so callers need not change
#     [BOARD       <cmake board token>]  only the bare-metal arm reads it, because
#                                        only there is the cargo feature
#                                        board-specific (issue 1512); defaults to
#                                        the ambient NROS_BOARD
#     CAPABILITIES <param_services;params;lifecycle;safety;…>
#     [NO_STD_CROSS]                     force the embedded tier regardless of
#                                        CMAKE_CROSSCOMPILING (native_sim is a
#                                        cross build that wants the std tier)
# )
#
# Writes the cargo feature list into <out> in the caller's scope.
function(nros_feature_set out_var)
    # phase-405 W1 removed BOARD from this parse, correctly: it was "accepted but
    # UNUSED since phase-338 W5.a" and referenced zero times in the body, so every
    # caller passing it wrote a line that did nothing.
    #
    # issue 1512 is the condition changing, not a revert of that reasoning. Bare
    # metal is the one platform where the cargo feature IS board-specific
    # (`platform-mps2-an385` vs `platform-esp32-qemu`; see
    # NanoRosBareMetalPlatform.cmake), so the board is load-bearing again for
    # exactly one arm of the ladder. It is OPTIONAL: the two direct callers
    # (nros-c / nros-cpp) already pass `BOARD "${NROS_BOARD}"` and those lines
    # become live again, while the workspace umbrella
    # (`nros_synth_runtime_umbrella`) has no BOARD argument at all and falls back
    # to the ambient variable — the same one the direct callers forward.
    cmake_parse_arguments(_FS "NO_STD_CROSS" "CRATE;EDITION;RMW;PLATFORM;BOARD" "CAPABILITIES" ${ARGN})
    set(_fs_board "${_FS_BOARD}")
    if(_fs_board STREQUAL "")
        set(_fs_board "${NROS_BOARD}")
    endif()

    # ---- edition -----------------------------------------------------------
    # RFC-0056: the edition drives the runtime keyexpr format, which must match
    # the codegen-baked type_hash. Hardcoding it here is a WIRE mismatch, not a
    # build error, so an unknown value fails loudly instead of defaulting.
    # phase-405 W3 — resolution AND validation live in NanoRosRosEdition.cmake,
    # which is now the one file allowed to spell an edition literal. This ladder
    # was the model the other five sites were supposed to copy and four did not.
    _nros_resolve_ros_edition("${_FS_EDITION}" _edition)
    set(_feats "ros-${_edition}")

    # ---- rmw ---------------------------------------------------------------
    # Selection happens at link time (`NanoRos::Rmw::<name>`); WHICH backend the
    # one Rust staticlib bundles is the image crate's dependency (RFC-0071 D9),
    # so the API crate's own features only say `rmw-cffi`.
    # phase-347 W3 — validity comes from the DESCRIPTORS, not a list kept here.
    # This used to enumerate zenoh/xrce/cyclonedds/uorb/none while
    # `nros_rmw_dispatch` accepted only the first three and FATAL_ERROR'd on
    # uorb: two lists disagreeing about the same tree. Both now read
    # `NROS_RMW_KNOWN`, which is derived from `packages/rmw/*/*/nros-rmw.toml`.
    if(NOT _FS_CRATE STREQUAL "c" AND NOT _FS_CRATE STREQUAL "cpp")
        message(FATAL_ERROR
            "nros_feature_set: CRATE must be 'c' or 'cpp' (got '${_FS_CRATE}') — "
            "the two crates' feature tables differ.")
    endif()
    # `none` is not a backend and has no descriptor; it is the absence of one.
    if(_FS_RMW STREQUAL "none" OR _FS_RMW STREQUAL "")
        list(APPEND _feats rmw-cffi)
    else()
        nros_rmw_is_known("${_FS_RMW}" _fs_rmw_known)
        if(NOT _fs_rmw_known)
            nros_rmw_known(_fs_known_names)
            message(FATAL_ERROR
                "nros_feature_set: resolving RMW '${_FS_RMW}' failed "
                "(announced by a provider: ${_fs_known_names}; or 'none'). "
                "`nros dev rmw dispatch ${_FS_RMW}`: ${_fs_rmw_known_WHY}")
        endif()
        nros_rmw_dispatch("${_FS_RMW}")
        # RFC-0071 D9 (phase-506 W4d) — neither API crate names a backend, so
        # both take the RMW-agnostic `rmw-cffi` whatever the RMW is. Selecting
        # the backend used to be a feature here (`nros-c/rmw-zenoh`,
        # `nros-cpp/rmw-zenoh-cffi`, from the descriptor's `c_cffi_feature`);
        # it is now the image crate's DEPENDENCY on the backend
        # (`cmake/NanoRosImageCrate.cmake`), which every road that links a
        # bundled backend builds through.
        list(APPEND _feats rmw-cffi)
        # issue 1893 — the edition's THIRD destination. `ros-<edition>` above
        # reaches `nros` and stops at `nros-node`, while a backend may key its
        # WIRE on the edition (zenoh's data key). The backend declares its own
        # feature for it, and this names it as a `<rlib>/<feature>` row, which
        # the image crate turns into a feature of its backend dependency — so
        # neither API crate has to name a backend to forward it (RFC-0071).
        if(NROS_RMW_RLIB_DEP AND NROS_RMW_EDITION_FEATURE)
            string(REPLACE "{edition}" "${_edition}" _fs_ed_feat
                "${NROS_RMW_EDITION_FEATURE}")
            list(APPEND _feats "${NROS_RMW_RLIB_DEP}/${_fs_ed_feat}")
        endif()
    endif()

    # ---- platform ----------------------------------------------------------
    # Kept from the DIRECT path, deliberately: the umbrella's old helper had no
    # BOARD input and so could not split the two threadx tiers. Unifying onto
    # the helper would have regressed threadx (phase-314 W1).
    set(_cross ${_FS_NO_STD_CROSS})
    if(NOT _cross AND CMAKE_CROSSCOMPILING)
        set(_cross TRUE)
    endif()
    if(_FS_PLATFORM STREQUAL "posix")
        # phase-359 W10 stage C — the third host tier off `std`, after
        # threadx-linux (issue 1763) and freertos-posix (issue 1778), and the
        # last. `std` meant four things at once: libstd in the staticlib,
        # libstd's panic handler, libstd's allocator, and the hosted extras.
        # The first three are properties of the IMAGE, and a library feature
        # decided them; now the image root is `#![no_std]` on every road, its
        # panic ends in `nros_platform_panic` (`panic-platform`, the default
        # ending, which `std` used to make stand down) and its heap goes
        # through the port (`platform-posix` brings `global-allocator`). The
        # extras go through the C library, so this arm names the capabilities
        # the hosted runtime uses: the environment (`env`) and the `log` bridge.
        list(APPEND _feats alloc env log platform-posix)
    elseif(_FS_PLATFORM STREQUAL "freertos" OR _FS_PLATFORM STREQUAL "freertos_armcm3")
        # issue 1778 — ONE tier, `alloc`, host or cross, as issue 1763 made it
        # for ThreadX.
        #
        # phase-370 gave FreeRTOS two tiers: `mps2-an385-freertos` (cross) took
        # `alloc`, and the POSIX simulator (`freertos-posix`, a HOST build whose
        # tasks are pthreads) took `std`. Its stated reason was a link failure:
        # `alloc` without `std` on a host target links the sysroot's unwinding
        # `alloc` rlib, which references `rust_eh_personality`, and nothing
        # defined it. Since issue 1763 the port's `platform.c` defines it WEAK on
        # `__linux__`, so the reason is gone. What `std` cost was real:
        # `panic-platform` stood down, so a panic never reached
        # `nros_platform_panic`, and `PANIC halt` was refused (E0152, issue 1742).
        list(APPEND _feats alloc platform-freertos)
    elseif(_FS_PLATFORM STREQUAL "nuttx" OR _FS_PLATFORM STREQUAL "nuttx_armv7a")
        # REFUSED: NuttX has no Corrosion build of nros-c / nros-cpp. The target
        # has no prebuilt std, so the root CMakeLists.txt skips both crates on
        # `^nuttx` ("redundant + impossible there"), and the image's runtime is
        # built by the board's FFI crate (`nros-nuttx-ffi`, through
        # `nros_nuttx_build_example`) with `-Z build-std`. This arm used to answer
        # `std platform-nuttx`, written by phase-314 before phase-359 W7 took NuttX
        # off `std`; nothing in-tree reached it (measured: a traced NuttX C
        # configure calls this function zero times), and the one path that could
        # — a mixed Rust + C/C++ workspace on NuttX — would have handed Corrosion
        # a `std` for a target that cannot build one, failing deep in cargo.
        message(FATAL_ERROR
            "nros_feature_set: PLATFORM '${_FS_PLATFORM}' has no Corrosion build of "
            "nros-${_FS_CRATE}. A NuttX image's Rust runtime is built by the board's FFI "
            "crate (packages/boards/nros-board-nuttx-qemu/nros-nuttx-ffi, via "
            "nros_nuttx_build_example) with -Z build-std; nothing should ask for this "
            "feature set.")
    elseif(_FS_PLATFORM STREQUAL "threadx"
           OR _FS_PLATFORM STREQUAL "threadx_linux"
           OR _FS_PLATFORM STREQUAL "threadx_riscv64")
        # issue 1763 — ONE tier for every ThreadX board, `alloc`, host or cross.
        #
        # phase-338 W5.a split the tiers on `_cross`: the Linux sim, being a
        # host build, took `std`. But `std` was never something the port
        # needed. It supplied the runtime staticlib's `#[panic_handler]` and
        # allocator, and both belong to the port: `platform-threadx` brings
        # `global-allocator` (the ThreadX byte pool, the allocator the
        # hardware uses) and `nros-c`'s `panic-platform` ends in
        # `nros_platform_panic`. Under `std`, `panic-platform` stood down and
        # `PANIC halt` had to be refused (E0152, issue 1742). The Rust images
        # on this board dropped `std` in issue 1759, and this is the C/C++/mixed
        # half. The one host-only cost, the prebuilt `alloc`'s
        # `rust_eh_personality`, is a WEAK definition in the port's C (it yields
        # to libstd's where libstd is linked; see `nros-platform-threadx`).
        #
        # Still keyed on the PLATFORM, never a board name (RFC-0064): a third
        # ThreadX board lands in this tier with no edit here.
        list(APPEND _feats alloc platform-threadx)
    elseif(_FS_PLATFORM STREQUAL "baremetal" OR _FS_PLATFORM STREQUAL "bare-metal")
        # issue 1512 — the arm this ladder never had. Without it a bare-metal call
        # fell into the `elseif(_cross)` catch-all below and asked cargo for
        # `platform-${_FS_PLATFORM}`, i.e. `platform-baremetal` — a feature no crate
        # in the tree has. That failed HARD rather than building something wrong,
        # which is why nobody was hurt, but it meant the C road to bare metal could
        # not be driven at all.
        #
        # BOTH spellings are accepted, and that is not hedging. The two are
        # different NAMESPACES that meet at `PlatformKind::cmake_deploy()`, the same
        # boundary that already translates `Posix` -> `native` and both ThreadX
        # kinds -> `threadx`: `baremetal` is the CMake platform-MODULE token
        # (`cmake/platform/nano-ros-baremetal.cmake`, `NROS_PLATFORM`, and the
        # `-baremetal` stack suffix in every board name RFC-0093 R2 governs), while
        # `bare-metal` is the cargo-feature / descriptor spelling
        # (`config/bare-metal/`, `platform = "bare-metal"`, `PlatformKind::kebab`,
        # `nros-rmw-zenoh/platform-bare-metal`). Measured before choosing: 1759
        # occurrences of the first and 2242 of the second, so converging the tree on
        # one is a rename of ~4000 sites across every series of docs — and the
        # descriptor for this very board already lists BOTH in its `names`. What was
        # actually broken is that this ladder recognised NEITHER; accepting both is
        # what makes the two roads meet instead of merely agreeing on a word.
        #
        # No std/alloc derivation, unlike freertos and threadx: bare metal has no
        # hosted tier to derive. There is no libc to be hosted BY.
        nros_baremetal_platform_feature(_fs_bm_feature "${_fs_board}" "nros_feature_set")
        list(APPEND _feats alloc "${_fs_bm_feature}")
    elseif(_cross)
        # Unknown embedded cross target: no_std + alloc, matching the board tier
        # so nros-serdes / nros-params never pull `std`.
        list(APPEND _feats alloc "platform-${_FS_PLATFORM}")
    else()
        message(FATAL_ERROR
            "nros_feature_set: unknown PLATFORM '${_FS_PLATFORM}' (expected: posix, "
            "freertos, freertos_armcm3, threadx, threadx_linux, "
            "threadx_riscv64, baremetal/bare-metal)")
    endif()

    # ---- analysis (phase-463 W2) -------------------------------------------
    # The NATIVE C++ umbrella carries `metadata-mode`, so the entry's own host
    # binary can be run as the census producer (`NROS_CENSUS_OUT`). Nothing
    # else in the tree turns it on for a shipping image, and that is the point:
    # the census binary IS the boot binary, so the recorder has to be in the
    # one the host builds anyway rather than in a second compile.
    #
    # Three conditions, each load-bearing:
    #
    #  * `cpp` -- `metadata-mode` exists only on `nros-cpp`. Issue 0304 is the
    #    precedent: `set(NROS_EXTRA_CPP_FEATURES "metadata-mode")` once reached
    #    `nros-c` too and every probe build died on a feature that crate never
    #    had. The hook below is per-crate now for that reason; so is this.
    #  * `posix` -- the switch is read in the hosted boot funnel, which is
    #    `#[cfg(feature = "env")]`. An RTOS umbrella has no `env`, so the mode
    #    could not exist there even if the feature were on.
    #  * `NOT _cross` -- a cross-built posix target is somebody's firmware, not
    #    a host the CLI can run. phase-463 W5's
    #    `rtos-feature-set-excludes-analysis` is the gate that holds this to
    #    the native tier; keeping the condition narrow is what makes it pass.
    #
    # Issue 1556 items 2-3 -- and the NATIVE C umbrella too. `nros-c` has its
    # own `metadata-mode` now (the C census switch: support init selects the
    # recorder, the first spin writes the census), so a C application that
    # owns its own `main` -- an rclc-style standalone leaf -- is a census
    # producer in the host build the same way a C++ entry is. Issue 0304/0542's
    # objection (the feature reaching a crate that lacked it) no longer holds:
    # the crate has it. Still `posix` + `NOT _cross`, for the same reasons.
    if((_FS_CRATE STREQUAL "cpp" OR _FS_CRATE STREQUAL "c")
       AND _FS_PLATFORM STREQUAL "posix" AND NOT _cross)
        list(APPEND _feats metadata-mode)
    endif()
    # phase-463 W7 -- and `profile-mode`, the census's PROFILING half
    # (`$NROS_PROFILE_OUT`), for the same reason: the profiled binary IS the
    # boot binary. C++ only -- `nros-c` has no such feature (issue 0304's
    # lesson: a feature reaching a crate that lacks it kills the build), and
    # the switch is read in `nros-cpp`'s init. Same `posix` + `NOT _cross`.
    if(_FS_CRATE STREQUAL "cpp" AND _FS_PLATFORM STREQUAL "posix" AND NOT _cross)
        list(APPEND _feats profile-mode)
    endif()

    # ---- capabilities ------------------------------------------------------
    # One mapping, `nros_capability_features` below, shared with the NuttX FFI
    # lane (`nros_nuttx_build_example`), which builds nros-c / nros-cpp
    # through its own cargo command rather than through this function.
    nros_capability_features(_cap_feats RMW "${_FS_RMW}" CAPABILITIES "${_FS_CAPABILITIES}")
    list(APPEND _feats ${_cap_feats})

    # ---- callback trace (GitHub #7073) --------------------------------------
    # `trace.callbacks` turns on the executor's trace hooks; with a non-zero
    # `trace.ring_bytes` (default 8192) also the portable timestamped ring,
    # which becomes the default trace sink. Every platform this function serves
    # lacks a platform recorder for callback events (Zephyr, which records
    # them in CTF, never calls it), so the ring is the recorder here. Read
    # through `nros_image_env_value`, the value the build scripts will see, so
    # the feature and `NROS_TRACE_RING_BYTES` in nros-node cannot disagree.
    # The cargo road's twin is `apply_image_trace` in the CLI's facade.
    nros_image_env_value(_fs_trace NROS_TRACE_CALLBACKS)
    string(STRIP "${_fs_trace}" _fs_trace)
    string(TOLOWER "${_fs_trace}" _fs_trace)
    if(_fs_trace MATCHES "^\"?(1|y|yes|true|on)\"?$")
        list(APPEND _feats trace-callbacks)
        nros_image_env_value(_fs_ring NROS_TRACE_RING_BYTES)
        string(STRIP "${_fs_ring}" _fs_ring)
        if(NOT _fs_ring STREQUAL "0")
            list(APPEND _feats trace-ring)
        endif()
    endif()

    # ---- consumer extension point -----------------------------------------
    # Applied ONCE, by construction. This is the hook whose per-path duplication
    # caused issue 0304; there is now only one place for it to be missed.
    #
    # issue 0542 — and it is applied PER CRATE, because one place is not enough
    # when that place serves two. `NROS_EXTRA_CPP_FEATURES` used to be appended
    # to whatever crate was being assembled, so the metadata probe's
    # `set(NROS_EXTRA_CPP_FEATURES "metadata-mode")` reached `nros-c` too — and
    # `metadata-mode` exists only on `nros-cpp` (`git log -S` shows nros-c never
    # had it). Every C/C++ probe build then died with "the package 'nros-c' does
    # not contain this feature", so no C/C++ component could regenerate its
    # metadata sidecar.
    #
    # The variable already NAMED its crate; the assembly just ignored the name.
    # `CRATE` is a required argument here, so honouring it costs nothing and
    # makes the mistake unspellable rather than merely absent.
    if(_FS_CRATE STREQUAL "cpp" AND NROS_EXTRA_CPP_FEATURES)
        list(APPEND _feats ${NROS_EXTRA_CPP_FEATURES})
    endif()
    if(_FS_CRATE STREQUAL "c" AND NROS_EXTRA_C_FEATURES)
        list(APPEND _feats ${NROS_EXTRA_C_FEATURES})
    endif()

    list(REMOVE_DUPLICATES _feats)
    set(${out_var} "${_feats}" PARENT_SCOPE)
endfunction()

# ---------------------------------------------------------------------------
# Public — `nros_panic_policy_feature(<out_var> <policy> <context>)`
#
# Maps an RFC-0077 image-runtime policy (`platform`/`halt`/`own`) onto the
# nros-c/nros-cpp feature that supplies it, or the empty string for `own`.
#
# phase-366 — this lives here, beside the feature assembly, because the policy
# reaches the Rust archive by TWO routes and they must agree on the feature
# name. `nano_ros_entry(PANIC ...)` appends it to an already-imported
# nros-c/nros-cpp with `corrosion_set_features()`; a workspace instead bakes
# nros-cpp's features into the synthesized umbrella's dependency line
# (`default-features = false`, so the crate's own default never applies). When
# only the first route knew the mapping, the umbrella's nros-cpp was built
# without the feature while the entry's header expected it, and the two met at
# the link as issue-0369's variant anchor:
#
#   undefined symbol: nros_cpp_config_variant_alloc_panic_platform_..._std
#
# which is that anchor doing its job — a feature split caught at link instead of
# shipped as a silently mismatched ABI.
#
# `context` is the caller's name, used only in the diagnostic.
# ---------------------------------------------------------------------------
# ---------------------------------------------------------------------------
# Public — `nros_apply_panic_policy(<policy> <context>)`
#
# issue 0719 — apply an image's ending to the imported nros-c/nros-cpp
# staticlibs. THE one implementation, called by `nano_ros_entry()` and by every
# path that builds an image without going through it.
#
# It exists because those paths cannot all call the entry: `nano_ros_entry()` is
# entry-package shaped (NAME/BOARD/LAUNCH/MODEL/BRINGUP), while a board seam and
# an ESP-IDF component are shaped by the build system that owns the image. What
# they share is not the entry — it is this. #0666 was closed by converging one
# leaf onto one path; this converges the CROSS-CUTTING HALF for the paths that
# cannot converge.
#
# Before this, two of them carried hand-copied versions (added by #0688 and
# #0700, each after a build broke), and both copies were INCOMPLETE in the same
# two ways — no cross-entry conflict detection, and no respect for a lane that
# applies the ending itself. A second spelling of a rule is how the rule drifts;
# these were third and fourth.
#
# `context` names the caller, for the diagnostics.
# ---------------------------------------------------------------------------
function(nros_apply_panic_policy policy context)
    if(NOT policy)
        set(policy platform)
    endif()
    string(TOLOWER "${policy}" _app_policy)
    nros_panic_policy_feature(_app_feature "${policy}" "${context}")

    # One staticlib serves every image in a build, so two callers asking for
    # different endings is a contradiction rather than a merge — taking the
    # first silently would ship an image ending the way some OTHER caller asked.
    get_property(_app_seen GLOBAL PROPERTY NROS_ENTRY_PANIC_POLICY)
    if(_app_seen AND NOT _app_seen STREQUAL "${_app_policy}")
        message(FATAL_ERROR
            "${context}: PANIC ${_app_policy} conflicts with PANIC ${_app_seen} "
            "already requested in this build. The nros-c/nros-cpp staticlib is "
            "shared, so one ending applies to all of them — make them agree, or "
            "build them separately.")
    endif()
    set_property(GLOBAL PROPERTY NROS_ENTRY_PANIC_POLICY "${_app_policy}")

    # Some lanes apply the ending THEMSELVES because their Rust side is not a
    # Corrosion target (zephyr's `nros_cargo_build`, nuttx's custom-target cargo
    # build). Such a lane declares what it applied; this VERIFIES agreement
    # instead of scanning for a target that will never exist (issue 0689).
    get_property(_app_ext GLOBAL PROPERTY NROS_ENTRY_PANIC_APPLIED)
    get_property(_app_ext_lane GLOBAL PROPERTY NROS_ENTRY_PANIC_APPLIED_BY)
    get_property(_app_ext_how GLOBAL PROPERTY NROS_ENTRY_PANIC_APPLIED_HOW)
    if(_app_ext)
        string(TOLOWER "${_app_ext}" _app_ext_lc)
        if(NOT _app_ext_lc STREQUAL "${_app_policy}")
            message(FATAL_ERROR
                "${context}: PANIC ${_app_policy} contradicts the ending already "
                "built into this ${_app_ext_lane} image (${_app_ext_lc}). "
                "${_app_ext_how}")
        endif()
        return()
    endif()

    if(NOT _app_feature)
        return()  # `own` — the image supplies its own provider, by declaration.
    endif()

    # Corrosion names the importable target after the crate, and which spelling
    # exists depends on the crate's `crate-type` and Corrosion's version.
    set(_app_applied FALSE)
    foreach(_app_target nros_c nros_cpp nros_c-static nros_cpp-static)
        if(TARGET ${_app_target})
            # issue 1742's guard (PANIC halt refused on a `std` staticlib, E0152)
            # is gone with `std` itself (phase-359 W10 stage C): no nros-c /
            # nros-cpp staticlib links libstd any more, so every policy applies
            # on every platform.
            corrosion_set_features(${_app_target} FEATURES ${_app_feature})
            # Issue 1858 -- a feature set HERE lands after `nros-c` keyed the
            # shared cargo dir on its features, so two images that differ only
            # in their ending hashed equal and took turns rewriting one
            # `nros-cpp-generated/` header (and one archive). Record it; the
            # end-of-configure re-key folds it into the key.
            set_property(GLOBAL APPEND PROPERTY NROS_SHARED_CARGO_LATE_FEATURES
                "${_app_feature}")
            set(_app_applied TRUE)
        endif()
    endforeach()
    # A silent skip is the failure this exists to remove: the caller states an
    # ending, the archive is built without it, and nothing says so until a panic
    # does nothing — or the link fails four crates away, which is how #0688 and
    # #0700 were both found.
    if(NOT _app_applied)
        message(FATAL_ERROR
            "${context}: PANIC ${_app_policy} cannot be applied — no "
            "nros-c/nros-cpp Rust target exists at this point in the configure. "
            "The staticlib must be imported before the ending is declared.")
    endif()
endfunction()

function(nros_panic_policy_feature out_var policy context)
    string(TOLOWER "${policy}" _p)
    if(_p STREQUAL "platform")
        set(${out_var} panic-platform PARENT_SCOPE)
    elseif(_p STREQUAL "halt")
        set(${out_var} panic-halt PARENT_SCOPE)
    elseif(_p STREQUAL "own")
        # The image supplies its own provider; select neither feature. A
        # POSITIVE declaration, so a gate can tell deliberate from forgot.
        set(${out_var} "" PARENT_SCOPE)
    else()
        message(FATAL_ERROR
            "${context}: PANIC '${policy}' is not a policy "
            "(expected: platform — route to nros_platform_panic, the board's "
            "ending; halt — park the core; own — this image supplies its own "
            "#[panic_handler]).")
    endif()
endfunction()

# _nros_refuse_unservable_services(<axis> <rmw>)
#
# A capability axis whose runtime half creates services (`param_services`,
# `lifecycle`) on a backend whose `[rmw.facts]` states `services = false` is
# REFUSED, never built into an image that boots without them. The cmake twin of
# `backend_link::unservable_services_refusal`: it reads `NROS_RMW_FACTS`, the
# CLI's export of the same descriptor (`nros dev rmw dispatch`), never a second
# parse, and its message body is the Rust one word for word. Both spellings are
# held together by the capability-refusal parity test (nros-cli-core,
# `capability_refusal_parity`). An absent fact is unknown and refuses nothing.
# The message carries no tracker id.
function(_nros_refuse_unservable_services axis rmw)
    if("services=OFF" IN_LIST NROS_RMW_FACTS)
        message(FATAL_ERROR
            "nros_feature_set: capability `${axis}` is enabled (by the image's stock "
            "node interfaces, or declared in its features), but the `${rmw}` RMW "
            "cannot create services, so the node would boot without them and `ros2` "
            "could not reach them. Set `node_interfaces = \"none\"` (or drop "
            "`${axis}` from the features if you declared it), or select an RMW that "
            "serves services.")
    endif()
endfunction()

# nros_capability_features(<out> RMW <rmw> CAPABILITIES <caps>)
#
# The cargo features an image's declared capability axes turn on in nros-c and
# nros-cpp (the two crates share the vocabulary), plus the parameter store that
# every image carries (issue 1529). One mapping for every road that builds
# those crates: `nros_feature_set` (Corrosion) and the NuttX FFI crate's cargo
# command (`nros_nuttx_build_example`), which had none and so built every
# NuttX image without the capabilities it declared.
function(nros_capability_features out_var)
    cmake_parse_arguments(_CF "" "RMW" "CAPABILITIES" ${ARGN})
    set(_feats "")
    # Image-level, not platform-level. They used to be a `PLATFORM STREQUAL
    # posix` test on the direct paths only, so a MIXED workspace (which takes
    # the umbrella) silently lost them — phase-314 W1 established that as a gap
    # rather than intent.
    #
    # `param_services` / `lifecycle` still imply hosted: both are alloc-gated,
    # so an embedded image opts in explicitly rather than getting them by
    # default.
    foreach(_cap IN LISTS _CF_CAPABILITIES)
        if(_cap STREQUAL "")
        elseif(_cap STREQUAL "param_services")
            _nros_refuse_unservable_services(param_services "${_CF_RMW}")
            list(APPEND _feats param-services)
        elseif(_cap STREQUAL "params")
            # phase-461 W6 — the parameter STORE without the six services
            # (issue 1897: none of their code either). Every crate has the
            # feature. nros-c's rclc parameter API is a server, so a C image
            # that calls it declares `param_services`.
            list(APPEND _feats param-store)
        elseif(_cap STREQUAL "lifecycle")
            _nros_refuse_unservable_services(lifecycle "${_CF_RMW}")
            list(APPEND _feats lifecycle-services)
        elseif(_cap STREQUAL "rosout")
            # issue 1589 — the `/rosout` bridge; umbrella feature, no backend half.
            list(APPEND _feats rosout)
        elseif(_cap STREQUAL "sim_time")
            # phase-556 W11 — the `/clock` time source behind `use_sim_time`;
            # umbrella feature, no backend half.
            list(APPEND _feats sim-time)
        elseif(_cap STREQUAL "safety")
            # phase-439 W4 — DECLARED, not named. This read
            # `if(_FS_RMW STREQUAL "zenoh")` and warned "only the zenoh RMW
            # carries the CRC path", while `nros-cpp/CMakeLists.txt` had already
            # moved to `"safety" IN_LIST NROS_RMW_CAPABILITIES` (phase-347 W4).
            # Two sites, one rule, one of them fixed: a third-party backend
            # declaring `safety = "<its feature>"` was honoured on one path and
            # refused with a WRONG explanation on the other — issue 1219's
            # 0196-shaped half.
            #
            # `safety-e2e` stays spelled here because it is the UMBRELLA's
            # feature (nros-c / nros-cpp), which forwards to whatever the
            # backend calls its own implementation — the right-hand side of
            # `[rmw.capabilities]`, which core never learns. What moved is the
            # CONDITION: which backends offer the capability.
            #
            # Issue 2487 — REFUSED, not ignored. This warned and built on, so
            # an image that asked for E2E integrity on a backend with no CRC
            # carrier got none, and the backend's default take reported every
            # sample unchecked. The message carries no tracker id.
            if("safety" IN_LIST NROS_RMW_CAPABILITIES)
                list(APPEND _feats safety-e2e)
            else()
                message(FATAL_ERROR
                    "nros_feature_set: capability 'safety' is declared, but the "
                    "'${_CF_RMW}' RMW does not carry it, so the image would be built "
                    "without end-to-end integrity checks. Select an RMW whose "
                    "nros-rmw.toml [rmw.capabilities] declares 'safety', or drop "
                    "'safety' from the features.")
            endif()
        elseif(_cap STREQUAL "e2e-companion")
            # GitHub #7351 — E2E companion frames verified by the RUNTIME: the
            # umbrella's `safety-e2e` alone. The cffi layer verifies each frame
            # for a backend that does not (it refuses a companion subscription
            # and gets an ordinary one of the companion topic), so no backend
            # carrier is asked for and none is refused. It claims no CRC on the
            # image's native endpoints: `safety` beside it on a backend without
            # one is still refused above (issue 2487).
            list(APPEND _feats safety-e2e)
        elseif(_cap STREQUAL "link-tls")
            # Issue 2423 — Rust-only, refused BY NAME (as
            # `nros_lower_system_features` does): no C/C++ crate has a TLS link,
            # so building on would ship an image without the link it declared.
            message(FATAL_ERROR
                "nros_feature_set: capability 'link-tls' is Rust-only: the C/C++ "
                "road has no zenoh TLS link. Build this image from a Rust entry, "
                "or drop 'link-tls' from its features.")
        else()
            message(FATAL_ERROR
                "nros_feature_set: unknown capability '${_cap}' "
                "(known: param_services, params, lifecycle, safety, e2e-companion, rosout, sim_time)")
        endif()
    endforeach()

    # issue 1529 — the parameter STORE comes with every image; only the six
    # SERVICES are a capability. The C++ node facades and the entry's launch
    # seeds (`nros_cpp_declare_param`, emitted for every launch `<param>`) are
    # in every C++ image, so without the store a `features = []` bringup whose
    # launch file seeds a parameter failed to LINK on this road (measured:
    # `undefined reference to 'nros_cpp_declare_param'`). The Zephyr road has
    # made the same choice since 1529 (`_nros_cpp_param_suffix` in
    # `zephyr/CMakeLists.txt`). Added for BOTH crates whatever `CRATE` is, so
    # nros-c's and nros-cpp's sets keep naming one nros-c unit (issue 1100).
    # Every tier above already carries `alloc`, which the store needs.
    if(NOT "param-services" IN_LIST _feats)
        list(APPEND _feats param-store)
    endif()
    list(REMOVE_DUPLICATES _feats)
    set(${out_var} "${_feats}" PARENT_SCOPE)
endfunction()
