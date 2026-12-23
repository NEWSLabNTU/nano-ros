# NanoRosSizingDescriptor.cmake — phase-454 W4, RFC-0100 D4
#
# The CMake side of the one sizing descriptor `nros configure` writes per entry:
#
#     <build>/nros/sizing/<entry>.toml
#
# CMake does NOT parse it. The schema has exactly one reader
# (`packages/tooling/nros-sizing-descriptor`), and a second parser written in
# CMake would be the drift class `check-ffi-struct-mirrors` and
# `check-platform-abi-mirror` police one layer down — two spellings of one
# format, held equal by nothing. So this module asks the CLI
# (`nros dev image sizing-descriptor --output-cmake`) and `include()`s the answer.
#
# ## The freshness rule this module owes — issue 1018
#
# `execute_process()` has already run by the time ninja decides anything, so a
# configure-time emitter has no `DEPENDS` to carry its inputs. The freshness of
# what it emits therefore reduces to *does a configure happen*, and the only way
# to make one happen is `CMAKE_CONFIGURE_DEPENDS`. Two things go on that list
# here, and leaving out either is the failure 1018 measured:
#
#   * the DESCRIPTOR, so editing a contract and re-syncing re-configures;
#   * the TOOL, through `nros_codegen_tool_reconfigure()`, so rebuilding `nros`
#     re-configures. That is the half #182 registered at one of four sites and
#     the half the Zephyr interfaces generator was missing, which left a
#     single-example image holding museum generated code after a CLI rebuild.
#
# ## What a caller reads, and how a refusal reaches it — RFC-0100 D6
#
# A STATED field becomes `set(NROS_SIZING_<FIELD> <value>)`. A REFUSED one gets
# NO value variable at all and a `set(NROS_SIZING_<FIELD>_REFUSED "<reason>")`
# beside it; an ABSENT one gets `set(NROS_SIZING_<FIELD>_ABSENT TRUE)`. So
#
#     if(DEFINED NROS_SIZING_TARGET_POINTER_BYTES)
#
# is the only road to a number, and there is no spelling of "read it, and if it
# is empty use 8" that skips the check. That is D6 in CMake's vocabulary: a
# consumer either reads a value this model derived or reads nothing at all.
#
# The per-endpoint table arrives as parallel lists — `NROS_SIZING_ENDPOINT_KIND`,
# `_TYPE`, `_TOPIC`, `_DEPTH`, `_REGISTRATION_PATH`, `_STORAGE_BYTES` — each with
# `NROS_SIZING_ENDPOINT_COUNT` elements, indexed together. A refused cell is the
# literal `REFUSED` and an absent one `ABSENT`, never an empty element: an empty
# element vanishes on the next `list()` operation, which would shorten one column
# and silently mis-align every row after it.

include_guard(GLOBAL)

include("${CMAKE_CURRENT_LIST_DIR}/NanoRosDiagnostics.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosFeatureImage.cmake")  # issue 2702
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCliRows.cmake")  # issue 2200

# phase-462 W6c -- `_nros_board_rx_cost_args`, the board's `[board.rx]`.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosBoardRxCost.cmake")
# phase-530 W4 (RFC-0120 D5) -- the west decision fragment is held to the
# module's decision by a promise check.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosPromise.cmake")

# _nros_sizing_contract_verdict(<rc> <stderr>) -- #5599
#
# Stops the configure when `nros dev image sizing-descriptor` refused on the
# contract join's verdict: the endpoints the code creates do not match the
# contract. The CLI exits 4 for that and only that (`EXIT_CONTRACT_VERDICT` in
# nros-cli-core's contract_join.rs).
#
# Every writer below may carry on past a failed write, keeping its default
# sizes (RFC-0100 D6), and they used to carry on past this one too. On the C
# and C++ roads that built and booted a refused contract with no declared row
# at all: no configure error, no boot check, nothing. The cargo road already
# stops on the verdict; this makes every road agree.
function(_nros_sizing_contract_verdict _rc _err)
    if(NOT "${_rc}" STREQUAL "4")
        return()
    endif()
    message(FATAL_ERROR
        "nano-ros: the sizing descriptor was refused because the endpoints the code "
        "creates do not match the contract:\n${_err}\n"
        "Fix the contract entry or the call site; the build does not continue on "
        "default sizes past a contract it was told to check.")
endfunction()

# nros_sizing_descriptor_path(<out_var> <build_dir> <entry>)
#
# The ONE path rule, mirroring `nros_sizing_descriptor::descriptor_path`. Spelled
# here rather than inline at each call site for the reason `model_location`
# exists one artifact over: three consumers each derived the SystemModel path
# independently and two of them drifted.
function(nros_sizing_descriptor_path _out_var _build_dir _entry)
    set(${_out_var} "${_build_dir}/nros/sizing/${_entry}.toml" PARENT_SCOPE)
endfunction()

# _nros_sizing_target_args(<out_var>) — phase-457 W4
#
# The `[target]` arguments for a `ws sizing-descriptor` invocation: either
# `--host-build`, or `--target-triple <t>`, or nothing.
#
# ONE SPELLING, called by both producers. `from_model` and `from_leaf` each built
# `--host-build` themselves, identically, and each omitted the triple — so a
# CROSS cmake image got a REFUSED `pointer_bytes`/`max_align` on both roads, and
# `storage_bytes` with them (a receive region is sized from the pointer width).
# Fixing one would have left the other, which is issue 1513's shape and #282's
# before it: a second copy of a rule is how a class fix stops being one.
#
# `--host-build` answers only the NATIVE case — the target IS this process, which
# is RFC-0100 D1's single exemption to "build scripts run for the host"
# (phase-118-E). For a cross configure the triple is resolvable right here, and
# `_nros_resolve_rust_target()` is the one way to ask: never `Rust_CARGO_TARGET`,
# a normal var that does not survive `add_subdirectory()` (phase-155's wrong-arch
# link).
#
# Emits NOTHING when cross-compiling and the resolver has no answer, so the
# writer REFUSES rather than guessing. A guessed pointer width under-sizes a
# ring's length array, and the CLI's own `size_of` would answer for the host.
function(_nros_sizing_target_args _out_var)
    set(_args "")
    if(NOT CMAKE_CROSSCOMPILING)
        set(_args --host-build)
    elseif(COMMAND _nros_resolve_rust_target)
        _nros_resolve_rust_target(_nsta_triple)
        if(_nsta_triple)
            set(_args --target-triple "${_nsta_triple}")
        endif()
    endif()
    # SAY which branch was taken. A silent no-op here is the "green that never
    # ran" shape: the `COMMAND` guard above means a configure that never included
    # `NanoRosCodegenCore` would quietly keep refusing `[target]` and look exactly
    # like one that resolved it. The printed line is the only evidence, the same
    # reason the Corrosion resolver prints its origin (issue 0500).
    if(_args)
        message(STATUS "nano-ros: sizing descriptor [target] via ${_args}")
    else()
        message(STATUS
            "nano-ros: sizing descriptor [target] REFUSED -- cross-compiling and "
            "no rustc triple resolvable here, so `pointer_bytes` is not guessed")
    endif()
    set(${_out_var} "${_args}" PARENT_SCOPE)
endfunction()

