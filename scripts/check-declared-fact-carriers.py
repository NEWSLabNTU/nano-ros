#!/usr/bin/env python3
"""Every `NROS_DECLARED_*` fact is produced, consumed, and WATCHED — issue 1122.

A declared fact is how a number CMake computed crosses into cargo on a lane
that has no Kconfig. `NROS_DERIVED_*` is the Zephyr road (`nros_resolve_knobs()`
-> `NROS_RESOLVED_*`, gated by `check-knob-delivery`); `NROS_DECLARED_*` is the
lane-independent one, carried by `corrosion_set_env_vars` and read as a DEFAULT
by a build script.

Issue 1122 measured what happens when the second road is missing: every derived
pool knob in the tree was computed, written to `message_bound_knobs.cmake`, and
consumed only under `zephyr/`, so a FreeRTOS image carried 131,072 B of
`LARGE_PAYLOADS` while its own build dir held
`set(NROS_DERIVED_MAX_LARGE_SUBSCRIBERS 0)`.

Four rules, and each is a defect this tree has already had:

1. PRODUCED — the name appears in a `corrosion_set_env_vars` payload under
   `cmake/`. A fact nothing writes is a default that silently never applies.

2. CONSUMED — some Rust build-side file reads it with `std::env::var`. A fact
   nothing reads is 1122's own shape one step earlier: computed, delivered,
   discarded.

3. WATCHED — the file that reads it also declares
   `cargo:rerun-if-env-changed=<name>`. This is the rule with a measured
   history: `resolve_queryable_default` consumed `NROS_DECLARED_SERVICE_SERVERS`
   and `NROS_DECLARED_INFRA_QUERYABLES` without declaring either, so an entry
   that gained or lost a service server kept its previously-sized tables until
   something else forced a rebuild -- the sizing read as applied while being
   stale, and setting the variable by hand produced a byte-identical image.

4. VALUED — an emitter must not be able to compose a carrier with NO VALUE
   (issue 1429). A carrier is three-valued (absent / `refused` / a count) and an
   empty string is none of the three, so a consumer written to be loud about an
   unreadable value -- which is what 1015 and 1033 ask for -- aborts the build.
   It is checked as the IDIOM rather than as the string, because the idiom is
   what went wrong: `get_property()` leaves its output variable UNDEFINED when
   the property was never set, and `if(NOT _v STREQUAL "")` then compares the
   LITERAL NAME `_v` against `""`, which is never equal -- so the guard that
   exists to skip an absent fact takes its branch and emits `NAME=`. Three sites
   carried that idiom; two were masked by an accident of which properties happen
   to be set, and the third took `check-template-copy-out` down on `main`.

Deliberately NOT checked: that the VALUE is right. That is a build's job, and
`check-knob-delivery` already owns the Zephyr half. This gate answers the
cheaper question the tree kept getting wrong -- whether the wire is connected at
all.
"""

import importlib.util
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# phase-472 W3 — ONE comment stripper. A commented-out
# `// println!("cargo:rerun-if-env-changed=…")` used to count as the watch, and a
# cmake COMMENT naming a fact as its production. Producers, consumers and rule 4
# read CODE. (The `NotCarried` disposition deliberately reads a COMMENT — it
# quotes the prose where a decision was taken — so it keeps the raw text.)
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import comments  # noqa: E402


def _sibling(name):
    """Import a dash-named sibling gate.

    The resolver road is HARVESTED, and it is harvested in exactly one place --
    `check-knob-delivery.py`, which owns that road. A second parser here would
    be a second derivation of one thing, which is the failure this whole file
    is about one level up.
    """
    spec = importlib.util.spec_from_file_location(
        name.replace("-", "_"), ROOT / "scripts" / name)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


_KNOB_DELIVERY = _sibling("check-knob-delivery.py")

# issue 1199 — the two roads a derived number takes into cargo, paired.
#
# `leaf_entity_env.rs` writes cargo `[env]` for a Rust LEAF; `NanoRosEntityFacts.cmake`
# writes `NROS_DECLARED_*` through `corrosion_set_env_vars` for a CMake image
# with no leaf. They must deliver the same KNOBS, or an image's sizing depends
# on which lane built it -- which is issue 1122 with the roads swapped.
#
# The names differ by construction: the sidecar may write the knob itself
# (cargo `[env]` without `force` is still overridable), while the CMake road
# must not (the child environment is not), so it hands over a DECLARED fact the
# build script takes as a default. This map is the one place that pairing is
# written down.
# =============================================================================
# phase-412 #7 — every PUBLISHED fact has a stated DISPOSITION on every road
# =============================================================================
#
# A `NROS_DERIVED_*` fact is published by one of the two inventories below. It
# then takes zero or more of THREE roads into a compile:
#
#   resolver   `nros_resolve_knobs()` -> `NROS_RESOLVED_*`   (Zephyr images)
#   sidecar    `leaf_entity_env.rs` cargo `[env]`            (Rust leaves)
#   declared   `NROS_DECLARED_*` via `corrosion_set_env_vars` (CMake, no leaf)
#
# The three registries that used to describe this described DIFFERENT SUBSETS of
# it, and the difference was invisible because each was internally consistent.
# Measured at phase-412 #7, over 14 published facts:
#
#   * 3 facts (LARGEST_TYPE, LARGEST_RX, LARGE_TYPES) were on NO road and named
#     in no registry. They are provenance -- correct, but indistinguishable
#     from a wire nobody connected.
#   * EXECUTOR_ACTION_CLIENTS was on TWO roads and in no registry at all.
#   * SUBSCRIPTION_BUFFER_SIZE was on one road and in no registry at all.
#   * EXECUTOR_MAX_NODES and SUBSCRIPTION_BUFFER_SIZE are on the resolver road
#     only, and the tree says nowhere why.
#
# So: every fact appears here, and every road of every fact carries either the
# names it is delivered under, or a REASON. A `NotCarried` reason must QUOTE a
# comment that already exists in the tree -- the gate re-reads the file and
# fails if the quote is gone, so a deliberate omission cannot decay into an
# undocumented one. Where no such comment exists, the entry is an `OpenGap`:
# reported on every run, not silently absorbed, and never invented.


class NotCarried:
    """Deliberately off this road, in the tree's OWN words.

    `quote` must appear VERBATIM in `path`. Inventing a reason here would make
    this registry the authority on a decision it did not make; requiring the
    quote keeps the decision where it was taken and turns deleting the comment
    into a gate failure rather than a silent loss.
    """

    def __init__(self, path, quote, note=""):
        self.path, self.quote, self.note = path, quote, note

    def describe(self):
        return "not carried: %s (%s: \"%s\")" % (
            self.note or "see the cited comment", self.path, self.quote)


class OpenGap:
    """Off this road with no reason anywhere in the tree.

    NOT a failure -- the gap may well be correct, and guessing at a
    justification is worse than recording that none exists. It is REPORTED on
    every run and carries a tracked issue id, the same rule
    `check-rmw-api-parity` holds its `gap` rows to.
    """

    def __init__(self, issue, note):
        self.issue, self.note = issue, note

    def describe(self):
        return "OPEN (issue %s): %s" % (self.issue, self.note)


_MSG_BOUNDS = "cmake/NanoRosMessageBounds.cmake"
_LEAF = "packages/cli/nros-cli-core/src/leaf_entity_env.rs"
_FACTS = "cmake/NanoRosEntityFacts.cmake"

