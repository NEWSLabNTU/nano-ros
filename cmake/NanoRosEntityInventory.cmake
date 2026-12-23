# NanoRosEntityInventory.cmake -- phase-403 W9 (issue 0965): the READER for the
# ENTITY inventory, and the second half `NanoRosMessageBounds.cmake` says it
# needs by name.
#
# That module's own header states the split:
#
#   NOT DERIVABLE HERE -- a question about entity COUNTS, which needs a second
#   source (an entity inventory), not this one:
#     NROS_EXECUTOR_MAX_CBS, NROS_EXECUTOR_ARENA_BYTES, ...
#
# This is that second source. A bound inventory prices a TYPE; this one counts
# the ENTITIES an image creates, which is the half `NROS_EXECUTOR_MAX_CBS` has
# always needed and never had.
#
# =============================================================================
# Where the answer comes from
# =============================================================================
#
# Every `nano_ros_node_register(... ENTITIES ...)` in the image, composed
# through the file that call already writes -- `${CMAKE_BINARY_DIR}/
# nros-metadata.json`. `nros dev image entity-inventory` reads it and renders the same
# three transports `bounds.rs` does (JSON, this CMake fragment, and env lines
# for the cargo carrier), from one data model.
#
# It is AUTHOR-STATED, and the reason is timing rather than taste. RFC-0043/0044
# components wire themselves in CONSTRUCTORS; `NROS_SUBSCRIBE` /
# `create_publisher` / `NROS_CREATE_WALL_TIMER` do know the kind and the type `M`,
# and a descriptor emitted from them would name every entity -- but that
# descriptor is a LINK-SECTION fact and exists only after linking, while
# `NROS_EXECUTOR_MAX_CBS` is a `const` compiled into `nros-node` before a single
# component TU is compiled. Emitted evidence can VERIFY a count; it cannot
# SUPPLY one. So the declaration supplies, and the running image verifies.
#
# =============================================================================
# What it derives, and what it does not
# =============================================================================
#
#   DERIVABLE HERE:
#     NROS_EXECUTOR_MAX_CBS      the executor's callback-entry slot demand
#
#   SUPPLIED HERE, derived NEXT DOOR (phase-403 step 1):
#     the zenoh payload classes  `NROS_ENTITY_SUBSCRIBED_TYPES` is the JOIN KEY
#                                `nros_derive_message_bound_knobs` reads through
#                                its `ENTITY_INVENTORY` argument. This module
#                                says WHICH types are received; that one prices
#                                them. Neither half derives a class alone.
#     the arena                  `NROS_ENTITY_RECEIVED_TYPES` is the wider set
#                                it needs -- a service server, a service client
#                                and both action roles all carry receive
#                                buffers that no payload class covers.
#
#   SUPPLIED HERE, consumed NEXT DOOR (phase-403 step 2):
#     the declared QoS DEPTHS    `NROS_ENTITY_DECLARED_DEPTHS` is the multiplier
#                                the arena needs on top of the type bound, and
#                                `NROS_ENTITY_UNDECLARED_DEPTH_COUNT` is what a
#                                consumer must refuse on -- a table over the
#                                endpoints that happened to be annotated sizes
#                                an image from a subset of itself.
#                                The same declaration also reaches the COMPILER,
#                                in two halves (issue 1084):
#                                `nano_ros_node_register()` claims the include
#                                dir, and a deferred render -- after the entry
#                                has resolved the model that states the depths --
#                                writes `<rclc/detail/nros_declared_qos_generated.h>`
#                                into it, so `NROS_SUBSCRIBE` static_asserts the
#                                QoS at each call site against it.
#
#   DERIVABLE HERE, from the SystemModel (phase-446 W4):
#     the PARAMETER STORE        the contract's `params:` give the slot count
#                                (every declared name + one `use_sim_time` per
#                                node) and the longest name. A string / array /
#                                byte-array capacity is 0 when no declared type
#                                uses it; when one does, the BOARD states it and
#                                `NROS_PARAM_NEEDS_<knob>` names the parameter,
#                                so nros-params' build script can refuse when
#                                nothing does. No `params:` anywhere = no answer.
#
#   NOT YET, and deliberately left alone:
#     NROS_EXECUTOR_ARENA_BYTES   the type set and the depths are both necessary
#                                and still not sufficient: the arena needs a
#                                size probe per entry KIND, which is step 3.
#
# =============================================================================
# A PUBLISHER CLAIMS NO SLOT
# =============================================================================
#
# `NROS_EXECUTOR_MAX_CBS` sizes the executor's callback-entry table. Every
# registration that claims an entry calls `Executor::next_entry_slot()`, and the
# 24 sites that do are subscriptions, timers, services, service clients, action
# servers, action clients and guard conditions. `create_publisher` is not one:
# on the C++ path it writes an `RmwPublisher` into caller-owned storage, and on
# the C path there is no `nros_executor_add_publisher` to increment
# `handle_count`.
#
# This is why the derived number is SMALLER than the entity count, and both are
# published. The mr-canhubk344 bring-up recorded "33 handles" for the island and
# set `MAX_CBS=36` from it; 33 is the entity total and 14 of those are
# publishers. `nros_cli_core::entity_inventory::EntityKind::callback_slots` is
# the one place that difference is spelled, and
# `scripts/check-entity-slot-costs.py` holds it to those 24 sites.
#
# The other way this could be short is an entity the executor creates that no
# component declares. There are two candidates and neither claims a slot:
# `ParamState` is stored outside the arena precisely so it does not consume
# `MAX_CBS` slots, and the five REP-2002 lifecycle servers go through
# `create_lc_srv`, which calls `session.create_service` directly rather than
# `Executor::register_service_*`. The declared application entities are the
# whole demand.
#
# =============================================================================
# An incomplete inventory is REFUSED, never averaged
# =============================================================================
#
# If ANY component in the image states no `ENTITIES`, nothing is derived at all
# and every knob keeps its configured value. That is the same rule
# `nros_derive_message_bound_knobs` holds when any type in the closure is
# unbounded, and for the same reason: a count composed over the components that
# did answer is SMALLER than the image needs, and a short `MAX_CBS` fails entity
# creation on a board.
#
# The derived value also carries NO headroom. It is exactly the declared demand,
# which makes the running image a checker of its own declaration: one entity
# more than declared and registration returns `NodeError::ExecutorFull`, which
# names this knob, and `ComponentNode`'s `ok()` flag halts boot naming the
# failing node. `MAX_CBS` is the right FIRST consumer precisely because that
# failure is loud -- an under-sized ARENA halts during entity creation, before
# the first spin, which is why issue 0900 W1's advisory cannot cover it.
#
# =============================================================================
# Usage
# =============================================================================
#
#   include(NanoRosEntityInventory.cmake)
#   nros_derive_entity_inventory_knobs(
#       CLI <path to nros>                  # required
#       [METADATA <nros-metadata.json>]     # default ${CMAKE_BINARY_DIR}/...
#       [MODEL <system_model.yaml>]         # resolved SystemModel, if any
#       [WORKSPACE <colcon ws root>]        # probe sidecars floor the contract
#       [OUTPUT_FILE <path>]                # default the knobs file below
#       [QUIET])
#
# MODEL is a SECOND source of the same wiring, not a replacement: the verb
# takes the larger of the two per component and per kind. The metadata
# declaration knows the timers the model's schema cannot express; the model
# knows the wiring an `ENTITIES` list can be silently short of. It is ignored
# when the path is empty or missing, and the verb abstains on a model that
# describes no wiring, so an image with no contract sees no change.
#
# WORKSPACE (issue 1694) is the colcon workspace whose metadata-probe sidecars
# record what each launched node's CODE creates. The contract's inventory is
# floored by them before it meets the metadata, so a contract that describes
# only some endpoints refines their sizing and never shrinks a count below what
# the code registers. Remembered configure-wide like MODEL; `nros build`'s
# stage-3.5 seed always floors, so passing it keeps this configure's answer
# equal to the seed's. The sidecars are configure inputs through the sizing
# descriptor, which reads the same fresh set and prints each as `input <path>`.
#
# MODEL ACCUMULATES across calls in one configure (issue 1600): each call
# composes over every model passed so far, because a multi-entry configure
# links ONE runtime into every entry and that runtime must hold all of them.
#
# Sets in the CALLER's scope:
#
#   NROS_ENTITY_INVENTORY_STATUS          derived | refused
#   NROS_ENTITY_INVENTORY_REASON          prose, when refused
#   NROS_ENTITY_INVENTORY_COMPONENT_COUNT components composed
#   NROS_ENTITY_INVENTORY_ENTITY_TOTAL    entities declared (slots or not)
#   NROS_ENTITY_COUNT_<KIND>              per-kind counts
#   NROS_DERIVED_EXECUTOR_MAX_CBS         unset when not derivable -- ABSENT
#                                         means "no answer", never a default
#   NROS_ENTITY_DECLARED_DEPTH_STATUS     resolved | refused (phase-403 step 2)
#   NROS_ENTITY_DECLARED_DEPTHS           SUBSCRIPTION `type|topic=depth` triples
#   NROS_ENTITY_DECLARED_DEPTH_COUNT      subscriptions that stated a depth
#   NROS_ENTITY_UNDECLARED_DEPTH_COUNT    endpoints of ANY depth-carrying kind
#                                         that COULD have and did not
#   NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION
#                                         the same, subscriptions only (1227)
#   NROS_ENTITY_DECLARED_DEPTHS_PUBLISHER PUBLISHER triples (phase-454 W2)
#   NROS_ENTITY_DECLARED_DEPTH_COUNT_PUBLISHER
#                                         publishers that stated a depth
#   NROS_ENTITY_UNDECLARED_DEPTH_COUNT_PUBLISHER
#                                         the same, publishers only
#   NROS_ENTITY_DECLARED_QOS_STATUS       resolved | refused (phase-454 W3)
#   NROS_ENTITY_DECLARED_QOS_REASON       prose, when refused
#   NROS_ENTITY_DECLARED_<P>              SUBSCRIPTION `type|topic=value`, for
#                                         P in RELIABILITY, DURABILITY, HISTORY
#   NROS_ENTITY_DECLARED_<P>_PUBLISHER    the publisher list
#   NROS_ENTITY_UNDECLARED_<P>_COUNT_SUBSCRIPTION
#   NROS_ENTITY_UNDECLARED_<P>_COUNT_PUBLISHER
#                                         endpoints of that kind that did NOT
#                                         state that policy
#
# A consumer that sizes from depth must refuse while the UNDECLARED count FOR
# ITS OWN KIND is non-zero. The broad count answers no term's question: one
# unannotated endpoint of the other kind would pin both terms on the worst case
# forever, which is what issue 1227 measured (18 against 11 on the reference
# island, all eleven subscriptions declaring). The same rule applies per POLICY
# to the three lists above -- an image can state `reliability` on every
# subscription and `durability` on none.
#
# phase-454 W3 -- NROS_ENTITY_DECLARED_DEPTH_STATUS can now read `refused` for a
# reason that has nothing to do with the composition: some endpoint declared
# `history: keep_all`, which has NO STATIC BOUND, so a depth stated beside it
# prices nothing (RFC-0100 D6). The refusal is per FACT -- the policy lists and
# the entity counts stay resolved, and `NROS_ENTITY_DECLARED_QOS_REASON` is not
# set -- so a consumer must read the status of the fact IT reads, never one
# status for the fragment.
#
# A derived value is a DEFAULT. Every consumer applies it only where nothing
# else stated a number -- see `_nros_resolve_derivable_knob` in
# `zephyr/cmake/nros_cargo_build.cmake` for the precedence ladder
# (env > Kconfig/board > derived > crate default).