# _nros_sizing_bound_args(<out_var>) — phase-457-payload W2
#
# The `--bound-inventory` arguments for a `ws sizing-descriptor` invocation: one
# per bound table this configure's interface closure REGISTERED.
#
# EXPORTED, not re-derived. Codegen already walked every type and wrote
# `nros_message_bounds.json` beside each `nros_message_bounds.cmake` fragment,
# and `nros_message_bounds_register_fragment` already collects those fragments
# image-wide for the message-bound aggregator. This reads that SAME list, so the
# descriptor and the aggregator cannot disagree about which packages are in the
# closure. The JSON sibling is named by `nros_message_bounds_files()`, the one
# function that owns both file names, never spelled here.
#
# ONE SPELLING, called by both producers, for the reason
# `_nros_sizing_target_args` gives above.
#
# EVERY registered table is passed, present or not. On the non-Zephyr cmake lane
# a table is a BUILD-time output, so on a clean tree it is absent at the first
# configure; the CLI then REFUSES the bound fields naming that table's package,
# which is the aggregator's rule for the same list ("a promise rather than a
# fact"). No table is a `CMAKE_CONFIGURE_DEPENDS` (see below).
#
# THE SEED'S TABLES fill in every package this configure did not register
# (`nros_resolved_bound_tables`). A configure whose entry is a Rust
# `nros::main!` -- what `nros build` picks for a freertos or a native board --
# calls no `nros_find_interfaces()`, so it registers NO fragment, while
# `nros configure` composed the image's message-bound seed over the metadata
# probe's tables for the same closure. Before they reached this writer the
# descriptor refused `wire_bound_bytes` on every subscription, every
# `described_payload_classes` reader fell to its crate default, and an image
# receiving types over the large-class size failed subscription setup -- while
# the cargo road, over the same declarations, derived them (issue 1393's
# class: a producer refusing because its ROAD handed it no input). A package
# this configure registered keeps its own table, so a C/C++ configure is
# unchanged. The probe's tables and the record naming them are both written
# by `nros configure` before cmake runs; the record is a
# configure dependency (issue 1018), the tables are not (their digests are in
# it).
function(_nros_sizing_bound_args _out_var)
    set(_args "")
    set(_pkgs "")
    set(_registered 0)
    set(_present 0)
    if(COMMAND nros_message_bounds_fragments AND COMMAND nros_message_bounds_files)
        nros_message_bounds_fragments(_nsba_frags)
        foreach(_nsba_frag IN LISTS _nsba_frags)
            get_filename_component(_nsba_dir "${_nsba_frag}" DIRECTORY)
            nros_message_bounds_files("${_nsba_dir}" _nsba_json _nsba_unused)
            list(APPEND _args --bound-inventory "${_nsba_json}")
            get_filename_component(_nsba_pkg "${_nsba_dir}" NAME)
            list(APPEND _pkgs "${_nsba_pkg}")
            math(EXPR _registered "${_registered} + 1")
            # Counted, never made a configure dependency (phase-530 W7): the
            # table is an output of the build-time codegen command, so a build
            # that re-ran it would make the next build re-configure; its inputs
            # are configure dependencies already (`nros_generate_interfaces()`).
            if(EXISTS "${_nsba_json}")
                math(EXPR _present "${_present} + 1")
            endif()
        endforeach()
    endif()
    set(_seeded 0)
    if(COMMAND nros_resolved_bound_tables)
        nros_resolved_bound_tables(_nsba_seed _nsba_rec)
        foreach(_nsba_json IN LISTS _nsba_seed)
            get_filename_component(_nsba_dir "${_nsba_json}" DIRECTORY)
            get_filename_component(_nsba_pkg "${_nsba_dir}" NAME)
            if(_nsba_pkg IN_LIST _pkgs)
                continue()
            endif()
            list(APPEND _args --bound-inventory "${_nsba_json}")
            list(APPEND _pkgs "${_nsba_pkg}")
            math(EXPR _seeded "${_seeded} + 1")
            if(EXISTS "${_nsba_json}")
                math(EXPR _present "${_present} + 1")
            endif()
        endforeach()
        if(_seeded GREATER 0)
            set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_nsba_rec}")
        endif()
    endif()
    math(EXPR _named "${_registered} + ${_seeded}")
    # SAY which branch was taken -- the same reason as `[target]` above. A
    # configure that registered no table and one whose tables were all read
    # otherwise look identical, and only one of them states a bound; and a
    # table this configure registered and one `nros configure` composed over are
    # different provenances.
    set(_from "${_registered} registered table(s)")
    if(_seeded GREATER 0)
        string(APPEND _from " and ${_seeded} table(s) `nros configure` composed the "
            "message-bound seed over")
    endif()
    if(_named EQUAL 0)
        message(STATUS
            "nano-ros: sizing descriptor bounds REFUSED -- this configure registered "
            "no message-bound table and `nros configure` recorded none, so "
            "`wire_bound_bytes` and `[types]` are not stated")
    elseif(_present LESS _named)
        message(STATUS
            "nano-ros: sizing descriptor bounds REFUSED -- ${_present} of ${_named} "
            "bound table(s) exist (${_from}); a registered one is built by the first "
            "build and read from the next configure, a seeded one by `nros configure`")
    else()
        message(STATUS "nano-ros: sizing descriptor bounds from ${_from}")
    endif()
    set(${_out_var} "${_args}" PARENT_SCOPE)
endfunction()

# _nros_sizing_heap_args(<out_var>) — issue 1653, RFC-0100 D11
#
# `--heap-budget-bytes <n>` when the caller of this configure stated the BOARD
# heap (`-DNROS_BOARD_HEAP_BUDGET_BYTES`, which `nros build` stage 4 passes from
# `[knobs.memory] heap_bytes`), or nothing -- and then the descriptor
# REFUSES `[target] heap_budget_bytes`, Cyclone's "nobody said".
#
# The configure never reads the board file itself: that would be a second
# reader of the board's knobs (RFC-0064 R5 D4). A value that is not a count is a
# FATAL_ERROR, because sizing a heap check from a typo while the board believes
# it stated one is the silent default D6 forbids.
function(_nros_sizing_heap_args _out_var)
    set(${_out_var} "" PARENT_SCOPE)
    if(NOT DEFINED NROS_BOARD_HEAP_BUDGET_BYTES OR NROS_BOARD_HEAP_BUDGET_BYTES STREQUAL "")
        return()
    endif()
    if(NOT NROS_BOARD_HEAP_BUDGET_BYTES MATCHES "^[0-9]+$")
        message(FATAL_ERROR
            "nano-ros: NROS_BOARD_HEAP_BUDGET_BYTES=${NROS_BOARD_HEAP_BUDGET_BYTES} is not a "
            "count of bytes. It is the board's `[knobs.memory] heap_bytes`, passed by "
            "`nros build`; unset it to leave the heap budget unstated.")
    endif()
    set(${_out_var} --heap-budget-bytes "${NROS_BOARD_HEAP_BUDGET_BYTES}" PARENT_SCOPE)
endfunction()