# issue 1255 -- the per-type bound table is off both cargo roads for ONE stated
# reason, written where the declared road's exclusions are documented.
_ARENA_COUNTS_FIRST = "table delivered here would price nothing the rows do not"


def _provenance(what):
    """The three facts the bounds derivation publishes as EVIDENCE, not as
    knobs. Its own header says so, and that sentence is the citation."""
    return NotCarried(_MSG_BOUNDS, what,
                      "provenance, not a knob: it explains a number that IS "
                      "carried, and no consumer sizes anything from it")


_PROV_TYPE = "_LARGEST_RX  provenance for the two above"
_PROV_LARGE = "which types drove MAX_LARGE"

# `ZPICO_MAX_QUERYABLES` is off both cargo roads for one stated reason, and the
# leaf sidecar is where that reason is written down at length.
_FACTS_CMAKE = "cmake/NanoRosEntityFacts.cmake"
_NROS_BUILD = "packages/api/nros/build.rs"

# phase-412 W2 / issue 1130 -- the two facts whose roads are deliberately
# fewer than three, each quoted where that was decided.
_LIVELINESS_NEEDS_INFRA_COUNT = (
    "inventory cannot see those families, so a count from it would be SHORT for")
_LIVELINESS_NOT_ON_DECLARED = (
    "`NROS_DERIVED_MAX_LIVELINESS` is NOT carried on this road (phase-412 W2)")
_CELLS_NOT_ON_RESOLVER = (
    "The Zephyr RESOLVER road carries no such fact and wants no Kconfig")

_QUERYABLES_NOT_DERIVED = "`ZPICO_MAX_QUERYABLES` is never stated here as a COUNT"

# phase-461 W3 -- the two inbox slot sizes are off the resolver and sidecar
# roads, each for a reason written where the decision was taken.
_RESOLVER = "zephyr/cmake/nros_cargo_build.cmake"
_INBOX_NOT_DERIVABLE = "They ride the DECLARED road, the one"
_INBOX_DESCRIPTOR_ANSWERS = "A LEAF ANSWERS THIS QUESTION FROM ITS SIZING DESCRIPTOR"
_QUERYABLES_COMPLETED = "sizes the queryable table from"

# issue 1549 -- the cargo roads' zenoh-pico has the same-session query path on
# unconditionally; the decision and its reason are written where it is made.
_ZPICO_BUILD = "packages/rmw/zenoh/nros-zpico-build/src/lib.rs"
_LOCAL_LOOPBACK_ALWAYS = "Enabled on EVERY target, embedded included"

# Issue 1649 (RFC-0100 D12) -- nine entity counts left the declared road: the
# sizing descriptor states each as an `[image]` field (issue 1655) and every
# road that carried them names a descriptor now. The decision is quoted from
# the producer, where it was taken.
_RETIRED_ONTO_DESCRIPTOR = NotCarried(
    _FACTS,
    "NINE entity counts were retired onto the",
    "retired onto the sizing descriptor's `[image]` fields (issue 1649); "
    "its consumer reads the descriptor first")

# Issue 1655 -- the per-kind cell capacity followed the nine onto the
# descriptor (`[image] cell_entities`). Quoted from the producer, as above.
_RETIRED_CELLS = NotCarried(
    _FACTS,
    "the per-kind cell registry capacity (issue 1130's",
    "retired onto the sizing descriptor's `[image] cell_entities` (issue "
    "1655); `nros/build.rs` reads it first")

# Issue 1649 -- the payload trio and the transient-local retention slot left
# the declared road with `_nros_payload_facts_env`; and two parameter-store
# counts left `_nros_param_store_env`'s list. Quoted from the producer.
_RETIRED_PAYLOAD = NotCarried(
    _FACTS,
    "It carried the payload trio",
    "retired onto the sizing descriptor (issue 1649): `nros-rmw-zenoh` reads "
    "`subscriber_payload_classes` / `transient_local_retain_bytes` first")
_RETIRED_TAKE_BUFFER = NotCarried(
    _FACTS,
    "It carried `NROS_DECLARED_SUBSCRIPTION_BUFFER_SIZE` (issue 1233)",
    "retired onto the sizing descriptor's `[types] max_wire_bound_bytes` "
    "(phase-486 W9), which an image with no wiring states too; `nros-node` "
    "reads only that")
_RETIRED_PARAM_COUNTS = NotCarried(
    _FACTS,
    "MAX_PARAMETERS and MAX_PARAM_NAME_LEN left this list",
    "retired onto the sizing descriptor's `[params]` (issue 1649); "
    "`nros-params` reads it first")

# Issue 1649 -- the two service-inbox slot sizes followed (their consumer,
# `nros-rmw-zenoh`, reads the descriptor's per-family request bound first, and
# the drop was zero-diff on the cmake road and the Zephyr west road). Quoted
# from the producer.
_RETIRED_INBOX = NotCarried(
    _FACTS,
    "the service-inbox families' slot sizes",
    "retired onto the sizing descriptor (issue 1649): `nros-rmw-zenoh` reads "
    "`declared_service_request_bytes` first, and only")

# phase-462 W6b -- the zenoh read-task budget rides the sizing descriptor
# (`[image] rx_task_budget_*`), not a cargo `[env]` key: it is a wire knob, and
# an env row would outrank a board's stated value. Quoted from the leaf, where
# that decision is written.
_RX_BUDGET_SIDECAR = NotCarried(
    _LEAF,
    "the zenoh read task's frame budget is NOT a",
    "a wire knob resolves env-first, so a sidecar row would outrank a "
    "board's `[knobs.zenoh.wire]` value; the leaf names its sizing "
    "descriptor, whose `[image] rx_task_budget_*` `nros-zpico-build` reads "
    "below every stated rung")
_RX_BUDGET_DECLARED = NotCarried(
    _FACTS,
    "The zenoh read-task budget (phase-462 W6b) is not carried on this road",
    "the sizing descriptor's `[image] rx_task_budget_frames` / "
    "`rx_task_budget_rest_us` carry it, read by `nros-zpico-build`")