include_guard(GLOBAL)

include("${CMAKE_CURRENT_LIST_DIR}/NanoRosDiagnostics.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosFeatureImage.cmake")  # issue 2702

# What a schema refusal must be able to cite (issue 1389).
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosSchemaReader.cmake")
# phase-462 W6c -- `_nros_board_rx_cost_args`, the board's `[board.rx]`.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosBoardRxCost.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosResolved.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCliRows.cmake")  # issue #6364

# The inventory schema this reader understands --
# `nros_cli_core::entity_inventory::ENTITY_INVENTORY_SCHEMA_VERSION`. A fragment
# that states anything else is REFUSED, never read field-by-field on the hope
# that nothing moved.
#
# `CACHE INTERNAL` and not a plain variable, for the reason
# `NROS_MESSAGE_BOUNDS_SCHEMA_SUPPORTED` gives at length: this file is reachable
# from inside a function frame, and with `include_guard(GLOBAL)` a file-scope
# `set()` that lands in such a frame is gone when it pops and never comes back.
#
# **2** (phase-403 step 1) added the join key -- `NROS_ENTITY_SUBSCRIBED_TYPES`
# and `NROS_ENTITY_RECEIVED_TYPES`, each with its own status. Nothing MOVED, and
# it still bumps: a version-1 fragment carries neither, and a reader that took
# their absence for "this image receives nothing" would derive a payload class
# over an EMPTY set. Absence has to be distinguishable from zero here for the
# same reason `ENTITIES NONE` exists.
#
# **3** (phase-403 step 2) added the QoS DEPTHS -- `NROS_ENTITY_DECLARED_DEPTHS`
# and, load-bearing beside it, `NROS_ENTITY_UNDECLARED_DEPTH_COUNT`. Bumps on
# the same argument again: depth is a MULTIPLIER on the type bound, so a reader
# that took an absent list for "every endpoint is depth 0" would size an arena
# an order of magnitude short.
#
# **4** (phase-454 W2) SPLIT the depth table by kind. `NROS_ENTITY_DECLARED_
# DEPTHS` is now SUBSCRIPTIONS only -- which is what its one sizing consumer,
# `nros-node/build.rs::subs_arena`, always required, since it refuses unless the
# list's length equals the SUBSCRIPTION count -- and a publisher's declared
# depth rides `NROS_ENTITY_DECLARED_DEPTHS_PUBLISHER` with its own counts. Bumps
# because the first variable's DEFINITION narrowed and the second one's absence
# in a version-3 fragment is an older CLI's silence, not "no publisher
# declared".
#
# **5** (phase-454 W3, issue 1256) added the OTHER THREE QoS policies --
# `NROS_ENTITY_DECLARED_{RELIABILITY,DURABILITY,HISTORY}[_PUBLISHER]` with a
# per-policy, per-kind undeclared count and their own `_QOS_STATUS`. The
# contract has stated them per endpoint for four phases and nano-ros dropped
# them at `depth_of`. Bumps for the usual reason -- an absent list in a
# version-4 fragment is an older CLI's silence, not "nobody declared one" --
# and for one that is NOT merely additive: `NROS_ENTITY_DECLARED_DEPTH_STATUS`
# can now say `refused` because an endpoint declared `history: keep_all`, and a
# version-4 reader that had never seen that reason would keep sizing from a
# depth that has stopped bounding anything.
# **6** (phase-454 W8, RFC-0100 D9) gave the depth rows a PROVENANCE.
# `NROS_ENTITY_DERIVED_DEPTHS` and `NROS_ENTITY_DERIVED_DEPTH_COUNT` name the
# subset of `NROS_ENTITY_DECLARED_DEPTHS` that this CLI DERIVED, from a
# `buffer: queue` endpoint's publish and drain rates, rather than read off a
# contract. Bumps for the usual reason -- an absent list in a version-5 fragment
# is an older CLI's silence, not "nothing was derived" -- and for one that is
# not additive: `NROS_ENTITY_DECLARED_DEPTHS`' own DEFINITION widened, from "the
# numbers an author wrote" to "the numbers this image will size from, however
# they were arrived at". A consumer that SIZES from the list is unaffected and
# is the reason the derived rows are in it at all; a consumer that ASSERTS
# against it must subtract the derived subset, or it turns a default into a
# requirement every call site has to match.
set(NROS_ENTITY_INVENTORY_SCHEMA_SUPPORTED 6 CACHE INTERNAL
    "phase-403 W9: the nros_entity_inventory fragment schema this tree reads")