# nros_sizing_descriptor_from_model(<out_var>) — phase-454 W14
#
# WRITE a descriptor for this entry from its resolved SystemModel, and remember
# the path so the cargo lane can be told about it.
#
# ## Why a cmake road needs its own producer
#
# `nros configure` writes a descriptor for a single-package cargo LEAF, where the CLI
# has the leaf's `metadata/` probe and its `generated/` bound tables to hand. A
# cmake / Zephyr west / NuttX entry has NEITHER. Its one statement of what the
# image declares is the resolved SystemModel — so through phase-454 W12 this
# road wrote no descriptor at all and every RFC-0100 D5 derivation was inert on
# it, which is exactly what W11 measured.
#
# What the model-only producer may CLAIM is settled by RFC-0100 D6: STATE what
# the inputs support, REFUSE per field on an input that is missing.
# phase-454 W14 refused `wire_bound_bytes`, `storage_bytes`, `[types]`'s three
# maxima and `registration_path` outright on this road (issue 1393). That issue
# is CLOSED: phase-457-payload W2 hands this producer the bound tables the
# closure registered (`_nros_sizing_bound_args`), phase-457 W4 the triple
# (`_nros_sizing_target_args`), and the producer composes each field with the
# leaf road's own code. What still refuses is per input: a table not built yet
# (named), and an in-place backend's subscription path wherever no FRESH probe
# sidecar in `WORKSPACE` could be attributed to it by the contract join
# (issue 1594). `Fact::stated()` is the only accessor
# that yields a value, so a consumer cannot read a refusal as a default.
#
# ## Three things this function does NOT do
#
# * It does not write a file for a model that describes no wiring. The CLI
#   reports that and writes nothing, so `nros_sizing_descriptor_read()` below
#   finds none and every consumer keeps its defaults — "no contract, no change",
#   which is phase-454 W12's own control held on this road.
# * It does not fail a configure. A model this producer cannot read leaves the
#   build exactly where it was, for the reason `resolve_image` states one
#   artifact over: making a descriptor a new way for a build to stop would be a
#   regression paid by every image for the benefit of the few that derive.
# * It does not GUESS a target. `_nros_sizing_target_args` passes
#   `--host-build` for a native configure and the resolved rustc triple for a
#   cross one (phase-457 W4); a cross configure with no resolvable triple gets a
#   REFUSED `[target]`, naming the board rule (RFC-0100 D1), and says so.
function(nros_sizing_descriptor_from_model _out_var)
    cmake_parse_arguments(_nsw "" "CLI;MODEL;ENTRY;BUILD_DIR;RMW;METADATA;WORKSPACE;SCHED_TASK_RECORD" "" ${ARGN})
    set(${_out_var} "" PARENT_SCOPE)

    set(_build_dir "${_nsw_BUILD_DIR}")
    if(NOT _build_dir)
        set(_build_dir "${CMAKE_BINARY_DIR}")
    endif()

    # RFC-0100 D12 (issue 1649) -- every ENTRY of this configure links the one
    # runtime, whether or not its model describes wiring, so it is recorded
    # BEFORE the early returns below: an entry that writes no descriptor still
    # shares the runtime, and `nros_sizing_descriptor_cargo_env` must not size
    # that runtime from the others' file as if it were alone. The inputs every
    # entry hands the producer are recorded beside it for the runtime write.
    if(_nsw_ENTRY)
        set_property(GLOBAL APPEND PROPERTY NROS_SIZING_RUNTIME_ENTRIES "${_nsw_ENTRY}")
        set_property(GLOBAL APPEND PROPERTY NROS_SIZING_RUNTIME_RMWS "${_nsw_RMW}")
        set_property(GLOBAL PROPERTY NROS_SIZING_RUNTIME_BUILD_DIR "${_build_dir}")
        if(_nsw_CLI)
            set_property(GLOBAL PROPERTY NROS_SIZING_RUNTIME_CLI "${_nsw_CLI}")
        endif()
        if(_nsw_METADATA)
            set_property(GLOBAL PROPERTY NROS_SIZING_RUNTIME_METADATA "${_nsw_METADATA}")
        endif()
        if(_nsw_WORKSPACE)
            set_property(GLOBAL PROPERTY NROS_SIZING_RUNTIME_WORKSPACE "${_nsw_WORKSPACE}")
        endif()
    endif()

    if(NOT _nsw_ENTRY OR NOT _nsw_MODEL OR NOT EXISTS "${_nsw_MODEL}")
        return()
    endif()
    if(NOT _nsw_CLI OR NOT EXISTS "${_nsw_CLI}")
        return()
    endif()

    # Issue 1018 — the MODEL is an input to a CONFIGURE-TIME emitter, so its
    # freshness reduces to "does a configure happen". The tool half is
    # registered by `nros_sizing_descriptor_read()` below, which every caller of
    # this function calls next.
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_nsw_MODEL}")

    _nros_sizing_target_args(_host_arg)
    set(_rmw_arg "")
    if(_nsw_RMW)
        set(_rmw_arg --rmw "${_nsw_RMW}")
    endif()

    # phase-457 W0 (issue 1407) — the COMPONENT METADATA, composed with the
    # contract by the same `merged_per_kind_max` `nros dev image entity-inventory`
    # uses. Without it this producer derived over the contract's nodes alone,
    # while the `NROS_DECLARED_*` carriers beside it derived over every
    # REGISTERED component — two numbers for one image, the descriptor's the
    # smaller, and a short `NROS_EXECUTOR_MAX_NODES` is `NodeTableFull` at boot.
    #
    # The path comes from the function that owns it, never spelled here: the
    # emitter (`_nros_metadata_emit`) and every reader must agree on one
    # location. ABSENT is a normal state — a configure where nothing called
    # `nano_ros_node_register()` has no such file, and the contract's set is
    # then the whole truth — so the flag is only passed when the file exists.
    # Passing a path that is not there would make the CLI fail the configure for
    # the most ordinary shape in the tree.
    set(_meta_arg "")
    set(_meta "${_nsw_METADATA}")
    if(NOT _meta AND COMMAND nros_entity_inventory_metadata_file)
        nros_entity_inventory_metadata_file(_meta)
    endif()
    if(_meta AND EXISTS "${_meta}")
        set(_meta_arg --metadata "${_meta}")
        # Issue 1018 again: a configure-time emitter's inputs reduce to "does a
        # configure happen", and this is now one of them.
        set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_meta}")
    endif()

    _nros_sizing_bound_args(_bound_args)
    _nros_sizing_heap_args(_heap_args)
    _nros_board_rx_cost_args(_rx_args)

    # Issue 1594 -- the WORKSPACE whose metadata-probe sidecars carry each
    # subscription's REGISTRATION observation (`in_place`). Without it every
    # subscription on an in-place backend (zenoh, XRCE) refuses its
    # `registration_path` and keeps a receive region. The CLI joins a FRESH
    # sidecar's observation onto the model's rows by the contract join's own rule
    # and prints every sidecar it read as an `input <path>` line, registered below
    # as a configure dependency (issue 1018). A root that is not a workspace is
    # reported by the CLI and costs nothing but the observation.
    set(_ws_arg "")
    if(_nsw_WORKSPACE AND IS_DIRECTORY "${_nsw_WORKSPACE}/src")
        set(_ws_arg --workspace "${_nsw_WORKSPACE}")
    endif()

    # Issue 1970 -- `codegen entry`'s priority record, which names this
    # entry's sched tasks: on a board whose runner sizes each sched task's executor from its
    # own members, the CLI states one `[[sched_task]]` row per sched task. Rewritten by
    # every `codegen entry`, so it is current whenever this configure ran the
    # codegen; absent (no entry codegen yet) passes nothing.
    set(_sched_task_arg "")
    if(_nsw_SCHED_TASK_RECORD AND EXISTS "${_nsw_SCHED_TASK_RECORD}")
        set(_sched_task_arg --sched-task-record "${_nsw_SCHED_TASK_RECORD}")
    endif()

    # Issue 2700 -- the image this configure builds, whose own `features` and
    # `node_interfaces` decide the service families the descriptor states.
    _nros_feature_image_arg(_image_arg)

    execute_process(
        COMMAND "${_nsw_CLI}" dev image sizing-descriptor
                --from-model "${_nsw_MODEL}"
                --build-dir "${_build_dir}"
                --entry "${_nsw_ENTRY}"
                --road "a cmake entry"
                ${_host_arg} ${_heap_args} ${_rx_args} ${_rmw_arg} ${_meta_arg} ${_ws_arg} ${_bound_args}
                ${_sched_task_arg} ${_image_arg}
        OUTPUT_VARIABLE _out
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _rc EQUAL 0)
        _nros_sizing_contract_verdict("${_rc}" "${_err}")
        nros_cli_failure(_why "${_rc}" "${_err}")  # issue #6364
        string(REGEX REPLACE "\n+" " " _why "${_why}")
        # History: RFC-0100 D6.
        message(STATUS
            "nano-ros: no sizing descriptor written for `${_nsw_ENTRY}` -- ${_why}. "
            "Every consumer keeps its own default sizes.")
        return()
    endif()
    if(_out STREQUAL "")
        # The model describes no wiring. The CLI already said so on stderr.
        return()
    endif()
    # Line 1 is the descriptor; each later `input <path>` line is a probe sidecar
    # the observation join read (issue 1594).
    # Issue 2200 -- never through a cmake list: a `;` or `[` in a path would
    # split or merge the lines.
    nros_cli_rows(_row "${_out}")
    set(_out "${_row_0}")
    foreach(_i IN LISTS _row_INDICES)
        set(_line "${_row_${_i}}")
        if(_line MATCHES "^input (.+)$")
            set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${CMAKE_MATCH_1}")
        endif()
    endforeach()
    set(${_out_var} "${_out}" PARENT_SCOPE)
    set_property(GLOBAL APPEND PROPERTY NROS_SIZING_DESCRIPTOR_PATHS "${_out}")
endfunction()