FACT_DISPOSITION = {
    # ---- the entity inventory's counts -----------------------------------
    "NROS_DERIVED_EXECUTOR_MAX_CBS": {
        "resolver": ("NROS_RESOLVED_NROS_EXECUTOR_MAX_CBS",),
        "sidecar": ("NROS_EXECUTOR_MAX_CBS",),
        "declared": _RETIRED_ONTO_DESCRIPTOR,
    },
    "NROS_DERIVED_EXECUTOR_ACTION_CLIENTS": {
        "resolver": ("NROS_RESOLVED_NROS_EXECUTOR_ACTION_CLIENTS",),
        "sidecar": ("NROS_EXECUTOR_ACTION_CLIENTS",),
        "declared": _RETIRED_ONTO_DESCRIPTOR,
    },
    "NROS_DERIVED_MAX_SUBSCRIBERS": {
        # TWO resolved knobs from one fact -- the zenoh session pool and the
        # XRCE one. See `DERIVED_PAIRS` in check-knob-delivery.py.
        "resolver": ("NROS_RESOLVED_NROS_ENTITY_MAX_SUBSCRIBERS",
                     "NROS_RESOLVED_NROS_XRCE_MAX_SUBSCRIBERS"),
        "sidecar": ("NROS_ZENOH_MAX_SUBSCRIBERS",),
        "declared": _RETIRED_ONTO_DESCRIPTOR,
    },
    "NROS_DERIVED_MAX_PUBLISHERS": {
        "resolver": ("NROS_RESOLVED_NROS_ENTITY_MAX_PUBLISHERS",),
        "sidecar": ("NROS_ZENOH_MAX_PUBLISHERS",),
        "declared": _RETIRED_ONTO_DESCRIPTOR,
    },
    "NROS_DERIVED_RMW_SUBSCRIBER_SLOTS": {
        "resolver": ("NROS_RESOLVED_NROS_RMW_SUBSCRIBER_SLOTS",),
        "sidecar": ("NROS_RMW_SUBSCRIBER_SLOTS",),
        "declared": _RETIRED_ONTO_DESCRIPTOR,
    },
    # phase-412 W2 -- the liveliness pool. Every token is declared by THIS
    # session (one per node name, one per publisher/subscriber/service server
    # and client), so the demand is the inventory's own count; the C define
    # `ZPICO_MAX_LIVELINESS` is floored from the resolved value.
    "NROS_DERIVED_MAX_LIVELINESS": {
        "resolver": ("NROS_RESOLVED_NROS_ENTITY_MAX_LIVELINESS",),
        "sidecar": NotCarried(
            _LEAF, _LIVELINESS_NEEDS_INFRA_COUNT,
            "a session token is declared per parameter and lifecycle service "
            "server too, and this road's inventory cannot see those families, "
            "so a sidecar count would be SHORT -- the silent graph outage "
            "issue 0283 exists to prevent. `nros-zpico-build` completes the "
            "pool from the NROS_DECLARED_* facts this road does carry "
            "(issue 1713; the crate default of 16 was short)"),
        "declared": NotCarried(
            _FACTS_CMAKE, _LIVELINESS_NOT_ON_DECLARED,
            "the same families, one level over: the fragment knows them only "
            "from the model it was composed with, so the road abstains and "
            "`nros-zpico-build` completes the pool from per-entry facts, as "
            "it does the queryable table (issue 1713)"),
    },
    # issue 1130 -- the knob-capped cell registries. Per-IMAGE, composed across
    # entries by MAX; an explicit per-CLASS `ENTITY_BOUNDS` is always tighter
    # and keeps winning.
    "NROS_DERIVED_RUNTIME_MAX_CELL_ENTITIES": {
        "resolver": NotCarried(
            _NROS_BUILD, _CELLS_NOT_ON_RESOLVER,
            "a Zephyr entry is a CMake image, so it already receives this "
            "fact on the declared road; a CONFIG_ spelling would be a second "
            "rung for one number"),
        "sidecar": ("NROS_RUNTIME_MAX_CELL_ENTITIES",),
        # Issue 1655 -- `[image] cell_entities`, read first by `nros/build.rs`.
        "declared": _RETIRED_CELLS,
    },
    "NROS_DERIVED_MAX_QUERYABLES": {
        # Issue 3021 -- zenoh's table only: the XRCE service-server pool is
        # derived by its build script from the descriptor.
        "resolver": ("NROS_RESOLVED_NROS_ENTITY_MAX_QUERYABLES",),
        "sidecar": NotCarried(
            _LEAF, _QUERYABLES_NOT_DERIVED,
            "the count excludes the param and lifecycle service families a "
            "feature enables, and a leaf has no channel to complete it; a "
            "sidecar stating the bare count would be SHORT, which is a "
            "registration failure at boot rather than a smaller pool"),
        "declared": NotCarried(
            _LEAF, _QUERYABLES_COMPLETED,
            "the RAW inputs -- the application's counts, the node count and "
            "the service families -- come from the sizing descriptor "
            "(issue 1649 and phase-486 retired their carriers), and the "
            "consumer completes the sum, so the derived count itself has "
            "nothing to carry"),
    },
    "NROS_DERIVED_EXECUTOR_MAX_NODES": {
        "resolver": ("NROS_RESOLVED_NROS_EXECUTOR_MAX_NODES",),
        "sidecar": ("NROS_EXECUTOR_MAX_NODES",),
        "declared": _RETIRED_ONTO_DESCRIPTOR,
    },
    # issue 1198 / phase-448 W6 -- the executor's OTHER fixed table, and the one
    # that was on NO road: `MAX_SC` was not even published as a fact. It is the
    # scheduling half, so it comes from the SCHEDULE (`execution.tiers`) rather
    # than from the entity count its sibling above uses. Worth 672 B of every
    # FreeRTOS executor backing on top of what the node table gave back.
    "NROS_DERIVED_EXECUTOR_MAX_SC": {
        "resolver": ("NROS_RESOLVED_NROS_EXECUTOR_MAX_SC",),
        "sidecar": ("NROS_EXECUTOR_MAX_SC",),
        "declared": _RETIRED_ONTO_DESCRIPTOR,
    },
    # phase-496 W1 (issue 1471) -- the contract-monitor tables. Counted from
    # the MODEL (`monitor_rows` / `age_rows`, the functions the entry emitters
    # bake the tables with), so every road carries them only when a model was
    # seen, and absent leaves the crate default of 8.
    "NROS_DERIVED_EXECUTOR_MAX_MONITORS": {
        "resolver": ("NROS_RESOLVED_NROS_EXECUTOR_MAX_MONITORS",),
        "sidecar": ("NROS_EXECUTOR_MAX_MONITORS",),
        "declared": _RETIRED_ONTO_DESCRIPTOR,
    },
    "NROS_DERIVED_EXECUTOR_MAX_AGE_MONITORS": {
        "resolver": ("NROS_RESOLVED_NROS_EXECUTOR_MAX_AGE_MONITORS",),
        "sidecar": ("NROS_EXECUTOR_MAX_AGE_MONITORS",),
        "declared": _RETIRED_ONTO_DESCRIPTOR,
    },
    # phase-462 W6b (RFC-0074) -- the zenoh read task's frame budget, from
    # the subscriber with the largest declared `ingress`. The Zephyr resolver
    # carries it; every cargo road reads it off the sizing descriptor. Absent
    # leaves the task unbounded.
    "NROS_DERIVED_ZENOH_RX_TASK_BUDGET_FRAMES": {
        "resolver": ("NROS_RESOLVED_NROS_ZENOH_RX_TASK_BUDGET_FRAMES",),
        "sidecar": _RX_BUDGET_SIDECAR,
        "declared": _RX_BUDGET_DECLARED,
    },
    "NROS_DERIVED_ZENOH_RX_TASK_BUDGET_REST_US": {
        "resolver": ("NROS_RESOLVED_NROS_ZENOH_RX_TASK_BUDGET_REST_US",),
        "sidecar": _RX_BUDGET_SIDECAR,
        "declared": _RX_BUDGET_DECLARED,
    },
    # ---- the message-bound inventory's sizes -----------------------------
    "NROS_DERIVED_SUBSCRIBER_BUFFER_SIZE": {
        "resolver": ("NROS_RESOLVED_NROS_SUBSCRIBER_BUFFER_BYTES",),
        "sidecar": ("NROS_SUBSCRIBER_BUFFER_BYTES",),
        "declared": _RETIRED_PAYLOAD,
    },
    "NROS_DERIVED_SUBSCRIBER_LARGE_SIZE": {
        "resolver": ("NROS_RESOLVED_NROS_ZENOH_SUBSCRIBER_LARGE_BYTES",),
        "sidecar": ("NROS_ZENOH_SUBSCRIBER_LARGE_BYTES",),
        "declared": _RETIRED_PAYLOAD,
    },
    "NROS_DERIVED_MAX_LARGE_SUBSCRIBERS": {
        "resolver": ("NROS_RESOLVED_NROS_ENTITY_MAX_LARGE_SUBSCRIBERS",),
        "sidecar": ("NROS_ZENOH_MAX_LARGE_SUBSCRIBERS",),
        "declared": _RETIRED_PAYLOAD,
    },
    "NROS_DERIVED_SUBSCRIPTION_BUFFER_SIZE": {
        "resolver": ("NROS_RESOLVED_NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES",),
        "sidecar": ("NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES",),
        "declared": _RETIRED_TAKE_BUFFER,
    },
    # issue 1255 -- the PER-TYPE bound table, for the one consumer that
    # allocates per subscription rather than from a shared pool.
    #
    # (This entry was written out THREE times, identically -- a dict literal
    # keeps the last duplicate key silently, so two were dead. Issue 1577
    # collapsed them while rewording the reason.)
    "NROS_DERIVED_SUBSCRIBED_TYPE_BOUNDS": {
        "resolver": ("NROS_RESOLVED_NROS_SUBSCRIBED_TYPE_BOUNDS",),
        "sidecar": NotCarried(
            _FACTS, _ARENA_COUNTS_FIRST,
            "its only consumer is the executor arena's per-kind sum, which "
            "on a descriptor road (issue 1577) prices each subscription from "
            "the descriptor's own [[endpoint]] rows -- a table delivered here "
            "would price nothing the rows do not"),
        "declared": NotCarried(
            _FACTS, _ARENA_COUNTS_FIRST,
            "same reason: where the declared road names a descriptor, its "
            "rows already price the receive region, and there is nothing for "
            "a bound table to refine"),
    },
    # phase-461 W3 (issue 1352) -- the two service-inbox families' slot sizes,
    # joined in `NanoRosEntityInventory.cmake` from this image's declared
    # service and action REQUEST types and the message-bound fragments. The
    # DECLARED road is the one that matters here: a cmake / Zephyr west entry
    # has no sizing descriptor at all, which is the gap phase-454 W11 measured
    # and the road the safety island is on.
    "NROS_DERIVED_SERVICE_INBOX_BYTES": {
        "resolver": NotCarried(
            _RESOLVER, _INBOX_NOT_DERIVABLE,
            "`NROS_SERVICE_INBOX_BYTES`'s Kconfig default is the one-release "
            "alias `NROS_SERVICE_BUFFER_SIZE`, so a DERIVE sentinel there "
            "would break the alias and a derivation resolved into the same "
            "name would outrank a stated board value. The fact rides the "
            "DECLARED road instead, resolved beside it in the same function, "
            "and the build script takes it as a rung below both"),
        "sidecar": NotCarried(
            _LEAF, _INBOX_DESCRIPTOR_ANSWERS,
            "a cargo leaf is the one road that HAS a sizing descriptor, and "
            "`declared_service_request_bytes` prices this family from its "
            "`[[endpoint]] wire_bound_bytes` rows directly -- a second "
            "carrier would be two derivations of one number (issue 1025)"),
        "declared": _RETIRED_INBOX,
    },
    "NROS_DERIVED_ACTION_INBOX_BYTES": {
        "resolver": NotCarried(
            _RESOLVER, _INBOX_NOT_DERIVABLE,
            "same alias, same rung: `NROS_ACTION_INBOX_BYTES` defaults to "
            "`NROS_SERVICE_INBOX_BYTES`, so it inherits the reason above"),
        "sidecar": NotCarried(
            _LEAF, _INBOX_DESCRIPTOR_ANSWERS,
            "same descriptor, same family split -- the action rows are priced "
            "from `pkg/action/Name_SendGoal_Request`, which is the largest of "
            "the three requests an action server's queryables receive"),
        "declared": _RETIRED_INBOX,
    },
    # issue 1498 -- the transient-local retention pool: its slot COUNT from
    # the entity inventory (the same rule that adds one cache queryable per
    # such publisher to NROS_DERIVED_MAX_QUERYABLES) and its slot SIZE from
    # the message-bound inventory. The resolver USED to forward the count under
    # the CMake road's carrier name; issue 1649 retired it, because the west
    # entry names its sizing descriptor and dropping the forward was zero-diff.
    # The inventory still publishes it: NanoRosMessageBounds.cmake checks the
    # durability table against it.
    "NROS_DERIVED_TL_PUBLISHERS": {
        "resolver": NotCarried(
            _RESOLVER,
            "Issue 1649 retired the `NROS_DECLARED_TL_PUBLISHERS` forward",
            "the west entry names its sizing descriptor to cargo, and "
            "`transient_local_publisher_demand` reads its durability rows; "
            "dropping the forward was zero-diff on a west image"),
        "sidecar": NotCarried(
            _LEAF, _INBOX_DESCRIPTOR_ANSWERS,
            "a cargo leaf names its sizing descriptor to cargo, and "
            "`transient_local_publisher_demand` reads the count from its "
            "`[[endpoint]]` durability rows first -- the same rule"),
        "declared": NotCarried(
            _FACTS, "application counts from the sizing descriptor",
            "the declared road's `NROS_DECLARED_TL_PUBLISHERS` carrier was "
            "retired onto the descriptor's `[[endpoint]]` durability rows "
            "(issue 1649), which every cmake configure names"),
    },
    "NROS_DERIVED_TL_RETAIN_BYTES": {
        "resolver": ("NROS_RESOLVED_NROS_ZENOH_TL_RETAIN_BYTES",),
        "sidecar": NotCarried(
            _LEAF, _INBOX_DESCRIPTOR_ANSWERS,
            "a cargo leaf names its sizing descriptor to cargo, and "
            "`transient_local_retain_demand` prices the slot from its "
            "transient-local publisher rows' `wire_bound_bytes` -- the same "
            "refusals as `_nros_bounds_tl_retain` (issue 1498)"),
        "declared": _RETIRED_PAYLOAD,
    },
    # issue 1549 -- zenoh-pico's same-session query path, a 0/1 derived from
    # whether the image holds a service client AND a service server. Only the
    # Zephyr resolver road builds zenoh-pico from cmake and needs the fact;
    # both cargo roads build it through `nros-zpico-build`, which turns the
    # flag on for every target, so there is nothing for them to carry.
    "NROS_DERIVED_RMW_LOCAL_QUERYABLE": {
        "resolver": ("NROS_RESOLVED_NROS_RMW_LOCAL_QUERYABLE",),
        "sidecar": NotCarried(
            _ZPICO_BUILD, _LOCAL_LOOPBACK_ALWAYS,
            "the cargo-built zenoh-pico compiles the same-session query path "
            "in on every target, so a derived 0/1 has no consumer there"),
        "declared": NotCarried(
            _ZPICO_BUILD, _LOCAL_LOOPBACK_ALWAYS,
            "same builder, same constant: the declared road's zenoh-pico "
            "comes from `nros-zpico-build` too"),
    },
    # ---- provenance: published, carried by nothing, and that is correct ---
    "NROS_DERIVED_LARGEST_TYPE": {
        "resolver": _provenance(_PROV_TYPE),
        "sidecar": _provenance(_PROV_TYPE),
        # It never even reaches the fragment as a `set()`: the writer emits it
        # as a COMMENT line ("# <type> is the largest type in the closure.").
        "declared": _provenance(_PROV_TYPE),
    },
    "NROS_DERIVED_LARGEST_RX": {
        # Numerically identical to NROS_DERIVED_SUBSCRIPTION_BUFFER_SIZE by
        # construction -- both are published from `${_max_rx}` two lines apart.
        # Carrying it would deliver the same number twice under two names.
        "resolver": _provenance(_PROV_TYPE),
        "sidecar": _provenance(_PROV_TYPE),
        "declared": _provenance(_PROV_TYPE),
    },
    "NROS_DERIVED_LARGE_TYPES": {
        # A LIST OF TYPE NAMES, not a number. It explains
        # MAX_LARGE_SUBSCRIBERS, which is carried on all three roads.
        "resolver": _provenance(_PROV_LARGE),
        "sidecar": _provenance(_PROV_LARGE),
        "declared": _provenance(_PROV_LARGE),
    },
}