# Issue 1389 — WHICH FILE the number above came from, so a refusal can name it.
#
# Not a redundancy: two copies of this module at two paths BOTH run
# (`include_guard(GLOBAL)` keys on the resolved path) and the last one wins,
# constant and `function()` definitions alike. A refusal that prints only the
# two numbers therefore cannot distinguish "the producer is stale" from "the
# older of two checkouts answered", and it told tier 2 the wrong one of those
# for three runs. `CACHE INTERNAL` for its partner's reason, and paired with it
# by `check-schema-reader-provenance`.
set(NROS_ENTITY_INVENTORY_SCHEMA_SUPPORTED_FROM "${CMAKE_CURRENT_LIST_FILE}"
    CACHE INTERNAL
    "issue 1389: the module file NROS_ENTITY_INVENTORY_SCHEMA_SUPPORTED was read from")

# nros_entity_inventory_knobs_file(<out_var>)
#
# Where the composed, image-wide answer is written, and where a consumer reads
# it. ONE path, because the writer and the reader are in different files, run at
# different points of one configure, and a second spelling is how a derived
# value silently stops arriving.
#
# `CMAKE_BINARY_DIR` and not a per-package dir: the answer is a property of the
# IMAGE. It sits beside `message_bound_knobs.cmake`, its sibling.
# _nros_entity_inbox_bytes(<types-list> <family> <out-bytes> <out-why>)
#
# phase-461 W3 (issue 1352) -- the slot size one INBOX FAMILY's declared
# requests ask for: the largest derived `_RX` over `<types-list>`, which the
# entity fragment publishes as NROS_ENTITY_SERVICE_REQUEST_TYPES /
# NROS_ENTITY_ACTION_REQUEST_TYPES.
#
# THE JOIN LIVES HERE, and that is a property of the two data models rather
# than a preference. The entity inventory counts entities and holds no type
# bound; the bound inventory prices a type and cannot say whether this image
# creates it. This function is where the two meet, exactly as
# `_nros_bounds_join_subscribed` is for the payload classes -- and the fragments
# are read through the GLOBAL PROPERTY rather than through
# `nros_message_bounds_fragments()` because that module includes THIS one from
# inside its own join, and a top-level include back would be a cycle.
#
# `<out-bytes>` is left EMPTY, with a reason in `<out-why>`, whenever the answer
# would be short: no declared endpoint of this family (absence is not zero --
# RFC-0100 D6), a list the producer refused, a type no fragment prices, or a
# type whose own bound is `unbounded`/`unresolved`. ONE unpriced row refuses the
# whole family, because the slot is shared by every queryable in it and a
# maximum over the rows that answered is not a bound on the rows that did not.
function(_nros_entity_inbox_bytes _types _family _o_bytes _o_why)
    set(${_o_bytes} "" PARENT_SCOPE)
    set(${_o_why} "" PARENT_SCOPE)
    if(NOT _types)
        set(${_o_why}
            "this image declares no ${_family} endpoint, so there is no request to price"
            PARENT_SCOPE)
        return()
    endif()
    get_property(_frags GLOBAL PROPERTY NROS_MESSAGE_BOUNDS_FRAGMENTS)
    if(NOT _frags)
        set(${_o_why}
            "no message-bound fragment is registered in this configure, so no ${_family} request type is priced"
            PARENT_SCOPE)
        return()
    endif()
    foreach(_f IN LISTS _frags)
        if(EXISTS "${_f}")
            include("${_f}")
        endif()
    endforeach()
    set(_max 0)
    set(_open "")
    foreach(_t IN LISTS _types)
        string(REGEX REPLACE "[^A-Za-z0-9]" "_" _key "${_t}")
        if(NOT DEFINED NROS_MESSAGE_BOUND_${_key}_STATE)
            list(APPEND _open "${_t} (not in the bound inventory)")
            continue()
        endif()
        if(NOT NROS_MESSAGE_BOUND_${_key}_STATE STREQUAL "bounded")
            list(APPEND _open
                 "${_t} (${NROS_MESSAGE_BOUND_${_key}_STATE}: ${NROS_MESSAGE_BOUND_${_key}_REASON})")
            continue()
        endif()
        if(NROS_MESSAGE_BOUND_${_key}_RX GREATER _max)
            set(_max "${NROS_MESSAGE_BOUND_${_key}_RX}")
        endif()
    endforeach()
    if(_open)
        string(REPLACE ";" "\n    " _block "${_open}")
        set(${_o_why}
            "${_family} request type(s) carry no derived bound, so the family's inbox slot cannot be sized:\n    ${_block}\n  Bound the member in its `.srv`/`.action` (`string<=64`) or cap it `inline` in the package's `nros-codegen.toml` (RFC-0033)."
            PARENT_SCOPE)
        return()
    endif()
    set(${_o_bytes} "${_max}" PARENT_SCOPE)
endfunction()

function(nros_entity_inventory_knobs_file _out_var)
    set(${_out_var} "${CMAKE_BINARY_DIR}/nros/entity_inventory.cmake" PARENT_SCOPE)
endfunction()

# nros_refuse_refused_param_declaration(<fragment>)
#
# phase-460 W2 (issue 1421) -- the ONE check that a REFUSED `params:`
# declaration stops the configure, for every road that sizes the parameter
# store from this fragment: the cmake road (`_nros_param_store_env`,
# NanoRosEntityFacts.cmake) and the Zephyr module's parameter ladder
# (`zephyr/cmake/nros_cargo_build.cmake`). The Zephyr road used to read only
# the derived NUMBERS, so a refusal there wrote none and the store took the
# crate defaults with no build-time line -- issue 1421's failure, one road
# over (the follow-up phase-460 W2 recorded).
#
# `absent`, `declared` and a fragment with no status pass: only the
# producer's own verdict is fatal. Runs in its own frame, so including the
# fragment here sets nothing in the caller.
function(nros_refuse_refused_param_declaration _inv)
    if(NOT EXISTS "${_inv}")
        return()
    endif()
    include("${_inv}")
    if(NROS_PARAM_DECLARATION_STATUS STREQUAL "refused")
        message(FATAL_ERROR
            "nros: the parameter store cannot be sized: the entity inventory "
            "REFUSED the contract's `params:` declaration "
            "(NROS_PARAM_DECLARATION_STATUS \"refused\" in ${_inv}):\n"
            "  ${NROS_PARAM_DECLARATION_REASON}\n"
            "Declare `params:` on every node in the image, or on none. The "
            "configure stops here rather than build the image on nros-params' "
            "crate defaults.")
    endif()
endfunction()

# nros_entity_inventory_metadata_file(<out_var>)
#
# The input: the file `nano_ros_node_register` rewrites on every call
# (`_nros_metadata_emit`). Spelled once here so a reader never hand-derives it.
function(nros_entity_inventory_metadata_file _out_var)
    set(${_out_var} "${CMAKE_BINARY_DIR}/nros-metadata.json" PARENT_SCOPE)
endfunction()