# nros_sizing_descriptor_from_leaf(<out_var>) — phase-457 W0.b, issues 1407/1378
#
# WRITE a descriptor for a STANDALONE LEAF, from its own `system.toml`
# `[[component]] entities`.
#
# ## The road this exists for
#
# A copy-out cmake project has no bringup, no launch file and no SystemModel, so
# `nros_sizing_descriptor_from_model` above can never reach it — and it is the
# road issue 1378 measured FAILING. `examples/qemu-armv7a-nuttx/{c,cpp}/action-server`
# declare one action server; the queryable table was sized to its three services
# and the action server's own TRANSIENT_LOCAL `/status` publisher was the FOURTH
# slot, so `rclc_executor_attach_action_server` returned -1 at boot. The cargo-leaf
# road never saw it because `nros configure` writes that road a descriptor whose
# `action_server` row is counted.
#
# So this is the third producer, and it states what a DECLARATION can: the
# counts, the endpoint table, and every QoS policy the declaration spells. The
# payload class stays REFUSED — a C or C++ leaf has no `generated/` bound table
# either — and the refusal names the leaf's own `system.toml` rather than a
# SystemModel this road does not have.
#
# ## Soft on every absence, exactly like `nros_record_leaf_entity_facts`
#
# No `system.toml`, no CLI, a leaf that declares nothing, a leaf that is a CARGO
# leaf (whose descriptor is `nros configure`'s, with strictly more inputs) — each
# means "this configure has no leaf descriptor to carry", which is the state
# every standalone leaf was already in. None is a configuration error, so none
# is fatal.
#
# `REQUIRED` turns a refusal into a FATAL_ERROR: a leaf that sizes from its
# census (`entities = "census"`) has no other statement to fall back on, so
# degrading to the backend's guess there is issue 1142's 31 KB chosen by nobody
# (issue 1556).
#
# `ENTITY_CMAKE <path>` (phase-530 W7, RFC-0120 D5) also writes the leaf's
# entity-inventory fragment there, from the same declaration, and sets
# `<out_var>_ENTITY_FRAGMENT` to it when one was written (a leaf that declares
# nothing gets none).
function(nros_sizing_descriptor_from_leaf _out_var)
    # IMAGE / OWNED_ENTRY / WORKSPACE (issue 2433): LEAF is then a BRINGUP and
    # the image builds the owned entry at OWNED_ENTRY, sized by its census.
    # CENSUS_NOT_TAKEN (issue 2806): with OWNED_ENTRY, its census was not
    # taken under `[census] on_missing = "warn"`; the descriptor refuses every
    # count the census would have stated.
    cmake_parse_arguments(_nsl "REQUIRED;CENSUS_NOT_TAKEN"
        "CLI;LEAF;ENTRY;BUILD_DIR;ENTITY_CMAKE;IMAGE;OWNED_ENTRY;WORKSPACE" "" ${ARGN})
    set(${_out_var} "" PARENT_SCOPE)
    set(${_out_var}_ENTITY_FRAGMENT "" PARENT_SCOPE)

    if(NOT _nsl_LEAF OR NOT EXISTS "${_nsl_LEAF}/system.toml")
        return()
    endif()
    if(NOT _nsl_ENTRY OR NOT _nsl_CLI OR NOT EXISTS "${_nsl_CLI}")
        return()
    endif()
    set(_build_dir "${_nsl_BUILD_DIR}")
    if(NOT _build_dir)
        set(_build_dir "${CMAKE_BINARY_DIR}")
    endif()

    # Issue 1018 — a configure-time emitter has no `DEPENDS`, so the freshness of
    # what it writes reduces to "does a configure happen". The declaration is the
    # input; the CLI half is registered by `nros_sizing_descriptor_read()`.
    set_property(DIRECTORY APPEND PROPERTY
        CMAKE_CONFIGURE_DEPENDS "${_nsl_LEAF}/system.toml")

    _nros_sizing_target_args(_host_arg)
    _nros_sizing_bound_args(_bound_args)
    _nros_sizing_heap_args(_heap_args)
    set(_entity_arg "")
    if(_nsl_ENTITY_CMAKE)
        set(_entity_arg --entity-cmake "${_nsl_ENTITY_CMAKE}")
    endif()

    # phase-530 W2 (M1) -- the census default depends on the SELECTED image.
    set(_leaf_image "")
    if(_nsl_IMAGE)
        set(_leaf_image --leaf-image "${_nsl_IMAGE}")
    elseif(DEFINED NROS_IMAGE AND NOT "${NROS_IMAGE}" STREQUAL "")
        set(_leaf_image --leaf-image "${NROS_IMAGE}")
    endif()
    set(_owned_args "")
    set(_road "a standalone cmake leaf")
    if(_nsl_OWNED_ENTRY)
        set(_owned_args --owned-entry "${_nsl_OWNED_ENTRY}")
        if(_nsl_WORKSPACE)
            list(APPEND _owned_args --workspace "${_nsl_WORKSPACE}")
        endif()
        if(_nsl_CENSUS_NOT_TAKEN)
            list(APPEND _owned_args --census-not-taken)
        endif()
        set(_road "a workspace image's owned cmake entry")
    endif()
    execute_process(
        COMMAND "${_nsl_CLI}" dev image sizing-descriptor
                --from-leaf "${_nsl_LEAF}" ${_leaf_image} ${_owned_args}
                --build-dir "${_build_dir}"
                --entry "${_nsl_ENTRY}"
                --road "${_road}"
                ${_entity_arg}
                ${_host_arg} ${_heap_args} ${_bound_args}
        OUTPUT_VARIABLE _out
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _rc EQUAL 0)
        _nros_sizing_contract_verdict("${_rc}" "${_err}")
        if(_nsl_REQUIRED)
            nros_cli_failure(_nsl_why "${_rc}" "${_err}")
            message(FATAL_ERROR
                "nano-ros: ${_nsl_LEAF}/system.toml sizes from its census, and "
                "`nros dev image sizing-descriptor --from-leaf` failed, ${_nsl_why}")
        endif()
        nros_cli_failure(_why "${_rc}" "${_err}")  # issue #6364
        string(REGEX REPLACE "\n+" " " _why "${_why}")
        string(SUBSTRING "${_why}" 0 200 _why)
        # History: RFC-0100 D6.
        message(STATUS
            "nano-ros: no sizing descriptor written for leaf `${_nsl_LEAF}` -- ${_why}. "
            "Every consumer keeps its own default sizes.")
        return()
    endif()
    if(_out MATCHES "\nentity-fragment ([^\n]+)$")
        set(${_out_var}_ENTITY_FRAGMENT "${CMAKE_MATCH_1}" PARENT_SCOPE)
        string(REGEX REPLACE "\nentity-fragment [^\n]+$" "" _out "${_out}")
    endif()
    if(_out STREQUAL "")
        # The leaf declares nothing, or is a cargo leaf. The CLI said which.
        return()
    endif()
    set(${_out_var} "${_out}" PARENT_SCOPE)
    # A property of its OWN, not `NROS_SIZING_DESCRIPTOR_PATHS`. The entry road
    # decides which file sizes a shared staticlib (RFC-0100 D12: one entry's
    # own, or the runtime's for several), and appending a leaf path to that
    # list would make a leaf that also declares an entry read as a second
    # descriptor of one image — a file the decision has no rule for.
    # Measured 2026-09-27: no `nano_ros_entry(` call site in the tree has a
    # `system.toml` at all, so the collision does not occur today; keeping the
    # lists apart makes that a property of the code rather than of the survey.
    set_property(GLOBAL APPEND PROPERTY NROS_SIZING_DESCRIPTOR_LEAF_PATHS "${_out}")
endfunction()