ROADS = ("resolver", "sidecar", "declared")

# The two files that PUBLISH facts. Every `NROS_DERIVED_*` token in them is a
# published fact -- both publish through a `_nros_*_publish` helper AND through
# a `foreach(_pool ...)` that expands the name, so matching the helper call
# alone would miss five of the seven counts.
PUBLISHER_CMAKE = ("cmake/NanoRosEntityInventory.cmake", _MSG_BOUNDS)


def _carried(entry, road):
    v = entry[road]
    return tuple(v) if isinstance(v, (tuple, list)) else ()


# phase-446 W4 -- the parameter-store facts, from the contract's `params:`.
# Carried by the resolver and the declared road; the leaf road reads no
# SystemModel, so it has nothing to carry (the reason is quoted from
# `cmake/NanoRosEntityFacts.cmake`, where the decision lives).
# The resolver delivers to the knob's registry name (renamed to `_BYTES` by
# phase-581 W5); the DECLARED carrier keeps the fact's own suffix.
for _fact, _knob in (
    ("NROS_DERIVED_MAX_PARAMETERS", "NROS_PARAMS_MAX_PARAMETERS"),
    ("NROS_DERIVED_MAX_PARAM_NAME_LEN", "NROS_PARAMS_MAX_NAME_BYTES"),
    ("NROS_DERIVED_MAX_STRING_VALUE_LEN", "NROS_PARAMS_MAX_STRING_VALUE_BYTES"),
    ("NROS_DERIVED_MAX_ARRAY_LEN", "NROS_PARAMS_MAX_ARRAY_LEN"),
    ("NROS_DERIVED_MAX_STRING_ARRAY_LEN", "NROS_PARAMS_MAX_STRING_ARRAY_LEN"),
    ("NROS_DERIVED_MAX_BYTE_ARRAY_LEN", "NROS_PARAMS_MAX_BYTE_ARRAY_BYTES"),
):
    FACT_DISPOSITION[_fact] = {
        "resolver": ("NROS_RESOLVED_" + _knob,),
        "sidecar": NotCarried(
            "cmake/NanoRosEntityFacts.cmake",
            "The cargo-LEAF road carries none of this",
            "the leaf sidecar comes from a metadata probe that sees no "
            "SystemModel, so it has no parameter declaration to forward"),
        "declared": (
            _RETIRED_PARAM_COUNTS
            if _knob in ("NROS_PARAMS_MAX_PARAMETERS", "NROS_PARAMS_MAX_NAME_BYTES")
            else ("NROS_DECLARED_" + _fact[len("NROS_DERIVED_"):],)
        ),
    }