# nros_entity_inventory_seed_knobs_file(<path>)
#
# Write a "nothing composed yet" fragment, for a reader that runs BEFORE the
# entry lane in the same configure.
#
# Exactly the mechanical reason `nros_message_bounds_seed_knobs_file` exists: a
# consumer registers this path with `CMAKE_CONFIGURE_DEPENDS`, and a ninja input
# that does not exist and has no rule producing it is a hard `missing and no
# known rule to make it` at LOAD, before any rule runs. Seeding makes the
# dependency well-formed on the first configure; the real answer overwrites it
# later in that same configure.
#
# Issue 0991 -- "and the next build picks it up" used to stand here, and was
# false. That registration never makes `build.ninja` stale, because
# `build.ninja` is written after this file. Nothing re-runs cmake for it: the
# readers read `nros configure`'s seed, and the composer is held to it by the
# promise check (cmake/NanoRosPromise.cmake, RFC-0120 D5). The placeholder
# carries `nros_promise_placeholder_line`, so a reader that read it is known to
# have used its defaults.
#
# Does NOT overwrite an existing file: the point is that it may already hold an
# answer.
function(nros_entity_inventory_seed_knobs_file _path)
    if(EXISTS "${_path}")
        return()
    endif()
    get_filename_component(_dir "${_path}" DIRECTORY)
    file(MAKE_DIRECTORY "${_dir}")
    nros_promise_placeholder_line(_placeholder)
    file(WRITE "${_path}"
        "# GENERATED by nros (phase-403 W9, issue 0965). Do not edit.\n"
        "${_placeholder}"
        "#\n"
        "# Placeholder: no entity inventory had been composed when this configure\n"
        "# first needed one. It is rewritten with the real answer by\n"
        "# nros_derive_entity_inventory_knobs(); a reader that read it used its\n"
        "# defaults (cmake/NanoRosPromise.cmake).\n"
        "set(NROS_ENTITY_INVENTORY_SCHEMA_VERSION ${NROS_ENTITY_INVENTORY_SCHEMA_SUPPORTED})\n"
        "set(NROS_ENTITY_INVENTORY_STATUS \"refused\")\n"
        "set(NROS_ENTITY_INVENTORY_REASON \"no entity inventory composed yet\")\n")
endfunction()

# _nros_entity_publish(<name> <value>)
#
# Set a result BOTH locally and in the caller's scope. A macro, not a function,
# for the reason `_nros_bounds_publish` is one: a macro runs in the CALLER's
# scope, so its `PARENT_SCOPE` is the caller's parent, which is what the name
# promises. Publishing to only one of the two scopes is the shape that reads as
# working while half the values are empty.
macro(_nros_entity_publish _name _value)
    set(${_name} "${_value}")
    set(${_name} "${_value}" PARENT_SCOPE)
endmacro()

# nros_derive_entity_inventory_knobs(...)  -- see the header comment.
# nros_entity_inventory_recompose_bounds(<inventory>)
#
# Issue 2504 -- re-derive the image's message-bound sizes over the entity
# inventory this configure just wrote, when this configure's codegen composed
# them over the same file earlier (it records that; see NanoRosCodegenCore).
#
# The bounds derivation runs at codegen time and the entity composers
# (`nano_ros_entry()`, the deferred `nano_ros_node_register()` composer) run
# later, so on a fresh build dir the bounds were composed over a placeholder.
# The promise checks then fail the configure once for the inventory and, on the
# next pass, once more for the bounds the new inventory moves: three passes
# where the remedy text promises two. Re-deriving here, BEFORE the caller's
# promise check, leaves both files holding this configure's final answer, so
# the next configure reads both and converges.
#
# A no-op when codegen composed no bounds, or composed them over another file.
function(nros_entity_inventory_recompose_bounds _inventory)
    get_property(_out GLOBAL PROPERTY NROS_MESSAGE_BOUNDS_COMPOSED_OUTPUT)
    get_property(_over GLOBAL PROPERTY NROS_MESSAGE_BOUNDS_COMPOSED_OVER)
    if("${_out}" STREQUAL "" OR NOT "${_over}" STREQUAL "${_inventory}"
       OR NOT COMMAND nros_derive_message_bound_knobs)
        return()
    endif()
    nros_derive_message_bound_knobs(OUTPUT_FILE "${_out}" ENTITY_INVENTORY "${_inventory}")
endfunction()