# _nros_sizing_descriptor_runtime(<out_var>) — RFC-0100 D12, issue 1649
#
# WRITE the descriptor for the ONE runtime a multi-entry configure links into
# every entry, and return its path (empty when none was written).
#
# A configure with several entries links them all against one
# `nros-cpp`/`nros-c` staticlib. `nros build` used to make that the normal
# shape (one configure per coordinate; `examples/workspaces/cpp` native had five
# entries); since issue 2702 it gives every workspace image a configure of its
# own, so only a HAND-WRITTEN root that registers several entries reaches here.
#
# ONE REDUCTION, THREE OUTPUTS (D12 rule 1). The model list is
# `NROS_ENTITY_INVENTORY_MODELS` -- the list the entity-inventory fragment
# folds (issue 1600) -- and the CLI composes it with the same Rust call, so the
# descriptor's counts are the carriers' counts by construction. A second list
# assembled here would be issue 1025's shape: one formula, inputs derived twice.
#
# Memoised on its inputs, because `nros_entity_facts_env` runs once per
# Corrosion target and the west road records on every entry.
function(_nros_sizing_descriptor_runtime _out_var)
    set(${_out_var} "" PARENT_SCOPE)
    get_property(_entries GLOBAL PROPERTY NROS_SIZING_RUNTIME_ENTRIES)
    get_property(_models GLOBAL PROPERTY NROS_ENTITY_INVENTORY_MODELS)
    get_property(_rmws GLOBAL PROPERTY NROS_SIZING_RUNTIME_RMWS)
    get_property(_cli GLOBAL PROPERTY NROS_SIZING_RUNTIME_CLI)
    get_property(_build_dir GLOBAL PROPERTY NROS_SIZING_RUNTIME_BUILD_DIR)
    get_property(_meta GLOBAL PROPERTY NROS_SIZING_RUNTIME_METADATA)
    get_property(_ws GLOBAL PROPERTY NROS_SIZING_RUNTIME_WORKSPACE)
    list(REMOVE_DUPLICATES _entries)
    if(_models)
        list(REMOVE_DUPLICATES _models)
    endif()
    list(REMOVE_DUPLICATES _rmws)
    list(LENGTH _entries _n)

    if(NOT _cli OR NOT EXISTS "${_cli}")
        return()
    endif()
    set(_model_args "")
    foreach(_m IN LISTS _models)
        if(EXISTS "${_m}")
            list(APPEND _model_args --from-model "${_m}")
        endif()
    endforeach()
    if(NOT _model_args)
        # History: RFC-0100 D12.
        message(STATUS
            "nano-ros: ${_n} entries share this configure's runtime and none resolved a "
            "model, so no runtime sizing descriptor is written")
        return()
    endif()
    list(LENGTH _rmws _nrmw)
    if(_nrmw GREATER 1)
        # One configure is one coordinate, so this does not happen through
        # `nros build`; a hand-written configure could. Two backends in one
        # runtime have no single `registration_path`, so refuse the file.
        message(STATUS
            "nano-ros: the entries sharing this runtime name different backends "
            "(${_rmws}), so no runtime sizing descriptor is written")
        return()
    endif()
    set(_entry_args "")
    foreach(_e IN LISTS _entries)
        list(APPEND _entry_args --composed-entry "${_e}")
    endforeach()
    set(_rmw_arg "")
    if(_rmws)
        set(_rmw_arg --rmw "${_rmws}")
    endif()
    set(_meta_arg "")
    if(_meta AND EXISTS "${_meta}")
        set(_meta_arg --metadata "${_meta}")
    endif()
    set(_ws_arg "")
    if(_ws AND IS_DIRECTORY "${_ws}/src")
        set(_ws_arg --workspace "${_ws}")
    endif()
    _nros_sizing_target_args(_host_arg)
    _nros_sizing_bound_args(_bound_args)
    _nros_sizing_heap_args(_heap_args)
    _nros_board_rx_cost_args(_rx_args)

    # Issue 2700 -- every model read for the image this configure builds, as
    # the entity-inventory fragment over the same list reads them.
    _nros_feature_image_arg(_image_arg)

    set(_args ${_model_args} ${_entry_args} --build-dir "${_build_dir}"
        --entry shared-runtime --road "a multi-entry cmake configure"
        ${_host_arg} ${_heap_args} ${_rx_args} ${_rmw_arg} ${_meta_arg} ${_ws_arg} ${_bound_args}
        ${_image_arg})
    string(SHA256 _key "${_cli};${_args}")
    get_property(_memo_key GLOBAL PROPERTY NROS_SIZING_RUNTIME_MEMO_KEY)
    if(_memo_key STREQUAL _key)
        get_property(_memo GLOBAL PROPERTY NROS_SIZING_RUNTIME_MEMO_PATH)
        set(${_out_var} "${_memo}" PARENT_SCOPE)
        return()
    endif()

    execute_process(
        COMMAND "${_cli}" dev image sizing-descriptor ${_args}
        OUTPUT_VARIABLE _out
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    set(_path "")
    if(NOT _rc EQUAL 0)
        _nros_sizing_contract_verdict("${_rc}" "${_err}")
        nros_cli_failure(_why "${_rc}" "${_err}")  # issue #6364
        string(REGEX REPLACE "\n+" " " _why "${_why}")
        # History: RFC-0100 D6.
        message(STATUS
            "nano-ros: no runtime sizing descriptor written -- ${_why}. Every consumer "
            "keeps its own default sizes.")
    elseif(NOT _out STREQUAL "")
        nros_cli_rows(_row "${_out}")  # issue 2200
        set(_path "${_row_0}")
        foreach(_i IN LISTS _row_INDICES)
            set(_line "${_row_${_i}}")
            if(_line MATCHES "^input (.+)$")
                set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${CMAKE_MATCH_1}")
            endif()
        endforeach()
        # History: RFC-0100 D12.
        message(STATUS
            "nano-ros: runtime sizing descriptor for ${_n} entries (${_entries}) -- ${_path}")
    endif()
    set_property(GLOBAL PROPERTY NROS_SIZING_RUNTIME_MEMO_KEY "${_key}")
    set_property(GLOBAL PROPERTY NROS_SIZING_RUNTIME_MEMO_PATH "${_path}")
    set(${_out_var} "${_path}" PARENT_SCOPE)
endfunction()

# nros_sizing_descriptor_cargo_env(<out_var>) — phase-454 W14, issue 0460
#
# The `KEY=VALUE` row that names this configure's descriptor to CARGO, or empty.
#
# Issue 0460 is the whole reason this is a row rather than a `set(ENV{...})`:
# that only touches the configure-time process, the C lane re-bakes its own
# command and zephyr-lang-rust's `rust_cargo_application` inherits nothing — so
# a knob published that way reaches one lane and not the other, which is how
# `MAX_QUERYABLES` came to be 16 in one TU and 8 in another. It rides the same
# carrier as the entity facts, onto the same Corrosion targets, at the same
# deferred moment.
#
# EXACTLY ONE (RFC-0100 D12, issue 1649). `NROS_SIZING_DESCRIPTOR` names a
# single file, and the unit it sizes is the RUNTIME BUILD. One entry: its own
# descriptor, unchanged. Several entries share one staticlib, so handing cargo
# one entry's file would size the shared archive from one image -- that is the
# collision phase-457 W0.c answered with "none". D12 answers it with the
# runtime's own descriptor (`_nros_sizing_descriptor_runtime`), composed by
# the reduction the entity fragment already uses (issue 1600), so the
# carriers' union and the descriptor's rows describe one runtime.
function(nros_sizing_descriptor_cargo_env _out_var)
    set(${_out_var} "" PARENT_SCOPE)
    # Issue 2235 -- the census's own host build is sizing-insensitive: it
    # counts what the sources create, on crate defaults with no seeds
    # (`NROS_LEAF_CENSUS_HOST`). Naming the leaf's descriptor to cargo there
    # sized nothing the census reads, and put a per-leaf PATH into the shared
    # cargo dir's key (issue 1700's rekey), so no two leaves' census builds
    # could share a runtime.
    if(NOT "$ENV{NROS_LEAF_CENSUS_HOST}" STREQUAL "")
        return()
    endif()
    get_property(_entries GLOBAL PROPERTY NROS_SIZING_RUNTIME_ENTRIES)
    if(_entries)
        list(REMOVE_DUPLICATES _entries)
    endif()
    list(LENGTH _entries _n_entries)
    if(_n_entries GREATER 1)
        _nros_sizing_descriptor_runtime(_runtime)
        if(_runtime AND EXISTS "${_runtime}")
            set(${_out_var} "NROS_SIZING_DESCRIPTOR=${_runtime}" PARENT_SCOPE)
        endif()
        return()
    endif()
    get_property(_paths GLOBAL PROPERTY NROS_SIZING_DESCRIPTOR_PATHS)
    if(NOT _paths)
        # phase-457 W0.b — the STANDALONE LEAF road, BELOW the entry road and
        # never beside it. An entry's descriptor is derived from the resolved
        # model of the image about to be built; a leaf declaration is what
        # answers when there is no entry at all. Ranked rather than merged, so
        # the entry road's rule keeps deciding on its own terms.
        get_property(_paths GLOBAL PROPERTY NROS_SIZING_DESCRIPTOR_LEAF_PATHS)
    endif()
    if(NOT _paths)
        return()
    endif()
    list(REMOVE_DUPLICATES _paths)
    list(LENGTH _paths _n)
    if(_n GREATER 1)
        # Only reachable with several descriptors and at most one recorded
        # ENTRY -- i.e. a hand-written caller of the producer. Kept as the
        # refusal it always was rather than guessing which file is the image.
        # History: RFC-0100 D6.
        message(STATUS
            "nano-ros: ${_n} sizing descriptors in this configure and one shared cargo "
            "archive, so none is named to cargo -- the Rust half keeps its own defaults "
            "rather than sizing every image from one of them.")
        return()
    endif()
    list(GET _paths 0 _one)
    set(${_out_var} "NROS_SIZING_DESCRIPTOR=${_one}" PARENT_SCOPE)
endfunction()

# nros_sizing_descriptor_west_fragment(<out_var>) — issue 1407
#
# Where a Zephyr west configure records the descriptor it names to cargo, so
# that the module's knob resolver — which runs during `find_package(Zephyr)`,
# long before `nano_ros_entry()` writes the descriptor — can read it. One
# spelling for the writer and the reader.
function(nros_sizing_descriptor_west_fragment _out_var)
    set(${_out_var} "${CMAKE_BINARY_DIR}/nros/sizing/west-cargo-descriptor.cmake" PARENT_SCOPE)
endfunction()

# nros_sizing_descriptor_west_cargo_path(<out_var>) — phase-439 W6
#
# The ONE path the west road names to cargo, whichever descriptor the entry
# picks. A pure function of the build dir, so the module's resolver can name it
# on a pass that runs before any entry has decided anything.
#
# Why a fixed path and not the entry's own file: the fragment above used to
# record `<build>/nros/sizing/<entry>.toml` (or the D12 runtime file). The
# resolver cannot know the entry's NAME, so on a clean build dir it found no
# fragment, named nothing, and the entry's write armed a re-configure to carry
# the path -- one whole configure pass spent on a string (phase-439 W5,
# measured). The CONTENT never needed that pass: every Rust consumer reads it
# at build time through `load_for_build_script`, which puts the edge on the
# file. So the entry COPIES its choice here (`copy_if_different`, so an
# unchanged descriptor moves no mtime), and the fragment records only whether
# one is named.
function(nros_sizing_descriptor_west_cargo_path _out_var)
    set(${_out_var} "${CMAKE_BINARY_DIR}/nros/sizing/west-cargo.toml" PARENT_SCOPE)
endfunction()

# nros_sizing_descriptor_west_body(<out_var> <named>) — phase-439 W6
#
# The fragment's text: <named> TRUE names `west-cargo.toml`, FALSE names none.
# One spelling for the entry (the writer) and the module's default for a
# configure no entry has answered yet, because the promise check compares BYTES:
# a default that differs from the writer by a comment would fail it (the
# inbox-join regression phase-439 W5 found, one fragment over).
function(nros_sizing_descriptor_west_body _out_var _named)
    set(_path "")
    if(_named)
        nros_sizing_descriptor_west_cargo_path(_path)
    endif()
    set(_body
        "# GENERATED by nano_ros_entry() (issue 1407) -- do not edit.\n"
        "# The sizing descriptor this west configure names to cargo (empty = none).\n"
        "set(NROS_SIZING_DESCRIPTOR_FOR_CARGO \"${_path}\")\n")
    string(CONCAT _body ${_body})
    set(${_out_var} "${_body}" PARENT_SCOPE)
endfunction()

# nros_sizing_descriptor_west_default(<resolved_dir> <leaf_descriptor>) — phase-439 W6
#
# Write the fragment the module's resolver reads when no entry has answered yet
# (a clean build dir). It is the entry's own text for the likely decision, so a
# configure that agrees arms nothing:
#
#   * `nros build`'s resolve phase is in front of the configure (<resolved_dir>
#     non-empty) and no standalone leaf wrote a descriptor -- "named". That is
#     the road that writes one.
#   * anything else (a bare `west build`, a standalone Rust leaf) -- "none",
#     which is what the resolver forwarded before W6.
function(nros_sizing_descriptor_west_default _resolved _leaf)
    set(_named FALSE)
    if(NOT _resolved STREQUAL "" AND (_leaf STREQUAL "" OR NOT EXISTS "${_leaf}"))
        set(_named TRUE)
    endif()
    nros_sizing_descriptor_west_fragment(_frag)
    nros_sizing_descriptor_west_body(_body ${_named})
    get_filename_component(_dir "${_frag}" DIRECTORY)
    file(MAKE_DIRECTORY "${_dir}")
    file(WRITE "${_frag}" "${_body}")
endfunction()

# nros_sizing_descriptor_west_decide(<resolved_dir> <leaf_descriptor>) — phase-530 W3
#
# The module resolver's one-or-none decision, before it reads the fragment.
#
#   * the resolve directory holds `resolved-sizing.cmake` (issue 2233): `nros
#     build` decided for a Zephyr west RUST image, which calls no
#     `nano_ros_entry()` and so has no writer in its configure. The decision is
#     TAKEN on every configure -- the descriptor it names is copied to the
#     fixed path cargo is named (`copy_if_different`, so an unchanged
#     descriptor moves no mtime) and the fragment records it. Both files are
#     configure dependencies, so a moved resolve re-runs this; nothing is
#     armed, because nothing later in the configure revisits the decision.
#   * otherwise, on a clean build dir only, `nros_sizing_descriptor_west_default`:
#     the likely answer an entry will confirm or take back.
function(nros_sizing_descriptor_west_decide _resolved _leaf)
    nros_sizing_descriptor_west_fragment(_frag)
    set(_decision "")
    if(NOT _resolved STREQUAL "" AND EXISTS "${_resolved}/resolved-sizing.cmake")
        set(_decision "${_resolved}/resolved-sizing.cmake")
    endif()
    if(_decision STREQUAL "")
        nros_sizing_descriptor_west_default_if_absent("${_resolved}" "${_leaf}")
        return()
    endif()
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_decision}")
    unset(NROS_RESOLVED_SIZING_DESCRIPTOR)
    include("${_decision}")
    nros_sizing_descriptor_west_cargo_path(_cargo_file)
    set(_named FALSE)
    if(NOT "${NROS_RESOLVED_SIZING_DESCRIPTOR}" STREQUAL ""
       AND EXISTS "${NROS_RESOLVED_SIZING_DESCRIPTOR}")
        set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS
            "${NROS_RESOLVED_SIZING_DESCRIPTOR}")
        get_filename_component(_dir "${_cargo_file}" DIRECTORY)
        file(MAKE_DIRECTORY "${_dir}")
        execute_process(
            COMMAND "${CMAKE_COMMAND}" -E copy_if_different
                    "${NROS_RESOLVED_SIZING_DESCRIPTOR}" "${_cargo_file}"
            ERROR_VARIABLE _copy_err
            RESULT_VARIABLE _copy_rc)
        # Issue 2233 -- the copy is what names the resolve's descriptor to cargo.
        if(NOT _copy_rc EQUAL 0)
            nros_cli_failure(_copy_why "${_copy_rc}" "${_copy_err}")
            message(FATAL_ERROR
                "nano-ros: could not copy the sizing descriptor "
                "${NROS_RESOLVED_SIZING_DESCRIPTOR} to ${_cargo_file}, ${_copy_why}")
        endif()
        set(_named TRUE)
        message(STATUS "nros: sizing descriptor decided by the resolve phase "
                       "(${_decision}): ${NROS_RESOLVED_SIZING_DESCRIPTOR}")
    else()
        if(EXISTS "${_cargo_file}")
            file(REMOVE "${_cargo_file}")
        endif()
        message(STATUS "nros: sizing descriptor decided by the resolve phase "
                       "(${_decision}): none")
    endif()
    nros_sizing_descriptor_west_body(_body ${_named})
    set(_old "")
    if(EXISTS "${_frag}")
        file(READ "${_frag}" _old)
    endif()
    if(NOT _old STREQUAL _body)
        get_filename_component(_dir "${_frag}" DIRECTORY)
        file(MAKE_DIRECTORY "${_dir}")
        file(WRITE "${_frag}" "${_body}")
    endif()