# Derived, not authored twice (issue 1199's map). The leaf-road <-> CMake-road
# pairing is a PROJECTION of the disposition table: a fact carried on both
# cargo roads pairs the name it takes on each.
ROAD_PAIRS = {
    _carried(e, "sidecar")[0]: _carried(e, "declared")[0]
    for e in FACT_DISPOSITION.values()
    if len(_carried(e, "sidecar")) == 1 and len(_carried(e, "declared")) == 1
}

# Issue 1649 -- a leaf-road knob whose CMake twin is now the SIZING DESCRIPTOR
# (its declared carrier retired onto an `[image]` field). Derived from the same
# disposition table, so a row cannot claim a descriptor twin it was not given.
DESCRIPTOR_TWINS = {
    _carried(e, "sidecar")[0]
    for e in FACT_DISPOSITION.values()
    if len(_carried(e, "sidecar")) == 1
    and any(
        e["declared"] is r
        for r in (
            _RETIRED_ONTO_DESCRIPTOR,
            _RETIRED_CELLS,
            _RETIRED_PAYLOAD,
            _RETIRED_TAKE_BUFFER,
        )
    )
}

# Facts with no leaf-road twin, each for a stated reason.
ROAD_UNPAIRED = {
    "NROS_DECLARED_QOS_MODELS": "QoS wiring, not a pool size.",
    "NROS_DECLARED_QOS_PENDING": "QoS wiring, not a pool size.",
    "NROS_DECLARED_QOS_SCHEDULED": "QoS wiring, not a pool size.",
}

# phase-446 W4 -- the parameter-store facts come from the SystemModel's
# `contracts.node_params`. The capacities are PUBLISHED `NROS_DERIVED_*` facts,
# so they live in FACT_DISPOSITION above. The three `PARAM_NEEDS_*` and the
# service shape used to be listed here as declared-road carriers with no leaf
# twin; issue 1649 retired all four onto the descriptor's `[params]`, so no
# road carries them and there is nothing to pair.

LEAF_ENV = "packages/cli/nros-cli-core/src/leaf_entity_env.rs"

NAME_RE = re.compile(r"\bNROS_DECLARED_[A-Z0-9_]+\b")
WATCH_RE = re.compile(r"cargo:rerun-if-env-changed=(NROS_DECLARED_[A-Z0-9_]+)")
# A quoted literal in a build-side file is the READ. It used to be
# `env::var("…")`, which stopped being where the name appears once the readers
# became helpers taking the name as a parameter — and a rule that only sees one
# spelling reports a wired fact as unconsumed (issue 1199, caught by this gate
# on itself). Quoted, so a name mentioned in prose does not count; comments in
# this tree spell them in backticks.
READ_RE = re.compile(r'"(NROS_DECLARED_[A-Z0-9_]+)"')


def tracked(*globs):
    out = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "--", *globs],
        capture_output=True, text=True, check=True,
    ).stdout.split()
    return [ROOT / p for p in out]


# phase-550 W6b -- the declared road's rows are COMPOSED by this verb, which
# the cmake road calls (`nros_entity_facts_env`) and the NuttX make road calls
# too. A cmake file that hands cargo the verb's output produces what the verb
# names, so the harvest reads the verb's code through the call.
ENTITY_FACTS_VERB_CALL = "dev image entity-facts"
ENTITY_FACTS_VERB = "packages/cli/nros-cli-core/src/cmd/image_entity_facts.rs"


