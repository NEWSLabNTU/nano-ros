# nros Cargo Build Helpers for Zephyr
# Copyright (c) 2024 nros contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Provides CMake functions for building Rust crates from the nros workspace
# and bridging Kconfig values to Cargo environment variables.

# phase-336 — the shared cargo-profile resolver (`nros dev profile`), included at
# FILE scope so a function body never include()s inside its own frame.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosCargoProfile.cmake")
# The checkout root, for the scripts a function below runs (phase-593 W2).
get_filename_component(_NROS_CARGO_BUILD_ROOT "${CMAKE_CURRENT_LIST_DIR}/../.." ABSOLUTE CACHE)
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosRustToolchain.cmake")  # issue 2312
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosCliRows.cmake")  # issue 2200
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosArtifactLayout.cmake")  # issue 1852
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosBoardFacts.cmake")
# `nros_host_rust_triple` — native_sim's Rust target is the HOST's (issue 0582).
# FILE scope for the same reason as the two above: an include() inside a
# function frame drops the file's vars when the frame pops.
include("${CMAKE_CURRENT_LIST_DIR}/../../packages/api/nros-c/cmake/nros-rtos-helpers.cmake")
# phase-403 W8 (issue 0940) -- `nros_message_bounds_knobs_file`, the ONE path the
# derived size knobs are written to and read from. FILE scope for the same
# reason, and here rather than via NanoRosCodegenCore.cmake because
# `nros_resolve_knobs()` runs long before the interface generator is included.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosMessageBounds.cmake")
# phase-403 W9 (issue 0965) -- `nros_entity_inventory_knobs_file`, the same one
# path for the ENTITY inventory beside it. Two inventories, two files, one
# ladder: a bound inventory prices a TYPE and this one counts the ENTITIES, and
# `NROS_EXECUTOR_MAX_CBS` is a question only the second can answer.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosEntityInventory.cmake")
# phase-439 W2 (RFC-0094 D1) -- `nros_resolved_seed_entity_inventory`, the
# configure-side reader for `nros build`'s resolve phase. FILE scope for the
# same reason as its neighbours: an include() inside a function frame drops the
# file's vars when the frame pops.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosResolved.cmake")
# phase-530 W4 (RFC-0120 D5) -- `nros_promise_read`, for the three loaders
# below. They are the EARLIEST readers of each fragment in a Zephyr configure,
# so they record what the configure's readers consumed, which the late
# producers are then held to. FILE scope, same reason as the two above.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosPromise.cmake")
# The zenoh POSIX pool floors, shared with the pre-Kconfig hook that derives the
# pools' defaults from them (`nros_zpico_pthread_floors`).
include("${CMAKE_CURRENT_LIST_DIR}/nros_zpico_pthread_pools.cmake")
# phase-484 W5a/W8 (RFC-0103 D2b) -- `_nros_knob_env`, rung 1 under a knob's
# canonical spelling, refusing a retired one. FILE scope, same reason as its
# neighbours.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosKnobEnv.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/nros_heap_floor.cmake")
# Issue 1407 -- `nros_sizing_descriptor_west_fragment`, the one path both the
# entry (writer) and `_nros_load_west_sizing_descriptor` (reader) name. FILE
# scope, same reason as the three above.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosSizingDescriptor.cmake")
# phase-530 W6 -- `nros_census_step`, the build edge that keeps a leaf census
# current. FILE scope, same reason as its neighbours.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosCensusStep.cmake")

# Issues 1015 + 1033 / RFC-0100 D7 -- `_nros_c_array_pool_floor`, the ONE CMake
# spelling of "raise a derived demand to what a fixed C array can be sized to".
# It lives in `cmake/` rather than here because phase-454 W6.d gave it a second
# backend: uORB's two C++ pools are floored by the same function, from a build
# that cannot include a Zephyr module file. FILE scope, same reason as above.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosPoolFloor.cmake")
# Issue 1550 -- which fragment decided CONFIG_NROS_DOMAIN_ID, for the boot
# record. Functions only; included at file scope with its neighbours.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosDomainAgreement.cmake")

# =============================================================================
# nros_detect_rust_target()
#
# Maps Zephyr CONFIG_* to a Rust target triple. Sets NROS_RUST_TARGET in
# parent scope.
# =============================================================================
function(nros_detect_rust_target)
    if(CONFIG_BOARD_NATIVE_SIM OR CONFIG_BOARD_NATIVE_POSIX)
        if(CONFIG_64BIT)
            # native_sim compiles a HOST binary, so its Rust target is whatever
            # this host is — not a constant. This said
            # `x86_64-unknown-linux-gnu`, which is the host triple on an x86
            # machine and a CROSS COMPILE on every other: on aarch64 the build
            # got as far as compiling Rust dependencies for a target whose std
            # is not installed and died in `stable_deref_trait`, naming neither
            # the triple nor native_sim (issue 0582's class, fifth site).
            #
            # `nros_host_rust_triple` is the one spelling of this question —
            # the same helper the ThreadX rustlib lookups use.
            nros_host_rust_triple(_nros_host_triple)
            set(NROS_RUST_TARGET "${_nros_host_triple}" PARENT_SCOPE)
        else()
            # 32-bit native_sim is x86-only in practice; a 32-bit ARM host would
            # want `armv7-unknown-linux-gnueabihf` here. Left as-is rather than
            # guessed, since nothing in this repo builds it.
            set(NROS_RUST_TARGET "i686-unknown-linux-gnu" PARENT_SCOPE)
        endif()
    elseif(CONFIG_CPU_CORTEX_M0PLUS OR CONFIG_CPU_CORTEX_M0)
        # Issue 2206 -- ARMv6-M (RP2040's Cortex-M0+). Without this arm the lane
        # fell through to the HOST triple and cc-rs handed `arm-zephyr-eabi-gcc`
        # `-m64`. thumbv6m has no compare-and-swap: Rust read-modify-write goes
        # through `portable-atomic` (its single-core polyfill on
        # `target_os = "none"`), and the C side's `__atomic_*_4` libcalls come
        # from `zephyr/nros_armv6m_atomic.c`.
        set(NROS_RUST_TARGET "thumbv6m-none-eabi" PARENT_SCOPE)
    elseif(CONFIG_CPU_CORTEX_M3)
        set(NROS_RUST_TARGET "thumbv7m-none-eabi" PARENT_SCOPE)
    elseif(CONFIG_CPU_CORTEX_M4 OR CONFIG_CPU_CORTEX_M7)
        if(CONFIG_FPU)
            set(NROS_RUST_TARGET "thumbv7em-none-eabihf" PARENT_SCOPE)
        else()
            set(NROS_RUST_TARGET "thumbv7em-none-eabi" PARENT_SCOPE)
        endif()
    elseif(CONFIG_CPU_CORTEX_M33)
        if(CONFIG_FPU)
            set(NROS_RUST_TARGET "thumbv8m.main-none-eabihf" PARENT_SCOPE)
        else()
            set(NROS_RUST_TARGET "thumbv8m.main-none-eabi" PARENT_SCOPE)
        endif()
    elseif(CONFIG_CPU_AARCH32_CORTEX_R OR CONFIG_CPU_CORTEX_R52 OR CONFIG_CPU_CORTEX_R5)
        # AArch32 Cortex-R (ARMv7-R / ARMv8-R) — Phase 117.11's
        # NXP S32Z R52. zephyr-lang-rust learns the matching
        # triple via `scripts/zephyr/cortex-r-rust-patch.sh`. The
        # FPU bit decides hard-float vs soft-float; both triples
        # are tier-2 Rust.
        if(CONFIG_FPU)
            set(NROS_RUST_TARGET "armv7r-none-eabihf" PARENT_SCOPE)
        else()
            set(NROS_RUST_TARGET "armv7r-none-eabi" PARENT_SCOPE)
        endif()
    elseif(CONFIG_CPU_CORTEX_A9 OR CONFIG_CPU_CORTEX_A7 OR CONFIG_CPU_AARCH32_CORTEX_A)
        # Cortex-A 32-bit (Phase 92's qemu_cortex_a9 + future Zynq /
        # i.MX targets). The zephyr-lang-rust workspace patches set
        # the same triple for the Rust API path; the C/C++ FFI must
        # match so the codegen FFI staticlib links cleanly.
        set(NROS_RUST_TARGET "armv7a-none-eabi" PARENT_SCOPE)
    elseif(CONFIG_ARM64 OR CONFIG_CPU_AARCH64_CORTEX_A OR
           CONFIG_CPU_AARCH64_CORTEX_R OR
           CONFIG_CPU_CORTEX_A53 OR CONFIG_CPU_CORTEX_A72)
        # AArch64 Cortex-A / Cortex-R — Phase 117.10's FVP Base_RevC
        # AEMv8-R SMP is actually AArch64 Cortex-R (CPU_AARCH64_CORTEX_R)
        # despite the name. Same Rust triple covers both. zephyr-lang-rust
        # learns the matching triple via
        # `scripts/zephyr/aarch64-rust-patch.sh`, applied at `just zephyr
        # build-fixtures` time.
        set(NROS_RUST_TARGET "aarch64-unknown-none" PARENT_SCOPE)
    else()
        # phase-340 W3 — "defaulting to host" now NAMES the host triple instead
        # of leaving the variable empty. Empty used to mean "omit --target",
        # cargo's IMPLICIT host spelling, which is a different `-C metadata`
        # identity from `--target <host-triple>` and shares nothing with the
        # rest of the tree (measured: 0 sccache hits across the two spellings).
        # The warning still stands — this branch is a guess about the ARCH — but
        # the guess is now spelled the same way every other build spells it.
        _nros_resolve_rust_target(_nros_host_triple)
        message(WARNING
            "nros: Unknown Zephyr target, defaulting to host (${_nros_host_triple})")
        set(NROS_RUST_TARGET "${_nros_host_triple}" PARENT_SCOPE)
    endif()
endfunction()

# phase-400 W5.b — the ONE keyed shared-cargo-directory rule. Included at FILE
# scope: inside a function `CMAKE_CURRENT_LIST_DIR` names the CALLER's file and
# the frame pop drops what the include defined (the `_NROS_ENTRY_DIR` pattern).
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosSharedCargoDir.cmake")
# phase-481 W1 — issue 1712's image-env `--config` file, which the module's
# `module_ext_root` hook records for this lane (`nros_image_kconfig.cmake`).
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosImageEnv.cmake")

# =============================================================================
# Knob resolution (issue 0316)
#
# A "knob" is a compile-time static pool size. TWO consumers read the same
# value: the cargo build (an environment variable read by some build.rs) and,
# for the zpico C sources, a preprocessor define emitted by
# nros_rmw_zenoh.cmake. They MUST agree — a Rust/C size disagreement is a
# silent ABI break (issue 0135). That is why resolution happens exactly once,
# here, and both consumers read `NROS_RESOLVED_<KNOB>` instead of reading
# `CONFIG_*` separately.
#
# Precedence is uniform: an explicit environment value WINS over Kconfig, and a
# disagreement is REPORTED rather than silently resolved. Before this the
# `set(ENV{X} ...)` calls were unconditional, so a value exported by a shell or
# justfile was overwritten by the Kconfig default with no diagnostic — six of
# autoware_sentinel's tuned knobs were dead that way, and the two knob classes
# (overwritten vs passed through) were indistinguishable at the call site.
# =============================================================================

# Resolve one knob. `kconfig_value` is the Kconfig-derived value, used only when
# the environment does not already carry an explicit one.
#
# The optional third argument names where `kconfig_value` came from when it is
# NOT Kconfig: `derived` (an inventory, rung 3) or `default` (nobody, rung 4, for
# a knob whose consumer has no literal of its own). Issue 1549 -- the rung is
# recorded beside the value as `NROS_KNOB_SOURCE_<knob>` and rides to cargo with
# it, so an image can say in its boot record not only WHAT a knob was but WHO
# decided it. The spelling is one of: environment, kconfig, derived, default —
# and `image` (phase-481 W1) for an `[image.<id>] env` row Kconfig has no symbol
# for (every knob the boot record carries has one, so that rung never reaches
# it).
function(_nros_resolve_knob env_name kconfig_value)
    set(_source kconfig)
    if(ARGC GREATER 2)
        set(_source "${ARGV2}")
    endif()
    # phase-484 W8 -- the environment under the knob's canonical spelling; a
    # retired one that is set (`ZPICO_FRAG_MAX_SIZE`) stops the configure.
    _nros_knob_env(${env_name} _env_value _env_from)
    if(NOT _env_value STREQUAL "")
        set(_resolved "${_env_value}")
        set(_source environment)
        if(NOT "${_resolved}" STREQUAL "${kconfig_value}")
            message(STATUS
                "nros: ${env_name}=${_resolved} from environment "
                "(Kconfig says ${kconfig_value}) — environment wins")
        endif()
    elseif("${env_name}" IN_LIST NROS_IMAGE_ENV_ROWS)
        # phase-481 W1 (RFC-0098 D11) -- the image states this knob in
        # `[image.<id>] env` and Kconfig has no symbol for it, so the module hook
        # (`nros_image_kconfig.cmake`) recorded the row here. It also rides the
        # unforced `--config` file, but this lane forwards every resolved knob
        # with `cmake -E env`, which would OVERWRITE that row; so the image's
        # value is the resolved one, below the environment and above whatever
        # this lane would have derived or defaulted.
        set(_resolved "${NROS_IMAGE_ENV_ROW_${env_name}}")
        set(_source image)
        message(STATUS
            "nros: ${env_name}=${_resolved} from the image's system.toml env "
            "(this lane would have used ${kconfig_value})")
    else()
        set(_resolved "${kconfig_value}")
    endif()
    # A CHOICE knob's resolved value is checked whichever rung decided it.
    _nros_knob_canonical("${env_name}" _canon)
    string(REGEX REPLACE "^NROS_" "" _id "${_canon}")
    _nros_knob_choice_check("${_id}" "${env_name} (from ${_source})" "${_resolved}")
    set(NROS_KNOB_SOURCE_${env_name} "${_source}" CACHE INTERNAL
        "which rung of the knob ladder decided ${env_name} (issue 1549)")

    # CACHE INTERNAL, not PARENT_SCOPE: the readers are other functions in other
    # included files, and a normal var would not survive the frame pop
    # (the `_NROS_ENTRY_DIR` pattern — see AGENTS.md CMake Pitfalls).
    set(NROS_RESOLVED_${env_name} "${_resolved}" CACHE INTERNAL
        "nros knob ${env_name}, resolved from environment or Kconfig")

    list(APPEND NROS_RESOLVED_KNOBS "${env_name}")
    list(REMOVE_DUPLICATES NROS_RESOLVED_KNOBS)
    set(NROS_RESOLVED_KNOBS "${NROS_RESOLVED_KNOBS}" CACHE INTERNAL
        "every nros knob resolved during this configure")
endfunction()

# `_nros_c_array_pool_floor` — issue 1015, moved to `cmake/NanoRosPoolFloor.cmake`
# by phase-454 W6.d, which gave it a SECOND backend (uORB's two C++ pools) whose
# build cannot include this Zephyr file. Included at FILE scope with its
# neighbours above, for the same reason: an `include()` inside a function frame
# drops the file's vars when the frame pops. The call sites below are unchanged.

# =============================================================================
# The DERIVE sentinel (phase-403 W8, issue 0940)
#
# A Kconfig `int` always states a number, so "the image chose nothing" has no
# spelling of its own -- which is why a derived value could never be a DEFAULT
# without one. `-1` is that spelling. It is not a legal size for any knob that
# takes it, and, importantly, it is NOT `0`: W4 made
# `ZPICO_MAX_LARGE_SUBSCRIBERS = 0` a MEANINGFUL claim ("this image's types all
# fit the small class"), so `0` was already taken.
#
# The precedence ladder, highest first:
#
#   1. an explicit environment value          -- a person, right now
#   2. a Kconfig / board `.conf` value        -- a person, in the tree
#   3. the value derived from message bounds  -- the build
#   4. the crate's own default                -- nobody; the knob stays unset
#
# A derived value is therefore a DEFAULT and never an override. Rung 4 is
# "leave it unresolved", the same tri-state `NROS_EXECUTOR_ARENA_BYTES` already
# uses: an unforwarded knob reaches no cargo environment, the reading build
# script falls through to its own literal, and nothing has to restate that
# literal here where it would drift.
# =============================================================================
set(NROS_KNOB_DERIVE_SENTINEL -1)

# _nros_load_derived_message_bounds()
#
# Read the image-wide answer `nros_find_interfaces()` composed. Sets
# `NROS_DERIVED_*` in the CALLER's scope, or nothing at all.
#
# ORDERING, stated rather than assumed. A Zephyr module's CMakeLists is
# processed during `find_package(Zephyr)`, so this runs BEFORE the application
# reaches its own `nros_find_interfaces()` call -- the file being read is the
# one the PREVIOUS configure wrote.
#
# Issue 0991 -- `CMAKE_CONFIGURE_DEPENDS` was described here as closing that
# lag by itself ("ninja re-runs cmake"). MEASURED: it never did. `build.ninja`
# is written at the END of the generate step, AFTER any file the configure
# wrote, and ninja's regeneration rule fires only on an input that is NEWER
# than `build.ninja`. So the lag did not close slowly; it did not close at all
# until someone re-configured by hand -- which is how a memory-tight image came
# to fail at LINK on a clean build dir, naming 103160 bytes and no knob.
#
# The dependency is still registered (it is what makes a hand re-configure pick
# the file up, and what keeps the ninja input well-formed). What closed the lag
# for issues 0991/1002/1119 was a fixed point that future-dated the fragment
# until ninja re-ran cmake -- up to THREE configures on a clean build dir, since
# the producers are a chain (the entity inventory feeds the bounds). It is
# deleted (phase-530 W7, RFC-0120 D5): `nros configure` runs before this
# configure (the module hook) and writes the answer as a SEED, this loader
# reads it, and the producer is held to it at the end of the configure. A read
# with no seed is held to the same check and never re-converged
# (cmake/NanoRosPromise.cmake).
#
# `check-knob-delivery <build-dir>` still answers "did the value ARRIVE" for a
# build dir directly, and is the thing to run before trusting a size out of one.
function(_nros_load_derived_message_bounds)
    nros_message_bounds_knobs_file(_knobs)
    # phase-439 W6 (issue 1252) -- prefer the answer `nros build` composed
    # before this configure over a placeholder: this is the first reader, and
    # the producer (`nros_find_interfaces()`) runs after it, so on a clean
    # build dir the placeholder is what costs the extra configure. No-op with
    # no resolve phase, or when `nros build` declined to seed.
    nros_resolved_seed_message_bounds("${_knobs}")
    if(NOT EXISTS "${_knobs}")
        # Created EMPTY rather than skipped, because the next line registers it
        # as a configure dependency and a ninja input with no producing rule is
        # a hard `missing and no known rule to make it` at load. Seeding a
        # placeholder makes the dependency well-formed on the very first
        # configure, and the interfaces lane overwrites it later in this same
        # one; a reader that read the placeholder is known to have used its
        # defaults (cmake/NanoRosPromise.cmake).
        nros_message_bounds_seed_knobs_file("${_knobs}")
    endif()
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_knobs}")
    # RFC-0120 D5 -- what this configure's readers consume. Seeded (configure
    # wrote the answer), the producer is held to it at the end of the
    # configure; with no seed the same end check applies, never a re-converge
    # (NanoRosPromise.cmake).
    nros_promise_read("${_knobs}")
    include("${_knobs}")
    # issue 1498 -- re-export every DERIVED fact the file sets, read off the
    # file itself rather than a hand-kept list. The list this replaced named
    # five of the six facts the writer publishes and left out
    # NROS_DERIVED_SUBSCRIBED_TYPE_BOUNDS, so its `_nros_resolve_derivable_knob`
    # call below saw the variable undefined on every image and the island's
    # `check-knob-delivery` showed that one knob red from phase-412 W4 on. A
    # producer gaining a fact must not need a second edit here to deliver it.
    file(STRINGS "${_knobs}" _set_lines REGEX "^[ \t]*set\\((NROS_DERIVED_[A-Z0-9_]+)")
    set(_names NROS_MESSAGE_BOUNDS_STATUS)
    foreach(_line IN LISTS _set_lines)
        if(_line MATCHES "^[ \t]*set\\((NROS_DERIVED_[A-Z0-9_]+)")
            list(APPEND _names "${CMAKE_MATCH_1}")
        endif()
    endforeach()
    list(REMOVE_DUPLICATES _names)
    foreach(_v IN LISTS _names)
        if(DEFINED ${_v})
            set(${_v} "${${_v}}" PARENT_SCOPE)
        endif()
    endforeach()
endfunction()