endfunction()

# nros_sizing_descriptor_west_default_if_absent(<resolved_dir> <leaf_descriptor>)
#
# The module resolver's unseeded arm: a clean build dir has no fragment, so
# write the default -- and say first that it is THIS configure's own default
# (`nros_promise_note_absent`), so the promise check does not take it for an
# earlier configure's answer when the backstop takes it back (phase-530 W7
# review M1). One spelling for the resolver and its test.
function(nros_sizing_descriptor_west_default_if_absent _resolved _leaf)
    nros_sizing_descriptor_west_fragment(_frag)
    if(EXISTS "${_frag}")
        return()
    endif()
    nros_promise_note_absent("${_frag}")
    nros_sizing_descriptor_west_default("${_resolved}" "${_leaf}")
endfunction()

# nros_sizing_descriptor_west_arm_backstop(<forwarded>) — phase-439 W6
#
# The resolver forwarded <forwarded>, a file that does not exist yet. Defer a
# check to the end of the top-level configure. By then every entry has run
# `nros_sizing_descriptor_record_for_west`, which copies the file there. If it
# is still missing, nothing will write it before cargo reads it, so record
# "none", and the promise check stops this configure with the reason: cargo is
# never handed a file that is not there (RFC-0100 D6). Nothing happens when an
# entry wrote the file.
function(nros_sizing_descriptor_west_arm_backstop _forwarded)
    set_property(GLOBAL PROPERTY NROS_WEST_SIZING_FORWARDED "${_forwarded}")
    cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}"
        CALL _nros_sizing_descriptor_west_backstop)
endfunction()

function(_nros_sizing_descriptor_west_backstop)
    get_property(_forwarded GLOBAL PROPERTY NROS_WEST_SIZING_FORWARDED)
    if("${_forwarded}" STREQUAL "" OR EXISTS "${_forwarded}")
        return()
    endif()
    nros_sizing_descriptor_west_fragment(_frag)
    nros_sizing_descriptor_west_body(_body FALSE)
    set(_old "")
    if(EXISTS "${_frag}")
        file(READ "${_frag}" _old)
    endif()
    nros_promise_snapshot("${_frag}" _before)
    if(NOT _old STREQUAL _body)
        file(WRITE "${_frag}" "${_body}")
        # The account is true only when THIS write moved the answer; set
        # unconditionally it would relabel a same-inputs disagreement.
        string(CONCAT _why_text
            "the module named a sizing descriptor (${_forwarded}) that no entry of "
            "this configure wrote")
        nros_promise_why("${_frag}" "${_why_text}")
    endif()
    nros_promise_check("${_frag}" "${_before}"
        LABEL "the sizing descriptor this image names to cargo (none was written)")