def produced():
    """Names appearing in a `corrosion_set_env_vars` payload under cmake/."""
    names = set()
    for f in tracked("cmake/*.cmake", "cmake/**/*.cmake"):
        text = comments.strip_comments(f.read_text(errors="replace"), "cmake")
        # The payload is built up in a list variable and passed through, so the
        # honest test is "this file both names the fact and calls the setter" —
        # matching the call's arguments would miss every accumulating site,
        # which is how every producer in this tree is written.
        if "corrosion_set_env_vars" not in text:
            continue
        names |= set(NAME_RE.findall(text))
        if ENTITY_FACTS_VERB_CALL in text:
            verb = (ROOT / ENTITY_FACTS_VERB).read_text(errors="replace")
            # The verb's unit tests name rows too; only its code produces.
            code = comments.strip_comments(verb.split("#[cfg(test)]")[0], "rust")
            names |= set(NAME_RE.findall(code))
    return names


def consumed():
    """name -> {file: (reads, watches)} over the Rust build side."""
    seen = {}
    # BUILD-SIDE only. `packages/**/*.rs` also sweeps CLI and runtime sources,
    # where a `NROS_DECLARED_*` literal is the PRODUCER naming what it writes,
    # not a consumer reading it — and demanding `rerun-if-env-changed` of a
    # non-build script is a finding that cannot be acted on.
    for f in tracked("packages/**/build.rs", "packages/**/*-build/src/*.rs"):
        text = f.read_text(errors="replace")
        if "NROS_DECLARED_" not in text:
            continue
        # phase-581 W9 -- the knob registry's GENERATED tables name every
        # carrier row (`declared.*`) as data; they read nothing.
        if "@generated" in text.split("\n", 1)[0]:
            continue
        reads, watches = reads_and_watches(text)
        for n in reads | watches:
            seen.setdefault(n, []).append((f, n in reads, n in watches))
    return seen


def reads_and_watches(rust_text):
    """(names read, names watched) by one build-side Rust file's CODE."""
    code = comments.strip_comments(rust_text, "rust")
    return set(READ_RE.findall(code)), set(WATCH_RE.findall(code))


# Rule 4's two halves (issue 1429).
#
# `get_property(<v> ...)` — the reader that leaves <v> UNDEFINED when the
# property was never set. `set(... PARENT_SCOPE)` and `execute_process(...
# OUTPUT_VARIABLE)` always define theirs, so neither is in scope here.
_GET_PROPERTY_RE = re.compile(r"^\s*get_property\(\s*([A-Za-z_][A-Za-z0-9_]*)\b")
# An UNQUOTED emptiness test. `"${v}" STREQUAL ""` is fine — the dereference
# happens before `if()` sees it — and so is `DEFINED v`, so both are excluded by
# requiring a bare word with no `$`, `{` or quote against it.
_BARE_EMPTY_RE = re.compile(r'(?<![$"{])\b([A-Za-z_][A-Za-z0-9_]*)\s+STREQUAL\s+""')
_BARE_EMPTY_REV_RE = re.compile(r'""\s+STREQUAL\s+(?![$"{])([A-Za-z_][A-Za-z0-9_]*)\b')


def valueless_carrier_guards(sources=None):
    """Rule 4 — a `get_property` variable tested with an UNQUOTED `STREQUAL ""`.

    The sweep that found the class:

        git grep -n 'get_property' -A3 -- 'cmake/**' | grep 'STREQUAL ""'

    Reported as the IDIOM, not as a name, because the emit line is one variable
    away from the guard and any of them can be the next carrier.

    `sources` is `(label, text)` pairs, for the self-test; the default is every
    tracked cmake file.
    """
    if sources is None:
        sources = [
            (f.relative_to(ROOT), f.read_text(errors="replace"))
            for f in tracked("cmake/*.cmake", "cmake/**/*.cmake")
        ]
    findings = []
    for label, text in sources:
        # Blanked, not deleted: line numbers in the finding stay exact.
        text = comments.strip_comments(text, "cmake")
        owner = {}
        for lineno, line in enumerate(text.splitlines(), start=1):
            m = _GET_PROPERTY_RE.match(line)
            if m:
                owner[m.group(1)] = lineno
            for rx in (_BARE_EMPTY_RE, _BARE_EMPTY_REV_RE):
                for hit in rx.finditer(line):
                    var = hit.group(1)
                    if var not in owner:
                        continue
                    findings.append(
                        "%s:%d compares `%s` (filled by get_property at :%d)\n"
                        "       against \"\" WITHOUT dereferencing it. An unset property\n"
                        "       leaves `%s` UNDEFINED, so `if()` compares the literal\n"
                        "       name and the guard NEVER fires — the branch that was\n"
                        "       meant to skip an absent fact emits `NAME=` instead, and\n"
                        "       a valueless carrier is a fourth answer no consumer has\n"
                        "       an arm for (issue 1429).\n"
                        "       Read it through a helper that always defines its output\n"
                        "       (`_nros_entity_fact` in NanoRosEntityFacts.cmake), or\n"
                        "       quote the dereference: if(NOT \"${%s}\" STREQUAL \"\")."
                        % (label, lineno, var, owner[var], var, var)
                    )
    return findings


def published_facts():
    """Every `NROS_DERIVED_*` an inventory publishes into the caller's scope."""
    names = set()
    for rel in PUBLISHER_CMAKE:
        names |= set(re.findall(r"\bNROS_DERIVED_[A-Z0-9_]+\b",
                                (ROOT / rel).read_text(errors="replace")))
    return names


def leaf_keys():
    """The cargo `[env]` keys the leaf sidecar writes -- the SIDECAR road."""
    leaf = (ROOT / LEAF_ENV).read_text(errors="replace")
    keys = set()
    for const in ("DERIVED_ENV_KEYS", "DERIVED_PAYLOAD_ENV_KEYS",
                  "DERIVED_CLOSURE_ENV_KEYS", "DERIVED_MONITOR_ENV_KEYS"):
        m = re.search(const + r"[^=]*=\s*&\[(.*?)\];", leaf, re.S)
        if m:
            keys |= set(re.findall(r'"([A-Z0-9_]+)"', m.group(1)))
    return keys