function(nros_derive_entity_inventory_knobs)
    cmake_parse_arguments(_E "QUIET" "CLI;METADATA;MODEL;WORKSPACE;OUTPUT_FILE" "" ${ARGN})

    set(_metadata "${_E_METADATA}")
    if(NOT _metadata)
        nros_entity_inventory_metadata_file(_metadata)
    endif()
    set(_output "${_E_OUTPUT_FILE}")
    if(NOT _output)
        nros_entity_inventory_knobs_file(_output)
    endif()

    # ---- Nothing derived until proven otherwise -------------------------
    # Every out-variable starts UNSET, in BOTH scopes. A knob that cannot be
    # derived must be ABSENT, so a consumer either reads a number this function
    # computed or reads nothing; and a refusal after a successful call must not
    # leave the previous numbers standing, which is what clearing this frame's
    # copy is for (a function inherits the caller's variables through the scope
    # chain).
    _nros_entity_publish(NROS_ENTITY_INVENTORY_STATUS "refused")
    _nros_entity_publish(NROS_ENTITY_INVENTORY_REASON "")
    _nros_entity_publish(NROS_ENTITY_INVENTORY_COMPONENT_COUNT 0)
    foreach(_v NROS_DERIVED_EXECUTOR_MAX_CBS NROS_DERIVED_EXECUTOR_ACTION_CLIENTS
               NROS_DERIVED_MAX_SUBSCRIBERS NROS_DERIVED_RMW_SUBSCRIBER_SLOTS
               NROS_DERIVED_MAX_PUBLISHERS NROS_DERIVED_MAX_QUERYABLES
               NROS_DERIVED_EXECUTOR_MAX_NODES NROS_DERIVED_EXECUTOR_MAX_SC
               NROS_DERIVED_EXECUTOR_MAX_MONITORS NROS_DERIVED_EXECUTOR_MAX_AGE_MONITORS
               NROS_DERIVED_ZENOH_RX_TASK_BUDGET_FRAMES
               NROS_DERIVED_ZENOH_RX_TASK_BUDGET_REST_US
               NROS_DERIVED_MAX_LIVELINESS NROS_DERIVED_RUNTIME_MAX_CELL_ENTITIES
               NROS_DERIVED_RMW_LOCAL_QUERYABLE
               NROS_ENTITY_APP_QUERYABLES NROS_DERIVED_TL_PUBLISHERS
               NROS_ENTITY_INVENTORY_ENTITY_TOTAL
               NROS_ENTITY_DECLARED_DEPTH_STATUS NROS_ENTITY_DECLARED_DEPTH_REASON
               NROS_ENTITY_DECLARED_DEPTHS NROS_ENTITY_DECLARED_DEPTH_COUNT
               NROS_ENTITY_UNDECLARED_DEPTH_COUNT
               NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION
               NROS_ENTITY_DECLARED_DEPTHS_PUBLISHER
               NROS_ENTITY_DECLARED_DEPTH_COUNT_PUBLISHER
               NROS_ENTITY_UNDECLARED_DEPTH_COUNT_PUBLISHER
               # phase-454 W3 -- the other three policies. Written out here and
               # in the republish loop below rather than built by
               # interpolation: a knob name assembled from a variable is the
               # name that silently resolves EMPTY (the rule the parameter
               # block at the end of this list already states).
               NROS_ENTITY_DECLARED_QOS_STATUS NROS_ENTITY_DECLARED_QOS_REASON
               NROS_ENTITY_DECLARED_RELIABILITY
               NROS_ENTITY_DECLARED_RELIABILITY_PUBLISHER
               NROS_ENTITY_UNDECLARED_RELIABILITY_COUNT_SUBSCRIPTION
               NROS_ENTITY_UNDECLARED_RELIABILITY_COUNT_PUBLISHER
               NROS_ENTITY_DECLARED_DURABILITY
               NROS_ENTITY_DECLARED_DURABILITY_PUBLISHER
               NROS_ENTITY_UNDECLARED_DURABILITY_COUNT_SUBSCRIPTION
               NROS_ENTITY_UNDECLARED_DURABILITY_COUNT_PUBLISHER
               NROS_ENTITY_DECLARED_HISTORY
               NROS_ENTITY_DECLARED_HISTORY_PUBLISHER
               NROS_ENTITY_UNDECLARED_HISTORY_COUNT_SUBSCRIPTION
               NROS_ENTITY_UNDECLARED_HISTORY_COUNT_PUBLISHER
               NROS_ENTITY_COMPANION_PUBLISHERS
               NROS_PARAM_DECLARATION_STATUS NROS_PARAM_DECLARATION_REASON
               NROS_PARAM_DECLARED_COUNT
               NROS_DERIVED_MAX_PARAMETERS NROS_DERIVED_MAX_PARAM_NAME_LEN
               NROS_DERIVED_MAX_STRING_VALUE_LEN NROS_DERIVED_MAX_ARRAY_LEN
               NROS_DERIVED_MAX_STRING_ARRAY_LEN NROS_DERIVED_MAX_BYTE_ARRAY_LEN
               NROS_PARAM_NEEDS_MAX_STRING_VALUE_LEN NROS_PARAM_NEEDS_MAX_ARRAY_LEN
               NROS_PARAM_NEEDS_MAX_STRING_ARRAY_LEN NROS_PARAM_NEEDS_MAX_BYTE_ARRAY_LEN
               NROS_PARAM_SERVICE_SHAPE
               # phase-461 W3 -- the two inbox families' slot sizes.
               NROS_DERIVED_SERVICE_INBOX_BYTES NROS_DERIVED_ACTION_INBOX_BYTES
               NROS_ENTITY_SERVICE_INBOX_REASON NROS_ENTITY_ACTION_INBOX_REASON)
        unset(${_v})
        unset(${_v} PARENT_SCOPE)
    endforeach()

    # Issue 1600 -- record this entry's model in the configure-wide list FIRST,
    # before either early return below. The list is not this function's alone:
    # RFC-0100 D12 (issue 1649) composes the shared runtime's SIZING DESCRIPTOR
    # over the same list (`nros_sizing_descriptor_cargo_env`), and "one
    # reduction, three outputs" holds only while all three read one list. A
    # configure with no `nros-metadata.json` still has entries and models.
    if(_E_MODEL AND EXISTS "${_E_MODEL}")
        set_property(GLOBAL APPEND PROPERTY NROS_ENTITY_INVENTORY_MODELS "${_E_MODEL}")
    endif()
    # Issue 1694 -- the workspace, configure-wide for the same reason: a later
    # call (the standalone node-register flush) composes the same image.
    if(_E_WORKSPACE AND IS_DIRECTORY "${_E_WORKSPACE}/src")
        set_property(GLOBAL PROPERTY NROS_ENTITY_INVENTORY_WORKSPACE "${_E_WORKSPACE}")
    endif()

    if(NOT _E_CLI OR NOT EXISTS "${_E_CLI}")
        set(_why "the `nros` CLI was not available to this configure")
        _nros_entity_publish(NROS_ENTITY_INVENTORY_REASON "${_why}")
        nros_entity_inventory_seed_knobs_file("${_output}")
        return()
    endif()

    # A MISSING metadata file is a refusal, not a fatal: a configure that has
    # registered no component yet is the state every build was in before this
    # wave, and it is the state a pure-Rust or launch-only image stays in.
    if(NOT EXISTS "${_metadata}")
        set(_why
            "no component metadata at ${_metadata} -- nothing in this image called nano_ros_node_register()")
        _nros_entity_publish(NROS_ENTITY_INVENTORY_REASON "${_why}")
        nros_entity_inventory_seed_knobs_file("${_output}")
        return()
    endif()

    # The verb renders the fragment. It is the ONE derivation: the counting
    # rule, the per-kind slot cost and the refusal all live in
    # `nros_cli_core::entity_inventory`, and this file only reads what it wrote.
    # A second count in cmake is how two green tools come to disagree.
    # MODEL is optional and passed only when the file EXISTS. An entry that
    # names no bringup resolves no model, and a path that is empty or absent
    # must not reach the verb: `--model <missing>` is an error there, and the
    # absence of a contract is a normal state, not a broken configure.
    #
    # Issue 1600 -- and EVERY model this configure has seen, not just this
    # call's. A multi-entry configure calls this once per entry and links ONE
    # runtime into all of them, while the fragment is one file per configure:
    # passing only this entry's model made each call overwrite the last, so the
    # runtime was sized for whichever entry cmake happened to process LAST.
    # `examples/workspaces/cpp`'s `linux_entry` (two callbacks) got the service
    # server's `MAX_CBS` of 1 and died `ExecutorFull` at boot. Accumulated
    # here, the final call composes over all of them -- the verb folds several
    # models into the union the shared runtime must hold -- and the fragment
    # the readers find after the entries is that union. The intermediate
    # rewrites are not promised: the promise check compares the FINAL answer
    # with what the readers consumed (issue 1119's lesson, RFC-0120 D5).
    get_property(_models GLOBAL PROPERTY NROS_ENTITY_INVENTORY_MODELS)
    if(_models)
        list(REMOVE_DUPLICATES _models)
    endif()
    set(_model_arg "")
    foreach(_m IN LISTS _models)
        if(EXISTS "${_m}")
            list(APPEND _model_arg --model "${_m}")
        endif()
    endforeach()
    set(_ws_arg "")
    get_property(_ws GLOBAL PROPERTY NROS_ENTITY_INVENTORY_WORKSPACE)
    if(_ws AND _model_arg)
        set(_ws_arg --workspace "${_ws}")
    endif()
    # phase-462 W6c -- the board's per-frame receive cost: the read-task budget
    # below is derived with it, and an arrival curve the board cannot satisfy fails
    # here, naming the subscriber (RFC-0074).
    _nros_board_rx_cost_args(_rx_args)
    # Issue 2700 -- the image this configure builds: every model is read for
    # it, so its own `features` and `node_interfaces` reach the pools, as they
    # reach the resolve phase's composition below.
    _nros_feature_image_arg(_image_arg)
    # phase-439 W7 (issue 1228) -- read the resolve phase's answer when it was
    # composed over this configure's inputs; see `nros_resolved_entity_take`.
    # The inbox join and the republish below run either way: they read the
    # fragment, not the call that wrote it.
    nros_resolved_entity_take("${_metadata}" "${_output}"
        "${CMAKE_BINARY_DIR}/nros/entity_inventory.json" _taken)
    if(NOT _taken)
        execute_process(
            COMMAND "${_E_CLI}" dev image entity-inventory
                    --metadata "${_metadata}"
                    ${_model_arg}
                    ${_ws_arg}
                    ${_rx_args}
                    ${_image_arg}
                    --output-cmake "${_output}"
                    --output-json "${CMAKE_BINARY_DIR}/nros/entity_inventory.json"
            OUTPUT_VARIABLE _out
            ERROR_VARIABLE _err
            RESULT_VARIABLE _rc
            OUTPUT_STRIP_TRAILING_WHITESPACE)
        if(NOT _rc EQUAL 0)
            # A non-zero exit is a BROKEN DECLARATION -- an unknown entity kind, a
            # component claiming NONE beside real entities -- not an absent one, and
            # the CLI's message names the component. That is a configuration error
            # and it is fatal, the same way a malformed message-bound fragment is.
            # RFC-0098 D8. Issue #6364: an exec failure has no stderr, so the
            # result is printed and the cause is only claimed when it says so.
            nros_cli_failure(_why "${_rc}" "${_err}")
            message(FATAL_ERROR
                "nros: `nros dev image entity-inventory` failed, ${_why}\n"
                "  If it names a component, the entity declaration is not readable.\n"
                "  Fix the declaration the named component makes: a bringup states it in\n"
                "  `<bringup>/launch/<stem>.contract.yaml`; a standalone leaf states it in\n"
                "  its own `system.toml` `[[component]] entities`.")
        endif()
    endif()

    if(NOT EXISTS "${_output}")
        set(_why "`nros dev image entity-inventory` wrote no fragment")
        _nros_entity_publish(NROS_ENTITY_INVENTORY_REASON "${_why}")
        nros_entity_inventory_seed_knobs_file("${_output}")
        return()
    endif()

    unset(NROS_ENTITY_INVENTORY_SCHEMA_VERSION)
    include("${_output}")
    if(NOT DEFINED NROS_ENTITY_INVENTORY_SCHEMA_VERSION)
        message(FATAL_ERROR
            "nros: ${_output} sets no NROS_ENTITY_INVENTORY_SCHEMA_VERSION.\n"
            "  Either it is not an entity-inventory fragment, or it predates the "
            "schema. Rebuild the `nros` CLI: `./scripts/bootstrap.sh` "
            "(contributors: `just setup-cli`).")
    endif()
    if(NOT NROS_ENTITY_INVENTORY_SCHEMA_VERSION EQUAL
       NROS_ENTITY_INVENTORY_SCHEMA_SUPPORTED)
        nros_schema_mismatch_diagnosis(_diag
            SUPPORTED_VAR NROS_ENTITY_INVENTORY_SCHEMA_SUPPORTED
            ARTIFACT "${_output}"
            ARTIFACT_VERSION "${NROS_ENTITY_INVENTORY_SCHEMA_VERSION}"
            REGENERATE "Rebuild the `nros` CLI so the producer and the reader come from one tree: `./scripts/bootstrap.sh` (contributors: `just setup-cli`).")
        message(FATAL_ERROR
            "nros: ${_output} states entity-inventory schema version "
            "${NROS_ENTITY_INVENTORY_SCHEMA_VERSION}; this reader understands "
            "${NROS_ENTITY_INVENTORY_SCHEMA_SUPPORTED}.\n"
            "  Refusing rather than reading fields that may have moved.\n"
            "${_diag}")
    endif()

    # phase-461 W3 (issue 1352) -- the two inbox families' slot sizes, joined
    # from the fragment's per-family request-type lists and the registered
    # message-bound fragments, and published into this frame ONLY.
    #
    # Phase-439 -- this join used to APPEND its answer to `${_output}`, because
    # the declared road (`_nros_entity_budget_env`) read the FILE. Issue 1649
    # retired that road for both sizes (`nros-rmw-zenoh` reads the sizing
    # descriptor's `declared_service_request_bytes` and only that), so the
    # appendix had no reader left -- and it was the one thing in the fragment
    # the CLI did not write. Stage 3.5's seed (`resolved.cmake`) is the CLI's
    # text, so the fragment's hash moved on every configure and issue 0991's
    # entity arm (deleted, phase-530 W7) fired for nothing but these lines. The
    # fragment is now exactly what the CLI wrote, byte for byte.
    #
    # The REASON for an absent value is published beside it, never instead of
    # a number: absence is the answer here (RFC-0100 D6). Being a variable and
    # not a comment, a multi-line reason no longer needs issue 1480's per-line
    # `#` -- there is no generated file left for it to break.
    #
    # Both names are written IN FULL and neither is built by interpolation --
    # the rule this file already states one block down, and the reason
    # `check-declared-fact-carriers` can see a published fact at all: it greps
    # for the token.
    set(_svc_types "")
    if(DEFINED NROS_ENTITY_SERVICE_REQUEST_TYPES_STATUS AND
       NROS_ENTITY_SERVICE_REQUEST_TYPES_STATUS STREQUAL "resolved")
        set(_svc_types "${NROS_ENTITY_SERVICE_REQUEST_TYPES}")
    endif()
    _nros_entity_inbox_bytes("${_svc_types}" "service" _svc_bytes _svc_why)
    if(_svc_bytes STREQUAL "")
        _nros_entity_publish(NROS_ENTITY_SERVICE_INBOX_REASON "${_svc_why}")
    else()
        _nros_entity_publish(NROS_DERIVED_SERVICE_INBOX_BYTES "${_svc_bytes}")
    endif()
    set(_act_types "")
    if(DEFINED NROS_ENTITY_ACTION_REQUEST_TYPES_STATUS AND
       NROS_ENTITY_ACTION_REQUEST_TYPES_STATUS STREQUAL "resolved")
        set(_act_types "${NROS_ENTITY_ACTION_REQUEST_TYPES}")
    endif()
    _nros_entity_inbox_bytes("${_act_types}" "action" _act_bytes _act_why)
    if(_act_bytes STREQUAL "")
        _nros_entity_publish(NROS_ENTITY_ACTION_INBOX_REASON "${_act_why}")
    else()
        _nros_entity_publish(NROS_DERIVED_ACTION_INBOX_BYTES "${_act_bytes}")
    endif()

    # Republish everything the fragment set. `include()` inside a function keeps
    # its `set()`s in THIS frame, so without this the caller sees nothing.
    _nros_entity_publish(NROS_ENTITY_INVENTORY_STATUS "${NROS_ENTITY_INVENTORY_STATUS}")
    _nros_entity_publish(NROS_ENTITY_INVENTORY_REASON "${NROS_ENTITY_INVENTORY_REASON}")
    _nros_entity_publish(NROS_ENTITY_INVENTORY_COMPONENT_COUNT
        "${NROS_ENTITY_INVENTORY_COMPONENT_COUNT}")
    if(DEFINED NROS_ENTITY_INVENTORY_ENTITY_TOTAL)
        _nros_entity_publish(NROS_ENTITY_INVENTORY_ENTITY_TOTAL
            "${NROS_ENTITY_INVENTORY_ENTITY_TOTAL}")
    endif()
    if(DEFINED NROS_DERIVED_EXECUTOR_MAX_CBS)
        _nros_entity_publish(NROS_DERIVED_EXECUTOR_MAX_CBS
            "${NROS_DERIVED_EXECUTOR_MAX_CBS}")
    endif()
    # Issue 0900 — how many of those slots the arena budgets at the ACTION
    # entry size. Published beside MAX_CBS because the two are only meaningful
    # together: build.rs clamps this to that.
    if(DEFINED NROS_DERIVED_EXECUTOR_ACTION_CLIENTS)
        _nros_entity_publish(NROS_DERIVED_EXECUTOR_ACTION_CLIENTS
            "${NROS_DERIVED_EXECUTOR_ACTION_CLIENTS}")
    endif()
    # phase-412 W1 -- the SESSION pools, republished on the same terms: present
    # only when the whole image declared, absent otherwise, so a consumer reads
    # a derived value or reads nothing.
    foreach(_pool NROS_DERIVED_MAX_SUBSCRIBERS NROS_DERIVED_RMW_SUBSCRIBER_SLOTS
                  NROS_DERIVED_MAX_PUBLISHERS NROS_DERIVED_MAX_QUERYABLES
                  NROS_DERIVED_EXECUTOR_MAX_NODES NROS_DERIVED_EXECUTOR_MAX_SC
                  # phase-496 W1 -- the contract-monitor tables, present only
                  # when the fragment was composed with a model.
                  NROS_DERIVED_EXECUTOR_MAX_MONITORS NROS_DERIVED_EXECUTOR_MAX_AGE_MONITORS
                  # phase-462 W6b -- the zenoh read-task budget, present only
                  # when a subscriber in the model declared arrival curve.
                  NROS_DERIVED_ZENOH_RX_TASK_BUDGET_FRAMES
                  NROS_DERIVED_ZENOH_RX_TASK_BUDGET_REST_US
                  NROS_DERIVED_MAX_LIVELINESS NROS_DERIVED_RUNTIME_MAX_CELL_ENTITIES
                  # Issue 1549 -- same-session queries, a 0/1 over the same
                  # declaration: on when a client and a server share the image.
                  NROS_DERIVED_RMW_LOCAL_QUERYABLE)
        if(DEFINED ${_pool})
            _nros_entity_publish(${_pool} "${${_pool}}")
        endif()
    endforeach()
    # Issue 1485 -- the application's share of NROS_DERIVED_MAX_QUERYABLES,
    # so the zenoh shim can give the runtime's parameter and lifecycle services
    # the rest of the table at their own ring geometry. Same terms as the pool
    # it is a share of: present only when the image declared.
    if(DEFINED NROS_ENTITY_APP_QUERYABLES)
        _nros_entity_publish(NROS_ENTITY_APP_QUERYABLES "${NROS_ENTITY_APP_QUERYABLES}")
    endif()
    # The transient-local retention pool, from the same rule that put one
    # cache queryable per such publisher into NROS_DERIVED_MAX_QUERYABLES.
    # When the rule refused (a publisher stated no durability) this is the
    # WORST CASE, with the reason as a comment beside it (issue 1572).
    if(DEFINED NROS_DERIVED_TL_PUBLISHERS)
        _nros_entity_publish(NROS_DERIVED_TL_PUBLISHERS "${NROS_DERIVED_TL_PUBLISHERS}")
    endif()
    foreach(_kind PUBLISHER SUBSCRIPTION TIMER SERVICE_SERVER SERVICE_CLIENT
                  ACTION_SERVER ACTION_CLIENT GUARD_CONDITION)
        if(DEFINED NROS_ENTITY_COUNT_${_kind})
            _nros_entity_publish(NROS_ENTITY_COUNT_${_kind}
                "${NROS_ENTITY_COUNT_${_kind}}")
        endif()
    endforeach()
    # phase-403 step 1 -- the JOIN KEY. `nros_derive_message_bound_knobs`
    # includes the fragment itself rather than reading these, so republishing
    # them buys a caller that wants to inspect the set, not the join. Both views
    # travel: SUBSCRIBED is the payload-class population, RECEIVED is the wider
    # set the arena needs.
    foreach(_view SUBSCRIBED RECEIVED)
        foreach(_field TYPES_STATUS TYPES_REASON TYPES TYPE_COUNTS ENTITY_COUNT)
            if(DEFINED NROS_ENTITY_${_view}_${_field})
                _nros_entity_publish(NROS_ENTITY_${_view}_${_field}
                    "${NROS_ENTITY_${_view}_${_field}}")
            endif()
        endforeach()
    endforeach()
    # phase-403 step 2 -- the declared QoS DEPTHS. The UNDECLARED count travels
    # beside the list and is the one a size consumer reads FIRST: a list over
    # the endpoints that happened to be annotated is a subset of the image, and
    # sizing from a subset is the under-report this module exists to prevent.
    #
    # phase-454 W2 -- a PER-KIND count beside the broad one, and the publisher
    # list beside the subscription one. A consumer prices ONE kind and must
    # refuse on that kind's silence; the broad count answers neither term.
    #
    # `UNDECLARED_DEPTH_COUNT_SUBSCRIPTION` was missing from this list since
    # issue 1227 published it -- a fourth instance of the drift
    # `_nros_load_derived_entity_inventory` in `zephyr/cmake/nros_cargo_build.
    # cmake` lists three of ("the symbol loaded here, died at the function
    # boundary, and the consumer fell back to a default that looked
    # deliberate"). It reached the Zephyr lane only because that twin gave up on
    # a whitelist and PARSES the fragment for names. Nothing had read it through
    # this path, so nothing failed; a whitelist that is silently short is the
    # shape, not the symptom.
    foreach(_field DECLARED_DEPTH_STATUS DECLARED_DEPTH_REASON DECLARED_DEPTHS
                   DECLARED_DEPTH_COUNT UNDECLARED_DEPTH_COUNT
                   UNDECLARED_DEPTH_COUNT_SUBSCRIPTION
                   DECLARED_DEPTHS_PUBLISHER DECLARED_DEPTH_COUNT_PUBLISHER
                   UNDECLARED_DEPTH_COUNT_PUBLISHER
                   # phase-454 W3 (issue 1256) -- the other three policies, on
                   # the same terms. `reliability` gates XRCE's two 64 KiB
                   # `*_reliable_buf`, `durability` is publisher-side retention
                   # and `history` is the one that REFUSES: `keep_all` has no
                   # static bound, so the depth table above says `refused` and
                   # these lists stay resolved (RFC-0100 D6, refusal per fact).
                   DECLARED_QOS_STATUS DECLARED_QOS_REASON
                   DECLARED_RELIABILITY DECLARED_RELIABILITY_PUBLISHER
                   UNDECLARED_RELIABILITY_COUNT_SUBSCRIPTION
                   UNDECLARED_RELIABILITY_COUNT_PUBLISHER
                   DECLARED_DURABILITY DECLARED_DURABILITY_PUBLISHER
                   UNDECLARED_DURABILITY_COUNT_SUBSCRIPTION
                   UNDECLARED_DURABILITY_COUNT_PUBLISHER
                   DECLARED_HISTORY DECLARED_HISTORY_PUBLISHER
                   UNDECLARED_HISTORY_COUNT_SUBSCRIPTION
                   UNDECLARED_HISTORY_COUNT_PUBLISHER
                   # GitHub #7603 follow-up -- `type|topic=<overhead>` per
                   # companion-carried publisher (the TL retention slot reads it).
                   COMPANION_PUBLISHERS)
        if(DEFINED NROS_ENTITY_${_field})
            _nros_entity_publish(NROS_ENTITY_${_field} "${NROS_ENTITY_${_field}}")
        endif()
    endforeach()
    # phase-446 W4 -- the parameter store. Written out in full: a knob name
    # built by interpolation is the name that silently resolves EMPTY.
    foreach(_v NROS_PARAM_DECLARATION_STATUS NROS_PARAM_DECLARATION_REASON
               NROS_PARAM_DECLARED_COUNT
               NROS_DERIVED_MAX_PARAMETERS NROS_DERIVED_MAX_PARAM_NAME_LEN
               NROS_DERIVED_MAX_STRING_VALUE_LEN NROS_DERIVED_MAX_ARRAY_LEN
               NROS_DERIVED_MAX_STRING_ARRAY_LEN NROS_DERIVED_MAX_BYTE_ARRAY_LEN
               NROS_PARAM_NEEDS_MAX_STRING_VALUE_LEN NROS_PARAM_NEEDS_MAX_ARRAY_LEN
               NROS_PARAM_NEEDS_MAX_STRING_ARRAY_LEN NROS_PARAM_NEEDS_MAX_BYTE_ARRAY_LEN
               NROS_PARAM_SERVICE_SHAPE)
        if(DEFINED ${_v})
            _nros_entity_publish(${_v} "${${_v}}")
        endif()
    endforeach()

    if(_E_QUIET)
        return()
    endif()
    if(NROS_ENTITY_INVENTORY_STATUS STREQUAL "derived")
        message(STATUS
            "nros: entity inventory DERIVED from "
            "${NROS_ENTITY_INVENTORY_COMPONENT_COUNT} components -- "
            "${NROS_ENTITY_INVENTORY_ENTITY_TOTAL} entities, "
            "${NROS_DERIVED_EXECUTOR_MAX_CBS} executor callback slots "
            "-> NROS_EXECUTOR_MAX_CBS, "
            "${NROS_DERIVED_EXECUTOR_ACTION_CLIENTS} of them action-sized "
            "-> NROS_EXECUTOR_ACTION_CLIENTS")
        # Issue 1402 -- components this image registers but never launches. They
        # no longer refuse the derivation; saying which ones keeps that visible,
        # because "not started here" is an inference from the launch tree and a
        # reader may know better than the model does.
        if(NROS_ENTITY_INVENTORY_NOT_LAUNCHED)
            list(LENGTH NROS_ENTITY_INVENTORY_NOT_LAUNCHED _nros_nl_n)
            string(REPLACE ";" ", " _nros_nl "${NROS_ENTITY_INVENTORY_NOT_LAUNCHED}")
            message(STATUS
                "nros:   ${_nros_nl_n} component(s) registered but not launched by this "
                "image, so they claim no slot: ${_nros_nl}")
        endif()
        if(DEFINED NROS_ENTITY_COUNT_PUBLISHER AND
           NROS_ENTITY_COUNT_PUBLISHER GREATER 0)
            message(STATUS
                "nros:   ${NROS_ENTITY_COUNT_PUBLISHER} of them are publishers, "
                "which claim no callback slot")
        endif()
    else()
        message(STATUS
            "nros: entity counts not derived this configure; "
            "NROS_EXECUTOR_MAX_CBS keeps its configured value.")
        nros_message_detail("nros:   ${NROS_ENTITY_INVENTORY_REASON}")
    endif()