# _nros_load_derived_entity_inventory()
#
# phase-403 W9 (issue 0965) -- the sibling of the loader above, for the ENTITY
# inventory: WHICH entities the image creates, which is the half the bound
# inventory cannot answer and `NROS_EXECUTOR_MAX_CBS` has always needed.
#
# Same ordering, same lag, same reason it is not silent. The producer here is
# `nano_ros_entry()` rather than `nros_find_interfaces()` -- an entity count is
# a property of the registered COMPONENTS, so it is composed at the point every
# `nano_ros_node_register()` has run -- but from this module's seat both are
# "later in this configure than I am", and the seed `nros configure` writes
# before this configure is what closes it (RFC-0120 D5). The
# `CMAKE_CONFIGURE_DEPENDS` registration is NOT that mechanism and never was;
# see the note on the loader above.
function(_nros_load_derived_entity_inventory)
    nros_entity_inventory_knobs_file(_knobs)
    # phase-439 W2 (RFC-0094 D1) -- the resolve phase's answer, written BEFORE
    # this configure, if `nros build` ran one for this image. This is the
    # EARLIEST reader in a Zephyr configure, so it is the one the placeholder
    # costs a whole extra pass. A lane that ran no resolve phase falls through
    # to the placeholder below, unchanged.
    #
    # Issue 1729 -- called on EVERY configure, not only when the fragment is
    # absent: for a generated Rust entry the seed is the fragment's only
    # producer, so a resolve that moved must reach it (the function re-seeds
    # only then, and registers the projection as a configure dependency).
    nros_resolved_seed_entity_inventory("${_knobs}")
    if(NOT EXISTS "${_knobs}")
        nros_entity_inventory_seed_knobs_file("${_knobs}")
    endif()
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_knobs}")
    nros_promise_read("${_knobs}")
    include("${_knobs}")

    # Re-export EVERY name the fragment sets, read from the fragment itself.
    #
    # This was a hand-maintained WHITELIST and it dropped a symbol three times:
    # phase-412 W1's four session pools (the image derived 10/14/0 and the
    # zenoh session was built 8/8/8 -- eight subscriber slots for ten
    # subscriptions, a RUNTIME failure), W2's MAX_NODES, and phase-403 step 3's
    # five per-kind counts. Each time the symbol loaded here, died at the
    # function boundary, and the consumer fell back to a default that looked
    # deliberate. `include()` inside a function keeps its `set()`s in THIS
    # frame, which is the whole reason a re-export is needed at all.
    #
    # The fragment is GENERATED and every line it emits is `set(<NAME> ...)`,
    # so the set of names is a property of the file rather than of anyone's
    # memory. Parsing it cannot fall behind a producer that adds a name; a list
    # can, and did, three times.
    file(READ "${_knobs}" _frag_text)
    string(REGEX MATCHALL "set\\(([A-Za-z_][A-Za-z0-9_]*)" _frag_sets "${_frag_text}")
    foreach(_hit IN LISTS _frag_sets)
        string(REGEX REPLACE "^set\\(" "" _v "${_hit}")
        if(DEFINED ${_v})
            set(${_v} "${${_v}}" PARENT_SCOPE)
        endif()
    endforeach()
endfunction()

# _nros_west_leaf_sizing()
#
# Issue 1662 -- a standalone Zephyr RUST leaf (`examples/zephyr/rust/*`) calls
# no `nano_ros_entry()`, so the two producers an ENTRY image has on this road
# -- the entity-inventory fragment `_nros_load_derived_entity_inventory()`
# reads, and the sizing descriptor `_nros_load_west_sizing_descriptor()` names
# to cargo -- never ran for it, and its pools stayed at Kconfig / crate
# defaults although the metadata probe answers for its node package.
#
# `nros dev image west-leaf-sizing` is the ONE derivation for both lanes: it writes
# the fragment at the path rung 3 already loads (so the resolver gains a
# SOURCE, not a second ladder) and the descriptor under this build dir, both
# from one inventory over the leaf's probe sidecars. It prints nothing for an
# application that is not such a leaf (an entry image, a C/C++ leaf), and then
# this function changes nothing.
#
# Runs BEFORE the fragment loader, synchronously: the sidecars exist before
# west runs (`nros configure` wrote them), so unlike an entry's producer there is no
# later-in-this-configure lag to settle. Every file it read is a configure
# dependency, so a probe that changes re-runs this.
function(_nros_west_leaf_sizing)
    set(NROS_WEST_LEAF_DESCRIPTOR "" CACHE INTERNAL
        "issue 1662: a standalone Zephyr Rust leaf's sizing descriptor")
    # Issue 2086 -- a C/C++ application with a `system.toml` is a leaf too:
    # the verb sizes it from its `[[component]] entities` (or its census) and
    # prints nothing for one that declares none.
    if(NOT EXISTS "${APPLICATION_SOURCE_DIR}/system.toml")
        return()
    endif()
    nros_resolve_cli(_nros OPTIONAL CONTEXT "_nros_west_leaf_sizing")
    if(NOT _nros OR NOT EXISTS "${_nros}")
        # History: issues 1662, 2086.
        message(STATUS
            "nros: standalone leaf sizes NOT derived -- no nros CLI "
            "(build it with `./scripts/bootstrap.sh`; contributors: `just setup-cli`); "
            "pools stay at Kconfig / crate defaults")
        return()
    endif()
    # Issue 2086 -- a leaf that sizes from its census had it taken by the
    # module's pre-Kconfig hook (`nros_image_kconfig.cmake`), which needs it
    # first: the census also decides the parameter store's Kconfig axis.
    # The fragment and descriptor it writes outlive this configure, so a
    # rebuilt CLI must re-run it (issue 1018).
    nros_codegen_tool_reconfigure("${_nros}")
    nros_detect_rust_target()
    nros_entity_inventory_knobs_file(_knobs)
    set(_args ws west-leaf-sizing
        --leaf "${APPLICATION_SOURCE_DIR}"
        --build-dir "${CMAKE_BINARY_DIR}"
        --output-cmake "${_knobs}"
        --nano-ros-path "${NROS_REPO_DIR}")
    if(NROS_RUST_TARGET)
        list(APPEND _args --target-triple "${NROS_RUST_TARGET}")
    endif()
    # phase-481 W3 -- the image this configure builds. A leaf states one image
    # per RMW (`-DNROS_IMAGE=zephyr_xrce`), and the descriptor speaks for the
    # backend that links, so it must be THAT image's, never the default's.
    if(DEFINED NROS_IMAGE AND NOT NROS_IMAGE STREQUAL "")
        list(APPEND _args --image "${NROS_IMAGE}")
    endif()
    execute_process(
        COMMAND "${_nros}" ${_args}
        OUTPUT_VARIABLE _out
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _rc EQUAL 0)
        # History: issue 1662.
        nros_cli_failure(_why "${_rc}" "${_err}")
        message(FATAL_ERROR
            "nros: `nros dev image west-leaf-sizing` failed for ${APPLICATION_SOURCE_DIR}, "
            "${_why}")
    endif()
    if(NOT _err STREQUAL "")
        message(STATUS "nros: west-leaf-sizing: ${_err}")
    endif()
    nros_cli_rows(_row "${_out}")  # issue 2200: never through a cmake list
    foreach(_i IN LISTS _row_INDICES)
        set(_line "${_row_${_i}}")
        if(_line MATCHES "^input (.+)$")
            set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${CMAKE_MATCH_1}")
        elseif(_line MATCHES "^NROS_SIZING_DESCRIPTOR=(.+)$")
            set(NROS_WEST_LEAF_DESCRIPTOR "${CMAKE_MATCH_1}" CACHE INTERNAL
                "issue 1662: a standalone Zephyr leaf's sizing descriptor")
        elseif(_line MATCHES "^basis (.+)$")
            set(_basis "${CMAKE_MATCH_1}")
        endif()
    endforeach()
    # The verb names what it read: a Rust leaf's probe sidecars, or a C/C++
    # leaf's `[[component]] entities` / census (issue 2086).
    if(_basis)
        # History: issues 1662, 2086.
        message(STATUS
            "nros: standalone leaf -- entity inventory from its ${_basis}")
        # phase-530 W4 (RFC-0120 D5) -- this IS the leaf's answer, written
        # before every reader from configure's own inputs. The readers read it
        # as a seed, and the standalone composer (`NanoRosNodeRegister.cmake`),
        # which cannot see a census, stands down rather than overwrite it (it
        # did, every pass, which is what kept the talker from converging).
        nros_promise_seeded("${_knobs}" "`nros dev image west-leaf-sizing` (${_basis})")
        set_property(GLOBAL PROPERTY NROS_ENTITY_INVENTORY_LEAF_SIZED "${_basis}")
        # phase-530 W6 (RFC-0120 D7) -- the census it read stays current
        # through a build edge, and its digest (the `input` row above) moves
        # only when the entities do.
        if(_basis STREQUAL "census")
            nros_census_step(CLI "${_nros}" LEAF "${APPLICATION_SOURCE_DIR}")
        endif()
    endif()
endfunction()