def check_dispositions(prod, facts=None, roads=None, disposition=None):
    """Every published fact states what each road does with it.

    Returns (findings, open_gaps). An `OpenGap` is not a finding: it is the
    honest record of a gap nobody has justified, and it is printed either way.

    `roads` is the HARVESTED delivery per road; the registry is the CLAIM.
    Both directions are checked, because a registry that only has to be a
    subset drifts one entry at a time and reports success throughout.
    """
    disposition = FACT_DISPOSITION if disposition is None else disposition
    facts = published_facts() if facts is None else facts
    if roads is None:
        roads = {
            # fact -> set(resolved knob), harvested by the gate that owns it
            "resolver": {f: set(k) for f, k in
                         _KNOB_DELIVERY.resolver_road().items()},
            "sidecar": leaf_keys(),
            "declared": prod - set(ROAD_UNPAIRED),
        }
    findings, gaps = [], []

    for fact in sorted(facts - set(disposition)):
        findings.append(
            "%s is PUBLISHED by an inventory and has no entry in\n"
            "       FACT_DISPOSITION. Every published fact states what each of\n"
            "       the three roads does with it -- carried, or deliberately\n"
            "       not with the tree's reason quoted. A fact with no stated\n"
            "       disposition is indistinguishable from a wire nobody\n"
            "       connected (phase-412 #7)." % fact)
    for fact in sorted(set(disposition) - facts):
        findings.append(
            "FACT_DISPOSITION names %s and no inventory publishes it." % fact)

    claimed = {road: set() for road in ROADS}
    for fact in sorted(set(disposition) & facts):
        entry = disposition[fact]
        for road in ROADS:
            if road not in entry:
                findings.append(
                    "%s states no disposition for the %s road." % (fact, road))
                continue
            v = entry[road]
            if isinstance(v, OpenGap):
                gaps.append((fact, road, v))
                continue
            if isinstance(v, NotCarried):
                text = (ROOT / v.path).read_text(errors="replace")
                if v.quote not in text:
                    findings.append(
                        "%s is recorded as deliberately off the %s road, and\n"
                        "       the comment it cites is GONE from %s:\n"
                        "         \"%s\"\n"
                        "       A deliberate omission whose reason has been\n"
                        "       deleted is an undocumented one."
                        % (fact, road, v.path, v.quote))
                continue
            for name in v:
                claimed[road].add(name)

    # Direction 2: nothing may travel a road unattributed.
    for road in ROADS:
        harvested = roads[road]
        if road == "resolver":
            flat = {k for ks in harvested.values() for k in ks}
            for fact, ks in sorted(harvested.items()):
                entry = disposition.get(fact)
                if entry is None:
                    continue  # already reported as unpublished/unstated
                want = set(_carried(entry, "resolver")) if not isinstance(
                    entry.get("resolver"), (NotCarried, OpenGap)) else set()
                for name in sorted(set(ks) - want):
                    findings.append(
                        "%s is delivered to %s on the resolver road and\n"
                        "       FACT_DISPOSITION does not say so." % (fact, name))
                for name in sorted(want - set(ks)):
                    findings.append(
                        "%s claims the resolver road delivers it to %s, and no\n"
                        "       call site does." % (fact, name))
            unattributed = claimed[road] - flat
            for name in sorted(unattributed):
                findings.append(
                    "FACT_DISPOSITION claims %s on the resolver road and the\n"
                    "       resolver produces no such knob." % name)
            continue
        for name in sorted(harvested - claimed[road]):
            findings.append(
                "%s travels the %s road and FACT_DISPOSITION attributes it to\n"
                "       no fact. A number delivered by a road nobody wrote down\n"
                "       is how the three registries came to describe three\n"
                "       different subsets (phase-412 #7)." % (name, road))
        for name in sorted(claimed[road] - harvested):
            findings.append(
                "FACT_DISPOSITION says the %s road carries %s and it does not.\n"
                "       Either the road dropped it -- which is issue 1122 -- or\n"
                "       the registry is stale." % (road, name))
    return findings, gaps


def check_roads(prod):
    """The two roads must deliver the same knobs (issue 1199)."""
    findings = []
    keys = leaf_keys()
    for key in sorted(keys - set(ROAD_PAIRS) - DESCRIPTOR_TWINS):
        findings.append(
            "%s is on the cargo-LEAF road and has no CMake twin in ROAD_PAIRS.\n"
            "       An image sized one way by a leaf build and another way by a\n"
            "       CMake build is issue 1122 with the roads swapped." % key
        )
    for key, fact in sorted(ROAD_PAIRS.items()):
        if key not in keys:
            findings.append(
                "%s is paired to %s here but is no longer on the\n"
                "       cargo-LEAF road. Either the leaf dropped it deliberately --\n"
                "       then say so in ROAD_UNPAIRED -- or the roads have drifted."
                % (key, fact)
            )
        elif fact not in prod:
            findings.append(
                "%s is on the cargo-LEAF road; its CMake twin %s\n"
                "       is produced by no cmake file, so a CMake image with no Rust\n"
                "       leaf keeps the crate default (issue 1122)." % (key, fact)
            )
    return findings


def check():
    prod = produced()
    cons = consumed()
    findings = []

    for name in sorted(prod - set(cons)):
        findings.append(
            "%s is PRODUCED by cmake and read by no build script.\n"
            "       A fact nothing consumes is a default that never applies —\n"
            "       issue 1122's shape one step earlier." % name
        )

    for name in sorted(set(cons) - prod):
        findings.append(
            "%s is read on the Rust side and PRODUCED by no cmake file.\n"
            "       Nothing will ever set it, so the default silently wins."
            % name
        )

    for name in sorted(set(cons) & prod):
        for path, reads, watches in cons[name]:
            rel = path.relative_to(ROOT)
            if reads and not watches:
                findings.append(
                    "%s is read in %s with no\n"
                    "       `cargo:rerun-if-env-changed=%s`. cargo will not\n"
                    "       re-run this script when the declaration changes, so the\n"
                    "       sizing reads as applied while being STALE (issue 1122)."
                    % (name, rel, name)
                )
    findings += valueless_carrier_guards()
    findings += check_roads(prod)
    disposition_findings, gaps = check_dispositions(prod)
    findings += disposition_findings
    return findings, gaps