endfunction()

# -----------------------------------------------------------------------------
# `cmake -P` entry point.
#
# Running the derivation without configuring a project is what makes it
# TESTABLE, and it is how the message-bound reader beside it is tested
# (`tests/cmake-message-bounds-tests.sh`):
#
#   cmake -DNROS_ENTITY_CLI=<nros> -DNROS_ENTITY_METADATA=<meta.json> \
#         [-DNROS_ENTITY_OUTPUT=out.cmake] \
#         -P cmake/NanoRosEntityInventory.cmake
#
# `CMAKE_BINARY_DIR` in script mode is the invocation CWD, which is what makes
# the default output path land somewhere writable.
# -----------------------------------------------------------------------------
if(CMAKE_SCRIPT_MODE_FILE AND
   CMAKE_SCRIPT_MODE_FILE STREQUAL CMAKE_CURRENT_LIST_FILE)
    if(NOT DEFINED NROS_ENTITY_CLI OR NOT DEFINED NROS_ENTITY_METADATA)
        message(FATAL_ERROR
            "usage: cmake -DNROS_ENTITY_CLI=<nros> -DNROS_ENTITY_METADATA=<meta.json> "
            "[-DNROS_ENTITY_MODEL=<system_model.yaml>] [-DNROS_ENTITY_OUTPUT=path] "
            "-P cmake/NanoRosEntityInventory.cmake")
    endif()
    set(_args CLI "${NROS_ENTITY_CLI}" METADATA "${NROS_ENTITY_METADATA}")
    if(DEFINED NROS_ENTITY_MODEL)
        list(APPEND _args MODEL "${NROS_ENTITY_MODEL}")
    endif()
    if(DEFINED NROS_ENTITY_OUTPUT)
        list(APPEND _args OUTPUT_FILE "${NROS_ENTITY_OUTPUT}")
    endif()
    nros_derive_entity_inventory_knobs(${_args})
    message(STATUS "NROS_ENTITY_INVENTORY_STATUS=${NROS_ENTITY_INVENTORY_STATUS}")
    foreach(_v
        NROS_ENTITY_INVENTORY_COMPONENT_COUNT
        NROS_ENTITY_INVENTORY_ENTITY_TOTAL
        NROS_DERIVED_EXECUTOR_MAX_CBS
        NROS_DERIVED_EXECUTOR_ACTION_CLIENTS
        NROS_DERIVED_MAX_SUBSCRIBERS
        NROS_DERIVED_RMW_SUBSCRIBER_SLOTS
        NROS_DERIVED_MAX_PUBLISHERS
        NROS_DERIVED_MAX_QUERYABLES
        NROS_DERIVED_EXECUTOR_MAX_NODES
        NROS_DERIVED_EXECUTOR_MAX_SC
        NROS_DERIVED_EXECUTOR_MAX_MONITORS
        NROS_DERIVED_EXECUTOR_MAX_AGE_MONITORS
        NROS_DERIVED_ZENOH_RX_TASK_BUDGET_FRAMES
        NROS_DERIVED_ZENOH_RX_TASK_BUDGET_REST_US
        # phase-412 W2 / issue 1130 -- the liveliness pool and the cell
        # registry bound. Listed here because this dump IS the module's own
        # diagnostic surface and the one `tests/cmake-entity-inventory-tests.sh`
        # reads: a value that crosses the function boundary and is not printed
        # here is untestable and invisible, which is how the other half of a
        # publish comes to be missing without anyone noticing.
        NROS_DERIVED_MAX_LIVELINESS
        NROS_DERIVED_RUNTIME_MAX_CELL_ENTITIES
        NROS_DERIVED_RMW_LOCAL_QUERYABLE
        NROS_ENTITY_APP_QUERYABLES
        NROS_DERIVED_TL_PUBLISHERS
        NROS_ENTITY_COUNT_PUBLISHER
        NROS_ENTITY_COUNT_SUBSCRIPTION
        NROS_ENTITY_COUNT_TIMER
        NROS_ENTITY_COUNT_SERVICE_SERVER
        NROS_ENTITY_COUNT_SERVICE_CLIENT
        NROS_ENTITY_COUNT_ACTION_SERVER
        NROS_ENTITY_COUNT_ACTION_CLIENT
        NROS_ENTITY_COUNT_GUARD_CONDITION
        NROS_ENTITY_SUBSCRIBED_TYPES_STATUS
        NROS_ENTITY_SUBSCRIBED_TYPES
        NROS_ENTITY_SUBSCRIBED_TYPE_COUNTS
        NROS_ENTITY_SUBSCRIBED_ENTITY_COUNT
        NROS_ENTITY_RECEIVED_TYPES_STATUS
        NROS_ENTITY_RECEIVED_TYPES
        NROS_ENTITY_RECEIVED_TYPE_COUNTS
        NROS_ENTITY_RECEIVED_ENTITY_COUNT
        NROS_ENTITY_DECLARED_DEPTH_STATUS
        NROS_ENTITY_DECLARED_DEPTHS
        NROS_ENTITY_DECLARED_DEPTH_COUNT
        NROS_ENTITY_UNDECLARED_DEPTH_COUNT
        NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION
        NROS_ENTITY_DECLARED_DEPTHS_PUBLISHER
        NROS_ENTITY_DECLARED_DEPTH_COUNT_PUBLISHER
        NROS_ENTITY_UNDECLARED_DEPTH_COUNT_PUBLISHER
        NROS_ENTITY_DECLARED_DEPTH_REASON
        # phase-454 W3 (issue 1256) -- the other three QoS policies. Printed
        # for the reason the block above says: a value that crosses the
        # function boundary and is NOT printed here is untestable and
        # invisible, which is how half a publish survives a review.
        NROS_ENTITY_DECLARED_QOS_STATUS
        NROS_ENTITY_DECLARED_QOS_REASON
        NROS_ENTITY_DECLARED_RELIABILITY
        NROS_ENTITY_DECLARED_RELIABILITY_PUBLISHER
        NROS_ENTITY_UNDECLARED_RELIABILITY_COUNT_SUBSCRIPTION
        NROS_ENTITY_UNDECLARED_RELIABILITY_COUNT_PUBLISHER
        NROS_ENTITY_DECLARED_DURABILITY
        NROS_ENTITY_DECLARED_DURABILITY_PUBLISHER
        NROS_ENTITY_UNDECLARED_DURABILITY_COUNT_SUBSCRIPTION
        NROS_ENTITY_UNDECLARED_DURABILITY_COUNT_PUBLISHER
        NROS_ENTITY_DECLARED_HISTORY
        NROS_ENTITY_DECLARED_HISTORY_PUBLISHER
        NROS_ENTITY_UNDECLARED_HISTORY_COUNT_SUBSCRIPTION
        NROS_ENTITY_UNDECLARED_HISTORY_COUNT_PUBLISHER
        NROS_PARAM_DECLARATION_STATUS
        NROS_PARAM_DECLARATION_REASON
        NROS_PARAM_DECLARED_COUNT
        NROS_DERIVED_MAX_PARAMETERS
        NROS_DERIVED_MAX_PARAM_NAME_LEN
        NROS_DERIVED_MAX_STRING_VALUE_LEN
        NROS_DERIVED_MAX_ARRAY_LEN
        NROS_DERIVED_MAX_STRING_ARRAY_LEN
        NROS_DERIVED_MAX_BYTE_ARRAY_LEN
        NROS_PARAM_NEEDS_MAX_STRING_VALUE_LEN
        NROS_PARAM_NEEDS_MAX_ARRAY_LEN
        NROS_PARAM_NEEDS_MAX_STRING_ARRAY_LEN
        NROS_PARAM_NEEDS_MAX_BYTE_ARRAY_LEN
        NROS_PARAM_SERVICE_SHAPE
        # phase-461 W3 -- printed for the reason the block above gives: a
        # value that crosses the function boundary and is not printed here is
        # untestable and invisible.
        NROS_DERIVED_SERVICE_INBOX_BYTES
        NROS_DERIVED_ACTION_INBOX_BYTES
        NROS_ENTITY_SERVICE_INBOX_REASON
        NROS_ENTITY_ACTION_INBOX_REASON)
        if(DEFINED ${_v})
            message(STATUS "${_v}=${${_v}}")
        endif()
    endforeach()
    if(NROS_ENTITY_INVENTORY_REASON)
        message(STATUS "NROS_ENTITY_INVENTORY_REASON=${NROS_ENTITY_INVENTORY_REASON}")
    endif()
endif()