# _nros_load_west_sizing_descriptor()
#
# Issue 1407 -- read the fragment `nros_sizing_descriptor_record_for_west()`
# wrote on the previous pass, and resolve `NROS_SIZING_DESCRIPTOR` from it.
#
# Resolved as a knob, so it joins `NROS_RESOLVED_KNOBS` and rides the C lane's
# command like every other one (issue 0460). Rung 1 still wins: a descriptor
# path exported by a caller is theirs. Only a path to a file that EXISTS is
# forwarded -- a named descriptor that is not there is an error in every
# consumer (RFC-0100 D6), and the fragment can outlive the file it names.
#
# phase-439 W6 -- the path is FIXED (`nros_sizing_descriptor_west_cargo_path`),
# so on a clean build dir this pass can name it before the entry has written
# it; cargo reads the content at build time. Only the one-or-none DECISION is
# still the entry's, and the default written here when no fragment exists yet
# is the entry's own text for the likely answer, so a configure that agrees
# arms nothing:
#
#   * `nros build`'s resolve phase is in front of the configure
#     (`nros_resolved_dir`) and no standalone leaf answered -- "named". That is
#     the road that writes a descriptor.
#   * anything else (a bare `west build`, a standalone Rust leaf) -- "none",
#     which is what this function forwarded before W6.
#
# phase-530 W3 (issue 2233) -- a Rust west image has no entry to decide, so
# `nros build` decides for it before the configure and writes the decision
# into the resolve directory (`resolved-sizing.cmake`). That decision is taken
# on every configure (`nros_sizing_descriptor_west_decide`), never defaulted.
#
# A "named" decision whose file still does not exist when the configure ends
# -- no entry ran, or the entry named none -- is taken back by the deferred
# `nros_sizing_descriptor_west_arm_backstop`, which records "none" and has the
# promise check stop the configure, so cargo is never handed a file that is not
# there (RFC-0100 D6).
function(_nros_load_west_sizing_descriptor)
    nros_sizing_descriptor_west_fragment(_frag)
    nros_resolved_dir(_resolved)
    get_property(_configured GLOBAL PROPERTY NROS_CONFIGURED_CURRENT)
    if(NOT "${_resolved}" STREQUAL "" AND EXISTS "${_resolved}/resolved-sizing.cmake")
        # phase-530 W3 (issue 2233) -- `nros build` decided for a Zephyr west
        # RUST image, which has no entry to decide in its configure. TAKEN on
        # every configure; nothing later revisits it, so it is also the
        # promise when `nros configure` is in front.
        nros_sizing_descriptor_west_decide("${_resolved}" "${NROS_WEST_LEAF_DESCRIPTOR}")
        if(_configured)
            nros_promise_seeded("${_frag}" "the resolve phase's decision for a Rust west image")
        endif()
    elseif(_configured)
        # phase-530 W4 (RFC-0120 D5) -- `nros configure` is in front of this
        # configure, so the decision is made from ITS facts, every configure,
        # and held as a promise: an entry that decides otherwise fails the
        # configure instead of arming another one.
        #
        # "named" only where a C/C++ ENTRY will run (`nano_ros_entry()`, the
        # writer): a generated workspace application that is not a Rust entry.
        # A standalone leaf names its own descriptor or none, and a Rust entry
        # runs no entry -- the "named" default used to wait for a writer it never
        # had, and the backstop took it back one pass later (issue 2233).
        if(NOT DEFINED NROS_IMAGE_SYSTEM_DIR OR "${NROS_IMAGE_SYSTEM_DIR}" STREQUAL ""
           OR "${NROS_IMAGE_LANGUAGE}" STREQUAL "rust")
            set(_resolved "")
        endif()
        nros_sizing_descriptor_west_default("${_resolved}" "${NROS_WEST_LEAF_DESCRIPTOR}")
        nros_promise_seeded("${_frag}" "the module's decision from `nros configure`'s answer")
    else()
        # Written rather than skipped, for the reason the bounds loader gives:
        # it is registered as a configure dependency below, and a ninja input
        # with no producing rule is a hard error at load. It is THIS configure's
        # default, not an earlier configure's answer (the promise check's kind).
        nros_sizing_descriptor_west_default_if_absent(
            "${_resolved}" "${NROS_WEST_LEAF_DESCRIPTOR}")
    endif()
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_frag}")
    nros_promise_read("${_frag}")
    include("${_frag}")
    if(NOT NROS_SIZING_DESCRIPTOR_FOR_CARGO STREQUAL "")
        message(STATUS
            "nros: sizing descriptor named to cargo -- ${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
        _nros_resolve_knob(NROS_SIZING_DESCRIPTOR "${NROS_SIZING_DESCRIPTOR_FOR_CARGO}" derived)
        if(NOT EXISTS "${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
            nros_sizing_descriptor_west_arm_backstop("${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
        endif()
    elseif(NOT NROS_WEST_LEAF_DESCRIPTOR STREQUAL ""
           AND EXISTS "${NROS_WEST_LEAF_DESCRIPTOR}")
        # Issue 1662 -- no entry named one, and this is a standalone leaf
        # whose descriptor `_nros_west_leaf_sizing()` just wrote.
        # History: issues 1662, 2086.
        message(STATUS
            "nros: sizing descriptor named to cargo -- ${NROS_WEST_LEAF_DESCRIPTOR} "
            "(standalone leaf)")
        _nros_resolve_knob(NROS_SIZING_DESCRIPTOR "${NROS_WEST_LEAF_DESCRIPTOR}" derived)
    endif()
endfunction()

# _nros_kconfig_statement(<env_name> <out_var>)
#
# Where a knob's Kconfig value was stated, for a message. `nros configure`
# writes each stated knob into `<build>/nros/Kconfig.from-system-toml` under a
# comment naming its row (`# knobs entity.max_liveliness = 8
# (ENTITY_MAX_LIVELINESS)`). Such a knob has no prompt, so a .conf line for it
# is an error: name the row instead. A knob with no row there (an application
# with no system.toml) was stated in Kconfig itself.
function(_nros_kconfig_statement env_name out_var)
    set(${out_var} "Kconfig (CONFIG_${env_name} in a .conf fragment or -D)" PARENT_SCOPE)
    set(_kgen "${CMAKE_BINARY_DIR}/nros/Kconfig.from-system-toml")
    if(NOT EXISTS "${_kgen}")
        return()
    endif()
    string(REGEX REPLACE "^NROS_" "" _id "${env_name}")
    file(STRINGS "${_kgen}" _rows REGEX "^# .* \\(${_id}\\)$")
    list(LENGTH _rows _n)
    if(NOT _n EQUAL 1)
        return()
    endif()
    string(REGEX REPLACE "^# (.*) \\(${_id}\\)$" "\\1" _row "${_rows}")
    set(${out_var} "the image's settings (${_row})" PARENT_SCOPE)
endfunction()

# _nros_compare_stated_to_derived(<env_name> <stated> <rung> <derived_var> <source>)
#
# phase-478 D2 (landed with phase-474 I5): a stated value of a DERIVABLE knob
# is compared with what this image's inventory derives, and the comparison is
# said. Below the derivation is a WARNING naming the knob, both numbers and the
# rung that stated it -- the image will run out of that pool where the inventory
# says it needs more. Above is a STATUS line (the over-provision is visible and
# reviewable); equal is a STATUS line suggesting the stated line be deleted.
# Never a refusal: the stated value still wins (an image may know better, e.g.
# entities created only by application code the inventory cannot see). No
# derivation, or a non-numeric value on either side: nothing to compare, silent.
# _nros_derived_composition(<derived_var> <out_var>)
#
# phase-478 D3 -- " (25 = 4 node tokens + ...)" when the entity inventory
# published the arithmetic behind `<derived_var>` (`NROS_COMPOSITION_<knob>`,
# beside the `NROS_DERIVED_<knob>` it explains), else "". A bare derived number
# is one nobody can check; the island recorded its liveliness pool as 25 with a
# formula from a different image.
function(_nros_derived_composition derived_var out_var)
    string(REPLACE "NROS_DERIVED_" "NROS_COMPOSITION_" _cv "${derived_var}")
    if(DEFINED ${_cv} AND NOT "${${_cv}}" STREQUAL "")
        set(${out_var} " (${${_cv}})" PARENT_SCOPE)
    else()
        set(${out_var} "" PARENT_SCOPE)
    endif()
endfunction()

function(_nros_compare_stated_to_derived env_name stated rung derived_var source)
    if(NOT DEFINED ${derived_var})
        return()
    endif()
    set(_derived "${${derived_var}}")
    if(NOT "${stated}" MATCHES "^[0-9]+$" OR NOT "${_derived}" MATCHES "^[0-9]+$")
        return()
    endif()
    _nros_derived_composition(${derived_var} _comp)
    if(stated LESS _derived)
        # History: phase-478 D2.
        message(WARNING
            "nros: ${env_name}=${stated}, stated by ${rung}, is BELOW the "
            "${_derived} this image's ${source} derives${_comp}. The stated value wins, "
            "so the image is sized short of what its own inventory says it "
            "needs. Delete the stated line to take the derivation, or raise it.")
    elseif(stated GREATER _derived)
        message(STATUS
            "nros: ${env_name}=${stated}, stated by ${rung}, is above the "
            "${_derived} this image's ${source} derives${_comp} (over-provisioned by "
            "the difference).")
    else()
        message(STATUS
            "nros: ${env_name}=${stated}, stated by ${rung}, equals what this "
            "image's ${source} derives; the stated line can be deleted.")
    endif()
endfunction()

# _nros_resolve_derivable_knob(<env_name> <kconfig_value> <derived_var>
#                              [<source-name> <reason-file>])
#
# `_nros_resolve_knob` plus rungs 3 and 4 of the ladder above. Use it for a knob
# whose Kconfig option documents `-1` as "derive"; a plain knob keeps
# `_nros_resolve_knob`.
#
# The two optional trailing arguments name WHICH inventory derived the value and
# where its refusal reason is written. They default to the message-bound
# inventory, which was the only one when this function was written; phase-403 W9
# added the ENTITY inventory as a second producer on the same ladder. Naming the
# source in the status line is not cosmetic -- "no value stated and none
# derivable" pointing at the wrong file is a user reading a REASON that explains
# a different refusal.
function(_nros_resolve_derivable_knob env_name kconfig_value derived_var)
    set(_src "message-bound inventory")
    set(_reason_file "${CMAKE_BINARY_DIR}/nros/message_bound_knobs.cmake")
    if(ARGC GREATER 3)
        set(_src "${ARGV3}")
    endif()
    if(ARGC GREATER 4)
        set(_reason_file "${ARGV4}")
    endif()
    if(NOT "${kconfig_value}" STREQUAL "${NROS_KNOB_DERIVE_SENTINEL}")
        # Someone stated a number. It wins over the derivation, in both
        # directions: that is what "a derived value is a DEFAULT" means. But
        # not in silence any more (phase-478 D2, landed with phase-474 I5):
        # the island's stated liveliness demand of 32 went 26 short of the
        # derivation the day `params:` was declared, and nothing said so.
        _nros_kconfig_statement(${env_name} _stated_in)
        _nros_compare_stated_to_derived(${env_name} "${kconfig_value}"
            "${_stated_in}" ${derived_var} "${_src}")
        _nros_resolve_knob(${env_name} "${kconfig_value}")
        return()
    endif()
    _nros_knob_env(${env_name} _env_value _env_from)
    if(NOT _env_value STREQUAL ""
       OR "${env_name}" IN_LIST NROS_IMAGE_ENV_ROWS)
        # Rung 1 still outranks rung 3, and so does an `[image.<id>] env` row
        # with no Kconfig symbol (phase-481 W1). `_nros_resolve_knob` picks the
        # stating rung and prints it; give it the derived value (or the
        # sentinel) as the thing being overridden so the message names the
        # real loser.
        if(NOT _env_value STREQUAL "")
            # phase-474 I5: a stated value below its derivation warns; an
            # `[image.<id>] env` row with no value here has nothing to compare.
            _nros_compare_stated_to_derived(${env_name} "${_env_value}"
                "the environment (${_env_from})" ${derived_var} "${_src}")
        endif()
        _nros_resolve_knob(${env_name} "${${derived_var}}")
        return()
    endif()
    if(DEFINED ${derived_var} AND NOT "${${derived_var}}" STREQUAL "")
        _nros_derived_composition(${derived_var} _comp)
        message(STATUS
            "nros: ${env_name}=${${derived_var}}${_comp} DERIVED from this image's "
            "${_src} (nothing in Kconfig or the environment states one)")
        _nros_resolve_knob(${env_name} "${${derived_var}}" derived)
        return()
    endif()
    # Rung 4. Deliberately NOT resolved: an unforwarded knob leaves the reading
    # build script on its own literal default, which is the one place that
    # literal is written.
    message(STATUS
        "nros: ${env_name} left to its crate default -- no value stated and "
        "none derivable (see the refusal reason in ${_reason_file})")
endfunction()

# =============================================================================
# nros_resolve_knobs()
#
# Resolve every knob for the selected backend. Must run BEFORE any consumer —
# zephyr/CMakeLists.txt calls it ahead of the backend modules, because
# nros_rmw_zenoh.cmake emits its compile definitions at include time.
# =============================================================================
function(nros_resolve_knobs)
    # Drop last configure's list AND every value it names. The per-knob values
    # are NOT all overwritten: `_nros_resolve_derivable_knob`'s rung 4 resolves
    # nothing on purpose, so a knob that was stated or derived last configure
    # and is neither now kept its old `NROS_RESOLVED_<knob>` CACHE INTERNAL
    # value, and every reader took it as this configure's answer. Measured
    # (issue 1253): build-cortex-m-c-talker-zenoh logged "NROS_RMW_SUBSCRIBER_SLOTS
    # left to its crate default" and then failed the phase-412 mutex floor "for
    # 8 subscribers" — the 8 was a 2026-08-28 configure's. Only a REUSED build
    # dir shows it, which is every incremental fixture build.
    #
    # Enumerated from the CACHE, not from `NROS_RESOLVED_KNOBS`: the list is
    # unset at the top of every configure, so a configure that dies after this
    # point (that one did — the floor is a FATAL_ERROR) leaves per-knob values
    # in the cache with no list naming them, and a list-driven sweep would
    # clear nothing next time.
    #
    # Only INTERNAL entries: `_nros_resolve_knob` writes every value CACHE
    # INTERNAL, while `NROS_RESOLVED_DIR` shares the prefix and was a CALLER's
    # `-D` on the cmake/west handoff (retired by phase-530 W4 and read by
    # nothing now, but a build dir configured before still caches it) --
    # clearing it would discard an input, not a stale answer. Named as well.
    get_property(_nros_cache_vars GLOBAL PROPERTY CACHE_VARIABLES)
    foreach(_nros_cache_var IN LISTS _nros_cache_vars)
        # Issue 1549 -- a knob's recorded SOURCE goes with its value: a knob
        # that falls to rung 4 this configure must not keep last configure's
        # "derived".
        if((_nros_cache_var MATCHES "^NROS_RESOLVED_"
            OR _nros_cache_var MATCHES "^NROS_KNOB_SOURCE_")
           AND NOT _nros_cache_var STREQUAL "NROS_RESOLVED_DIR")
            get_property(_nros_cache_type CACHE ${_nros_cache_var} PROPERTY TYPE)
            if(_nros_cache_type STREQUAL "INTERNAL")
                unset(${_nros_cache_var} CACHE)
            endif()
        endif()
    endforeach()

    # phase-403 W8 (issue 0940) -- the size knobs' rung-3 values, if this image
    # has an inventory to derive them from. Loaded once, before any resolution,
    # so every `_nros_resolve_derivable_knob` below reads the same answer.
    _nros_load_derived_message_bounds()
    if(NROS_MESSAGE_BOUNDS_STATUS STREQUAL "derived")
        message(STATUS
            "nros: size knobs may derive from this image's message-bound "
            "inventory; a Kconfig or environment value still wins")
    endif()

    # phase-403 W9 (issue 0965) -- the COUNT knobs' rung-3 value, from the
    # entity inventory. Same shape, same lag, different question. Issue 1662 --
    # a standalone Rust leaf writes that fragment (and its descriptor) first.
    _nros_west_leaf_sizing()
    _nros_load_derived_entity_inventory()
    if(NROS_ENTITY_INVENTORY_STATUS STREQUAL "derived")
        message(STATUS
            "nros: NROS_EXECUTOR_MAX_CBS may derive from this image's entity "
            "inventory (${NROS_ENTITY_INVENTORY_ENTITY_TOTAL} entities declared, "
            "${NROS_DERIVED_EXECUTOR_MAX_CBS} of them claim a callback slot); "
            "a Kconfig or environment value still wins")
    endif()

    # Issue 1407 -- the SIZING DESCRIPTOR, named to cargo. This road writes one
    # (`nano_ros_entry()` -> `nros_sizing_descriptor_from_model`) and used to
    # name none, so every descriptor-first consumer fell to the `NROS_DECLARED_*`
    # carriers resolved around this call. Same lag and same loader shape as the
    # two inventories above: the entry records the one-or-none decision after
    # this has run, and the promise check holds it to the module's decision.
    _nros_load_west_sizing_descriptor()

    # phase-412 W1 -- the SESSION pools, on the same ladder and with the same
    # fallback. These are what the ZENOH SESSION sizes its tables from, not what
    # the executor sizes its slots from, so they count publishers (which claim
    # no callback slot) and they add the entities a declared action opens
    # without declaring.
    #
    # Verified against the shim before wiring, not assumed: ZenohSubscriber::new
    # has exactly ONE caller, and the graph cache and liveliness tokens have
    # their own storage rather than sharing the subscriber pool -- so there is
    # no shim addend to carry here.
    # phase-581 W7 (RFC-0140 D3) -- these are the entity DEMAND rows
    # (`entity.max_*`, CONFIG_NROS_ENTITY_MAX_*); the zenoh pools below are
    # carriers derived from them through the floor, with no Kconfig symbol.
    #
    # Written out rather than looped: the knob is NROS_ENTITY_MAX_SUBSCRIBERS
    # and the derived variable is NROS_DERIVED_MAX_SUBSCRIBERS, so a loop that
    # builds `NROS_DERIVED_${_pool}` produces
    # NROS_DERIVED_NROS_ENTITY_MAX_SUBSCRIBERS, which names nothing. It
    # resolves EMPTY rather than failing, the empty reaches
    # zpico.c, and the diagnostic is
    #     error: flexible array member not at end of struct
    # on a struct nobody edited. Spelling both names in full is the point.
    _nros_resolve_derivable_knob(NROS_ENTITY_MAX_SUBSCRIBERS
        "${CONFIG_NROS_ENTITY_MAX_SUBSCRIBERS}" NROS_DERIVED_MAX_SUBSCRIBERS
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    _nros_resolve_derivable_knob(NROS_RMW_SUBSCRIBER_SLOTS
        "${CONFIG_NROS_RMW_SUBSCRIBER_SLOTS}" NROS_DERIVED_RMW_SUBSCRIBER_SLOTS
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    _nros_resolve_derivable_knob(NROS_ENTITY_MAX_PUBLISHERS
        "${CONFIG_NROS_ENTITY_MAX_PUBLISHERS}" NROS_DERIVED_MAX_PUBLISHERS
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    _nros_resolve_derivable_knob(NROS_ENTITY_MAX_QUERYABLES
        "${CONFIG_NROS_ENTITY_MAX_QUERYABLES}" NROS_DERIVED_MAX_QUERYABLES
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    # phase-412 W2 -- the LIVELINESS pool: every token this session declares,
    # which the inventory already counts (the session pools above plus node
    # names and service clients). Resolved beside its siblings rather than in
    # the zenoh block below so a non-zenoh image still resolves what the
    # fragment derived, which is what `check-knob-delivery` compares.
    _nros_resolve_derivable_knob(NROS_ENTITY_MAX_LIVELINESS
        "${CONFIG_NROS_ENTITY_MAX_LIVELINESS}" NROS_DERIVED_MAX_LIVELINESS
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    # phase-412 -- the POSIX mutex pool bounds the subscriber count, and nothing
    # said so until an island image spent days failing at the eleventh
    # subscription.
    #
    # zenoh-pico's Zephyr port creates one pthread mutex per subscriber sync
    # group (`_z_declare_subscriber` -> `_z_sync_group_create` ->
    # `_z_sync_group_state_create` -> `pthread_mutex_init`), and Zephyr's POSIX
    # mutex pool is STATIC. Past it, pthread_mutex_init fails, and the failure
    # reaches the application as an opaque -100 "transport error" naming
    # nothing, on a board whose console is not wired.
    #
    # The FIXED share is not derived. The remaining consumers are zenoh-pico's
    # own (session mutexes, liveliness subscribers, fifo/ring channels, the
    # scheduler, cancellation tokens), so a derivation would encode that crate's
    # internal structure into this build and break silently whenever upstream
    # adds a sync group. A floor with a measured constant is honest about being
    # a bound rather than a model. What IS derived is the pool's Kconfig
    # DEFAULT: the module hook states this same floor before Kconfig runs
    # (`nros_zpico_pthread_pools.cmake`), so an image that hand-sets no count
    # gets one that grows with its entities, and this refuses an explicit conf
    # line below it.
    #
    # MEASURED on mr-canhubk344, 2026-09-04: 10 subscribers boot at 32, 11 fail
    # at 32 and boot at 64. One mutex per subscriber, so the fixed overhead is
    # 22. The +4 is headroom for a subscriber added without re-measuring.
    if(CONFIG_NROS_RMW_ZENOH AND DEFINED NROS_RESOLVED_NROS_RMW_SUBSCRIBER_SLOTS
       AND NOT "${NROS_RESOLVED_NROS_RMW_SUBSCRIBER_SLOTS}" STREQUAL "")
        set(_nros_zpico_mutex_overhead ${NROS_ZPICO_MUTEX_FIXED_SUBS})
        math(EXPR _nros_mutex_floor
             "${NROS_RESOLVED_NROS_RMW_SUBSCRIBER_SLOTS} + ${_nros_zpico_mutex_overhead} + ${NROS_ZPICO_PTHREAD_HEADROOM}")
        # phase-432 W3.1 — why the zenoh leaves SAID 64 and not 32 (history:
        # since the pools' defaults are derived, an image with a resolve
        # hand-sets neither count).
        #
        # 32 was ONE constant hand-copied into 31 `prj-zenoh.conf` leaves,
        # against a floor this file COMPUTES. It caps an image at 6 subscriber
        # slots, and images outgrew it: the 8-slot ones stop here asking for
        # 34, so every one of those leaves was one entity away from the same
        # stop. 64 is the next value MEASURED to work (11 subscribers fail at
        # 32 and boot at 64, above) and covers 38 slots.
        #
        # It CANNOT be hoisted into a shared board fragment, which is the
        # obvious way to say it once: those merge LAST-WINS
        # (`zephyr-fixture-leaves.sh` appends `conf_tail`), so a shared 64
        # would clobber the cyclonedds leaves 256/2048 DOWNWARD — issue 0876
        # in reverse. The leaves are RMW-specific and this floor is not, so the
        # value belongs where the RMW overlay is.
        if(DEFINED CONFIG_MAX_PTHREAD_MUTEX_COUNT
           AND CONFIG_MAX_PTHREAD_MUTEX_COUNT LESS _nros_mutex_floor)
            message(FATAL_ERROR
                "CONFIG_MAX_PTHREAD_MUTEX_COUNT=${CONFIG_MAX_PTHREAD_MUTEX_COUNT} is too "
                "small for ${NROS_RESOLVED_NROS_RMW_SUBSCRIBER_SLOTS} subscribers.\n"
                "\n"
                "  need at least ${_nros_mutex_floor}"
                " = ${NROS_RESOLVED_NROS_RMW_SUBSCRIBER_SLOTS} subscribers"
                " + ${_nros_zpico_mutex_overhead} zenoh-pico fixed + 4 headroom\n"
                "\n"
                "zenoh-pico takes one pthread mutex per subscriber sync group and "
                "Zephyr's POSIX mutex pool is static. Past it pthread_mutex_init "
                "fails, and by the time that crosses the C ABI it is an opaque "
                "-100 transport error that names nothing.\n"
                "\n"
                "Set CONFIG_MAX_PTHREAD_MUTEX_COUNT=${_nros_mutex_floor} or higher, or delete "
                "the line: for an image nros configure resolved, the module derives the "
                "pool's default from its entities.")
        endif()
    endif()

    # phase-412 W2 -- one node per declared component. The one under-count is a
    # bridge, whose two nodes are runtime strings declared nowhere; that path
    # now names this knob when the table fills, which is what makes deriving it
    # safe rather than hopeful.
    # phase-403 step 3 -- the ARENA sums over what the image DECLARES, and the
    # byte arithmetic lives in nros-node's build.rs (it knows rx_buf and the
    # target's pointer width; this file knows neither). So the COUNTS travel
    # and the bytes stay put.
    #
    # These are not Kconfig symbols, so `$DOTCONFIG` cannot carry them and the
    # cargo env is the only route -- `nros_set_cargo_env_from_kconfig` exports
    # every name in NROS_RESOLVED_KNOBS, so resolving them here is what makes
    # them reachable. Forwarding a count the inventory did not publish would be
    # WORSE than not forwarding it: build.rs treats a missing count as "nobody
    # declared" and keeps the old worst case, while a zero would sum an arena
    # too small for entities that exist.
    # Spelled out, not looped. A computed name (`NROS_ENTITY_COUNT_${_kind}`)
    # is invisible to `check-kconfig-knob-forwarding`, which reads this file
    # statically: it saw the literal prefix as a forwarded knob no build script
    # reads, and failed. It is the same lesson a computed `NROS_DERIVED_${_pool}`
    # taught one wave earlier, where cmake resolved the built-up name to EMPTY
    # and the knob silently took a default. Knob names are written in full.
    if(DEFINED NROS_ENTITY_COUNT_SUBSCRIPTION AND
       NOT "${NROS_ENTITY_COUNT_SUBSCRIPTION}" STREQUAL "")
        _nros_resolve_knob(NROS_ENTITY_COUNT_SUBSCRIPTION
            "${NROS_ENTITY_COUNT_SUBSCRIPTION}")
        _nros_resolve_knob(NROS_ENTITY_COUNT_TIMER
            "${NROS_ENTITY_COUNT_TIMER}")
        _nros_resolve_knob(NROS_ENTITY_COUNT_SERVICE_SERVER
            "${NROS_ENTITY_COUNT_SERVICE_SERVER}")
        _nros_resolve_knob(NROS_ENTITY_COUNT_ACTION_CLIENT
            "${NROS_ENTITY_COUNT_ACTION_CLIENT}")
        _nros_resolve_knob(NROS_ENTITY_COUNT_ACTION_SERVER
            "${NROS_ENTITY_COUNT_ACTION_SERVER}")
        # Issue 0810 -- both claim an arena entry, and the model that summed
        # only the five above priced every service client and guard
        # condition at zero.
        _nros_resolve_knob(NROS_ENTITY_COUNT_SERVICE_CLIENT
            "${NROS_ENTITY_COUNT_SERVICE_CLIENT}")
        _nros_resolve_knob(NROS_ENTITY_COUNT_GUARD_CONDITION
            "${NROS_ENTITY_COUNT_GUARD_CONDITION}")
    endif()
    # Issue 1485 -- the APPLICATION's share of the queryable table this
    # function resolves from NROS_DERIVED_MAX_QUERYABLES above. nros-rmw-zenoh
    # gives the rest of the table to the runtime's parameter and lifecycle
    # services at their own ring geometry, and it can only do that subtraction
    # when it knows this number. The CMake road reads the same answer off the
    # sizing descriptor (`[image] service_server_queryables`); this line is the
    # resolver's own, and without it the builtin inbox of every Zephyr image
    # was sized and then allocated zero times.
    if(DEFINED NROS_ENTITY_APP_QUERYABLES AND
       NOT "${NROS_ENTITY_APP_QUERYABLES}" STREQUAL "")
        _nros_resolve_knob(NROS_ENTITY_APP_QUERYABLES
            "${NROS_ENTITY_APP_QUERYABLES}")
    endif()
    # The transient-local retention pool's DEMAND -- the other half of the
    # cache queryables NROS_DERIVED_MAX_QUERYABLES already counts -- reaches
    # nros-rmw-zenoh through the sizing descriptor this entry names (issue
    # 1407). Issue 1649 retired the `NROS_DECLARED_TL_PUBLISHERS` forward that
    # used to sit here (the Autoware Safety Island's latched publishers were
    # the reason it existed): zero-diff with it dropped on a west image.

    # issue 1227 / phase-403 step 2 -- the DEPTHS, forwarded to the lane that
    # was emitted for them. `NanoRosEntityInventory.cmake` has published these
    # since step 2 and nothing consumed them, so `nros-node`'s build script
    # billed every subscription at the ROS default depth of 10 even on an image
    # whose code states `QoS(1)` at every call site. On the reference island
    # that is 207,096 bytes of arena against 71,664.
    #
    # Both names or neither: build.rs refuses to size from depth unless the
    # UNDECLARED count is present and zero, so a half-forwarded pair reads as
    # "nobody declared" and keeps the worst case rather than summing an arena
    # too small for endpoints that exist.
    #
    # Spelled out, not looped, for the reason the block above states.
    # phase-454 W2 -- the presence test is on the count this block FORWARDS.
    # It used to read the broad `NROS_ENTITY_UNDECLARED_DEPTH_COUNT` while
    # handing the lane the subscription-scoped one; the two are published
    # together so nothing moved, but a guard on a variable other than the one it
    # guards is how a half-forwarded pair survives a review.
    if(DEFINED NROS_ENTITY_DECLARED_DEPTHS AND
       NOT "${NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION}" STREQUAL "")
        # `;` is cmake's LIST separator, and the cargo env is a flat string:
        # forwarding the raw value delivers only its first element -- measured,
        # the lane received one triple of eleven and sized from the worst case
        # while every knob looked present. Commas cross the boundary intact;
        # build.rs splits on either.
        string(REPLACE ";" "," _nros_declared_depths
            "${NROS_ENTITY_DECLARED_DEPTHS}")
        _nros_resolve_knob(NROS_ENTITY_DECLARED_DEPTHS
            "${_nros_declared_depths}")
        _nros_resolve_knob(NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION
            "${NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION}")
    endif()

    # issue 1255 -- the OTHER half of the per-subscription price. The triples
    # above carry a TYPE and a depth; this carries each type's own receive
    # bound, so `subs_arena` can charge a subscription for what it receives
    # rather than for the largest thing this image receives anywhere. On the
    # reference island that is eleven slots billed at the 880-byte class while
    # most of them carry small control/status messages.
    #
    # It is the message-bound inventory's JOIN (`NanoRosMessageBounds.cmake`)
    # that produces it, so it is in scope here for the same reason
    # NROS_DERIVED_SUBSCRIBER_BUFFER_SIZE is: `_nros_load_derived_message_bounds()`
    # ran at the top of `nros_resolve_knobs`.
    #
    # On the DERIVABLE ladder, with the sentinel passed literally, because
    # there is no `CONFIG_NROS_SUBSCRIBED_TYPE_BOUNDS` -- a per-type table is
    # not a number a person states, so the Kconfig rung is permanently "nobody
    # stated". Every other rung still applies: an environment value wins, an
    # absent derivation leaves the knob unresolved and build.rs keeps the
    # image-wide bound for every type (which is what every subscription was
    # billed before this, so absence reproduces the old number exactly).
    #
    # It also has to be THIS call and not `_nros_resolve_knob`, because the
    # resolver road is HARVESTED from `_nros_resolve_derivable_knob` call sites
    # (`check-knob-delivery.py::resolver_road`) -- a fact delivered by any other
    # spelling is invisible to `check-declared-fact-carriers`, which is the gate
    # that answers "is this wire connected at all".
    #
    # The `;` -> `,` conversion happens IN PLACE on the derived variable rather
    # than into a second name: the call site must spell the fact's own name for
    # that harvest to see it. cmake's list separator does not survive into a
    # flat cargo environment value, and delivering only the first pair would
    # price ten subscriptions of eleven at the fallback while the knob looked
    # present -- measured once already on the depths above.
    if(DEFINED NROS_DERIVED_SUBSCRIBED_TYPE_BOUNDS)
        string(REPLACE ";" "," NROS_DERIVED_SUBSCRIBED_TYPE_BOUNDS
            "${NROS_DERIVED_SUBSCRIBED_TYPE_BOUNDS}")
    endif()
    _nros_resolve_derivable_knob(NROS_SUBSCRIBED_TYPE_BOUNDS
        "${NROS_KNOB_DERIVE_SENTINEL}" NROS_DERIVED_SUBSCRIBED_TYPE_BOUNDS)

    _nros_resolve_derivable_knob(NROS_EXECUTOR_MAX_NODES
        "${CONFIG_NROS_EXECUTOR_MAX_NODES}" NROS_DERIVED_EXECUTOR_MAX_NODES
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    # issue 1198 -- the executor's OTHER fixed table, on the same ladder and
    # from the same inventory. Resolved HERE, beside its sibling, rather than
    # down in the nros-node block where a plain `_nros_resolve_knob` used to
    # sit: that call re-resolves from the raw Kconfig value, which is now the
    # `-1` DERIVE SENTINEL, and the sentinel would win as though someone had
    # stated it. Fourth instance of that shape in this file; the comment left
    # at the old site records the other three.
    _nros_resolve_derivable_knob(NROS_EXECUTOR_MAX_SC
        "${CONFIG_NROS_EXECUTOR_MAX_SC}" NROS_DERIVED_EXECUTOR_MAX_SC
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    # phase-496 W1 (issue 1471) -- the executor's contract-monitor tables, on
    # the same ladder and from the same inventory, which counts the rows from
    # the contract the entry bakes. Both Kconfig defaults are the `-1` DERIVE
    # sentinel, so these are the ONLY resolves of them in this file.
    _nros_resolve_derivable_knob(NROS_EXECUTOR_MAX_MONITORS
        "${CONFIG_NROS_EXECUTOR_MAX_MONITORS}" NROS_DERIVED_EXECUTOR_MAX_MONITORS
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    _nros_resolve_derivable_knob(NROS_EXECUTOR_MAX_AGE_MONITORS
        "${CONFIG_NROS_EXECUTOR_MAX_AGE_MONITORS}" NROS_DERIVED_EXECUTOR_MAX_AGE_MONITORS
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")

    # Zenoh transport tuning (zpico-sys build.rs + zpico.c defines).
    #
    # phase-412 W1 -- the three pool defines read NROS_RESOLVED_*, NOT the raw
    # CONFIG_ value. Those knobs default to the `-1` DERIVE sentinel now, and a
    # sentinel reaching zpico.c sizes a C array negative:
    #     error: size of array 'subscribers' is negative
    # which names neither the knob nor the sentinel. The resolution above must
    # therefore stay ABOVE this block; it was written below it first, and this
    # is what that cost.
    if(CONFIG_NROS_RMW_ZENOH)
        # issue 1015 — these three size C arrays; a derived 0 silences the
        # board with no diagnostic. Floored at the CONSUMER, because the same
        # derived numbers reach the XRCE pools where 0 is legal and load-bearing
        # (issue 1033). See `_nros_c_array_pool_floor` above.
        _nros_c_array_pool_floor(_nros_zpico_pubs
            "${NROS_RESOLVED_NROS_ENTITY_MAX_PUBLISHERS}" ZPICO_MAX_PUBLISHERS)
        _nros_c_array_pool_floor(_nros_zpico_subs
            "${NROS_RESOLVED_NROS_ENTITY_MAX_SUBSCRIBERS}" ZPICO_MAX_SUBSCRIBERS)
        _nros_c_array_pool_floor(_nros_zpico_qrys
            "${NROS_RESOLVED_NROS_ENTITY_MAX_QUERYABLES}" ZPICO_MAX_QUERYABLES)
        _nros_resolve_knob(NROS_ZENOH_MAX_PUBLISHERS "${_nros_zpico_pubs}")
        _nros_resolve_knob(NROS_ZENOH_MAX_SUBSCRIBERS "${_nros_zpico_subs}")
        _nros_resolve_knob(NROS_ZENOH_MAX_QUERYABLES "${_nros_zpico_qrys}")
        # The POSIX MUTEX and CONDITION-VARIABLE pools, for an image whose
        # entity inventory DERIVED its queryable table. zenoh-pico gives every
        # declared subscriber AND every declared queryable a callback-drop sync
        # group (`_z_declare_subscriber` / `_z_declare_queryable` ->
        # `_z_sync_group_create` -> `_z_sync_group_state_create`), which takes
        # one `pthread_mutex_init` and one `pthread_cond_init`. Both Zephyr
        # pools are static, and past either one the declaration fails and the
        # application sees -100 naming nothing.
        #
        # The mutex floor above counts subscribers only, which held while the
        # images it was measured on declared few queryables. A declared image
        # can now carry dozens (six parameter services per node, one cache
        # queryable per transient-local publisher), so for such an image the
        # floor is re-taken here with both terms, and the cond pool -- which
        # had no floor at all -- gets its own.
        #
        # MEASURED on the Autoware Safety Island under QEMU mps2/an385 (11
        # subscribers, 31 queryables; gdb on `pthread_cond_init` and on the
        # zpico declare-failure sites, 2026-09-25):
        #   * conds: one for the session's sync group, one in `zpico_open`,
        #     then exactly one per subscriber and per queryable. At the
        #     Kconfig default of 16 the 8th subscriber failed (pool 0x0000ffff).
        #   * mutexes: at 64 the 30th queryable failed with 11 subscribers and
        #     29 queryables declared and the pool full, so 24 are the rest of
        #     zenoh-pico's (session, liveliness, channels, scheduler).
        #
        # RE-MEASURED on a second line (issue 1498's "fixed overheads are one
        # image"), Zephyr 3.7 native_sim/native/64, gdb counting every
        # `pthread_{mutex,cond}_init` to `--stop_at=6` against a live router:
        #   c/talker         (0 sub, 0 qry): 11 mutex, 4 cond
        #   c/listener       (1 sub, 0 qry): 11 mutex, 5 cond
        #   c/service-server (0 sub, 1 qry): 11 mutex, 5 cond
        # The per-entity cond is confirmed; the FIXED cond count is 4 there, not
        # the island's 2, so the cond overhead is the larger of the two
        # measurements. (The mutex count did not move with a sync group on this
        # line, so the island's 24 stays the binding figure; inits are an UPPER
        # bound on live slots, which is the safe direction for a floor.)
        #
        # And on mps2_an385 under QEMU (issue 1498, 2026-10-02), the same
        # gdb count over a 25 s run against a live router:
        #   c/talker         (0 sub, 0 qry): 9 mutex, 2 cond
        #   c/listener       (1 sub, 0 qry): 9 mutex, 3 cond
        #   c/service-server (0 sub, 1 qry): 9 mutex, 3 cond
        #   rust/talker      (0 sub, 0 qry): 9 mutex, 2 cond
        # So the fixed cond count is 2 on a real-network board (the island's
        # figure) and 4 only under native_sim's NSOS; 4 stays, as the larger.
        # Same +4 headroom as the floor above. Only on a DERIVED table: an
        # undeclared image's table is a default, not a demand, and the floor
        # above keeps answering for it.
        if(DEFINED NROS_DERIVED_MAX_QUERYABLES AND
           NOT "${NROS_DERIVED_MAX_QUERYABLES}" STREQUAL "" AND
           "${_nros_zpico_qrys}" STREQUAL "${NROS_DERIVED_MAX_QUERYABLES}")
            # The formula is `nros_zpico_pthread_floors`, which the module hook
            # also turns into the pools' Kconfig defaults; this refuses an
            # explicit conf value below it.
            set(_nros_zpico_cond_overhead ${NROS_ZPICO_COND_FIXED})
            set(_nros_zpico_mutex_overhead_q ${NROS_ZPICO_MUTEX_FIXED})
            nros_zpico_pthread_floors(${_nros_zpico_subs} ${_nros_zpico_qrys} ""
                _nros_cond_floor _nros_mutex_floor_q)
            foreach(_nros_pool COND MUTEX)
                if(_nros_pool STREQUAL "COND")
                    set(_nros_have "${CONFIG_MAX_PTHREAD_COND_COUNT}")
                    set(_nros_need "${_nros_cond_floor}")
                    set(_nros_fixed "${_nros_zpico_cond_overhead}")
                    set(_nros_what "condition variable")
                else()
                    set(_nros_have "${CONFIG_MAX_PTHREAD_MUTEX_COUNT}")
                    set(_nros_need "${_nros_mutex_floor_q}")
                    set(_nros_fixed "${_nros_zpico_mutex_overhead_q}")
                    set(_nros_what "mutex")
                endif()
                if(NOT "${_nros_have}" STREQUAL "" AND _nros_have LESS _nros_need
                   AND NOT EXISTS "${CMAKE_BINARY_DIR}/nros/Kconfig.pthread-pools")
                    # The module hook derived no pool default for this image, so
                    # the value is the module's own, not a conf's: a reach gap in
                    # nano-ros (the hook found no resolve and no leaf inventory
                    # before Kconfig), not something a conf line fixes.
                    message(FATAL_ERROR
                        "CONFIG_MAX_PTHREAD_${_nros_pool}_COUNT=${_nros_have} is the module's "
                        "default, and this image needs at least ${_nros_need} "
                        "(${_nros_zpico_subs} subscribers + ${_nros_zpico_qrys} queryables "
                        "+ ${_nros_fixed} zenoh-pico fixed + 4 headroom).\n"
                        "\n"
                        "The nano-ros module derives this pool's default from the image's "
                        "entities before Kconfig runs, and found none to derive from: no "
                        "`nros configure` resolve with entity counts, and no standalone-leaf "
                        "inventory (`nros dev image west-leaf-sizing`). This configure counted them "
                        "afterwards, which is too late for Kconfig.\n"
                        "\n"
                        "Run `nros build` (or `nros configure`) for this image, or state the "
                        "image's entities (a contract sidecar beside its launch file, or "
                        "`[[component]] entities` in its system.toml).")
                endif()
                if(NOT "${_nros_have}" STREQUAL "" AND _nros_have LESS _nros_need)
                    message(FATAL_ERROR
                        "CONFIG_MAX_PTHREAD_${_nros_pool}_COUNT=${_nros_have} is too small "
                        "for ${_nros_zpico_subs} subscribers and ${_nros_zpico_qrys} queryables.\n"
                        "\n"
                        "  need at least ${_nros_need}"
                        " = ${_nros_zpico_subs} subscribers + ${_nros_zpico_qrys} queryables"
                        " + ${_nros_fixed} zenoh-pico fixed + 4 headroom\n"
                        "\n"
                        "zenoh-pico takes one pthread ${_nros_what} per subscriber and "
                        "queryable sync group, and Zephyr's POSIX pool is static. Past it "
                        "the declaration fails, and by the time that crosses the C ABI it "
                        "is an opaque -100 transport error that names nothing.\n"
                        "\n"
                        "Set CONFIG_MAX_PTHREAD_${_nros_pool}_COUNT=${_nros_need} or higher, "
                        "or delete the line: for an image nros configure resolved, the module "
                        "derives the pool's default from its entities.")
                endif()
            endforeach()
        endif()
        # phase-412 W2 -- a fourth fixed C array (`liveliness[ZPICO_MAX_LIVELINESS]`,
        # `#if < 1 / #error` in zpico.c), so the same consumer-side floor. The
        # derived demand is never below 1 (the session's own node token), but
        # the floor is the rule, not an inference from today's formula.
        _nros_c_array_pool_floor(_nros_zpico_lvl
            "${NROS_RESOLVED_NROS_ENTITY_MAX_LIVELINESS}" ZPICO_MAX_LIVELINESS)
        _nros_resolve_knob(NROS_ZENOH_MAX_LIVELINESS "${_nros_zpico_lvl}")
        # phase-581 W7 -- the demand, then the pool it carries to, as is: the
        # table is never derived, and a stated 0 reaches zpico.c's own
        # `#if ZPICO_MAX_PENDING_GETS < 1` refusal.
        _nros_resolve_knob(NROS_ENTITY_MAX_PENDING_GETS "${CONFIG_NROS_ENTITY_MAX_PENDING_GETS}")
        _nros_resolve_knob(NROS_ZENOH_MAX_PENDING_GETS
            "${NROS_RESOLVED_NROS_ENTITY_MAX_PENDING_GETS}")
        _nros_resolve_knob(NROS_ZENOH_GET_REPLY_BUFFER_BYTES "${CONFIG_NROS_ZENOH_GET_REPLY_BUFFER_BYTES}")
        _nros_resolve_knob(NROS_ZENOH_GET_POLL_INTERVAL_MS "${CONFIG_NROS_ZENOH_GET_POLL_INTERVAL_MS}")
        # RFC-0074 / phase-462 W6a/W6b -- the read task's frame budget, on the
        # derivable ladder: a stated env / Kconfig value wins, else the pair
        # the entity inventory derived from the contract's declared subscriber
        # `ingress` (W6b), else NOTHING is resolved (rung 4). Both Kconfig
        # defaults are the `-1` DERIVE sentinel, so -1 means "not stated":
        # with no ingress declared neither knob reaches cargo, the C lane in
        # nros_rmw_zenoh.cmake bakes no define, and the task stays unbounded on
        # both halves -- byte-identical to an image that never heard of it.
        _nros_resolve_derivable_knob(NROS_ZENOH_RX_TASK_BUDGET_FRAMES
            "${CONFIG_NROS_ZENOH_RX_TASK_BUDGET_FRAMES}" NROS_DERIVED_ZENOH_RX_TASK_BUDGET_FRAMES
            "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
        _nros_resolve_derivable_knob(NROS_ZENOH_RX_TASK_BUDGET_REST_US
            "${CONFIG_NROS_ZENOH_RX_TASK_BUDGET_REST_US}" NROS_DERIVED_ZENOH_RX_TASK_BUDGET_REST_US
            "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
        _nros_resolve_knob(NROS_ZENOH_FRAG_MAX_BYTES "${CONFIG_NROS_ZENOH_FRAG_MAX_BYTES}")
        _nros_resolve_knob(NROS_ZENOH_BATCH_UNICAST_BYTES "${CONFIG_NROS_ZENOH_BATCH_UNICAST_BYTES}")

        # phase-290 (RFC-0049) — tx knob trio, tri-state: always resolved to
        # (0|1) so the cargo-built zpico config header agrees with the zephyr
        # cmake TUs (issue-0135) and an explicit Kconfig `n` overrides the
        # zephyr platform toml's on-default.
        if(CONFIG_NROS_ZENOH_TX_BATCH)
            _nros_resolve_knob(NROS_ZENOH_TX_BATCH "1")
        else()
            _nros_resolve_knob(NROS_ZENOH_TX_BATCH "0")
        endif()
        if(CONFIG_NROS_ZENOH_TX_SPLIT_LOCK)
            _nros_resolve_knob(NROS_ZENOH_TX_SPLIT_LOCK "1")
        else()
            _nros_resolve_knob(NROS_ZENOH_TX_SPLIT_LOCK "0")
        endif()
        # RFC-0125 D2 — matched-only wire publish, always (0|1) so the
        # cargo-built shim and the zephyr cmake TUs agree.
        if(CONFIG_NROS_RMW_MATCHED_ONLY_WIRE)
            _nros_resolve_knob(NROS_RMW_MATCHED_ONLY_WIRE "1")
        else()
            _nros_resolve_knob(NROS_RMW_MATCHED_ONLY_WIRE "0")
        endif()
        if(CONFIG_NROS_ZENOH_TX_BATCH_FLUSH_MS)
            _nros_resolve_knob(NROS_ZENOH_TX_BATCH_FLUSH_MS
                "${CONFIG_NROS_ZENOH_TX_BATCH_FLUSH_MS}")
        endif()

        # D9 of the safety-island demo -- graph discovery, tri-state like the tx
        # pair: always resolved to (0|1), because `zpico.c` defaults the define
        # to 1 and an absent define would compile the cache back in silently.
        #
        # The ladder: the environment (`_nros_resolve_knob` prints the override),
        # then CONFIG_NROS_ZENOH_GRAPH_DISCOVERY, whose Kconfig DEFAULT is the
        # derived rung -- off when every zenoh link the image compiles is serial
        # or CAN. A Kconfig bool cannot be "unset", so the rule is re-derived
        # here from the same link symbols, and the line below says which of the
        # two the value is: the derivation, or a statement that overrides it.
        if(CONFIG_NROS_ZENOH_GRAPH_DISCOVERY)
            set(_nros_gd_kconfig 1)
        else()
            set(_nros_gd_kconfig 0)
        endif()
        set(_nros_gd_links "")
        foreach(_nros_gd_l SERIAL CAN ISOTP TCP UDP_UNICAST UDP_MULTICAST WS)
            if(CONFIG_NROS_ZENOH_LINK_${_nros_gd_l})
                string(TOLOWER "${_nros_gd_l}" _nros_gd_lc)
                list(APPEND _nros_gd_links "${_nros_gd_lc}")
            endif()
        endforeach()
        if(CONFIG_NROS_ZENOH_RAWETH_TRANSPORT)
            list(APPEND _nros_gd_links "raweth")
        endif()
        string(REPLACE ";" "," _nros_gd_links_txt "${_nros_gd_links}")
        if((CONFIG_NROS_ZENOH_LINK_SERIAL OR CONFIG_NROS_ZENOH_LINK_CAN OR
            CONFIG_NROS_ZENOH_LINK_ISOTP) AND
           NOT CONFIG_NROS_ZENOH_LINK_TCP AND NOT CONFIG_NROS_ZENOH_LINK_UDP_UNICAST AND
           NOT CONFIG_NROS_ZENOH_LINK_UDP_MULTICAST AND NOT CONFIG_NROS_ZENOH_LINK_WS AND
           NOT CONFIG_NROS_ZENOH_RAWETH_TRANSPORT)
            set(_nros_gd_derived 0)
        else()
            set(_nros_gd_derived 1)
        endif()
        _nros_resolve_knob(NROS_ZENOH_GRAPH_DISCOVERY "${_nros_gd_kconfig}")
        _nros_knob_env(NROS_ZENOH_GRAPH_DISCOVERY _nros_gd_env)
        if(_nros_gd_env STREQUAL "")
            if(_nros_gd_kconfig EQUAL _nros_gd_derived)
                message(STATUS
                    "nros: NROS_ZENOH_GRAPH_DISCOVERY=${_nros_gd_kconfig} DERIVED from this "
                    "image's zenoh links (${_nros_gd_links_txt}); nothing in Kconfig or "
                    "the environment states otherwise")
            else()
                message(STATUS
                    "nros: NROS_ZENOH_GRAPH_DISCOVERY=${_nros_gd_kconfig} from "
                    "CONFIG_NROS_ZENOH_GRAPH_DISCOVERY, which OVERRIDES the value "
                    "${_nros_gd_derived} derived from this image's zenoh links "
                    "(${_nros_gd_links_txt})")
            endif()
        endif()

        # Buffer sizing (nros-rmw-zenoh build.rs)
        #
        # The small payload class is DERIVABLE (phase-403 W8): it is the largest
        # bound at or under the class split, which the inventory knows exactly.
        # A service request is not a message type, so SERVICE_BUFFER_SIZE is not.
        # phase-403 -- ONE name, the backend-agnostic one, which is also what
        # the Kconfig symbol has always been called. This resolved under
        # `ZPICO_SUBSCRIBER_BUFFER_SIZE`, and the mismatch was not cosmetic: it
        # is what let a live delivery bug hide. `check-knob-delivery` pairs
        # NROS_DERIVED_<x> with NROS_RESOLVED_NROS_<x>, so a derived value
        # landing in a ZPICO_-spelled slot was outside every check, and the
        # island shipped the CLOSURE class (1496) while the inventory derived
        # the SUBSCRIBED one (880) -- over-sized, therefore silent.
        #
        # The concept is not zenoh's: it is the largest bound among the types
        # this IMAGE subscribes to. zenoh sizes a payload pool from it and the
        # executor sizes its receive regions from it; both consume one fact.
        _nros_resolve_derivable_knob(NROS_SUBSCRIBER_BUFFER_BYTES
            "${CONFIG_NROS_SUBSCRIBER_BUFFER_BYTES}"
            NROS_DERIVED_SUBSCRIBER_BUFFER_SIZE)
        _nros_resolve_knob(NROS_ZENOH_SERVICE_BUFFER_BYTES
            "${CONFIG_NROS_ZENOH_SERVICE_BUFFER_BYTES}")
        # The transient-local retention SLOT: the largest serialized bound over
        # the types this image publishes transient-local
        # (`_nros_bounds_tl_retain` in NanoRosMessageBounds.cmake). The pool is
        # ZPICO_MAX_TL_PUBLISHERS of these; a flat 1024 B slot was 5 x 1024 B
        # on the Autoware Safety Island for five 13-105 B latched messages.
        # No Kconfig row, so the sentinel literally, as for the type table.
        _nros_resolve_derivable_knob(NROS_ZENOH_TL_RETAIN_BYTES
            "${NROS_KNOB_DERIVE_SENTINEL}" NROS_DERIVED_TL_RETAIN_BYTES)

        # Issue 1549 -- zenoh-pico's same-session query path
        # (Z_FEATURE_LOCAL_QUERYABLE), derived from the entity inventory: on
        # when the image declares a service client AND a service server, which
        # otherwise never meet because the router does not return a query to
        # the session it came from. `nros_rmw_zenoh.cmake` emits the define
        # from this value, and it gates struct fields, so it may not be left
        # unresolved the way a size knob is: rung 4 is zenoh-pico's own
        # default, 0, stated here and recorded as `default`. The two arms are
        # exclusive (check-knob-resolved-once): the first is exactly the case
        # `_nros_resolve_derivable_knob` would leave unresolved.
        # Through the one environment reader (issue 2810), not a bare $ENV{}.
        _nros_knob_env(NROS_RMW_LOCAL_QUERYABLE _nros_lq_env)
        if("${CONFIG_NROS_RMW_LOCAL_QUERYABLE}" STREQUAL "${NROS_KNOB_DERIVE_SENTINEL}"
           AND _nros_lq_env STREQUAL ""
           AND "${NROS_DERIVED_RMW_LOCAL_QUERYABLE}" STREQUAL "")
            message(STATUS
                "nros: NROS_RMW_LOCAL_QUERYABLE=0, zenoh-pico's default -- no "
                "value stated and the entity inventory derived none")
            _nros_resolve_knob(NROS_RMW_LOCAL_QUERYABLE 0 default)
        else()
            _nros_resolve_derivable_knob(NROS_RMW_LOCAL_QUERYABLE
                "${CONFIG_NROS_RMW_LOCAL_QUERYABLE}" NROS_DERIVED_RMW_LOCAL_QUERYABLE
                "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
        endif()

        # The payload-class trio. These size LARGE_PAYLOADS and SMALL_PAYLOADS
        # (subscriber.rs:199-200) and were reachable only from the environment
        # of whatever shell ran ninja: a consumer exporting them got the right
        # image, and the same tree rebuilt by a bare `ninja` silently got crate
        # defaults. Same class as issue 0316 / #0749.
        _nros_resolve_knob(NROS_ZENOH_SUBSCRIBER_RING_DEPTH
            "${CONFIG_NROS_ZENOH_SUBSCRIBER_RING_DEPTH}")
        # The two W6 named by name: "numbers a human produced by reading
        # generated headers with their eyes". Both derivable, and the count is
        # the one that has an answer of ZERO -- W4 made that legal precisely so
        # an image whose types all fit the small class stops reserving
        # RING_DEPTH x LARGE_SIZE for a class it never routes into.
        # phase-581 W7 -- the demand, then the pool it carries to, unfloored:
        # zero large blocks is an answer here.
        _nros_resolve_derivable_knob(NROS_ENTITY_MAX_LARGE_SUBSCRIBERS
            "${CONFIG_NROS_ENTITY_MAX_LARGE_SUBSCRIBERS}"
            NROS_DERIVED_MAX_LARGE_SUBSCRIBERS)
        if(DEFINED NROS_RESOLVED_NROS_ENTITY_MAX_LARGE_SUBSCRIBERS)
            _nros_resolve_knob(NROS_ZENOH_MAX_LARGE_SUBSCRIBERS
                "${NROS_RESOLVED_NROS_ENTITY_MAX_LARGE_SUBSCRIBERS}"
                "${NROS_KNOB_SOURCE_NROS_ENTITY_MAX_LARGE_SUBSCRIBERS}")
        endif()
        _nros_resolve_derivable_knob(NROS_ZENOH_SUBSCRIBER_LARGE_BYTES
            "${CONFIG_NROS_ZENOH_SUBSCRIBER_LARGE_BYTES}"
            NROS_DERIVED_SUBSCRIBER_LARGE_SIZE)

        # issue 1368 -- the reassembly ceiling was compared to nothing.
        #
        # ZPICO_FRAG_MAX_SIZE sizes zenoh-pico's defragmentation buffer: it is
        # emitted as `Z_FRAG_MAX_SIZE`
        # (packages/rmw/zenoh/nros-zpico-build/src/lib.rs:265), and a sample
        # that arrives in fragments and reassembles past it is DROPPED inside
        # the transport. `_z_transport_unicast_handle_frag`
        # (zenoh-pico src/transport/unicast/rx.c:211) marks the buffer
        # OVERFLOW, and the final fragment clears it and returns `_Z_RES_OK` --
        # a SUCCESS, so no caller above it ever learns a sample existed. It
        # presents as a subscription that never fires, which is what
        # docs/guides/embedded-tuning.md:114 has said in prose ("limits the
        # largest message your node can receive. Messages exceeding this are
        # silently dropped") since before there was anything to compare it to.
        #
        # There is now. The payload classes resolved directly above are this
        # image's RECEIVE side: the largest serialized sample it is built to
        # take, derived from the message-bound inventory (phase-403 W8) or
        # stated by whoever owns the board. Both numbers are known here, so the
        # disagreement is a subtraction rather than a judgement.
        #
        # A CHECK AND NOT A DERIVATION, deliberately. Fragmentation is a
        # property of the TRANSPORT, not of the message: the buffer is a heap
        # allocation of the whole `Z_FRAG_MAX_SIZE` made on the first fragment
        # (`_z_wbuf_make`, rx.c:201), out of the same platform arena every
        # other allocation comes from. Deriving the knob from the message
        # bounds would size a transport buffer from a message fact and raise
        # that demand on every image whose closure happens to hold one large
        # type, including images that never receive one. Comparing the two
        # states the disagreement and leaves the number to whoever owns the
        # board's RAM budget.
        #
        # THE CEILING IS max(FRAG, BATCH), NOT FRAG ALONE. zenoh-pico announces
        # `Z_BATCH_UNICAST_SIZE` as this peer's batch size in its INIT
        # (src/protocol/definitions/transport.c:144) and reads into a zbuf of
        # that size (src/transport/common/rx.c:39), so a sample that fits one
        # batch arrives WHOLE and never touches the defragmentation buffer.
        # Taking the larger of the two is the direction that cannot invent a
        # failure; on the embedded defaults FRAG is what binds (2048 against
        # 1024), which is the case this exists for.
        #
        # A knob left on rung 4 (`_nros_resolve_derivable_knob` resolved
        # nothing: no value stated and none derivable) resolves to no variable
        # at all, and the check is SKIPPED rather than run against a number this
        # file would have to invent.
        set(_nros_rx_need "")
        set(_nros_rx_need_knob "")
        if(DEFINED NROS_RESOLVED_NROS_ZENOH_MAX_LARGE_SUBSCRIBERS
           AND NROS_RESOLVED_NROS_ZENOH_MAX_LARGE_SUBSCRIBERS GREATER 0
           AND DEFINED NROS_RESOLVED_NROS_ZENOH_SUBSCRIBER_LARGE_BYTES
           AND NOT "${NROS_RESOLVED_NROS_ZENOH_SUBSCRIBER_LARGE_BYTES}" STREQUAL "")
            # The image routes into the large class, so the large class is the
            # largest thing it can receive.
            set(_nros_rx_need "${NROS_RESOLVED_NROS_ZENOH_SUBSCRIBER_LARGE_BYTES}")
            set(_nros_rx_need_knob "NROS_ZENOH_SUBSCRIBER_LARGE_BYTES")
        elseif(DEFINED NROS_RESOLVED_NROS_SUBSCRIBER_BUFFER_BYTES
               AND NOT "${NROS_RESOLVED_NROS_SUBSCRIBER_BUFFER_BYTES}" STREQUAL "")
            set(_nros_rx_need "${NROS_RESOLVED_NROS_SUBSCRIBER_BUFFER_BYTES}")
            set(_nros_rx_need_knob "NROS_SUBSCRIBER_BUFFER_BYTES")
        endif()

        if(NOT "${_nros_rx_need}" STREQUAL "")
            # Issue 2943 -- zenoh-pico reassembles the whole zenoh message: the
            # sample plus its headers (measured ~88 B). The same headroom as
            # `nros_sizing_descriptor::receive_ceiling::REASSEMBLY_HEADROOM_BYTES`,
            # which a test there holds this literal to.
            set(_nros_rx_headroom 256)
            math(EXPR _nros_rx_want "${_nros_rx_need} + ${_nros_rx_headroom}")
            set(_nros_rx_ceiling "${NROS_RESOLVED_NROS_ZENOH_FRAG_MAX_BYTES}")
            set(_nros_rx_ceiling_knob "NROS_ZENOH_FRAG_MAX_BYTES")
            if(NROS_RESOLVED_NROS_ZENOH_BATCH_UNICAST_BYTES GREATER _nros_rx_ceiling)
                set(_nros_rx_ceiling "${NROS_RESOLVED_NROS_ZENOH_BATCH_UNICAST_BYTES}")
                set(_nros_rx_ceiling_knob "NROS_ZENOH_BATCH_UNICAST_BYTES")
            endif()
            if(_nros_rx_want GREATER _nros_rx_ceiling)
                message(FATAL_ERROR
                    "nros: this image is built to receive a sample zenoh-pico "
                    "cannot deliver.\n"
                    "  largest receivable sample     = ${_nros_rx_need}"
                    " (${_nros_rx_need_knob})\n"
                    "  plus zenoh's headers          = ${_nros_rx_want}"
                    " (headroom ${_nros_rx_headroom})\n"
                    "  NROS_ZENOH_FRAG_MAX_BYTES      ="
                    " ${NROS_RESOLVED_NROS_ZENOH_FRAG_MAX_BYTES}\n"
                    "  NROS_ZENOH_BATCH_UNICAST_BYTES ="
                    " ${NROS_RESOLVED_NROS_ZENOH_BATCH_UNICAST_BYTES}\n"
                    "  receive ceiling              = ${_nros_rx_ceiling}"
                    " (${_nros_rx_ceiling_knob})\n"
                    "\n"
                    "A fragmented sample that reassembles past "
                    "NROS_ZENOH_FRAG_MAX_BYTES is dropped inside the transport: it "
                    "reaches no callback and raises no error, so the "
                    "subscription looks like one that never fires. The "
                    "ceiling above is the LARGER of the two, because a frame "
                    "that fits one unicast batch whole is never "
                    "defragmented.\n"
                    "\n"
                    "Set CONFIG_NROS_ZENOH_FRAG_MAX_BYTES to at least "
                    "${_nros_rx_want} (or export NROS_ZENOH_FRAG_MAX_BYTES, which "
                    "wins over Kconfig). If ${_nros_rx_need_knob} OVER-states "
                    "what this image actually receives -- it is derived over "
                    "the linked interface closure when no entity inventory "
                    "narrows it to the subscribed set -- state the class "
                    "yourself instead: CONFIG_NROS_SUBSCRIBER_BUFFER_BYTES and "
                    "CONFIG_NROS_ZENOH_SUBSCRIBER_LARGE_BYTES. A stated value wins "
                    "over the derivation.")
            endif()
        endif()
    endif()

    # nros-rmw-cffi's static subscription-handle pool. Backend-independent:
    # the no_std slot path is in the cffi adapter, not in a transport.
    #
    # phase-412 W1/W4 -- resolved ABOVE, with the other session pools, because
    # it is derivable now. A second `_nros_resolve_knob` here would re-resolve
    # it from the raw Kconfig value, which is the `-1` DERIVE SENTINEL, and the
    # sentinel would win as though someone had stated it: the knob reached the
    # build as -1 while the inventory had derived 10. check-knob-delivery is
    # what found it, and this comment is here so it is not re-added.

    # The arena is tri-state. nros-node build.rs DERIVES a size when the knob
    # is absent, so forwarding a literal 0 would hand it a zero-byte arena
    # rather than the derivation. Resolve it only when someone actually chose
    # a value -- Kconfig non-zero, or an explicit environment override.
    if(DEFINED ENV{NROS_EXECUTOR_ARENA_BYTES}
       OR NOT "${CONFIG_NROS_EXECUTOR_ARENA_BYTES}" STREQUAL "0")
        _nros_resolve_knob(NROS_EXECUTOR_ARENA_BYTES
            "${CONFIG_NROS_EXECUTOR_ARENA_BYTES}")
    endif()

    # Application heap arena (phase-391 W3). `nros-platform`'s zephyr_heap
    # reads NROS_MEMORY_HEAP_BYTES via `option_env!`, but nothing forwarded it
    # into the cargo environment, so the knob was documented and unreachable
    # from a Zephyr build: exporting it had no effect and the arena stayed at
    # its 64 KiB default.
    #
    # That matters because 60b4e0c1e moved z_malloc AND __rust_alloc off the
    # kernel heap onto this arena, so CONFIG_HEAP_MEM_POOL_SIZE no longer
    # governs application allocation. A consumer needing more than 64 KiB has
    # no working way to ask for it, and starvation presents as a silent hang
    # rather than an error. See nano-ros-project/nano-ros#41.
    #
    # Issue 2780 -- and its parameter-service floor is DERIVED. Kconfig states
    # the `-1` sentinel for a C/C++ param_services image, and the floor scales
    # with the nodes that serve the services (zephyr/cmake/nros_heap_floor.cmake).
    # The env and a stated value still win, through the derivable ladder; with
    # no inventory to derive from, the image keeps the one-node 112 KiB it had,
    # never the 64 KiB crate default.
    set(_nros_heap_buf "")
    if(NOT "${CONFIG_NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES}" STREQUAL "${NROS_KNOB_DERIVE_SENTINEL}")
        set(_nros_heap_buf "${CONFIG_NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES}")
    endif()
    _nros_knob_env(NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES _nros_heap_buf_env)
    if(NOT _nros_heap_buf_env STREQUAL "")
        set(_nros_heap_buf "${_nros_heap_buf_env}")
    endif()
    _nros_zephyr_heap_class_base("${CONFIG_NROS_CAPABILITY_LIFECYCLE}"
        "${CONFIG_NROS_CAPABILITY_PARAM_SERVICES}" _nros_heap_base)
    _nros_zephyr_heap_floor("${_nros_heap_base}" "${_nros_heap_buf}" "${CONFIG_NROS_RMW_XRCE}"
        NROS_DERIVED_MEMORY_HEAP_BYTES NROS_COMPOSITION_MEMORY_HEAP_BYTES)
    if("${CONFIG_NROS_MEMORY_HEAP_BYTES}" STREQUAL "${NROS_KNOB_DERIVE_SENTINEL}"
       AND "${NROS_DERIVED_MEMORY_HEAP_BYTES}" STREQUAL "")
        if("${_nros_heap_base}" STREQUAL "")
            message(FATAL_ERROR
                "nros: CONFIG_NROS_MEMORY_HEAP_BYTES is the derive sentinel (-1), but "
                "the image carries neither the parameter services nor lifecycle, "
                "the only families it is derived for. State a size.")
        endif()
        message(STATUS
            "nros: NROS_MEMORY_HEAP_BYTES=${_nros_heap_base}, the one-node floor of "
            "this image's class -- the image declares no node count to derive it "
            "from (entity inventory: ${NROS_ENTITY_INVENTORY_STATUS})")
        _nros_resolve_knob(NROS_MEMORY_HEAP_BYTES "${_nros_heap_base}" default)
    else()
        nros_entity_inventory_knobs_file(_nros_heap_reason)
        _nros_resolve_derivable_knob(NROS_MEMORY_HEAP_BYTES "${CONFIG_NROS_MEMORY_HEAP_BYTES}"
            NROS_DERIVED_MEMORY_HEAP_BYTES "parameter-service and lifecycle node counts"
            "${_nros_heap_reason}")
    endif()

    # Issue 2953 -- a heap below what the image's own parameter and lifecycle
    # services allocate can never boot: their servers are boxed on this arena
    # before anything else runs. Refused, never warned. The bound is the
    # services' bytes alone, so it never refuses an image that would boot; a
    # value between it and the derived floor still only warns (above).
    _nros_zephyr_heap_least("${_nros_heap_buf}" "${CONFIG_NROS_RMW_XRCE}"
        _nros_heap_least _nros_heap_least_comp)
    if(NOT "${_nros_heap_least}" STREQUAL ""
       AND "${NROS_RESOLVED_NROS_MEMORY_HEAP_BYTES}" MATCHES "^[0-9]+$"
       AND NROS_RESOLVED_NROS_MEMORY_HEAP_BYTES LESS _nros_heap_least)
        message(FATAL_ERROR
            "nros: NROS_MEMORY_HEAP_BYTES=${NROS_RESOLVED_NROS_MEMORY_HEAP_BYTES} cannot hold "
            "this image's own parameter and lifecycle services: their servers alone "
            "allocate ${_nros_heap_least} bytes from this heap (${_nros_heap_least_comp}), "
            "before anything else the image needs. Built as configured, it would stop at "
            "boot. Delete the stated heap_bytes to take the derived size, or raise it.")
    endif()

    # phase-8 — the two arenas are coupled, and nothing used to check it.
    #
    # On this path the EXECUTOR arena is a single heap allocation out of the
    # PLATFORM arena, plus a fixed overhead, so the sizes are not independent:
    #
    #     NROS_EXECUTOR_ARENA_BYTES + overhead  <=  NROS_MEMORY_HEAP_BYTES
    #
    # Violate it and the image does not fail at link, does not fault, and does
    # not log. It stops mid-boot on a NULL from an allocation that could never
    # have succeeded. Measured on an FVP consumer: an executor arena of 458752
    # against the 64 KiB default asked for 477104 bytes from a 66048-byte arena
    # -- 7.2x the whole arena, in ONE request, decided entirely at build time.
    # Attributing it took a nine-step bisect.
    #
    # Both values are known here, so this is a build error rather than a runtime
    # hang. The overhead is EMPIRICAL, not derived: two builds differing only in
    # NROS_EXECUTOR_ARENA_BYTES (458752 -> 100000) moved the failing request by
    # exactly that delta, leaving a constant 18352. Treat it as a floor, not a
    # formula -- which is why this adds margin instead of comparing bare sizes.
    if(DEFINED NROS_RESOLVED_NROS_EXECUTOR_ARENA_BYTES
       AND NOT "${NROS_RESOLVED_NROS_EXECUTOR_ARENA_BYTES}" STREQUAL ""
       AND NOT "${NROS_RESOLVED_NROS_EXECUTOR_ARENA_BYTES}" STREQUAL "0")
        set(_nros_arena_overhead 24576)   # 18352 measured, rounded up to 24 KiB
        math(EXPR _nros_arena_need
             "${NROS_RESOLVED_NROS_EXECUTOR_ARENA_BYTES} + ${_nros_arena_overhead}")
        if(_nros_arena_need GREATER "${NROS_RESOLVED_NROS_MEMORY_HEAP_BYTES}")
            message(FATAL_ERROR
                "nros: the executor arena cannot fit in the platform heap.\n"
                "  NROS_EXECUTOR_ARENA_BYTES = ${NROS_RESOLVED_NROS_EXECUTOR_ARENA_BYTES}\n"
                "  NROS_MEMORY_HEAP_BYTES    = ${NROS_RESOLVED_NROS_MEMORY_HEAP_BYTES}\n"
                "  needed (arena + ~${_nros_arena_overhead} overhead) = ${_nros_arena_need}\n"
                "\n"
                "The executor arena is ONE heap allocation out of the platform "
                "arena. Built as configured, this image would stop mid-boot on a "
                "NULL with no fault and no log. Raise CONFIG_NROS_MEMORY_HEAP_BYTES "
                "(or the NROS_MEMORY_HEAP_BYTES environment override) to at least "
                "${_nros_arena_need}, or lower NROS_EXECUTOR_ARENA_BYTES.")
        endif()
    endif()

    # phase-593 W1 (RFC-0034 D9) -- on a rest-of-RAM image the arena is the
    # RAM the link left free, set up at boot, and the value resolved above is
    # its FLOOR. A size the environment or the image's `env` stated is a fixed
    # arena. (A board or image `[knobs.memory] heap_bytes` already turned the
    # Kconfig bool off, in the generated Kconfig.from-system-toml.) Cargo gets
    # NROS_MEMORY_HEAP_BYTES=0. The floor reaches the link as an ASSERT
    # (nros_heap_floor.ld, below) and the image as `nros_heap_floor_bytes`, a
    # constant in a generated C file, so no second knob name carries it.
    if(CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM
       AND NOT "${NROS_KNOB_SOURCE_NROS_MEMORY_HEAP_BYTES}" STREQUAL "environment"
       AND NOT "${NROS_KNOB_SOURCE_NROS_MEMORY_HEAP_BYTES}" STREQUAL "image")
        set(NROS_HEAP_FLOOR_BYTES "${NROS_RESOLVED_NROS_MEMORY_HEAP_BYTES}" CACHE INTERNAL
            "the rest-of-RAM arena's floor (phase-593)")
        message(STATUS
            "nros: the heap is the RAM the link leaves free, at least "
            "${NROS_HEAP_FLOOR_BYTES} bytes (state [image.<id>.knobs.memory] "
            "heap_bytes for a fixed arena)")
        set(NROS_RESOLVED_NROS_MEMORY_HEAP_BYTES 0 CACHE INTERNAL
            "nros knob NROS_MEMORY_HEAP_BYTES: 0, the rest-of-RAM arena")
        # The floor as a symbol in the image (`nros_heap_floor_bytes`), for
        # the boot print and `just mem-report`: an arena set up at boot has no
        # size in the symbol table. Generated beside the linker fragment.
        set(_nros_floor_c "${CMAKE_CURRENT_BINARY_DIR}/nros_heap_floor.c")
        file(WRITE "${_nros_floor_c}.tmp"
            "/* GENERATED by nros_cargo_build.cmake (phase-593 W1) */\n"
            "#include <stddef.h>\n"
            "__attribute__((used)) const size_t nros_heap_floor_bytes = ${NROS_HEAP_FLOOR_BYTES}u;\n")
        file(COPY_FILE "${_nros_floor_c}.tmp" "${_nros_floor_c}" ONLY_IF_DIFFERENT)
        zephyr_library_sources("${_nros_floor_c}")
        # The link refuses an image whose free RAM is below the floor. The
        # arena starts at the end of the image's highest SRAM section (`_end`,
        # or the load region's end on a board that runs from SRAM), exactly as
        # the boot code computes it (nros-platform-zephyr/src/platform.c).
        set(_nros_floor_ld "${CMAKE_CURRENT_BINARY_DIR}/nros_heap_floor.ld")
        # No `;` after the ASSERT: the fragment lands inside SECTIONS, where
        # this ld (binutils 2.38, Zephyr SDK 0.16) refuses one (measured).
        #
        # #5787 -- ld cannot format a number into an ASSERT message, so the
        # free bytes are an absolute symbol, `nros_heap_free_bytes`, assigned
        # just ahead of it. ld writes the map even when the ASSERT stops the
        # link, and the map lists the symbol's value there; the message says
        # where to read it. (Zephyr prints its RAM usage table only for the
        # final link stage, and the floor stops the first one.)
        set(_nros_free_expr
            "(${CONFIG_SRAM_BASE_ADDRESS} + ${CONFIG_SRAM_SIZE} * 1024)\n"
            "       - MAX(_end, (((__rom_region_start + _flash_used) > ${CONFIG_SRAM_BASE_ADDRESS})\n"
            "                    && ((__rom_region_start + _flash_used) <= (${CONFIG_SRAM_BASE_ADDRESS} + ${CONFIG_SRAM_SIZE} * 1024)))\n"
            "                   ? (__rom_region_start + _flash_used) : _end)")
        string(CONCAT _nros_free_expr ${_nros_free_expr})
        file(WRITE "${_nros_floor_ld}.tmp"
            "/* GENERATED by nros_cargo_build.cmake (phase-593 W1) */\n"
            "nros_heap_free_bytes = ${_nros_free_expr};\n"
            "ASSERT(nros_heap_free_bytes >= ${NROS_HEAP_FLOOR_BYTES} + 32,\n"
            "       \"nros: the RAM this image leaves free is below its heap floor of "
            "${NROS_HEAP_FLOOR_BYTES} bytes (the board has ${CONFIG_SRAM_SIZE} KiB of RAM), "
            "so this board cannot take the default heap. What it leaves free is "
            "nros_heap_free_bytes, in hex, in the .map file this link wrote under the "
            "build's zephyr/ directory. State [image.<id>.knobs.memory] heap_bytes (or the "
            "board's [knobs.memory] heap_bytes) for a fixed arena below that, or free RAM "
            "by lowering the statics.\")\n")
        file(COPY_FILE "${_nros_floor_ld}.tmp" "${_nros_floor_ld}" ONLY_IF_DIFFERENT)
        zephyr_linker_sources(SECTIONS "${_nros_floor_ld}")
        # phase-593 W2 -- after the link, refuse an image that places anything
        # in SRAM at or above where the arena starts: the heap would hand it
        # out and overwrite it. A Zephyr post-build command, so it runs on the
        # `nros build` road and on a plain `west build` alike.
        set(_nros_py "${Python3_EXECUTABLE}")
        if(NOT _nros_py)
            set(_nros_py "${PYTHON_EXECUTABLE}")
        endif()
        set_property(GLOBAL APPEND PROPERTY extra_post_build_commands
            COMMAND "${_nros_py}" "${_NROS_CARGO_BUILD_ROOT}/scripts/nros-heap-end-check.py"
                --elf "${CMAKE_BINARY_DIR}/zephyr/zephyr.elf"
                --sram-base "${CONFIG_SRAM_BASE_ADDRESS}"
                --sram-size-kib "${CONFIG_SRAM_SIZE}"
                --board "${BOARD}")
    endif()

    # XRCE transport tuning.
    #
    # `XRCE_TRANSPORT_MTU` is read unprefixed by xrce-sys/build.rs. The pool
    # knobs below are read by nros-rmw-xrce-cffi/build.rs, which spells them
    # `NROS_XRCE_*` — this bridge previously exported the UNPREFIXED names, so
    # nothing read them and five menuconfig options were inert (issue 0316
    # defect 2). The C defaults in nros-rmw-xrce/src/internal.h always won.
    if(CONFIG_NROS_RMW_XRCE)
        # issue 0968 — PREFIXED, like every sibling below it. Issue 0316 defect 2
        # is the comment directly above, and this line was the one site its sweep
        # missed: it kept exporting the unprefixed `XRCE_TRANSPORT_MTU`, which no
        # build script reads, so `CONFIG_NROS_XRCE_TRANSPORT_MTU` was documented
        # in the book, defined in Kconfig, resolved here, and consumed by nobody.
        # The UDP MTU stayed at its 4096 default and the two per-session stream
        # buffers cost 2 x 4096 x 16 = 131072 bytes against a 65536-byte heap.
        _nros_resolve_knob(NROS_XRCE_TRANSPORT_MTU "${CONFIG_NROS_XRCE_TRANSPORT_MTU}")
        # issue 1010 — and 0968's fix was still not the whole knob. The line
        # above forwards the MTU of the IP transports, and a Zephyr image links
        # NEITHER: both macros it binds sit inside `#ifdef UCLIENT_PROFILE_UDP`,
        # which xrce-config.txt gates on the `posix_ip` condition, and the
        # generated `uxr/client/config.h` in every Zephyr build dir reads
        # `/* #undef UCLIENT_PROFILE_UDP */`. The transport a Zephyr image
        # actually links is `transport_nros_udp.c` through
        # UCLIENT_PROFILE_CUSTOM_TRANSPORT, so the LIVE MTU is this knob — which
        # had no Kconfig symbol and no line here, so it kept its unstated 4096
        # and the two per-session reliable stream buffers cost 2 x 4096 x 16 =
        # 131072 bytes against the 65536-byte platform heap. Twice the arena,
        # before a single entity slot. Exactly the RING_DEPTH shape below (issue
        # 1033): read by a build script since phase-207, documented in the book,
        # forwarded by nobody — so no Zephyr image could set it by any means and
        # setting it looked like it had worked.
        _nros_resolve_knob(NROS_XRCE_CUSTOM_TRANSPORT_MTU
            "${CONFIG_NROS_XRCE_CUSTOM_TRANSPORT_MTU}")
        # issue 1033 — the subscriber cap joins the DERIVABLE ladder, on the
        # SAME `NROS_DERIVED_MAX_SUBSCRIBERS` the zenoh pools use. Reusing that
        # value rather than counting `sub:` entries here is the point: it
        # already carries `ACTION_CLIENT_SUBSCRIPTIONS`, the multiplier held by
        # `check-infra-queryable-counts`, so an action-carrying image is sized
        # right. A second count here would be a second derivation of one fact,
        # and the one that forgot the multiplier would under-size the image and
        # fail at registration.
        #
        # This is 86% of `xrce_session_state_t`: 8 slots x 32-deep rings of
        # 1024-byte buffers = 266,368 bytes on an image with one subscriber.
        _nros_resolve_derivable_knob(NROS_XRCE_MAX_SUBSCRIBERS
            "${CONFIG_NROS_XRCE_MAX_SUBSCRIBERS}" NROS_DERIVED_MAX_SUBSCRIBERS
            "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
        # issue 1033 -- the service-server slots count every served request
        # endpoint: the application's servers, three per action server, and
        # the runtime's parameter (6 per node) and lifecycle (5 per machine)
        # servers. Still a DEFAULT and not a ceiling: a stated knob wins.
        #
        # Issue 3021 -- NOT from NROS_DERIVED_MAX_QUERYABLES any more. That is
        # zenoh's pool, where a managed node's five lifecycle servers share one
        # queryable (phase-554 W4) and a transient-local publisher adds a cache
        # queryable that serves no request; XRCE gives every server a slot of
        # its own. Two managed parameter nodes derived 16 slots for 22 servers,
        # and the second node came up with no parameter services. At the
        # sentinel nothing is forwarded: `nros-rmw-xrce-cffi/build.rs` derives
        # the count from the sizing descriptor this road names, with the shared
        # `infra_service_servers_with`, as on the cargo and CMake roads -- one
        # rule, so the roads cannot price the same servers differently again.
        _nros_resolve_derivable_knob(NROS_XRCE_MAX_SERVICE_SERVERS
            "${CONFIG_NROS_XRCE_MAX_SERVICE_SERVERS}"
            _NROS_XRCE_FAMILY_DERIVED_BY_BUILD_SCRIPT
            "the sizing descriptor, which only the cargo lane reads"
            "${CMAKE_BINARY_DIR}/nros/sizing")
        # phase-400 W6 — the client slots derive like the three receive
        # families below: at the sentinel nothing is forwarded and
        # `nros-rmw-xrce-cffi/build.rs` reads them off the sizing descriptor
        # (declared service clients plus three per action client,
        # `nros_sizing_descriptor::infra::service_client_slots`). The variable
        # is the same never-set one, for the reason given there.
        _nros_resolve_derivable_knob(NROS_XRCE_MAX_SERVICE_CLIENTS
            "${CONFIG_NROS_XRCE_MAX_SERVICE_CLIENTS}"
            _NROS_XRCE_FAMILY_DERIVED_BY_BUILD_SCRIPT
            "the sizing descriptor, which only the cargo lane reads"
            "${CMAKE_BINARY_DIR}/nros/sizing")
        # issue 1033 — the slot COUNT above is half the arithmetic; this is the
        # other half. A slot is RING_DEPTH x BUFFER_SIZE, and BUFFER_SIZE was
        # forwarded while RING_DEPTH was not, so the 32 in `32 x 1024` was the
        # one factor of `subscriber_slots` no Zephyr image could touch.
        #
        # `nros-rmw-xrce-cffi/build.rs` has read this knob since phase-207 and
        # the book documented it with a default and a minimum, which is what
        # made it look live. It was not: this resolver decides what reaches the
        # cargo command (`NROS_RESOLVED_KNOBS` -> `_nros_knob_env`), a knob it
        # never resolves reaches no build script, and a shell export does not
        # survive the curated environment. Issue 0460's class, in the direction
        # `check-kconfig-knob-forwarding` does not look: that gate asks whether
        # every FORWARDED knob has a reader, never whether every READ knob is
        # forwarded.
        #
        # NOT on the derivable ladder, deliberately. The count is a fact about
        # the image ("how many subscriptions does it declare"); the depth is a
        # policy about bursts ("how many samples must survive one
        # `uxr_run_session_time` batch"), which no inventory knows. Default 32
        # is what every Zephyr XRCE image has always compiled, so this makes the
        # knob reachable without moving any image.
        _nros_resolve_knob(NROS_XRCE_SUBSCRIBER_RING_DEPTH
            "${CONFIG_NROS_XRCE_SUBSCRIBER_RING_DEPTH}")
        _nros_resolve_knob(NROS_XRCE_BUFFER_BYTES "${CONFIG_NROS_XRCE_BUFFER_BYTES}")
        _nros_resolve_knob(NROS_XRCE_STREAM_HISTORY
            "${CONFIG_NROS_XRCE_STREAM_HISTORY}")
        # phase-601 W13 -- the reliable stream's heartbeat (retransmit) period,
        # which a transport profile names rather than restates.
        _nros_resolve_knob(NROS_XRCE_HEARTBEAT_MS
            "${CONFIG_NROS_XRCE_HEARTBEAT_MS}")
        # Issue 2970 -- the graph reader's re-sync period.
        _nros_resolve_knob(NROS_XRCE_GRAPH_RESYNC_MS
            "${CONFIG_NROS_XRCE_GRAPH_RESYNC_MS}")
        # GitHub #6195 -- the longest wait for a live Agent's entity answer.
        _nros_resolve_knob(NROS_XRCE_ENTITY_CONFIRM_TIMEOUT_MS
            "${CONFIG_NROS_XRCE_ENTITY_CONFIRM_TIMEOUT_MS}")
        # phase-454 W6.b — the three per-family receive buffers. Each defaults
        # to the DERIVE sentinel, and the derivation they fall through to is
        # `nros-rmw-xrce-cffi/build.rs` reading the sizing descriptor
        # (RFC-0100 D4/D5), NOT a `NROS_DERIVED_*` this resolver could supply.
        # So the third argument names a variable this file deliberately never
        # sets: at the sentinel nothing is forwarded, the build script keeps
        # ownership of the answer, and a STATED number still wins here exactly
        # as it does for every other knob on this ladder.
        #
        # `_nros_resolve_knob` would have been wrong: it forwards the Kconfig
        # value verbatim, so the `-1` sentinel would reach the build script as
        # a rung-1 environment value and `stated()` would panic on it.
        #
        # The variable is deliberately NOT spelled `NROS_DERIVED_*`.
        # `check-knob-delivery` harvests that prefix out of this file as "a
        # fact this road carries to a knob", and then checks the fact ARRIVED
        # in the CMake cache. This road carries no such fact — the derivation
        # is `XrceDemand` on the cargo side, past the point that gate can see —
        # so naming one here would claim a delivery nothing performs.
        #
        # Spelled one call per knob rather than a `foreach` over the three:
        # `check-xrce-config-manifest` reads the forwarded set out of THIS FILE
        # by matching `_nros_resolve*_knob(NROS_XRCE_...`, so a loop variable
        # would leave all three reading as unforwarded — a gate blind in the
        # safe-looking direction.
        _nros_resolve_derivable_knob(NROS_XRCE_SUBSCRIBER_BUFFER_BYTES
            "${CONFIG_NROS_XRCE_SUBSCRIBER_BUFFER_BYTES}"
            _NROS_XRCE_FAMILY_DERIVED_BY_BUILD_SCRIPT
            "the sizing descriptor, which only the cargo lane reads"
            "${CMAKE_BINARY_DIR}/nros/sizing")
        _nros_resolve_derivable_knob(NROS_XRCE_SERVICE_REQUEST_BUFFER_BYTES
            "${CONFIG_NROS_XRCE_SERVICE_REQUEST_BUFFER_BYTES}"
            _NROS_XRCE_FAMILY_DERIVED_BY_BUILD_SCRIPT
            "the sizing descriptor, which only the cargo lane reads"
            "${CMAKE_BINARY_DIR}/nros/sizing")
        _nros_resolve_derivable_knob(NROS_XRCE_SERVICE_REPLY_BUFFER_BYTES
            "${CONFIG_NROS_XRCE_SERVICE_REPLY_BUFFER_BYTES}"
            _NROS_XRCE_FAMILY_DERIVED_BY_BUILD_SCRIPT
            "the sizing descriptor, which only the cargo lane reads"
            "${CMAKE_BINARY_DIR}/nros/sizing")
    endif()

    # Executor limits (nros-node build.rs, shared by both Rust and C APIs)
    # C API limits are derived from MAX_CBS via Cargo `links` metadata.
    # phase-403 W9 (issue 0965) -- MAX_CBS moved from the plain resolver to the
    # DERIVABLE one. Its Kconfig default is now the `-1` sentinel, so an image
    # that states nothing gets the entity inventory's answer, and an image whose
    # inventory refuses (any component that declared no ENTITIES -- which is
    # every image built before this wave) falls through to rung 4 and the crate
    # default of 4, exactly as it did before.
    _nros_resolve_derivable_knob(NROS_EXECUTOR_MAX_CBS
        "${CONFIG_NROS_EXECUTOR_MAX_CBS}" NROS_DERIVED_EXECUTOR_MAX_CBS
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    # Issue 0900 -- the same inventory answers how many of those slots must be
    # budgeted at the ACTION entry size. Derivable for the same reason and with
    # the same fallback: an image whose inventory refuses gets MAX_CBS, which is
    # the historical arithmetic, so no existing image moves.
    _nros_resolve_derivable_knob(NROS_EXECUTOR_ACTION_CLIENTS
        "${CONFIG_NROS_EXECUTOR_ACTION_CLIENTS}" NROS_DERIVED_EXECUTOR_ACTION_CLIENTS
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    # Issue 0316's fix listed ONE of nros-node's six build.rs knobs; the other
    # five stayed unreachable on Zephyr (the curated cargo environment drops
    # any knob not resolved here, and shell exports do not survive it), so a
    # consumer exporting NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES=16384 silently built
    # 1024-byte subscription buffers — every serialized sample above that is
    # dropped, and the C++ arena dispatch path drops it silently. Resolve the
    # whole class (nros-node + nros-params sizing knobs) in one place.
    #
    # phase-403 W8 (issue 0940): also DERIVABLE. This is buffer 1 -- the
    # runtime-owned take buffer -- and it is ONE global size for every
    # subscription in the image (`RX_BUF` is a const generic and the C/C++ path
    # is type-erased), so the number it wants is the largest type the image can
    # receive. The inventory knows that exactly; an eye reading a header does
    # not. Note the arena scales with it -- and by the QoS DEPTH as well, issue
    # 1190: `max_cbs * ((depth + 1) * (rx_buf + 8) + 1024) + 2048` for a pub/sub
    # image, where the ROS default depth is 10 -- so an image that also PINS
    # `NROS_EXECUTOR_ARENA_BYTES` must move the two together, which is an
    # argument for pinning neither.
    _nros_resolve_derivable_knob(NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES
        "${CONFIG_NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES}"
        NROS_DERIVED_SUBSCRIPTION_BUFFER_SIZE)
    # phase-412 W2 / issue 1198 -- NROS_EXECUTOR_MAX_SC is resolved ABOVE, with
    # the other derivable knobs, and the `_nros_resolve_knob(NROS_EXECUTOR_MAX_SC
    # ...)` that stood on this line is GONE. A second resolve here re-resolves
    # from the raw Kconfig value, which is the `-1` DERIVE SENTINEL, and the
    # sentinel wins as though someone had stated it. Fourth instance of this
    # exact shape in this file (NROS_RMW_SUBSCRIBER_SLOTS was the second);
    # check-knob-delivery caught the first three, and none was visible to any
    # other gate.
    # issue 0790 — shutdown-hook slots per phase. Read by nros-node/build.rs
    # through the derived CONFIG_<name> lookup, like its five siblings above.
    _nros_resolve_knob(NROS_EXECUTOR_MAX_SHUTDOWN_CBS
        "${CONFIG_NROS_EXECUTOR_MAX_SHUTDOWN_CBS}")
    # phase-474 I1 -- violation ring depth (and the SWD record's slot count).
    _nros_resolve_knob(NROS_EXECUTOR_MAX_VIOLATIONS
        "${CONFIG_NROS_EXECUTOR_MAX_VIOLATIONS}")
    # issue 1971 -- runtime remap-table slots (`-1` derives: 0 on bare metal).
    _nros_resolve_knob(NROS_EXECUTOR_RUNTIME_REMAPS
        "${CONFIG_NROS_EXECUTOR_RUNTIME_REMAPS}")
    # issue 1982 -- extra-session slots (`-1` derives: backends - 1).
    _nros_resolve_knob(NROS_EXECUTOR_EXTRA_SESSIONS
        "${CONFIG_NROS_EXECUTOR_EXTRA_SESSIONS}")
    # phase-474 I2 -- the arming deadline after the first spin.
    _nros_resolve_knob(NROS_MONITOR_ARM_GRACE_MS
        "${CONFIG_NROS_MONITOR_ARM_GRACE_MS}")
    # phase-474 I3 -- one timer tick in N keeps its trace pair.
    if(DEFINED CONFIG_NROS_TRACE_TIMER_EVERY)
        _nros_resolve_knob(NROS_TRACE_TIMER_EVERY
            "${CONFIG_NROS_TRACE_TIMER_EVERY}")
    endif()
    # phase-446 F3 -- the parameter-service buffer is DERIVABLE, but not to a
    # number here: the bound needs the store's capacities, and those are
    # resolved by nros-params' build script (where the `[knobs.params]` board
    # rung meets Kconfig and the environment). So a STATED size is forwarded
    # as before, and the `-1` sentinel forwards nothing: nros-node's build
    # script then derives it from the declaration shape below, or keeps its
    # default when there is none.
    # Through the one environment reader (issue 2810), not a bare $ENV{}.
    _nros_knob_env(NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES _nros_psb_env)
    if(NOT "${CONFIG_NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES}" STREQUAL "${NROS_KNOB_DERIVE_SENTINEL}"
       OR NOT _nros_psb_env STREQUAL "")
        _nros_resolve_knob(NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES
            "${CONFIG_NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES}")
    else()
        # History: phase-446 F3.
        message(STATUS
            "nros: NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES not stated -- nros-node derives "
            "it from the contract's params, or keeps its default")
    endif()
    # phase-446 W4 -- the PARAMETER STORE, on the derivable ladder. The entity
    # inventory reads the contract's `params:`: the slot count and the name
    # length are derived from what the nodes declare, and a string / array /
    # byte-array capacity derives to 0 when no declared type uses it. Each
    # Kconfig row defaults to the `-1` sentinel, so an image whose contract
    # declares no parameters falls through to rung 4 and the crate default,
    # exactly as before.
    #
    # Spelled out, not looped, for the reason the ENTITY_COUNT block above
    # states: a computed name is invisible to the gates that read this file.
    #
    # phase-460 W2 follow-up -- a REFUSED declaration derives no number, so
    # the five rows below would fall to the crate defaults with no line said.
    # The same check the cmake road runs stops the configure first.
    nros_entity_inventory_knobs_file(_nros_param_inv)
    nros_refuse_refused_param_declaration("${_nros_param_inv}")
    _nros_resolve_derivable_knob(NROS_PARAMS_MAX_PARAMETERS
        "${CONFIG_NROS_PARAMS_MAX_PARAMETERS}" NROS_DERIVED_MAX_PARAMETERS
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    _nros_resolve_derivable_knob(NROS_PARAMS_MAX_NAME_BYTES
        "${CONFIG_NROS_PARAMS_MAX_NAME_BYTES}" NROS_DERIVED_MAX_PARAM_NAME_LEN
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    _nros_resolve_derivable_knob(NROS_PARAMS_MAX_STRING_VALUE_BYTES
        "${CONFIG_NROS_PARAMS_MAX_STRING_VALUE_BYTES}" NROS_DERIVED_MAX_STRING_VALUE_LEN
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    _nros_resolve_derivable_knob(NROS_PARAMS_MAX_ARRAY_LEN
        "${CONFIG_NROS_PARAMS_MAX_ARRAY_LEN}" NROS_DERIVED_MAX_ARRAY_LEN
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    _nros_resolve_derivable_knob(NROS_PARAMS_MAX_STRING_ARRAY_LEN
        "${CONFIG_NROS_PARAMS_MAX_STRING_ARRAY_LEN}" NROS_DERIVED_MAX_STRING_ARRAY_LEN
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    _nros_resolve_derivable_knob(NROS_PARAMS_MAX_BYTE_ARRAY_BYTES
        "${CONFIG_NROS_PARAMS_MAX_BYTE_ARRAY_BYTES}" NROS_DERIVED_MAX_BYTE_ARRAY_LEN
        "entity inventory" "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake")
    # A capacity a declared type DOES use gets no derived number -- it is a
    # board fact -- so the inventory names the parameter instead. That NEED
    # reaches nros-params' build script through the sizing descriptor's
    # `[params]` (issue 1649 retired the three `NROS_DECLARED_PARAM_NEEDS_*`
    # forwards that used to sit here: zero-diff with them dropped on a
    # parameter-declaring west image). The script is where the environment,
    # Kconfig and the `[knobs.params]` board rung all meet, so it is the one
    # place "declared a string, and nothing states a length" can refuse.
    # phase-382 W3' -- does the image build a parameter STORE? Then the
    # executor carves it from its backing (`nros_params::IMPLIED_STORE_SLOTS`)
    # instead of the nros heap. Two declarations say so on this road, both set
    # by `nros build`: the bringup's `param_services` axis and a launch
    # `<param>` seed (issue 1706). A Kconfig bool reads `y` or nothing here,
    # and nros-params' ladder parses a NUMBER, so each is spelled 1 / 0. The
    # Rust lane reads the same two symbols from $DOTCONFIG.
    if(CONFIG_NROS_CAPABILITY_PARAM_SERVICES)
        set(_nros_store_axis 1)
    else()
        set(_nros_store_axis 0)
    endif()
    _nros_resolve_knob(NROS_CAPABILITY_PARAM_SERVICES "${_nros_store_axis}")
    if(CONFIG_NROS_PARAMS_STORE)
        set(_nros_store_seed 1)
    else()
        set(_nros_store_seed 0)
    endif()
    _nros_resolve_knob(NROS_PARAMS_STORE "${_nros_store_seed}")
    # phase-446 F2 -- a description's capacity. NOT derivable (the contract
    # declares no descriptions), so it rides the plain ladder like
    # NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES: Kconfig states it, the environment wins.
    _nros_resolve_knob(NROS_PARAMS_MAX_DESCRIPTION_BYTES
        "${CONFIG_NROS_PARAMS_MAX_DESCRIPTION_BYTES}")
    # phase-417 W4.a -- the descriptor's OTHER free text, its own knob and the
    # same ladder. Default 0; see the Kconfig help for why it is not the
    # description's knob.
    _nros_resolve_knob(NROS_PARAMS_MAX_CONSTRAINTS_BYTES
        "${CONFIG_NROS_PARAMS_MAX_CONSTRAINTS_BYTES}")
    # phase-491 W3 -- the /parameter_events publisher's history depth.
    _nros_resolve_knob(NROS_PARAMS_EVENTS_DEPTH
        "${CONFIG_NROS_PARAMS_EVENTS_DEPTH}")
    # phase-479 W5 (RFC-0102 D5) -- the runtime-logger arenas, on the plain
    # ladder: Kconfig states it, the environment wins, nros-log's build script
    # reads it (and, on the Rust lane, reads the same symbol from $DOTCONFIG).
    _nros_resolve_knob(NROS_LOG_DYNAMIC_LOGGERS
        "${CONFIG_NROS_LOG_DYNAMIC_LOGGERS}")
    # issue 1037 -- the rest of the logging tenant, on the same plain ladder.
    _nros_resolve_knob(NROS_LOG_MAX_LEVEL "${CONFIG_NROS_LOG_MAX_LEVEL}")
    _nros_resolve_knob(NROS_LOG_BUFFER_BYTES "${CONFIG_NROS_LOG_BUFFER_BYTES}")
    _nros_resolve_knob(NROS_LOG_EARLY_RECORDS "${CONFIG_NROS_LOG_EARLY_RECORDS}")
    _nros_resolve_knob(NROS_LOG_ROSOUT_RECORDS
        "${CONFIG_NROS_LOG_ROSOUT_RECORDS}")
    # phase-446 F3 -- the parameter services' declaration shape reaches
    # nros-node's and nros-rmw-zenoh's build scripts through the sizing
    # descriptor's `[params]` (issue 1649 retired this road's forward of
    # `NROS_DECLARED_PARAM_SERVICE_SHAPE`).
    # phase-461 W1 -- the per-family service inboxes (issue 1352), on the
    # plain ladder under their RMW-agnostic names: Kconfig states them, the
    # environment wins, nros-rmw-zenoh's build script reads them. The parameter
    # family's pair lands with its reader in nros-node (W2).
    # phase-461 W3 -- the two BYTES rows carry the `-1` DERIVE sentinel, and the
    # guard is the one `NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES` already uses below: a
    # STATED size is forwarded as before, and the sentinel forwards NOTHING, so
    # `nros-rmw-zenoh`'s build script runs its own ladder --
    # `NROS_DECLARED_*_INBOX_BYTES` (this image's declared request types,
    # resolved at the end of this function) and then the one-release alias
    # `ZPICO_SERVICE_BUFFER_SIZE`.
    #
    # NOT `_nros_resolve_derivable_knob`, and the difference is the ALIAS. That
    # helper resolves the derived value into this name, which would make a
    # derivation outrank a board `.conf` that states only
    # `CONFIG_NROS_ZENOH_SERVICE_BUFFER_BYTES` -- a knob this release still honours.
    # Forwarding nothing leaves both rungs visible to the build script under
    # their own names, which is the one place that can rank them.
    if(NOT "${CONFIG_NROS_SERVICE_INBOX_BYTES}" STREQUAL "${NROS_KNOB_DERIVE_SENTINEL}")
        _nros_resolve_knob(NROS_SERVICE_INBOX_BYTES "${CONFIG_NROS_SERVICE_INBOX_BYTES}")
    endif()
    _nros_resolve_knob(NROS_SERVICE_INBOX_DEPTH "${CONFIG_NROS_SERVICE_INBOX_DEPTH}")
    if(NOT "${CONFIG_NROS_ACTION_INBOX_BYTES}" STREQUAL "${NROS_KNOB_DERIVE_SENTINEL}")
        _nros_resolve_knob(NROS_ACTION_INBOX_BYTES "${CONFIG_NROS_ACTION_INBOX_BYTES}")
    endif()
    _nros_resolve_knob(NROS_ACTION_INBOX_DEPTH "${CONFIG_NROS_ACTION_INBOX_DEPTH}")
    # phase-461 W2 -- the parameter and lifecycle families' own inbox. W1 left
    # this pair unforwarded on purpose: `check-kconfig-knob-forwarding` refuses
    # a knob the cmake side exports and no Rust build script reads, and the
    # reader is nros-node's build script, which landed with W2.
    #
    # issue 1485 -- the BYTES row carries the `-1` DERIVE sentinel and the same
    # guard as its two siblings above. It used to default to 0 and be forwarded
    # unconditionally, so every Zephyr image handed both readers a literal 0:
    # nros-node took it as a STATED size (its probe for "not stated" is a value
    # no rung can produce, and 0 is not that value), and nros-rmw-zenoh took it
    # as the slot size. One family, two conventions, eleven lines apart. The
    # sentinel forwards NOTHING, so both build scripts run their own
    # derivation from `NROS_DECLARED_PARAM_SERVICE_SHAPE`; a stated 0 is
    # forwarded and REFUSED there, naming this knob.
    if(NOT "${CONFIG_NROS_PARAMS_SERVICE_INBOX_BYTES}" STREQUAL "${NROS_KNOB_DERIVE_SENTINEL}")
        _nros_resolve_knob(NROS_PARAMS_SERVICE_INBOX_BYTES "${CONFIG_NROS_PARAMS_SERVICE_INBOX_BYTES}")
    endif()
    _nros_resolve_knob(NROS_PARAMS_SERVICE_INBOX_DEPTH "${CONFIG_NROS_PARAMS_SERVICE_INBOX_DEPTH}")

    # phase-461 W3 -- the two families' slot sizes, DERIVED from the request
    # types this image's declared service and action endpoints carry
    # (`NanoRosEntityInventory.cmake` joins them against the message-bound
    # fragments). They ride the DECLARED road, the one
    # `NROS_DECLARED_PARAM_SERVICE_SHAPE` above already takes, and NOT
    # `_nros_resolve_derivable_knob`.
    #
    # Stated once, because it is the question a reader will ask. That helper
    # needs the Kconfig option to carry the `-1` DERIVE sentinel as its default,
    # and `NROS_SERVICE_INBOX_BYTES`'s default is the one-release ALIAS
    # `NROS_SERVICE_BUFFER_SIZE` (phase-461 W1) -- so every Zephyr image STATES
    # a number on that rung, a sentinel there would break the alias a board
    # `.conf` still sets, and a derivation resolved into the same name would
    # outrank a stated alias. A declared fact sits BELOW both rungs instead:
    # `nros-rmw-zenoh/build.rs` reads it through `env_usize_rung`, so anything
    # stated in Kconfig or the environment still wins and the derivation only
    # fills in what nobody stated. That is the same shape as the parameter
    # shape above and it needs no new Kconfig symbol.
    #
    # Issue 1649 -- and since then it rides the sizing DESCRIPTOR instead: the
    # per-family request bound (`declared_service_request_bytes`) is read
    # first by nros-rmw-zenoh, so the `NROS_DECLARED_{SERVICE,ACTION}_INBOX_BYTES`
    # forwards that sat here were retired -- zero-diff with them dropped on a
    # service-serving west image, and on the cmake road.
endfunction()

# =============================================================================
# nros_derived_knob_env(<out_var>)
#
# Issue 1796 -- every knob `nros_resolve_knobs()` resolved on the DERIVED rung,
# as a `KEY=VALUE` list for the Rust lane's `cmake -E env` (the
# `NROS_BOARD_FACTS_ENV` carrier `zephyr/CMakeLists.txt` publishes).
#
# The C lane bakes every resolved knob into its own cargo command. The Rust
# lane's command is zephyr-lang-rust's, and its crates resolve a knob through
# `nros_zephyr_build`'s ladder: the environment, then `$DOTCONFIG`. A STATED
# value is in `$DOTCONFIG` and an `[image.<id>] env` row rides the image's
# `--config` file, but a DERIVED one exists only in this configure's cache --
# `$DOTCONFIG` still holds the `-1` sentinel, so the crate fell to its builtin
# while the C lane compiled the derivation. Measured: `rust/talker`'s
# `zephyr_xrce` image derived `NROS_XRCE_MAX_SUBSCRIBERS=0` and booted
# `HEAP EXHAUSTED` with the session sized at the crate default.
#
# Only the derived rung: it is the one with no other road to that lane, and a
# derived value is only ever resolved when no person stated one, so forwarding
# it cannot outrank a statement.
# =============================================================================
function(nros_derived_knob_env out_var)
    set(_env "")
    foreach(_knob IN LISTS NROS_RESOLVED_KNOBS)
        # Issue 2780 -- and `default`: a value THIS configure decided (rung 4)
        # is no more readable from `$DOTCONFIG` than a derived one, since the
        # symbol there is still the `-1` sentinel.
        if(NOT "${NROS_KNOB_SOURCE_${_knob}}" STREQUAL "derived"
           AND NOT "${NROS_KNOB_SOURCE_${_knob}}" STREQUAL "default")
            continue()
        endif()
        set(_value "${NROS_RESOLVED_${_knob}}")
        if(_value MATCHES ";")
            # A list here would split into two `cmake -E env` arguments and
            # hand cargo a truncated value; the producer joins with `,`
            # (NROS_SUBSCRIBED_TYPE_BOUNDS), so this is a new producer's bug.
            # History: issue 1796.
            message(FATAL_ERROR
                "nros: derived knob ${_knob}='${_value}' holds a ';' and cannot "
                "ride the Rust lane's env -- join it with ','")
        endif()
        list(APPEND _env "${_knob}=${_value}")
    endforeach()
    set(${out_var} "${_env}" PARENT_SCOPE)
endfunction()

# =============================================================================
# nros_set_cargo_env_from_kconfig()
#
# Export the resolved knobs so Cargo build.rs scripts pick them up. Works for
# both nros_cargo_build() (C path) and rust_cargo_application() (Rust path).
#
# This function no longer resolves anything — it only exports what
# nros_resolve_knobs() decided, so calling it from several places cannot
# produce different values in different cargo invocations.
# =============================================================================
function(nros_set_cargo_env_from_kconfig)
    if(NOT DEFINED NROS_RESOLVED_KNOBS)
        message(FATAL_ERROR
            "nros: nros_set_cargo_env_from_kconfig() ran before "
            "nros_resolve_knobs() — knob values are unresolved. Call "
            "nros_resolve_knobs() early in the top-level CMakeLists.")
    endif()

    foreach(_knob IN LISTS NROS_RESOLVED_KNOBS)
        set(ENV{${_knob}} "${NROS_RESOLVED_${_knob}}")
    endforeach()

    if(CONFIG_NROS_RMW_ZENOH)
        # zpico-sys build.rs needs the nros-platform-cffi header dir. In-tree dev
        # gets it from .env/direnv; set it from the known module path so a
        # module-consumer / BYO `west build` (no .env) is self-contained
        # (Phase 202.7). CMAKE_CURRENT_FUNCTION_LIST_DIR = this cmake's dir
        # (<repo>/zephyr/cmake) → ../.. = the nano-ros module root. Guarded so
        # the .env value wins, which is what the fallback framing above intends.
        nros_configure_env_watch(NROS_PLATFORM_CFFI_INCLUDE)  # issue 2869: before the fallback sets it
        if(NOT DEFINED ENV{NROS_PLATFORM_CFFI_INCLUDE})
            set(ENV{NROS_PLATFORM_CFFI_INCLUDE}
                "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../../packages/platform/nros-platform-api/include")
        endif()
    endif()
endfunction()

# =============================================================================
# nros_resolve_cargo_dirs()
#
# phase-400 W5.a — resolve the ROOT workspace's cargo `--target-dir` once, and
# cache it, so the WRITER and the seven generated-header CONSUMERS cannot
# disagree about it.
#
# Same discipline, and the same reason, as `nros_resolve_knobs()` above: the
# value is read from several files in an order nobody controls, so resolving it
# per-reader is how two readers end up with two answers. Consumers ask through
# `_nros_generated_header_dir()` (cmake/NanoRosCodegenCore.cmake), which falls
# back to the historical literal when this has not run — a non-Zephyr build never
# loads this file.
#
# CACHE INTERNAL rather than PARENT_SCOPE for the `_NROS_ENTRY_DIR` reason
# (AGENTS.md CMake Pitfalls): the readers are functions in other included files,
# and a normal var does not survive the frame pop.
#
# Idempotent, and deliberately not re-resolving: a second call inside one
# configure must not be able to return a different directory than the first.
function(nros_resolve_cargo_dirs)
    if(NROS_GENERATED_HEADER_DIR)
        return()
    endif()
    # PER-IMAGE, always. The generated config headers are a function of this
    # image's Kconfig and of nros-{c,cpp}'s feature set, so two images must never
    # write one copy — that is issue 0360's variant collision, and 0528's probe
    # dir one layer down.
    set(NROS_GENERATED_HEADER_DIR "${CMAKE_BINARY_DIR}/nros-rust" CACHE INTERNAL
        "per-image root of the generated nros config headers (phase-400 W5.a)")
endfunction()

# _nros_root_cargo_dir(<out_var> <features> <package>)
#
# phase-400 W5.b — where cargo's DEPENDENCY MASS goes for the nros root
# workspace. Shareable across images; `${CMAKE_BINARY_DIR}/nros-rust` unless a
# caller asks with `-DNROS_SHARED_CARGO_ROOT=<dir>`. Nothing passes it yet, so
# W5.b changes no build — the wiring and the measurement are W5.c.
#
# NOT cached, and NOT resolved alongside the header dir above, because its key
# contains this PACKAGE's features and `nros_cargo_build()` is called once per
# package. A single cached answer cannot be keyed on a per-package input; the
# first draft of this tried and had to name a variable that does not exist.
#
# THE KEY, field by field. Cargo hashes what it owns — features, profile,
# target, deps — into the filenames under `deps/`, so those cannot collide. What
# it does NOT hash is the UPLIFTED artifact: `libnros_c.{a,rlib,so,d}`, the
# nros-cpp trio and the zenoh staticlib pair — ELEVEN files, enumerated from a
# real tree in the phase doc. Those are named for the crate, so two
# configurations sharing a directory overwrite each other's.
#
#   triple, profile   the artifact's target and optimisation
#   package           which API crate this is (`nros-c`, `nros-cpp`) — see
#                     "ONE DIRECTORY PER PACKAGE" below
#   features          this package's resolved set — nros-c and nros-cpp's
#                     archives genuinely differ
#   knobs             every `NROS_RESOLVED_*`, because they reach compiled code
#                     through the build-script environment. Issue 0528 measured
#                     what omitting them costs: two leaves at the same (target,
#                     features) disagreeing on `CONFIG_NROS_EXECUTOR_MAX_CBS`
#                     shared a probe dir, and one compiled against a constant
#                     sized for the other.
#
# Features are in the key rather than left to cargo's hashing precisely BECAUSE
# of the uplift: with them in, the artifacts that collide are byte-identical by
# construction, so the collision is harmless. That is how this lane avoids
# needing cargo's `--artifact-dir`, which requires `-Z unstable-options` — this
# lane forces nightly only for `armv7a|thumbv|riscv32`, so native_sim is on
# stable and the NuttX eviction mechanism is unavailable here.
#
# ONE DIRECTORY PER PACKAGE (issue 2281), in both modes. nros-c and nros-cpp
# are two custom targets, each its own `cargo build -p <one>` of one workspace,
# and cargo unifies features PER INVOCATION: measured with `--unit-graph`, the
# nros-cpp build turns on `nros/log`, `nros/macros`, `nros-rmw/log` and
# `nros-platform/alloc`, which the nros-c build does not. In one directory both
# compile `nros-c` into the SAME fingerprint directory against different
# dependency units, so each rebuilt what the other had just built and every
# `ninja` relinked `zephyr.elf` with no source change. Matching the two
# feature strings by hand (issues 1100, 1156) aligns what each passes to
# nros-c and cannot align the transitive set, which is cargo's. The price is
# the units the two builds did resolve identically (third-party crates and
# build dependencies), compiled once per directory on a cold build; the nros
# crates their unification splits were already compiled twice. nros-c keeps
# `<build>/nros-rust`, the per-image header root (`nros_resolve_cargo_dirs`),
# which does not move.
function(_nros_root_cargo_dir out_var features package)
    set(_dir "")
    # phase-400 W5.c — the refusal that stood here is LIFTED, because the
    # reason for it is gone rather than tolerated.
    #
    # It read: sharing the target dir leaves image B without its generated
    # headers, because B takes a cargo cache hit, its build script never runs,
    # and the per-image directory the consumers include is never written. That
    # was true while the headers came from a side channel inside the target dir.
    #
    # They no longer do. `cargo-out-dir-headers.py` places them from `$OUT_DIR`,
    # which cargo reports on its JSON stream EVEN ON A CACHE HIT (measured: 13
    # `build-script-executed` events with nothing to rebuild), and the BYPRODUCTS
    # name the per-image directory. So a cache hit still places the headers.
    if(COMMAND nros_shared_cargo_dir AND NROS_SHARED_CARGO_ROOT)
        if(NOT DEFINED NROS_RESOLVED_KNOBS)
            # History: issue 0528.
            message(FATAL_ERROR
                "_nros_root_cargo_dir: nros_resolve_knobs() has not run, so a "
                "shared cargo directory would be keyed WITHOUT the pool sizes it "
                "has to separate on. Resolve the knobs first.")
        endif()
        set(_key "triple=${NROS_RUST_TARGET}" "profile=${NROS_CARGO_PROFILE}"
                 "package=${package}" "features=${features}")
        # phase-439 W1 — the knob loop that stood here moved into
        # `nros_knob_key_fields()` so the `nros-c` and NuttX lanes get the SAME
        # rule rather than a second copy of it (RFC-0094 D4). Road 1 of that
        # function is this registry, in this order, so the text it returns here
        # is what the loop produced and no Zephyr image changes directory.
        nros_knob_key_fields(_knob_fields)
        list(APPEND _key ${_knob_fields})
        # phase-481 W1 -- and the image's `--config` rows (issue 0616's rule,
        # the field `nros_image_env_key_fields` gives every other lane).
        nros_image_env_key_fields(_image_env_fields)
        list(APPEND _key ${_image_env_fields})
        nros_shared_cargo_dir(_dir KEY ${_key})
    endif()
    if(NOT _dir)
        if(package STREQUAL "nros-c")
            set(_dir "${CMAKE_BINARY_DIR}/nros-rust")
        else()
            string(REGEX REPLACE "^nros-" "" _short "${package}")
            set(_dir "${CMAKE_BINARY_DIR}/nros-rust-${_short}")
        endif()
    endif()
    set(${out_var} "${_dir}" PARENT_SCOPE)
endfunction()

# =============================================================================
# _nros_cargo_workspace_root(<manifest> <out-var>)
#
# Resolve the WORKSPACE root manifest that cargo would use for <manifest>, as a
# realpath. This is the identity a `--target-dir` may serve (issue 0616): units
# are keyed by the path spelling their workspace root implies, so two roots
# sharing one directory get two copies of every shared crate.
#
# `cargo locate-project --workspace` is the authority — a manifest's workspace
# root is not derivable from the path (`packages/cli/Cargo.toml` is its own
# root while living inside the repo; a member manifest resolves UP to a root it
# does not name).
#
# Falls back to the manifest itself if cargo cannot answer, which degrades to
# "treat it as its own root" — a private target-dir. That is the safe
# direction: a needless directory costs rebuild time, a shared one costs a
# duplicate lang item.
# =============================================================================
function(_nros_cargo_workspace_root manifest out_var)
    get_filename_component(_manifest_real "${manifest}" REALPATH)

    # Issue 1304 — see cmake/NanoRosRustTool.cmake (via nros-rtos-helpers).
    nros_rust_tool(_nros_cargo cargo)
    execute_process(
        COMMAND "${_nros_cargo}" locate-project --workspace --message-format plain
                --manifest-path "${_manifest_real}"
        OUTPUT_VARIABLE _root
        OUTPUT_STRIP_TRAILING_WHITESPACE
        RESULT_VARIABLE _rc
        ERROR_VARIABLE _err)

    if(NOT _rc EQUAL 0 OR _root STREQUAL "")
        # History: issue 0616.
        message(STATUS
            "nano-ros: cargo locate-project could not resolve a workspace root for "
            "${_manifest_real} (${_err}); treating it as its own root, which gives it "
            "a private cargo target-dir.")
        set(${out_var} "${_manifest_real}" PARENT_SCOPE)
        return()
    endif()

    get_filename_component(_root "${_root}" REALPATH)
    set(${out_var} "${_root}" PARENT_SCOPE)
endfunction()

# =============================================================================
# nros_cargo_build(PACKAGE <pkg> FEATURES <features>)
#
# Builds a Rust crate from the nros workspace using Cargo and creates an
# imported static library target. The output library is placed in the Zephyr
# build directory to avoid lock conflicts with other Cargo builds.
#
# Arguments:
#   PACKAGE  - Cargo package name (e.g., "nros-c")
#   FEATURES - Comma-separated feature list (e.g., "rmw-zenoh,platform-zephyr")
#
# Creates target: <pkg_stem>_cargo (imported static library)
#   e.g., nros-c → nros_c_cargo, nros-cpp → nros_cpp_cargo
# =============================================================================
# =============================================================================
# nros_cross_cc_env(<out> <triple>)
#
# The cross-compile env the `cc` crate reads for <triple>: CC_/CFLAGS_/AR_
# pointed at THIS build's Zephyr toolchain. cc otherwise takes the host CC (or,
# for a `*-none-eabi` triple, `arm-none-eabi-gcc` from PATH), producing
# wrong-arch objects, or failing outright on a host that has only the Zephyr
# SDK. ONE spelling for both lanes: the C lane's command and the Rust lane's
# `NROS_BOARD_FACTS_ENV` (issue 2177: a Rust image on mps2-an385 failed in
# zpico-sys with `failed to find tool "arm-none-eabi-gcc"` on an installed
# host, and built in-tree only because contributors have that compiler).
# =============================================================================
function(nros_cross_cc_env out triple)
    set(_env "")
    if(triple)
        string(REPLACE "-" "_" _cc_triple "${triple}")
        # CMake's resolved C compiler first; the SDK layout if cmake did not
        # expose one.
        set(_cc_path "${CMAKE_C_COMPILER}")
        if(NOT _cc_path AND DEFINED ENV{ZEPHYR_SDK_INSTALL_DIR})
            file(GLOB _gcc_glob
                "$ENV{ZEPHYR_SDK_INSTALL_DIR}/*-zephyr-elf/bin/*-zephyr-elf-gcc")
            list(GET _gcc_glob 0 _cc_path)
        endif()
        if(_cc_path)
            # #6045 -- CC_/CXX_/AR_ from the shared rule every cmake road uses;
            # the sysroot CFLAGS row is Zephyr's own.
            if(CMAKE_C_COMPILER)
                nros_cmake_cc_rows(_cc_rows "${triple}")
                list(APPEND _env ${_cc_rows})
            else()
                list(APPEND _env CC_${_cc_triple}=${_cc_path} AR_${_cc_triple}=${CMAKE_AR})
            endif()
            list(APPEND _env CFLAGS_${_cc_triple}=--sysroot=${SYSROOT_DIR})
        endif()
    endif()
    set(${out} "${_env}" PARENT_SCOPE)
endfunction()

function(nros_cargo_build)
    cmake_parse_arguments(ARG "" "PACKAGE;FEATURES;MANIFEST_PATH;LIB" "" ${ARGN})

    if(NOT ARG_PACKAGE)
        message(FATAL_ERROR "nros_cargo_build: PACKAGE is required")
    endif()
    # RFC-0071 D9 (phase-506 W4b) — `LIB` is the API crate a generated IMAGE
    # crate stands in for (`nros-c` / `nros-cpp`). The image's lib keeps that
    # crate's name, so the archive, the targets and the per-build headers keep
    # theirs; only `-p` names the image package. Absent: the package itself.
    if(ARG_LIB)
        set(_nros_cb_ident "${ARG_LIB}")
    else()
        set(_nros_cb_ident "${ARG_PACKAGE}")
    endif()

    nros_detect_rust_target()

    set(NROS_REPO_DIR ${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../..)

    # phase-263 C2c-zephyr — a workspace with a Rust node bundles nros-cpp + every node into
    # the synthesised `nros_ws_runtime` umbrella crate (single-runtime invariant). That crate
    # lives OUTSIDE the nros workspace (its own `[workspace]`), so the caller passes its
    # MANIFEST_PATH; everything else (target / profile / cross-cc / build-std env) is shared.
    if(ARG_MANIFEST_PATH)
        set(_cargo_manifest "${ARG_MANIFEST_PATH}")
    else()
        set(_cargo_manifest "${NROS_REPO_DIR}/Cargo.toml")
    endif()

    # Issue 0616 — a `--target-dir` serves exactly ONE workspace root.
    #
    # The comment above says "everything else is shared", and the target-dir
    # used to be part of that. It cannot be. Cargo's `-C metadata` for a crate
    # includes the PATH SPELLING it was reached by, and one crate has two
    # spellings across two workspaces: inside the nros workspace `nros-platform`
    # is a member (recorded relative to that root), from the generated
    # `nros_ws_runtime` workspace it is an external path dep (recorded
    # absolute). Same package, same features, two `-C metadata` identities, two
    # rlibs in one `deps/` — and `nros-platform` carries the tree's ONE
    # `#[global_allocator]` (issue 0594), so BOTH copies define it. Whichever
    # compile then resolves a transitive `nros_platform` by searching
    # `-L dependency=` instead of an explicit `--extern` can bind the second
    # one and fail with the crate conflicting with itself:
    #
    #     error: the `#[global_allocator]` in nros_platform conflicts with
    #            global allocator in: nros_platform
    #
    # Sharing bought nothing to weigh against this: units are keyed by that
    # same spelling, so two workspaces can never REUSE each other's artifacts.
    # The shared directory produced only the collision. Measured on
    # ws-mixed-entry-zenoh from an empty dir: root-workspace build → 1
    # `libnros_platform-*.rlib`, then the generated-workspace build → 2.
    #
    # Keying on "is the manifest the repo root" would be wrong: `packages/cli`
    # is a separate workspace INSIDE the repo, and a path-prefix test would put
    # it back in the shared dir. Ask cargo which root it actually resolves.
    _nros_cargo_workspace_root("${_cargo_manifest}" _cargo_ws_root)
    get_filename_component(_nros_ws_root "${NROS_REPO_DIR}/Cargo.toml" REALPATH)
    # RFC-0071 D9 (phase-506 W4b) — an IMAGE crate (`LIB` given) stands in for
    # the repo root's `nros-c` / `nros-cpp`, so it takes the directory those
    # used: the per-build headers the module includes are PLACED under it
    # (`nros-c-generated/`, issue 1824). The repo root builds neither API
    # crate in such an image, so the dir still serves ONE root (issue 0616).
    if(_cargo_ws_root STREQUAL _nros_ws_root OR ARG_LIB)
        # phase-400 W5.a — the ROOT workspace's directory is resolved ONCE, by
        # `nros_resolve_cargo_dirs()` below, and published so the generated-header
        # CONSUMERS can follow it instead of re-spelling it as a literal. Today it
        # still resolves to `<build>/nros-rust`, so nothing moves.
        nros_resolve_cargo_dirs()
        # Deferred until after nros_detect_rust_target() / the profile resolve
        # below, which is where the key's triple and profile come from.
        set(_nros_defer_root_cargo_dir TRUE)
    else()
        get_filename_component(_foreign_dir "${_cargo_ws_root}" DIRECTORY)
        get_filename_component(_foreign_name "${_foreign_dir}" NAME)
        string(MAKE_C_IDENTIFIER "${_foreign_name}" _foreign_name)
        set(CARGO_TARGET_DIR ${CMAKE_BINARY_DIR}/nros-rust-ws-${_foreign_name})
    endif()


    # Determine library filename from package name
    string(REPLACE "-" "_" LIB_STEM ${_nros_cb_ident})
    set(LIB_NAME "lib${LIB_STEM}.a")

    # phase-336 — the profile and its target directory come from the shared
    # table (`nros dev profile`). This block used to be a fourth copy of the
    # mapping, defaulting to a literal that outlived the name it referred to.
    nros_resolve_cargo_profile()
    set(_nros_cargo_profile "${NROS_CARGO_PROFILE}")
    set(_nros_cargo_profile_dir "${NROS_CARGO_PROFILE_DIR}")

    # phase-340 W3 — one spelling, host included. `nros_detect_rust_target()`
    # always names a triple now (its unknown-arch fallback resolves the host
    # one), so the "no --target, no triple in the path" branch is gone. It was
    # the only way for this lane to emit cargo's implicit host spelling, which
    # is a distinct `-C metadata` identity that shares nothing with the
    # explicit one.
    if(NOT NROS_RUST_TARGET)
        message(FATAL_ERROR
            "nros_cargo_build: NROS_RUST_TARGET is empty. Call "
            "nros_detect_rust_target() first — a host build names its triple "
            "explicitly here.")
    endif()
    # phase-400 W5.b — the root-workspace dir needs the triple, the profile AND
    # this package's features, so it is resolved here rather than at the branch
    # that chose it. A foreign workspace root keeps its own dir (issue 0616).
    if(_nros_defer_root_cargo_dir)
        _nros_root_cargo_dir(CARGO_TARGET_DIR "${ARG_FEATURES}" "${_nros_cb_ident}")
    endif()

    # The invariant, enforced rather than described (issue 0616). A naming
    # scheme keeps roots apart only until someone adds a caller; this catches
    # it at configure, where the message can name both claimants. Two foreign
    # roots whose directories share a basename would otherwise collide here
    # silently, and the failure they'd produce is a duplicate lang item six
    # build steps later.
    string(MAKE_C_IDENTIFIER "${CARGO_TARGET_DIR}" _td_key)
    get_property(_td_owner GLOBAL PROPERTY "_NROS_TARGET_DIR_OWNER_${_td_key}")
    if(_td_owner AND NOT _td_owner STREQUAL _cargo_ws_root)
        # History: issue 0616.
        message(FATAL_ERROR
            "nros_cargo_build: two cargo workspace roots would share one --target-dir.\n"
            "  target-dir: ${CARGO_TARGET_DIR}\n"
            "  claimed by: ${_td_owner}\n"
            "  now also:   ${_cargo_ws_root}\n"
            "A target-dir serves exactly ONE workspace root: cargo keys a unit by the "
            "path spelling its root implies, so the same crate gets two `-C metadata` "
            "identities and `nros-platform`'s single `#[global_allocator]` is then "
            "defined twice. Give the new root its own directory.")
    endif()
    set_property(GLOBAL PROPERTY "_NROS_TARGET_DIR_OWNER_${_td_key}" "${_cargo_ws_root}")

    set(LIB_PATH ${CARGO_TARGET_DIR}/${NROS_RUST_TARGET}/${_nros_cargo_profile_dir}/${LIB_NAME})
    set(TARGET_ARGS --target ${NROS_RUST_TARGET})

    # Bridge Kconfig → env vars before invoking Cargo
    nros_set_cargo_env_from_kconfig()

    # Issue 2407 -- the STATICLIB ONLY. `nros-c` is ["staticlib", "cdylib",
    # "lib"] and `nros-cpp` ["staticlib", "lib"], and cargo passes no `-C lto`
    # to a crate that also emits an rlib -- silently -- so `cargo build` here
    # dropped the profile's LTO for every Zephyr C/C++ image. `cargo rustc
    # --lib --crate-type staticlib` emits the archive alone, and LTO applies.
    # Gate: `check-staticlib-only-roads`.
    set(CARGO_ARGS
        rustc
        --lib
        --crate-type staticlib
        -p ${ARG_PACKAGE}
        --manifest-path ${_cargo_manifest}
        --target-dir ${CARGO_TARGET_DIR}
        --no-default-features
    )
    # phase-481 W1 (RFC-0098 D11) -- the image's `[image.<id>] env` rows that no
    # Kconfig symbol carries, as issue 1712's unforced `[env]` file: an exported
    # variable still wins, and cargo fingerprints each row's value.
    nros_image_env_cargo_flags(_nros_image_env_flags)
    list(APPEND CARGO_ARGS ${_nros_image_env_flags})
    if(_nros_cargo_profile STREQUAL "dev")
    elseif(_nros_cargo_profile STREQUAL "release")
        # profile-literal-ok: flag mapping — the dev/release/custom translation of the RESOLVED profile
        list(APPEND CARGO_ARGS --release)
    else()
        list(APPEND CARGO_ARGS --profile ${_nros_cargo_profile})
    endif()

    if(ARG_FEATURES)
        list(APPEND CARGO_ARGS --features ${ARG_FEATURES})
    endif()

    if(TARGET_ARGS)
        list(APPEND CARGO_ARGS ${TARGET_ARGS})
    endif()

    # Tier-2/3 embedded targets (armv7a / thumbv* / riscv32) need a
    # nightly toolchain with rust-src + build-std. The workspace's
    # stable rust-toolchain.toml doesn't ship those targets, so
    # override via RUSTUP_TOOLCHAIN and add `-Z build-std`. Issue 2312: the
    # channel is the pinned nightly read from its one source, the same one
    # `nros setup board` installs and `nros build`'s preflight checks.
    set(_rustup_override "")
    nros_rust_target_builds_std("${NROS_RUST_TARGET}" _nros_builds_std)
    if(_nros_builds_std)
        nros_pinned_nightly(_nros_nightly)
        set(_rustup_override RUSTUP_TOOLCHAIN=${_nros_nightly})
        list(APPEND CARGO_ARGS -Z "build-std=core,alloc,compiler_builtins")
    else()
        # Issue 2370 — every other target builds on the PINNED toolchain when
        # nothing chose one for this app (no `RUSTUP_TOOLCHAIN`, no rustup
        # override above the app dir): the one `nros setup` provisions targets
        # on. A west app copied out of this checkout has no
        # `rust-toolchain.toml` above it, so the command's rustup would
        # otherwise answer with the host's default. The same rule as the cmake
        # road (issue 1914) and `nros build`'s cargo road.
        nros_pin_default_rust_toolchain()
        nros_rust_toolchain_env(_rustup_override)
    endif()

    # phase-400 W5.c — the headers are declared where the CONSUMERS look, which
    # is the per-image dir, not inside cargo's target dir. `cargo-out-dir-headers.py`
    # places them there from `$OUT_DIR` (cargo's own location for build-script
    # output, reported on the stable JSON stream even on a cache hit). Under a
    # SHARED target dir the old spelling named a file this image would never
    # write — image B gets a cargo cache hit and its build script never runs.
    set(_nros_hdr_root "${NROS_GENERATED_HEADER_DIR}")
    # Issue 1852 — the per-build header paths from the one layout definition.
    nros_generated_header(_nros_c_cfg_h "${_nros_hdr_root}" c nros_config_generated.h)
    nros_generated_header(_nros_c_api_h "${_nros_hdr_root}" c nros_generated.h)
    nros_generated_header(_nros_cpp_cfg_h "${_nros_hdr_root}" cpp nros_cpp_config_generated.h)
    set(_cargo_byproducts ${LIB_PATH})
    set(_nros_placer_pkgs --package ${_nros_cb_ident})
    if(_nros_cb_ident STREQUAL "nros-c")
        list(APPEND _cargo_byproducts
            ${_nros_c_cfg_h}
            ${_nros_c_api_h}
        )
    elseif(_nros_cb_ident STREQUAL "nros-cpp")
        # nros-cpp's Cargo dep on nros-c transitively runs nros-c's
        # build.rs, which writes both nros-c headers via cbindgen.
        # Declare them as byproducts so Ninja can order user TUs
        # that include them (`<rclcpp/parameter.hpp>` →
        # `<rclc/types.h>` → `<rclc/detail/nros_generated.h>`) after this
        # target instead of failing with "No such file or directory"
        # when only CONFIG_NROS_CPP_API=y (no separate nros-c build).
        list(APPEND _cargo_byproducts
            ${_nros_cpp_cfg_h}
        )
        # Phase 168.X gap 1 — when nros-c is built separately
        # (CPP_API path now builds it alongside nros-cpp for the log
        # glue), the c-format header is already declared as a
        # byproduct of `nros_c_cargo_build`. Declaring it on both
        # targets makes ninja error with "multiple rules generate".
        # Only claim it for nros-cpp when nros-c is NOT being built.
        if(NOT TARGET nros_c_cargo_build)
            list(APPEND _cargo_byproducts
                ${_nros_c_cfg_h}
                ${_nros_c_api_h}
            )
            # Issue 1824 — and PLACE them: nros-c's build script writes them
            # into nros-c's `$OUT_DIR` only, so without its package on the
            # placer they would be declared and never produced. (They used to
            # arrive through the flat target-dir copy, which IS this header
            # root — the side channel the issue deleted.) Not when nros-c has
            # its own build: that target places them, from the unit its own
            # archive links.
            list(APPEND _nros_placer_pkgs --package nros-c)
        endif()
    endif()

    # Pass both ZPICO_* and XRCE_* env vars — build.rs ignores vars it
    # doesn't consume, so it's safe to pass both sets unconditionally.
    # This is intentionally an always-evaluated target instead of an OUTPUT
    # rule keyed only on the static archive: build.rs also refreshes the
    # per-build generated headers, and stale headers can break C/C++ compiles
    # even when Cargo considers the archive fresh.
    # Derive target name from package: nros-c → nros_c_cargo
    string(REPLACE "-" "_" _target_stem ${_nros_cb_ident})
    set(_target_name "${_target_stem}_cargo")

    nros_cross_cc_env(_cc_env "${NROS_RUST_TARGET}")

    # Forward every resolved knob to the cargo invocation (issue 0316).
    #
    # This matters more than it looks: `set(ENV{X})` only changes the CONFIGURE
    # -time environment, and cargo runs at BUILD time under ninja. The only
    # values that reach a build.rs are the ones named here, whose `$ENV{}` is
    # expanded at configure time and baked into the build command. A knob that
    # is resolved but not listed is silently unreachable from Kconfig.
    #
    # The list used to be hand-maintained and had drifted three ways: the XRCE
    # entries used the unprefixed spelling that no build.rs reads (the readers
    # in nros-rmw-xrce-cffi/build.rs want `NROS_XRCE_*`), while
    # NROS_EXECUTOR_MAX_CBS and the RFC-0049 tx trio were resolved into the
    # environment but never forwarded at all. Generating the list from
    # NROS_RESOLVED_KNOBS makes "resolved but not forwarded" unrepresentable.
    set(_nros_knob_env "")
    foreach(_knob IN LISTS NROS_RESOLVED_KNOBS)
        list(APPEND _nros_knob_env "${_knob}=${NROS_RESOLVED_${_knob}}")
        # Issue 1549 -- and which rung decided it, for the boot record
        # (`nros-node/build.rs` reads the ones the record carries).
        if(DEFINED NROS_KNOB_SOURCE_${_knob})
            list(APPEND _nros_knob_env
                "NROS_KNOB_SOURCE_${_knob}=${NROS_KNOB_SOURCE_${_knob}}")
        endif()
    endforeach()

    # phase-412 -- the boot self-report. A BOOL, so it does not go through the
    # resolve ladder: that machinery carries a tri-state (env > Kconfig >
    # derived, with -1 and 0 as sentinels for "derive it") and a bool has no
    # derive state to represent. Putting one through would mean inventing a
    # third meaning for a sentinel, which is the shape that has already produced
    # three double-resolution defects in this file.
    #
    # But it rides THIS list, not `set(ENV{})`, for the reason the comment below
    # gives: the cargo that reads it is spawned by a custom target at BUILD
    # time, so a configure-time environment never reaches it. Written the wrong
    # way first, and the image linked without the record while every cmake
    # variable said it was on -- the delivery-failure class phase-412 W4 exists
    # for, arriving in the work that was meant to instrument it.
    if(CONFIG_NROS_BOOT_REPORT)
        list(APPEND _nros_knob_env "NROS_BOOT_REPORT=1")
    endif()
    # Issue 1036 -- stated BOTH ways, so the build script's own default (on
    # exactly when the boot report is) never decides for a Zephyr image.
    if(CONFIG_NROS_ARENA_EXHAUSTION_IS_FATAL)
        list(APPEND _nros_knob_env "NROS_ARENA_EXHAUSTION_IS_FATAL=1")
    else()
        list(APPEND _nros_knob_env "NROS_ARENA_EXHAUSTION_IS_FATAL=0")
    endif()
    # phase-474 I1 -- the drain-and-report hook's default, on this list for the
    # boot report's reason above (a Rust-lane image reads it from DOTCONFIG).
    if(CONFIG_NROS_VIOLATION_DRAIN_REPORT)
        list(APPEND _nros_knob_env "NROS_VIOLATION_DRAIN_REPORT=1")
    endif()
    # phase-474 I2 -- when the contract monitors arm.
    if(CONFIG_NROS_MONITOR_ARM_ON_CALL)
        list(APPEND _nros_knob_env "NROS_MONITOR_ARM_ON_CALL=1")
    endif()
    # phase-474 I3 -- the callback trace's take events, image-wide.
    if(CONFIG_NROS_TRACE_TAKES)
        list(APPEND _nros_knob_env "NROS_TRACE_TAKES=1")
    endif()

    # Issue 1550 -- the domain's rung, for the boot record. The VALUE reaches
    # the image through `app_config.h` and is stamped at boot from what the
    # resolver actually used; what only the configure knows is which fragment
    # stated it (default / kconfig / snippet / command-line).
    nros_domain_provenance(_nros_domain_src _nros_domain_label)
    list(APPEND _nros_knob_env "NROS_KNOB_SOURCE_NROS_DOMAIN_ID=${_nros_domain_src}")
    message(STATUS
        "nros: CONFIG_NROS_DOMAIN_ID=${CONFIG_NROS_DOMAIN_ID} from ${_nros_domain_label}")

    # phase-351 W5 — the board FACTS + SITE config ride the same command, for
    # the same reason the knobs do: Zephyr's cargo is spawned by this custom
    # target, and `set(ENV{})` would only touch the configure-time process.
    # Corrosion's `corrosion_set_env_vars` (the seam every other lane uses) is
    # not available here — zephyr-lang-rust builds its own cargo command — so
    # the delivery is the same VALUES through this lane's own carrier.
    nros_resolve_board_facts()
    # Issue 2400 W4 -- the stack-floor measurement rows the Rust lane carries too.
    nros_stack_floor_zephyr_cargo_env(_nros_stack_floor_env)
    # Phase-557 W9a -- and `.su` frames for the C cc-rs builds on this lane.
    nros_stack_floor_zephyr_cc_env(_cc_env)
    set(_nros_facts_env "")
    foreach(_fact IN LISTS NROS_BOARD_FACTS_ENV)
        list(APPEND _nros_facts_env "${_fact}")
    endforeach()

    # phase-336 — the preset's definition rides on the command, so a crate whose
    # own manifest declares no `nros-*` profile still resolves the name. Empty
    # for a user-owned profile, whose manifest governs.
    # phase-517 W10 — the cargo this command runs, resolved the way every
    # other cargo here is (`nros_rust_tool`, issue 1304): PATH, then rustup's
    # proxies, then `~/.cargo/bin`. A bare `cargo` failed for any reader of
    # integration-zephyr.md whose `west build` ran in a shell without
    # `~/.cargo/bin` on PATH — `nros setup` installs rustup there and touches no
    # PATH — as `FileNotFoundError: … 'cargo'` from the header placer
    # (measured on the installed track).
    nros_rust_tool(_nros_cb_cargo cargo)
    add_custom_target(${_target_name}_build
        COMMAND ${CMAKE_COMMAND} -E env
            ${_rustup_override}
            ${_cc_env}
            ${_nros_knob_env}
            ${_nros_facts_env}
            ${_nros_stack_floor_env}
            ${NROS_CARGO_PROFILE_ENV}
            NROS_PLATFORM_CFFI_INCLUDE=$ENV{NROS_PLATFORM_CFFI_INCLUDE}
            # phase-400 W5.c — cargo runs UNDER the placer, not piped into it:
            # `add_custom_target(COMMAND …)` has no shell, so there is no pipe.
            # One process tree, one exit code, and stderr untouched —
            # `json-render-diagnostics` keeps diagnostics human on stderr and
            # leaves stdout pure JSON for the placer to read `out_dir` from.
            python3 ${NROS_REPO_DIR}/scripts/build/cargo-out-dir-headers.py
                ${_nros_placer_pkgs}
                --dest ${_nros_hdr_root}
                -- ${_nros_cb_cargo} ${CARGO_ARGS} --message-format=json-render-diagnostics
        BYPRODUCTS ${_cargo_byproducts}
        COMMENT "Building ${_nros_cb_ident} via Cargo"
        VERBATIM
    )
    # nros_cargo_build() calls that share a workspace root share a
    # ${CARGO_TARGET_DIR} (issue 0616 split the foreign roots off into their
    # own). Serialize Cargo frontends to avoid artifact-dir lock stalls;
    # Cargo/rustc still get parallel compiler tokens from the inherited
    # jobserver. Kept unconditional across roots: the ordering is also what
    # makes the generated runtime crate build after the nros-c/nros-cpp
    # headers it includes, and one frontend at a time is cheap.
    if(NOT _nros_cb_ident STREQUAL "nros-c" AND TARGET nros_c_cargo_build)
        add_dependencies(${_target_name}_build nros_c_cargo_build)
    endif()
    if(NOT _nros_cb_ident STREQUAL "nros-c"
       AND NOT _nros_cb_ident STREQUAL "nros-cpp"
       AND TARGET nros_cpp_cargo_build)
        add_dependencies(${_target_name}_build nros_cpp_cargo_build)
    endif()

    add_library(${_target_name} STATIC IMPORTED GLOBAL)
    set_target_properties(${_target_name} PROPERTIES
        IMPORTED_LOCATION ${LIB_PATH}
    )
    add_dependencies(${_target_name} ${_target_name}_build)
    # Issue 2810 -- order cargo after the knob environment check, so a refused
    # build stops before compiling with the configure's stale values.
    if(TARGET nros_knob_env_check)
        add_dependencies(${_target_name}_build nros_knob_env_check)
    endif()
endfunction()