def self_test():
    """The gate must reject each of the shapes it exists to catch."""
    failures = 0

    def case(label, prod_set, cons_map, want):
        nonlocal failures
        global produced, consumed, check_roads, check_dispositions
        global valueless_carrier_guards
        p_orig, c_orig, r_orig = produced, consumed, check_roads
        d_orig, v_orig = check_dispositions, valueless_carrier_guards
        check_roads = lambda _p: []                      # noqa: E731
        check_dispositions = lambda _p: ([], [])         # noqa: E731
        # Rule 4 reads the REAL tree, and these cases are about rules 1-3.
        # Stubbed for the same reason the two above are: a case must fail for
        # the shape it names.
        valueless_carrier_guards = lambda: []            # noqa: E731
        produced = lambda: prod_set                      # noqa: E731
        consumed = lambda: cons_map                      # noqa: E731
        try:
            got = len(check()[0])
        finally:
            produced, consumed, check_roads = p_orig, c_orig, r_orig
            check_dispositions, valueless_carrier_guards = d_orig, v_orig
        ok = (got > 0) == want
        if not ok:
            failures += 1
        print("  %-46s %s" % (label, "ok" if ok else "FAILED"))

    def dcase(label, want, **kw):
        """The DISPOSITION rule, on synthetic inputs.

        A clean world plus one mutation each, so a rule that has stopped
        matching cannot report that every fact has a stated disposition."""
        nonlocal failures
        base = dict(
            facts={"NROS_DERIVED_A", "NROS_DERIVED_B"},
            disposition={
                "NROS_DERIVED_A": {"resolver": ("NROS_RESOLVED_A",),
                                   "sidecar": ("A_ENV",),
                                   "declared": ("NROS_DECLARED_A",)},
                "NROS_DERIVED_B": {
                    "resolver": NotCarried(
                        "scripts/check-declared-fact-carriers.py",
                        "SELF-TEST CITATION ANCHOR", "a quoted reason"),
                    "sidecar": OpenGap("1233", "nobody wrote down why"),
                    "declared": OpenGap("1233", "nor here"),
                },
            },
            roads={"resolver": {"NROS_DERIVED_A": {"NROS_RESOLVED_A"}},
                   "sidecar": {"A_ENV"},
                   "declared": {"NROS_DECLARED_A"}},
        )
        base.update(kw)
        got, _gaps = check_dispositions(set(), **base)
        ok = (len(got) > 0) == want
        if not ok:
            failures += 1
            print("       %s" % "\n       ".join(got))
        print("  %-46s %s" % (label, "ok" if ok else "FAILED"))

    # phase-472 W3 — the READER must not take a comment for a read or a watch.
    comments.self_test()
    live = 'let v = env("NROS_DECLARED_X");\nprintln!("cargo:rerun-if-env-changed=NROS_DECLARED_X");\n'
    dead = ('let v = env("NROS_DECLARED_X");\n'
            '// println!("cargo:rerun-if-env-changed=NROS_DECLARED_X");\n')
    for label, text, want in (
        ("reader: a live watch is a watch", live, ({"NROS_DECLARED_X"}, {"NROS_DECLARED_X"})),
        ("reader: a commented-out watch is NOT", dead, ({"NROS_DECLARED_X"}, set())),
    ):
        ok = reads_and_watches(text) == want
        failures += 0 if ok else 1
        print("  %-46s %s" % (label, "ok" if ok else "FAILED"))

    f = ROOT / "x.rs"
    case("produced, consumed and watched -> clean",
         {"NROS_DECLARED_X"}, {"NROS_DECLARED_X": [(f, True, True)]}, False)
    case("produced, never consumed -> finding",
         {"NROS_DECLARED_X"}, {}, True)
    case("consumed, never produced -> finding",
         set(), {"NROS_DECLARED_X": [(f, True, True)]}, True)
    case("consumed without a watch -> finding",
         {"NROS_DECLARED_X"}, {"NROS_DECLARED_X": [(f, True, False)]}, True)
    # A watch with no read is fine: a script may watch a fact it forwards.
    case("watched but not read -> clean",
         {"NROS_DECLARED_X"}, {"NROS_DECLARED_X": [(f, False, True)]}, False)

    # phase-412 #7 — the disposition rule. The `NotCarried` case cites this
    # very file, so the anchor string above is load-bearing: deleting it turns
    # the clean case into a failure, which is the rule demonstrating itself.
    dcase("every published fact has a disposition -> clean", False)
    dcase("a published fact with no entry -> finding", True,
          facts={"NROS_DERIVED_A", "NROS_DERIVED_B", "NROS_DERIVED_C"})
    dcase("an entry for a fact nothing publishes -> finding", True,
          facts={"NROS_DERIVED_A"})
    dcase("a road delivers a name no fact claims -> finding", True,
          roads={"resolver": {"NROS_DERIVED_A": {"NROS_RESOLVED_A"}},
                 "sidecar": {"A_ENV", "B_ENV"},
                 "declared": {"NROS_DECLARED_A"}})
    dcase("a claimed road no longer carries the fact -> finding", True,
          roads={"resolver": {"NROS_DERIVED_A": {"NROS_RESOLVED_A"}},
                 "sidecar": set(),
                 "declared": {"NROS_DECLARED_A"}})
    dcase("a second resolved knob the registry omits -> finding", True,
          roads={"resolver": {"NROS_DERIVED_A": {"NROS_RESOLVED_A",
                                                 "NROS_RESOLVED_A_XRCE"}},
                 "sidecar": {"A_ENV"},
                 "declared": {"NROS_DECLARED_A"}})
    dcase("a NotCarried whose quoted comment is gone -> finding", True,
          disposition={
              "NROS_DERIVED_A": {"resolver": ("NROS_RESOLVED_A",),
                                 "sidecar": ("A_ENV",),
                                 "declared": ("NROS_DECLARED_A",)},
              "NROS_DERIVED_B": {
                  # ASSEMBLED, never written as one literal: the first attempt
                  # spelled the missing sentence out here, which PUT it in the
                  # file and made the case pass for the wrong reason -- the
                  # rule catching its own self-test.
                  "resolver": NotCarried(
                      "scripts/check-declared-fact-carriers.py",
                      "no-such-quote-" + "z" * 40, "gone"),
                  "sidecar": OpenGap("1233", "x"),
                  "declared": OpenGap("1233", "y"),
              },
          })

    def gcase(label, text, want):
        """Rule 4 (issue 1429), on synthetic cmake text.

        The BROKEN and the CORRECT spelling of one guard differ by two
        characters, so the negative control is the only thing that says which
        one this gate is actually matching."""
        nonlocal failures
        got = valueless_carrier_guards([("synthetic.cmake", text)])
        ok = (len(got) > 0) == want
        if not ok:
            failures += 1
            print("       %s" % "\n       ".join(got))
        print("  %-46s %s" % (label, "ok" if ok else "FAILED"))

    gcase("get_property + bare `v STREQUAL \"\"` -> finding",
          'get_property(_v GLOBAL PROPERTY P)\nif(NOT _v STREQUAL "")\n', True)
    gcase("...with the operands reversed -> finding",
          'get_property(_v GLOBAL PROPERTY P)\nif(NOT "" STREQUAL _v)\n', True)
    gcase("get_property + quoted dereference -> clean",
          'get_property(_v GLOBAL PROPERTY P)\nif(NOT "${_v}" STREQUAL "")\n',
          False)
    gcase("get_property read through a defining helper -> clean",
          '_nros_entity_fact(_v P)\nif(NOT _v STREQUAL "")\n', False)
    # A variable `set()` locally is always DEFINED, so the bare form is correct
    # there and must not be reported -- the rule is about the READER, and a gate
    # that fires on every emptiness test in the tree gets switched off.
    gcase("a COMMENTED-OUT bare test -> clean",
          'get_property(_v GLOBAL PROPERTY P)\n# if(NOT _v STREQUAL "")\n', False)
    gcase("a `set()` variable tested bare -> clean",
          'set(_v "x")\nif(NOT _v STREQUAL "")\n', False)

    print("check-declared-fact-carriers --self-test: %d check(s) failed" % failures)
    return 1 if failures else 0


def main():
    # The negative control runs on the NORMAL path, not only behind a flag:
    # a gate that can no longer fail is a comment, and nobody types the flag.
    if self_test():
        return 1
    if "--self-test" in sys.argv:
        return 0
    findings, gaps = check()
    if findings:
        print("check-declared-fact-carriers: %d problem(s)" % len(findings),
              file=sys.stderr)
        for f in findings:
            print("  " + f, file=sys.stderr)
        return 1
    prod = produced()
    print("check-declared-fact-carriers: %d declared fact(s) produced, "
          "consumed and watched: %s" % (len(prod), ", ".join(sorted(prod))))
    facts = published_facts()
    print("check-declared-fact-carriers: %d published NROS_DERIVED_* fact(s), "
          "each with a stated disposition on all %d road(s)."
          % (len(facts), len(ROADS)))
    # Printed on the SUCCESS path deliberately. An unexplained gap is not a
    # failure -- it may be the right call -- but it must not be silent, which
    # is the state phase-412 #7 found all four of these in.
    if gaps:
        print("check-declared-fact-carriers: %d road(s) OPEN and unexplained "
              "-- recorded, not justified:" % len(gaps))
        for fact, road, gap in gaps:
            print("  - %s: %s road -- %s" % (fact, road, gap.describe()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