endfunction()

# nros_sizing_descriptor_record_for_west() — issue 1407
#
# The Zephyr WEST road's half of `nros_sizing_descriptor_cargo_env()` above.
#
# That function hands the descriptor to cargo as a row on the emitted Corrosion
# command, and a west build emits no such command: its cargo builds are created
# by `zephyr/cmake/nros_cargo_build.cmake`, whose `nros_resolve_knobs()` has
# already run by the time any entry is configured. So the west road had a
# descriptor in its build dir and named none to cargo, while forwarding the
# `NROS_DECLARED_*` carriers the descriptor was meant to replace.
#
# The same producer-after-reader shape the entity inventory has (issue 0991):
# the entry decides one-or-none (the same rule, the same function -- RFC-0100
# D12's "exactly one"), copies the chosen file to the fixed
# `nros_sizing_descriptor_west_cargo_path`, records the decision in the
# fragment, and is held to the module's decision by the promise check. The resolver
# puts `NROS_SIZING_DESCRIPTOR` into `NROS_RESOLVED_KNOBS`, and from there it
# rides the C lane's command exactly like every other resolved knob (issue
# 0460: never a `set(ENV{})` on its own). It is a PATH, and nothing watches the
# variable's text (issue 0491): `load_for_build_script` puts the edge on the
# file. The path no longer moves, so only "named" vs "none" can arm (phase-439
# W6), and the module's resolver defaults to "named" when `nros build`'s resolve
# phase is in front of the configure, which is the case that writes one.
#
# Called on every entry; the last call of a pass sees every entry, so a
# multi-entry configure lands on the RUNTIME descriptor exactly as the cmake road
# does (RFC-0100 D12).
function(nros_sizing_descriptor_record_for_west)
    nros_sizing_descriptor_west_fragment(_frag)
    nros_sizing_descriptor_west_cargo_path(_cargo_file)
    nros_sizing_descriptor_cargo_env(_row)
    string(REGEX REPLACE "^NROS_SIZING_DESCRIPTOR=" "" _path "${_row}")
    set(_named FALSE)
    if(NOT _path STREQUAL "" AND EXISTS "${_path}")
        execute_process(
            COMMAND "${CMAKE_COMMAND}" -E copy_if_different "${_path}" "${_cargo_file}"
            ERROR_VARIABLE _copy_err
            RESULT_VARIABLE _copy_rc)
        if(NOT _copy_rc EQUAL 0)
            # phase-439 W6.
            nros_cli_failure(_copy_why "${_copy_rc}" "${_copy_err}")
            message(FATAL_ERROR
                "nano-ros: could not copy the sizing descriptor ${_path} to "
                "${_cargo_file}, ${_copy_why}\n"
                "If it says permission denied: check that the build directory is writable.")
        endif()
        set(_named TRUE)
    elseif(EXISTS "${_cargo_file}")
        # None this pass: a copy left by an earlier decision must not outlive it,
        # or a later "named" default would hand cargo a stale image's facts.
        file(REMOVE "${_cargo_file}")
    endif()
    nros_sizing_descriptor_west_body(_body ${_named})
    set(_old "")
    if(EXISTS "${_frag}")
        file(READ "${_frag}" _old)
    endif()
    nros_promise_snapshot("${_frag}" _before)
    if(NOT _old STREQUAL _body)
        file(WRITE "${_frag}" "${_body}")
    endif()
    # phase-530 W4 (RFC-0120 D5) -- held to the decision the module made from
    # `nros configure`'s answer, at the end of this configure.
    nros_promise_check("${_frag}" "${_before}"
        LABEL "the sizing descriptor this image names to cargo")
    # Issue 1653 (west half) -- the Cyclone C++ TUs the module compiles into
    # `nros` read THIS file's content too, and the module applies them from a
    # deferred call at the end of the top-level configure
    # (`nros_sizing_descriptor_west_apply_cyclonedds_deferred`), i.e. after
    # this copy: a read after its producer, so no pass and no promise
    # (phase-530 W7 retired the re-configure arm that used to stand here).
endfunction()

# nros_sizing_descriptor_apply_cyclonedds() — issues 1653 + 1661, RFC-0100 D5/D11
#
# Hand the Cyclone facts the RUNTIME's descriptor states to the C++ TUs this
# configure compiles, as the `NROS_CYCLONEDDS_*` definitions `heap_budget.hpp`
# reads -- the same four `WrittenDescriptor::cyclonedds_env` turns into cargo
# `[env]` rows, and `nros-rmw-cyclonedds-sys/build.rs` into `-D`s, on the cargo
# roads (RFC-0100 D5: Cyclone reads `[types]` and `[target].heap_budget_bytes`,
# and nothing else):
#
#     [target] heap_budget_bytes   -> NROS_CYCLONEDDS_HEAP_BUDGET_BYTES   (1653)
#     [types]  max_fields          -> NROS_CYCLONEDDS_MAX_FIELDS          (1661)
#     [types]  max_kinds           -> NROS_CYCLONEDDS_MAX_KINDS           (1661)
#     [types]  max_nested_depth    -> NROS_CYCLONEDDS_MAX_NESTED_DEPTH    (1661)
#
# A REFUSED or ABSENT fact defines NOTHING, so the header keeps its default and
# `kHeapBudgetStated` stays false -- "nobody said" is not "too small" (D6).
#
# WHICH descriptor: the one this configure names to CARGO
# (`nros_sizing_descriptor_cargo_env`), because the unit a descriptor sizes is
# the RUNTIME build (RFC-0100 D12) and `nros_rmw_cyclonedds` is part of that
# runtime -- one target, linked into every entry. Applying each ENTRY's facts as
# the entry configured (issue 1653's first cut) put one `-D` per entry on a
# shared target, so in a multi-entry configure the LAST entry's `max_kinds` would
# have won: issue 1600's shape, one level down. So this runs ONCE, from the
# deferred entity-facts flush, after every entry has registered, and reads the
# same file cargo is handed -- one entry's own descriptor, the D12 runtime
# descriptor for several, a standalone leaf's when there is no entry, or none.
#
# NOT here: `NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES`. It is not a descriptor fact:
# a cmake image registers every descriptor whose register TU it LINKS, not the
# model's types, so on this road its single writer is the register-TU generator
# (`NrosRmwCycloneddsDescriptorCap.cmake`, issue 1663) and on the cargo road
# `model_ingest::resolve_cyclonedds_max_descriptor_types`. Both only ever RAISE
# the header's 256.
#
# Only a non-imported target is reached. On the cmake road that is
# `nros_rmw_cyclonedds`, where `session.cpp` compiles. The Zephyr WEST road
# compiles the same TUs into the module's own `nros` library
# (`zephyr/cmake/nros_rmw_cyclonedds.cmake`) and names its descriptor through
# the fragment `nros_sizing_descriptor_record_for_west()` writes, so it passes
# both explicitly (issue 1653's west half):
#
#     nros_sizing_descriptor_apply_cyclonedds(TARGET nros DESCRIPTOR <path>)
#
# `DESCRIPTOR` given but empty means "this road named none" -- the defaults
# stay, never a guess at which entry's file to read.
function(nros_sizing_descriptor_apply_cyclonedds)
    cmake_parse_arguments(_nac "" "TARGET;DESCRIPTOR" "" ${ARGN})
    if(NOT _nac_TARGET)
        set(_nac_TARGET nros_rmw_cyclonedds)
    endif()
    get_property(_done GLOBAL PROPERTY NROS_SIZING_CYCLONEDDS_APPLIED)
    if(_done)
        return()
    endif()
    if(NOT TARGET ${_nac_TARGET})
        return()
    endif()
    get_target_property(_imported ${_nac_TARGET} IMPORTED)
    if(_imported)
        return()
    endif()
    set_property(GLOBAL PROPERTY NROS_SIZING_CYCLONEDDS_APPLIED TRUE)

    if(DEFINED _nac_DESCRIPTOR OR "DESCRIPTOR" IN_LIST _nac_KEYWORDS_MISSING_VALUES)
        set(_path "${_nac_DESCRIPTOR}")
    else()
        nros_sizing_descriptor_cargo_env(_row)
        string(REGEX REPLACE "^NROS_SIZING_DESCRIPTOR=" "" _path "${_row}")
    endif()
    if(_path STREQUAL "" OR NOT EXISTS "${_path}")
        # History: RFC-0100 D6.
        message(STATUS
            "nano-ros: no sizing descriptor names this runtime, so ${_nac_TARGET}'s Cyclone "
            "TUs keep their header defaults")
        return()
    endif()
    nros_sizing_descriptor_read("${_path}" QUIET)

    set(_defs "")
    foreach(_pair IN ITEMS
            "TARGET_HEAP_BUDGET_BYTES:HEAP_BUDGET_BYTES"
            "TYPES_MAX_FIELDS:MAX_FIELDS"
            "TYPES_MAX_KINDS:MAX_KINDS"
            "TYPES_MAX_NESTED_DEPTH:MAX_NESTED_DEPTH")
        string(REPLACE ":" ";" _pair "${_pair}")
        list(GET _pair 0 _fact)
        list(GET _pair 1 _knob)
        if(DEFINED NROS_SIZING_${_fact})
            list(APPEND _defs "NROS_CYCLONEDDS_${_knob}=${NROS_SIZING_${_fact}}")
        endif()
    endforeach()
    if(NOT _defs)
        message(STATUS
            "nano-ros: ${_path} states no Cyclone fact, so ${_nac_TARGET} keeps its "
            "header defaults")
        return()
    endif()
    target_compile_definitions(${_nac_TARGET} PRIVATE ${_defs})
    # History: RFC-0100 D5/D11, issues 1653/1661.
    message(STATUS
        "nano-ros: Cyclone sized from the runtime's sizing descriptor -- ${_defs} "
        "-> ${_nac_TARGET}")
endfunction()

# nros_sizing_descriptor_west_apply_cyclonedds_deferred(<target>) — issue 1653,
# phase-530 W7
#
# The Zephyr WEST road's Cyclone half, read AFTER its producer. The module is
# processed inside `find_package(Zephyr)`, before any `nano_ros_entry()`, and
# the descriptor it compiles from is the one the entry copies to
# `west-cargo.toml` (`nros_sizing_descriptor_record_for_west`). Reading it
# there compiled the C++ half from the PREVIOUS configure's copy -- the fifth
# configure-time producer RFC-0120 D6 names -- and issue 0991's fixed point
# paid a pass for it. Deferred to the end of the top-level directory instead,
# where every entry has run (each runs synchronously inside the configure), the
# read follows the write: the cmake road already applies it from the deferred
# entity-facts flush for the same reason. One hop late, so it also follows
# every deferred call queued before it (the descriptor backstop among them).
function(nros_sizing_descriptor_west_apply_cyclonedds_deferred _target)
    set_property(GLOBAL PROPERTY NROS_WEST_CYCLONEDDS_TARGET "${_target}")
    cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}"
        CALL _nros_sizing_descriptor_west_apply_cyclonedds)
endfunction()

function(_nros_sizing_descriptor_west_apply_cyclonedds)
    get_property(_hop GLOBAL PROPERTY NROS_WEST_CYCLONEDDS_HOP)
    if(NOT _hop)
        set_property(GLOBAL PROPERTY NROS_WEST_CYCLONEDDS_HOP TRUE)
        cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}"
            CALL _nros_sizing_descriptor_west_apply_cyclonedds)
        return()
    endif()
    get_property(_target GLOBAL PROPERTY NROS_WEST_CYCLONEDDS_TARGET)
    nros_sizing_descriptor_west_fragment(_frag)
    set(NROS_SIZING_DESCRIPTOR_FOR_CARGO "")
    if(EXISTS "${_frag}")
        include("${_frag}")
    endif()
    set(_descriptor "")
    if(NOT NROS_SIZING_DESCRIPTOR_FOR_CARGO STREQUAL ""
       AND EXISTS "${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
        set(_descriptor "${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
    endif()
    nros_sizing_descriptor_apply_cyclonedds(TARGET "${_target}" DESCRIPTOR "${_descriptor}")
endfunction()

# nros_sizing_descriptor_read(<descriptor> [QUIET])
#
# Read a descriptor at CONFIGURE time and define the `NROS_SIZING_*` variables in
# the calling scope.
#
# A MISSING descriptor is not an error: an image nobody has run `nros configure` for
# has none, and every consumer is required to keep its own defaults in that case.
# It is REPORTED, because "the fallback decided" and "the declaration decided"
# are otherwise indistinguishable in the log (issue 0973's rule). A descriptor
# that EXISTS and does not read is a hard `FATAL_ERROR` — somebody generated it,
# and sizing from our own literals while a user believes they supplied numbers is
# the silent default this whole artifact exists to remove.
function(nros_sizing_descriptor_read _descriptor)
    cmake_parse_arguments(_nsd "QUIET" "" "" ${ARGN})

    if(_descriptor STREQUAL "")
        message(FATAL_ERROR "nros_sizing_descriptor_read: no descriptor path given")
    endif()

    # Registered BEFORE the existence check, deliberately. CMake re-configures
    # when a listed file appears as well as when it changes, so a build that has
    # no descriptor today picks one up on the sync that creates it — without
    # this, the first `nros configure` after a configure would be invisible until
    # something else happened to re-configure.
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_descriptor}")

    if(NOT EXISTS "${_descriptor}")
        if(NOT _nsd_QUIET)
            # History: RFC-0100 D6.
            message(STATUS
                "nano-ros: no sizing descriptor at ${_descriptor}, so every consumer keeps "
                "its own default sizes. Run `nros configure` in the entry's "
                "workspace to generate one.")
        endif()
        return()
    endif()

    if(NOT COMMAND nros_resolve_cli)
        message(FATAL_ERROR
            "nros_sizing_descriptor_read: the CLI resolver is not available, so "
            "${_descriptor} cannot be read. Include NanoRosCodegenCore.cmake first.")
    endif()
    nros_resolve_cli(_nros OPTIONAL
        CONTEXT "nros_sizing_descriptor_read (${_descriptor})")
    if(NOT _nros OR _nros STREQUAL "NOTFOUND" OR NOT EXISTS "${_nros}")
        message(FATAL_ERROR
            "nros_sizing_descriptor_read: a sizing descriptor exists at ${_descriptor} "
            "but the `nros` CLI that reads it was not found. Sizing from our own "
            "defaults here would ignore numbers this image declared.")
    endif()

    # Issue 1018 — the TOOL half. Without it the emitted fragment is as fresh as
    # the last configure, whenever that was, and a CLI rebuild does not cause one.
    if(COMMAND nros_codegen_tool_reconfigure)
        nros_codegen_tool_reconfigure("${_nros}")
    endif()

    get_filename_component(_stem "${_descriptor}" NAME_WE)
    set(_fragment "${CMAKE_CURRENT_BINARY_DIR}/nros-sizing-${_stem}.cmake")
    execute_process(
        COMMAND "${_nros}" dev image sizing-descriptor
                --descriptor "${_descriptor}"
                --output-cmake "${_fragment}"
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc)
    if(NOT _rc EQUAL 0)
        nros_cli_failure(_why "${_rc}" "${_err}")
        # Ruling R53: a command that re-runs cmake on this dir.
        nros_reconfigure_remedy(_cfg _again)
        if("${_cfg}" STREQUAL "")
            set(_cfg "`nros configure`")
        endif()
        message(FATAL_ERROR
            "nano-ros: the sizing descriptor ${_descriptor} exists and could not be read "
            "(`nros dev image sizing-descriptor --descriptor`) -- ${_why}\n"
            "It is a generated artifact, so re-run "
            "${_cfg} rather than editing it, then "
            "${_again}.")
    endif()

    # The verb writes write-if-changed, so an unchanged descriptor leaves this
    # fragment's mtime alone and does not re-arm the next configure.
    include("${_fragment}")

    # Re-export into the caller's scope: `include()` inside a function puts the
    # variables in the FUNCTION frame, which pops. Same trap as the `_NROS_ENTRY_DIR`
    # one in AGENTS.md's CMake pitfalls, reached a different way.
    #
    # `get_cmake_property(... VARIABLES)` and NOT `get_directory_property`: the
    # fragment's variables live in this FUNCTION frame, and the directory
    # property does not see them. Measured before relying on it.
    get_cmake_property(_vars VARIABLES)
    foreach(_v IN LISTS _vars)
        if(_v MATCHES "^NROS_SIZING_")
            set(${_v} "${${_v}}" PARENT_SCOPE)
        endif()
    endforeach()

    if(NOT _nsd_QUIET)
        nros_message_detail(
            "nano-ros: sizing descriptor ${_stem} -- status ${NROS_SIZING_STATUS}, "
            "basis ${NROS_SIZING_BASIS}, ${NROS_SIZING_ENDPOINT_COUNT} endpoint(s)")
    endif()
endfunction()
