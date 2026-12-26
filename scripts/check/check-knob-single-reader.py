#!/usr/bin/env python3
"""phase-400 W8 — a migrated knob has exactly ONE reader.

Retirement is a wave, not a side effect. A mechanism that still resolves is a
mechanism people still use, and a fallback left in place winning silently is how
issues 0135 and 0316 happened: two consumers disagreeing about one value with no
diagnostic. Both were "a struct's size differed between TUs"; neither failed
loudly.

So once a knob is migrated into the RFC-0049 ladder, the ladder must be the only
thing that resolves it. Concretely: a knob listed in KNOB_ENV_NAMES may be

  * READ once, by the resolver that owns it, and
  * mentioned freely in comments, docs and tests,

but must not be read a second time by a build script that would then disagree
with the resolver about the value.

The check is deliberately narrow. It looks for the env-reading IDIOMS this tree
uses -- `env_usize("X"`, `env::var("X")`, `env::var_os("X")` -- and not for the
bare string, because the whole point is that the NAME stays valid as a front-end
spelling. Finding the name in a comment is correct and expected.

=============================================================================
phase-454 W9 -- and this file is also the RETIREMENT LEDGER
=============================================================================

The sentence above is a rule about migrating a knob; W9 applied it to a WAVE,
and the wave's output belongs where the rule lives rather than in a phase doc
that stops being read. Two registries below:

  RETIRED -- a mechanism a wave removed, the one thing that answers the fact
             now, and the PATTERN that must not come back. A second resolver of
             a retired path is a hard red, which is the same failure this file
             already catches one level down.

  KEPT    -- a carrier that was IN the retirement's scope and did not retire,
             with the issue that tracks closing the gap. Completeness is
             DERIVED, not asserted: the carrier set is read from
             `check-declared-fact-carriers.py`, so a new carrier with no ledger
             row fails and a row for a carrier nothing produces fails.

A ledger with only retirements in it is a ledger that cannot say what was
considered and rejected, which is how "the surface is smaller than it looks"
turns into "the surface was never measured". phase-454 W9 retired 2 mechanisms
and KEPT all 26 `NROS_DECLARED_*` carriers, each for a reason that is checked
here rather than remembered.
"""

from __future__ import annotations

import functools
import re
import subprocess
import sys
from pathlib import Path
import sys as _w3_sys  # noqa: E402
from pathlib import Path as _W3Path  # noqa: E402
_w3_sys.path.insert(0, str(_W3Path(__file__).resolve().parent.parent / "lib"))
import comments  # noqa: E402  phase-472 W3 — the one comment stripper

REPO = Path(__file__).resolve().parents[2]

# Knobs migrated into the ladder, with the file that legitimately reads each.
#
# phase-400 W8 — the LIST is no longer maintained here. Which knobs are in the
# ladder is the census's answer (`KNOB_CLASS`, class `ladder`), and this file
# supplies only the OWNER. That coupling is the point: the previous version
# said so itself — "a knob that is in the ladder but not here is simply
# unchecked, which is why W6 and W8 move together" — and then relied on
# whoever migrated a knob remembering to add a row. Two of them did not, and
# the memory tenant's pair would have been three.
#
# Now a knob that reaches the ladder with no owner here FAILS, so the second
# half of migrating a knob cannot be skipped, only done or deliberately
# excused.
OWNERS: dict[str, str | tuple[str, ...]] = {
    "NROS_EXECUTOR_MAX_CBS": "packages/core/nros-node/build.rs",
    "NROS_EXECUTOR_MAX_SC": "packages/core/nros-node/build.rs",
    "NROS_EXECUTOR_MAX_NODES": "packages/core/nros-node/build.rs",
    "NROS_EXECUTOR_MAX_SHUTDOWN_CBS": "packages/core/nros-node/build.rs",
    "NROS_SLOT_SMALL_SLOT_BYTES": "packages/core/nros-node/build.rs",
    "NROS_SLOT_SMALL_COUNT": "packages/core/nros-node/build.rs",
    "NROS_SLOT_LARGE_SLOT_BYTES": "packages/core/nros-node/build.rs",
    "NROS_SLOT_LARGE_COUNT": "packages/core/nros-node/build.rs",
    "NROS_EXECUTOR_ACTION_CLIENTS": "packages/core/nros-node/build.rs",
    "NROS_EXECUTOR_ARENA_BYTES": "packages/core/nros-node/build.rs",
    # phase-448 W5 / issue 1145. `nros-node` OWNS it: it sizes `EXECUTOR_BACKING`
    # from it and carries the Kconfig rung this knob also has. The ThreadX byte
    # pool has to subtract exactly `8 *` the same number, and does NOT parse the
    # env for it — `threadx_sources` calls `platform_config::executor_rung_opt`,
    # the shared front-end beside `executor_env_key`, which is the file already
    # EXEMPT below as "the resolver names every knob; that is the map, not a
    # second reader". Two readers of one rung cannot disagree; two env-parsing
    # sites can, which is this gate's whole subject.
    "NROS_EXECUTOR_BACKING_BYTES": "packages/core/nros-node/build.rs",
    # Classed `derived` by the census (phase-403 makes it per-type) but still
    # ON the ladder as the fallback for a type with no declared bound, so it
    # keeps a single owner. Listed here deliberately: it is checked, and the
    # membership check below skips it because the census does not call it
    # `ladder`.
    "NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES": "packages/core/nros-node/build.rs",
    "NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES": "packages/core/nros-node/build.rs",
    "NROS_EXECUTOR_PUBLISH_STAGE_BYTES": "packages/core/nros-node/build.rs",
    # The memory tenant (phase-400 W6). ONE knob per fact on every platform
    # since phase-581 W5 (RFC-0140 Appendix A.1, reason F), read once PER
    # PLATFORM, by the build that writes that RTOS's configuration and converts
    # the bytes to its unit there: the FreeRTOS stack by the crate that owns the
    # ladder, the ThreadX one by the riscv64 board's build helper (issue 2400
    # W5b). A tuple names one owner per platform; each still has one reader.
    "NROS_MEMORY_APP_STACK_BYTES": (
        "packages/tooling/nros-board-build/src/freertos_build.rs",
        "packages/tooling/nros-board-build/src/threadx_qemu_riscv64_build.rs",
    ),
    # Issue 2624 -- the ThreadX byte pool (the `heap_bytes` rung on ThreadX):
    # every cargo-road compile of `threadx_hooks.c` sizes it through
    # `threadx_sources::define_byte_pool`.
    "NROS_THREADX_BYTE_POOL_BYTES": "packages/tooling/nros-board-build/src/threadx_sources.rs",
    # The heap, per platform: the Zephyr heap joined the memory tenant once
    # `nros-platform` could reach the ladder — it could not while the reader
    # lived in `nros-board-common`, which depends on `nros-platform` — and the
    # FreeRTOS heap is read by the board crate that sizes `ucHeap`.
    "NROS_MEMORY_HEAP_BYTES": (
        "packages/platform/nros-platform/build.rs",
        "packages/boards/nros-board-freertos/build.rs",
    ),
    # The transport and zenoh-tx tenants resolve inside the ladder itself, so
    # the resolver IS the owner. `nros-zpico-build` re-read the tx trio for its
    # no-platform case until W8 replaced that with `tx_env_only`.
    # The parameter tenant (phase-400 W6).
    "NROS_PARAMS_MAX_PARAMETERS": "packages/core/nros-params/build.rs",
    "NROS_PARAMS_MAX_NAME_BYTES": "packages/core/nros-params/build.rs",
    "NROS_PARAMS_MAX_STRING_VALUE_BYTES": "packages/core/nros-params/build.rs",
    "NROS_PARAMS_MAX_ARRAY_LEN": "packages/core/nros-params/build.rs",
    "NROS_PARAMS_MAX_STRING_ARRAY_LEN": "packages/core/nros-params/build.rs",
    "NROS_PARAMS_MAX_BYTE_ARRAY_BYTES": "packages/core/nros-params/build.rs",
    "NROS_PARAMS_MAX_DESCRIPTION_BYTES": "packages/core/nros-params/build.rs",
    # phase-417 W4.a -- the descriptor's OTHER free text. Its own capacity,
    # default 0, so no image pays for a field it never sets.
    "NROS_PARAMS_MAX_CONSTRAINTS_BYTES": "packages/core/nros-params/build.rs",
    "NROS_PARAMS_EVENTS_DEPTH": "packages/core/nros-params/build.rs",
    # phase-479 W5 (RFC-0102 D5) -- the logging tenant. The deprecated
    # `dynamic-loggers-<N>` features are read in the SAME script, never a
    # second one, so a feature can disagree with the knob only as a build error.
    "NROS_LOG_DYNAMIC_LOGGERS": "packages/core/nros-log/build.rs",
    # issue 1037 -- the rest of the logging tenant, same script, same rule for
    # their deprecated feature families.
    "NROS_LOG_MAX_LEVEL": "packages/core/nros-log/build.rs",
    "NROS_LOG_BUFFER_BYTES": "packages/core/nros-log/build.rs",
    "NROS_LOG_EARLY_RECORDS": "packages/core/nros-log/build.rs",
    "NROS_LOG_ROSOUT_RECORDS": "packages/core/nros-log/build.rs",
    # The RMW static-pool tenant (phase-400 W6). `NROS_RMW_SUBSCRIBER_SLOTS`
    # is NOT here: it lives in the same build script and looks identical, but
    # phase-412 W1 derives it from the entity inventory, so the census classes
    # it `derived` and this gate leaves it alone.
    "NROS_RMW_MAX_BACKENDS": "packages/rmw/cffi/build.rs",
    "NROS_RMW_MAX_NODES": "packages/rmw/cffi/build.rs",
    "NROS_RMW_MESSAGE_INFO_SLOTS": "packages/rmw/cffi/build.rs",
    # issue 1322 — the subscriber pool's slot WIDTH, split off the COUNT. The
    # count stays derived and out of this table; the width can never be (RFC-0100
    # D5), so it is an authored ladder knob with exactly one reader.
    "NROS_RMW_SUBSCRIBER_SLOT_BYTES": "packages/rmw/cffi/build.rs",
    # The smoltcp net tenant (phase-400 W6). The driver reads the ladder from
    # the LEAF crate; it cannot see `nros-board-common` without a cycle.
    "NROS_NET_MAX_SOCKETS": "packages/drivers/net/nros-smoltcp/build.rs",
    "NROS_NET_MAX_UDP_SOCKETS": "packages/drivers/net/nros-smoltcp/build.rs",
    "NROS_NET_BUFFER_BYTES": "packages/drivers/net/nros-smoltcp/build.rs",
    "NROS_NET_CONNECT_TIMEOUT_MS": "packages/drivers/net/nros-smoltcp/build.rs",
    "NROS_NET_SOCKET_TIMEOUT_MS": "packages/drivers/net/nros-smoltcp/build.rs",
    # The component-runtime tenant (phase-400 W6). phase-391 emits the consts
    # from these; the ladder decides their values.
    "NROS_RUNTIME_MAX_COMPONENTS": "packages/api/nros/build.rs",
    "NROS_RUNTIME_COMPONENT_SLOT_BYTES": "packages/api/nros/build.rs",
    "NROS_RUNTIME_MAX_CLASS_INSTANCES": "packages/api/nros/build.rs",
    "NROS_RUNTIME_MAX_CELL_ENTITIES": "packages/api/nros/build.rs",
    # The zenoh WIRE tenant (phase-400 W6). The two transport-band PRIORITIES
    # are deliberately absent: `ZPICO_READ_TASK_PRIORITY` mirrors a C `#define`
    # and `FreertosScheduling` already carries a per-board `zenoh_read_priority`
    # in raw FreeRTOS units, so a rung would be a THIRD path to one number.
    # Keyed by CANONICAL spelling (phase-484 W5a): a row stands for every
    # spelling the knob registry gives it, and `readers` searches all of them.
    "NROS_ZENOH_BATCH_UNICAST_BYTES": "packages/rmw/zenoh/nros-zpico-build/src/runner.rs",
    "NROS_ZENOH_BATCH_MULTICAST_BYTES": "packages/rmw/zenoh/nros-zpico-build/src/runner.rs",
    "NROS_ZENOH_FRAG_MAX_BYTES": "packages/rmw/zenoh/nros-zpico-build/src/runner.rs",
    "NROS_ZENOH_GET_REPLY_BUFFER_BYTES": "packages/rmw/zenoh/nros-zpico-build/src/runner.rs",
    "NROS_ZENOH_GET_POLL_INTERVAL_MS": "packages/rmw/zenoh/nros-zpico-build/src/runner.rs",
    "NROS_ZENOH_RX_TASK_BUDGET_FRAMES": "packages/rmw/zenoh/nros-zpico-build/src/runner.rs",
    "NROS_ZENOH_RX_TASK_BUDGET_REST_US": "packages/rmw/zenoh/nros-zpico-build/src/runner.rs",
    # The zenoh limits + xrce tenants, and the LET buffer (phase-400 W6).
    # `NROS_SERVICE_TIMEOUT_MS` is embedded twice (a Rust const and a C
    # define), and both build scripts call the one resolver below (issue 2007).
    "NROS_SERVICE_TIMEOUT_MS": "packages/tooling/nros-platform-config/src/platform_config.rs",
    # issue 2207 — the client connect budget, both knobs read by the zenoh
    # package's build script (RFC-0140 D2, phase-581 W15: core reads no
    # package-owned name), the rule in `build_connect_budget.rs`.
    "NROS_ZENOH_CONNECT_TIMEOUT_MS": "packages/rmw/zenoh/nros-rmw-zenoh/build.rs",
    "NROS_ZENOH_CONNECT_FOREVER": "packages/rmw/zenoh/nros-rmw-zenoh/build.rs",
    "NROS_ZENOH_KEYEXPR_STRING_BYTES": "packages/rmw/zenoh/nros-rmw-zenoh/build.rs",
    "NROS_ZENOH_SUBSCRIBER_RING_DEPTH": "packages/rmw/zenoh/nros-rmw-zenoh/build.rs",
    "NROS_XRCE_CUSTOM_TRANSPORT_MTU": "packages/rmw/xrce/nros-rmw-xrce-cffi/build.rs",
    "NROS_XRCE_STREAM_HISTORY": "packages/rmw/xrce/nros-rmw-xrce-cffi/build.rs",
    "NROS_ZENOH_TX_BATCH": "packages/tooling/nros-platform-config/src/platform_config.rs",
    "NROS_ZENOH_TX_SPLIT_LOCK": "packages/tooling/nros-platform-config/src/platform_config.rs",
    "NROS_ZENOH_TX_BATCH_FLUSH_MS": "packages/tooling/nros-platform-config/src/platform_config.rs",
    # phase-581 W9 — the executor backing's linker section: env front-end,
    # then the `[knobs.executor]` rungs, read once by nros-node.
    "NROS_EXECUTOR_BACKING_SECTION": "packages/core/nros-node/build.rs",
}


def owner_files(owner: str | tuple[str, ...]) -> tuple[str, ...]:
    """An OWNERS value as a tuple: one file, or one per platform (phase-581 W5)."""
    return (owner,) if isinstance(owner, str) else owner


def census_class(classes: tuple[str, ...]) -> set[str]:
    """The env names the census puts in any of `classes`."""
    import importlib.util

    census = REPO / "scripts" / "check" / "config-knob-census.py"
    spec = importlib.util.spec_from_file_location("config_knob_census", census)
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(mod)
    return {n for n, (cls, _) in mod.KNOB_CLASS.items() if cls in classes}


def ladder_knobs_from_census() -> set[str]:
    """The env names the LADDER maps, read from the ladder's own source.

    Imported rather than restated: two hand-kept lists of "what is in the
    ladder" is the same duplicate-fact shape the ladder itself exists to
    remove.

    This used to read the census's `KNOB_CLASS` rows with class `ladder`. Those
    rows are gone — they restated `platform_config.rs`, and being hand-kept made
    that table a per-PR conflict site (three of eleven dirty PRs on 2026-09-04
    conflicted there and nowhere else, because a phase-400 W6 migration flipped
    entries `sizing` -> `ladder` by hand). The census now DERIVES the mapping
    and refuses a row that restates it, so this reads the same derivation.

    `LADDER_MAPPED_NOT_MIGRATED` is subtracted for the same reason the census
    subtracts it: a knob the ladder maps but that still has two readers is not
    migrated, and this gate's whole subject is how many readers a knob has.
    """
    import importlib.util

    census = REPO / "scripts" / "check" / "config-knob-census.py"
    spec = importlib.util.spec_from_file_location("config_knob_census", census)
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(mod)
    return mod.ladder_env_keys() - mod.LADDER_MAPPED_NOT_MIGRATED


def registry_spellings() -> dict[str, list[str]]:
    """canonical env name -> every spelling, from the knob registry.

    phase-484 W5a. A knob read under a deprecated spelling is still the same
    knob: `ZPICO_FRAG_MAX_SIZE` and `NROS_ZENOH_FRAG_MAX_BYTES` are one row, so a
    second reader using the OLD literal is still a second reader.
    """
    import sys

    sys.path.insert(0, str(REPO / "scripts" / "lib"))
    import knob_registry  # the one reader of the registry

    rows = knob_registry.knob_rows()
    return {"NROS_" + r["id"]: ["NROS_" + r["id"], *r.get("legacy", [])] for r in rows}


def canonical(name: str, spellings: dict[str, list[str]]) -> str:
    for canon, names in spellings.items():
        if name in names:
            return canon
    return name


# =============================================================================
# phase-454 W9 -- THE RETIREMENT LEDGER
# =============================================================================


class Retired:
    """A mechanism a retirement wave removed, and what answers the fact now.

    `forbid` is a list of `(glob, regex)`. A match anywhere the glob reaches is
    a hard failure unless the file is named in `cite` -- the wave's own record
    of what it did has to be allowed to quote the thing it removed, or writing
    the explanation trips the check (the same concession `strip_comments` makes
    one rule up).

    `block` narrows the search to ONE named Rust item's body, for a pattern
    whose bare spelling is common: `entities` is a legitimate field on three
    other structs in the same file, and a rule that cannot tell them apart is a
    rule nobody can leave switched on.
    """

    def __init__(self, what, resolves_now, wave, forbid, cite=(), block=None):
        self.what = what
        self.resolves_now = resolves_now
        self.wave = wave
        self.forbid = forbid
        self.cite = set(cite)
        self.block = block


RETIRED = {
    # Measured at W9: zero readers and zero declaring leaves. The field was
    # PARSED AND DROPPED -- `leaf_system::read` lost its manifest fallback in
    # phase-445 W5 -- which is worse than an absent surface, because it accepts
    # what a user writes and sizes nothing from it.
    "[package.metadata.nros.component] entities": Retired(
        what="the cargo-manifest spelling of a component's declared entities",
        resolves_now=(
            "`system.toml`'s `[[component]] entities` (RFC-0098 D8), read by "
            "`nros_orchestration_ir::leaf_system::read`"
        ),
        wave="phase-454 W9",
        # Scoped to the struct that HELD it. `SystemComponentEntry::entities`
        # in the same file is the surviving surface and must stay.
        block=(
            "packages/cli/nros-cli-core/src/orchestration/cargo_metadata_schema.rs",
            "pub struct ComponentMetadata {",
        ),
        forbid=[(None, r"^\s*pub entities\s*:")],
    ),
    # The metadata JSON key the grammar used to travel on. Its writer had been
    # the empty string on every path since phase-412, so it emitted nothing; a
    # splice point for a key that can never be written is a producer a
    # retirement would otherwise still have to account for.
    'the `"entities"` key of `nros-metadata.json`': Retired(
        what="the cmake producer of a component's declared entities",
        resolves_now=(
            "the contract sidecar the bringup resolves, through "
            "`EntityInventory::from_model`; `nano_ros_node_register(... ENTITIES "
            "...)` is a FATAL_ERROR (phase-412)"
        ),
        wave="phase-454 W9",
        # `:(glob)` MAGIC, and it is load-bearing. Git's default pathspec is
        # wildmatch WITHOUT `WM_PATHNAME`, so a bare `cmake/**/*.cmake` means
        # "at least one directory level" and reaches 53 of the 142 files --
        # every module directly under `cmake/`, including the one that produced
        # this key, is invisible to it. W9's own negative control caught that:
        # the planted violation went undetected. Same shape as the four gates
        # the 2026-07-28 audit found with a reach narrower than their rule,
        # which is why `check_ledger` now also fails a glob that matches
        # nothing at all.
        forbid=[
            (":(glob)cmake/**/*.cmake", r"_entities_field"),
            (":(glob)cmake/**/*.cmake", r'\\"entities\\"\s*:'),
        ],
        # NO `cite`, deliberately. The first draft exempted
        # `cmake/NanoRosNodeRegister.cmake` on the reasoning that its
        # FATAL_ERROR necessarily names the keyword -- which put a blind spot
        # in the one file the producer actually lived in, so re-adding the
        # real thing there would have passed. It is not needed: the refusal
        # names `ENTITIES`, not `_entities_field`, and the prose explaining
        # the removal is a `#` comment that `strip_comments_hash` drops.
        # Verified by running the gate with the exemption removed.
    ),
    # Issue 1555 -- the READER of that key, which outlived its producer by two
    # waves. Measured over 248 real `nros-metadata.json` build artifacts: 0
    # carried the key. What kept it alive was the declared-QoS compile fixture,
    # a metadata document with the key in it; that fixture now renders from a
    # contract resolved into a model, which is the road a real image takes.
    # The field SURVIVES as `Option<IgnoredAny>` so a document still carrying
    # the key is refused instead of silently dropped -- so the rule forbids a
    # field that could hold the strings, not the name.
    # Issue 1649 (RFC-0100 D12) + issue 1655 -- NINE entity-count carriers.
    # Every road `_nros_entity_budget_env` reached names a sizing descriptor
    # now (a multi-entry configure its shared runtime's); the descriptor states
    # each as an `[image]` field from the same `derive`; each consumer reads it
    # first; and the W14 knob diff with all nine dropped moved ZERO generated
    # files on `examples/workspaces/cpp` native (7 entries) and
    # `freertos_posix` (1 entry, Cyclone). A second reader spelling one of
    # these names is the 0460/0491 shape coming back.
    "the nine entity-count `NROS_DECLARED_*` carriers": Retired(
        what="the declared road for MAX_CBS, MAX_SC, ACTION_CLIENTS, MAX_NODES, "
        "both MONITORS tables, MAX_PUBLISHERS, MAX_SUBSCRIBERS, RMW_SUBSCRIBER_SLOTS",
        resolves_now=(
            "the sizing descriptor's `[image]` fields (`callback_slots`, "
            "`sched_context_count`, `action_client_slots`, `node_count`, "
            "`monitor_rows`, `age_monitor_rows`, `publisher_count`, "
            "`subscriber_count`), read first by nros-node / nros-rmw-zenoh / "
            "nros-zpico-build / nros-rmw-cffi"
        ),
        wave="issue 1649",
        forbid=[
            (":(glob)cmake/**/*.cmake", r"NROS_DECLARED_(EXECUTOR_MAX_CBS|EXECUTOR_MAX_SC|EXECUTOR_ACTION_CLIENTS|EXECUTOR_MAX_NODES|EXECUTOR_MAX_MONITORS|EXECUTOR_MAX_AGE_MONITORS|MAX_PUBLISHERS|MAX_SUBSCRIBERS|RMW_SUBSCRIBER_SLOTS)[;=]"),
            (":(glob)zephyr/**/*.cmake", r"NROS_DECLARED_(EXECUTOR_MAX_CBS|EXECUTOR_MAX_SC|EXECUTOR_ACTION_CLIENTS|EXECUTOR_MAX_NODES|EXECUTOR_MAX_MONITORS|EXECUTOR_MAX_AGE_MONITORS|MAX_PUBLISHERS|MAX_SUBSCRIBERS|RMW_SUBSCRIBER_SLOTS)[;=]"),
            (":(glob)packages/**/*.rs", r'"NROS_DECLARED_(EXECUTOR_MAX_CBS|EXECUTOR_MAX_SC|EXECUTOR_ACTION_CLIENTS|EXECUTOR_MAX_NODES|EXECUTOR_MAX_MONITORS|EXECUTOR_MAX_AGE_MONITORS|MAX_PUBLISHERS|MAX_SUBSCRIBERS|RMW_SUBSCRIBER_SLOTS)"'),
        ],
    ),
    # Issue 1655 -- the last two entity-shaped carriers with a field or a
    # shared rule on the descriptor. `[image] cell_entities` (read first by
    # `nros/build.rs`) and `nros_sizing_descriptor::max_subscription_depth`
    # (the guarded MAX, ONE spelling, read first by `nros-node`). Knob diff
    # with each dropped: ZERO on `examples/workspaces/cpp` native (7 entries),
    # freertos_posix (Cyclone) and freertos (mps2-an385, zenoh); with the
    # readers reverted the same drop moves MAX_CELL_ENTITIES and the arena
    # (depth 1 -> 10, ARENA_SIZE 8192 -> 14444), so the diff can see them.
    "the cell-capacity and max-QoS-depth `NROS_DECLARED_*` carriers": Retired(
        what="NROS_DECLARED_RUNTIME_MAX_CELL_ENTITIES and NROS_DECLARED_MAX_QOS_DEPTH",
        resolves_now=(
            "the sizing descriptor: `[image] cell_entities` (nros/build.rs) and "
            "`max_subscription_depth` over the `[[endpoint]]` depths (nros-node)"
        ),
        wave="issue 1655",
        forbid=[
            (":(glob)cmake/**/*.cmake", r"NROS_DECLARED_(RUNTIME_MAX_CELL_ENTITIES|MAX_QOS_DEPTH)[;=]"),
            (":(glob)zephyr/**/*.cmake", r"NROS_DECLARED_(RUNTIME_MAX_CELL_ENTITIES|MAX_QOS_DEPTH)[;=]"),
            (":(glob)packages/**/*.rs", r'"NROS_DECLARED_(RUNTIME_MAX_CELL_ENTITIES|MAX_QOS_DEPTH)"'),
        ],
    ),
    # Issue 1649 -- the payload trio, the transient-local retention slot and
    # two parameter-store counts. Each consumer reads the descriptor first
    # (`subscriber_payload_classes`, `transient_local_retain_bytes`,
    # `[params]`); the W14 diff with them dropped was ZERO on a configure that
    # DELIVERS each -- `examples/workspaces/cpp` native (five entries) and
    # freertos (mps2-an385, zenoh), with temporary `params:`, a latched
    # `/chatter` and a 4 B class ceiling so the large class is non-empty --
    # while with NO descriptor named the same drops move every one of them.
    # The Zephyr resolver carries the payload facts as the knobs themselves and
    # the two parameter counts not at all.
    "the payload-trio, retention-slot and parameter-count `NROS_DECLARED_*` carriers": Retired(
        what="NROS_DECLARED_SUBSCRIBER_BUFFER_SIZE, _LARGE_SUBSCRIBERS, "
        "_SUBSCRIBER_LARGE_SIZE, _TL_RETAIN_BYTES, _MAX_PARAMETERS, _MAX_PARAM_NAME_LEN",
        resolves_now=(
            "the sizing descriptor: `subscriber_payload_classes` and "
            "`transient_local_retain_bytes` (nros-rmw-zenoh), `[params]` "
            "max_parameters / max_param_name_len (nros-params)"
        ),
        wave="issue 1649",
        forbid=[
            (":(glob)cmake/**/*.cmake", r"NROS_DECLARED_(SUBSCRIBER_BUFFER_SIZE|LARGE_SUBSCRIBERS|SUBSCRIBER_LARGE_SIZE|TL_RETAIN_BYTES|MAX_PARAMETERS|MAX_PARAM_NAME_LEN)[;=]"),
            (":(glob)zephyr/**/*.cmake", r"NROS_DECLARED_(SUBSCRIBER_BUFFER_SIZE|LARGE_SUBSCRIBERS|SUBSCRIBER_LARGE_SIZE|TL_RETAIN_BYTES|MAX_PARAMETERS|MAX_PARAM_NAME_LEN)[;=]"),
            (":(glob)packages/**/*.rs", r'"NROS_DECLARED_(SUBSCRIBER_BUFFER_SIZE|LARGE_SUBSCRIBERS|SUBSCRIBER_LARGE_SIZE|TL_RETAIN_BYTES|MAX_PARAMETERS|MAX_PARAM_NAME_LEN)"'),
        ],
    ),
    # Issue 1649 -- the four parameter rows and the two inbox families, the
    # rows the Zephyr WEST resolver forwarded. Measured on the road that was
    # missing: a temporary `[image.zephyr_svc]` of `examples/workspaces/cpp`
    # (native_sim, zenoh) whose code declares a service server and two
    # parameters (`offset`, integer; `weights`, integer_array) and whose
    # contract says so -- census `3 confirmed, 0 error(s)` -- built three times
    # in one west build dir: carriers on; the seven forwards dropped with the
    # descriptor named (0 of 41 build-script outputs differ); and dropped with
    # NO descriptor (the declared shape -> `None`, SERVICE_INBOX_BYTES 24 ->
    # 1024). The cmake road was measured zero-diff in the previous wave.
    # Each consumer (nros-params, nros-node, nros-rmw-zenoh) reads the
    # descriptor's `[params]` / per-family request bound, and only that.
    "the parameter-need, service-shape and service-inbox `NROS_DECLARED_*` carriers": Retired(
        what="NROS_DECLARED_PARAM_NEEDS_MAX_STRING_VALUE_LEN, _ARRAY_LEN, _BYTE_ARRAY_LEN, "
        "NROS_DECLARED_PARAM_SERVICE_SHAPE, NROS_DECLARED_SERVICE_INBOX_BYTES, "
        "NROS_DECLARED_ACTION_INBOX_BYTES",
        resolves_now=(
            "the sizing descriptor: `[params]` needs and service shape "
            "(nros-params, nros-node, nros-rmw-zenoh), "
            "`declared_service_request_bytes` (nros-rmw-zenoh)"
        ),
        wave="issue 1649",
        forbid=[
            (":(glob)cmake/**/*.cmake", r"NROS_DECLARED_(PARAM_NEEDS_MAX_STRING_VALUE_LEN|PARAM_NEEDS_MAX_ARRAY_LEN|PARAM_NEEDS_MAX_BYTE_ARRAY_LEN|PARAM_SERVICE_SHAPE|SERVICE_INBOX_BYTES|ACTION_INBOX_BYTES)[;=]"),
            (":(glob)zephyr/**/*.cmake", r"_nros_resolve_knob\(NROS_DECLARED_(PARAM_NEEDS_MAX_STRING_VALUE_LEN|PARAM_NEEDS_MAX_ARRAY_LEN|PARAM_NEEDS_MAX_BYTE_ARRAY_LEN|PARAM_SERVICE_SHAPE|SERVICE_INBOX_BYTES|ACTION_INBOX_BYTES)\b"),
            (":(glob)packages/**/*.rs", r'"NROS_DECLARED_(PARAM_NEEDS_MAX_STRING_VALUE_LEN|PARAM_NEEDS_MAX_ARRAY_LEN|PARAM_NEEDS_MAX_BYTE_ARRAY_LEN|PARAM_SERVICE_SHAPE|SERVICE_INBOX_BYTES|ACTION_INBOX_BYTES)"'),
        ],
    ),
    # Issue 1649 -- the application's own queryable inputs. `[image]
    # service_server_queryables` and the `[[endpoint]]` durability rows state
    # both, and both consumers (`nros-zpico-build`, `nros-rmw-zenoh`) read them
    # FIRST. Dropping the carriers with the descriptor named was zero-diff on
    # every road that carried them: cmake native (five entries) and freertos
    # (mps2-an385, zenoh); the Zephyr west road (TL); the CARGO LEAF
    # (`examples/linux/rust/service-server`, 0 of 16 build-script outputs);
    # the cargo WORKSPACE image (`examples/workspaces/rust`
    # linux_action_server with a contracted action server: SERVICE_SERVERS=3
    # and TL_PUBLISHERS=1 dropped, 0 of 16 outputs differ); and the standalone
    # cmake leaf (the six NuttX C leaves, every loadable image identical).
    # Each negative control -- the same drop with NO descriptor -- moved 3 of
    # 16 outputs (or the server images), so every measurement could have
    # failed.
    "the application service-server and transient-local `NROS_DECLARED_*` carriers": Retired(
        what="NROS_DECLARED_SERVICE_SERVERS, NROS_DECLARED_TL_PUBLISHERS (and "
        "the `refused:<n>` token parser `parse_declared_tl`, issue 1572)",
        resolves_now=(
            "the sizing descriptor: `[image] service_server_queryables` and the "
            "`[[endpoint]]` durability rows (nros-zpico-build, nros-rmw-zenoh)"
        ),
        wave="issue 1649",
        forbid=[
            (":(glob)cmake/**/*.cmake", r"NROS_DECLARED_(SERVICE_SERVERS|TL_PUBLISHERS)[;=]"),
            (":(glob)zephyr/**/*.cmake", r"_nros_resolve_(derivable_)?knob\(NROS_DECLARED_(SERVICE_SERVERS|TL_PUBLISHERS)\b"),
            (":(glob)packages/**/*.rs", r'"NROS_DECLARED_(SERVICE_SERVERS|TL_PUBLISHERS)'),
        ],
        # The leaf-road acceptance test names both to assert they are ABSENT.
        cite=("packages/cli/nros-cli-core/tests/sizing_descriptor_leaf_road.rs",),
    ),
    # phase-486 W9 -- the two carriers RFC-0100's 2026-10-03 ruling KEPT for a
    # contract-less image, which wrote no descriptor. The 2026-10-10 ruling
    # ("a stated fact earns a file, whatever it came from") gives that image
    # one: the model's node count and the closure's wire bound are MODEL facts,
    # so `Wiring::Unwired` states both, and every road that sent either carrier
    # names that file.
    "the node-count and take-buffer `NROS_DECLARED_*` carriers": Retired(
        what="NROS_DECLARED_NODES, NROS_DECLARED_SUBSCRIPTION_BUFFER_SIZE",
        resolves_now=(
            "the sizing descriptor: `[image] model_nodes` (nros-zpico-build, "
            "nros-rmw-xrce-cffi) and `[types] max_wire_bound_bytes` (nros-node)"
        ),
        wave="phase-486 W9",
        forbid=[
            (":(glob)cmake/**/*.cmake", r"NROS_DECLARED_(NODES|SUBSCRIPTION_BUFFER_SIZE)[;=]"),
            (":(glob)zephyr/**/*.cmake", r"_nros_resolve_(derivable_)?knob\(NROS_DECLARED_(NODES|SUBSCRIPTION_BUFFER_SIZE)\b"),
            (":(glob)packages/**/*.rs", r'"NROS_DECLARED_(NODES|SUBSCRIPTION_BUFFER_SIZE)'),
        ],
        # The leaf-road acceptance test and the leaf env test name the node
        # carrier to assert it is ABSENT.
        cite=(
            "packages/cli/nros-cli-core/tests/sizing_descriptor_leaf_road.rs",
            "packages/cli/nros-cli-core/src/leaf_entity_env.rs",
        ),
    ),
    # phase-486 -- the last queryable raw input. Its KEPT reason (RFC-0100's
    # 2026-10-03 ruling: a contract-less image writes no descriptor) went with
    # W9, which gave every resolved model's image a file; the families are a
    # MODEL fact, stated beside the node count. With it went the
    # `nros ws entity-facts` verb and the cmake fold that carried nothing else.
    "the service-family `NROS_DECLARED_*` carrier": Retired(
        what="NROS_DECLARED_INFRA_QUERYABLES (and `nros ws entity-facts`, "
        "`nros_record_entity_facts`, `nros_fold_entity_facts`)",
        resolves_now=(
            "the sizing descriptor's `[image] infra_families` "
            "(nros-zpico-build, nros-rmw-xrce-cffi)"
        ),
        wave="phase-486",
        forbid=[
            (":(glob)cmake/**/*.cmake", r"NROS_DECLARED_INFRA_QUERYABLES[;=]"),
            (":(glob)zephyr/**/*.cmake", r"_nros_resolve_(derivable_)?knob\(NROS_DECLARED_INFRA_QUERYABLES\b"),
            (":(glob)packages/**/*.rs", r'"NROS_DECLARED_INFRA_QUERYABLES'),
        ],
        cite=(),
    ),
    "the `nros-metadata.json` `entities` reader": Retired(
        what="the Rust reader of a component's declared entities in nros-metadata.json",
        resolves_now=(
            "the contract sidecar the bringup resolves, folded in on `--model` "
            "through `EntityInventory::from_model`; a standalone leaf's "
            "`system.toml` `[[component]] entities`"
        ),
        wave="issue 1555",
        block=(
            "packages/cli/nros-cli-core/src/cmd/entity_inventory.rs",
            "struct ComponentMeta {",
        ),
        forbid=[(None, r"^\s*(pub\s+)?entities\s*:\s*(Option<\s*)?Vec\s*<")],
    ),
}


class Kept:
    """A carrier in a retirement's scope that could NOT retire.

    `blocked_by` is a tracked issue id and is checked to exist and be OPEN. A
    reason with no issue behind it decays into a reason nobody re-examines,
    which is the `check-rmw-api-parity` `gap` rule applied to this ledger.
    """

    def __init__(self, blocked_by, why):
        self.blocked_by = blocked_by
        self.why = why


class ByDesign:
    """A carrier that will NEVER retire into the descriptor, by a DECISION.

    `Kept` points at an open issue because its gap is meant to close. Some
    carriers are not a gap: an RFC decided the fact belongs to a different
    owner, so no issue can honestly track "closing" it, and pointing such a row
    at an issue that happens to be open is a reason that silently decays the day
    that issue closes for its own reasons -- which is exactly what happened to
    the three board capacities when issue 1408 (the schema section) closed.

    So a design row cites the DECISION: an RFC number plus the decision label,
    and both are checked to exist in `docs/design/`. A row here is re-examined
    when that RFC is amended, which is the only event that can change it.
    """

    def __init__(self, rfc, decision, why):
        self.rfc = rfc
        self.decision = decision
        self.why = why


def by_design_failure(knob, entry, rfc_text_for):
    """`None` when `entry`'s decision exists; a failure line otherwise.

    `rfc_text_for(number)` returns the RFC's text or `None`, injected so the
    selftest can drive this on synthetic input.
    """
    text = rfc_text_for(entry.rfc)
    if text is None:
        return (
            f"  {knob} is KEPT BY DESIGN against RFC-{entry.rfc:04d}, and no such\n"
            "      RFC exists in docs/design/. A design reason must cite a decision\n"
            "      someone can read and amend."
        )
    if entry.decision not in text:
        return (
            f"  {knob} is KEPT BY DESIGN against RFC-{entry.rfc:04d} {entry.decision},\n"
            "      and that RFC does not contain the decision label. Either the\n"
            "      decision was renumbered or it was removed -- if removed, this\n"
            "      carrier's retirement question is open again."
        )
    return None


def rfc_text(number):
    hits = list((REPO / "docs" / "design").glob(f"{number:04d}-*.md"))
    return hits[0].read_text(encoding="utf-8", errors="ignore") if hits else None


# How the rows got here, condensed (each step is in its issue):
#
#   * issue 1393 (closed) filled the FIELD gap -- `wire_bound_bytes` and
#     `storage_bytes` on every producer road; issue 1595 gave the three
#     SUBSCRIBER classes a descriptor-first reader in `nros-rmw-zenoh`;
#   * issue 1407 (closed) composed `--metadata` into the model producer
#     (phase-457 W0) and made the Zephyr WEST entry name its descriptor;
#     phase-457 W0.b gave the STANDALONE LEAF a producer (`--from-leaf`);
#   * issue 1408 (closed) gave the parameter store its `[params]` section,
#     read FIRST by `nros-params` / `nros-node`;
#   * the last road -- a multi-entry cmake configure -- is RFC-0100 D12 below.
#
# CORRECTED 2026-10-01 (kept because it is the kind of reason that recurs): "a
# standalone ZEPHYR leaf reaches neither producer" is true and keeps nothing --
# such a leaf gets no CARRIER either, and the retirement test asks only about
# roads a carrier reaches. Nor is "a standalone cargo leaf with no model" a
# parameter road: with no model there is no `ParamDeclarations` to carry.
#
# ---------------------------------------------------------------------------
# RFC-0100 D12 (issue 1649, 2026-10-03) -- the ROAD these rows named is closed.
#
# A multi-entry cmake configure names its shared RUNTIME's descriptor to cargo
# now (`_nros_sizing_descriptor_runtime`, composed over the same model list and
# the same `shared_runtime_over` fold the carriers come from). So the reason
# "a multi-entry configure names no descriptor" is no longer true of ANY row,
# and the per-fact retirement test was re-run -- the W14 method, on
# `examples/workspaces/cpp`'s native configure (seven entries, one runtime):
# the configure's own Corrosion cargo command, built with the runtime
# descriptor named, then once per carrier with that ONE carrier dropped, every
# build script's generated output diffed against the run that kept it.
#
#   zero-diff  -- SUBSCRIBER_BUFFER_SIZE, LARGE_SUBSCRIBERS, SERVICE_INBOX_BYTES,
#                 ACTION_INBOX_BYTES, TL_PUBLISHERS, RMW_SUBSCRIBER_SLOTS: the
#                 descriptor states the fact and its consumer reads it. They
#                 wait on the retirement itself (deleting the producer and the
#                 fallback rung), which is the last step of issue 1649.
#                 Issue 1655's `[image]` fields + readers (2026-10-03) moved
#                 eight more here, each re-measured zero-diff on the same image:
#                 EXECUTOR_MAX_CBS / _MAX_SC / _ACTION_CLIENTS / _MAX_NODES /
#                 _MAX_MONITORS / _MAX_AGE_MONITORS, MAX_PUBLISHERS,
#                 MAX_SUBSCRIBERS.
#   RETIRED    -- those eight plus RMW_SUBSCRIBER_SLOTS (see RETIRED above),
#                 after the same diff on `freertos_posix` too and a rebuild with
#                 the producers deleted (0 generated files differ). The rest of
#                 the zero-diff set stays, each row saying why.
#   differs    -- the carriers still on issue 1655: INFRA, MAX_CELL_ENTITIES,
#                 MAX_QOS_DEPTH, SERVICE_SERVERS.
#   unmeasured -- carriers this image does not deliver at all (the parameter
#                 rows, TL_RETAIN_BYTES, SERVICE_SERVERS, SUBSCRIBER_LARGE_SIZE,
#                 and NODES, which is zero-diff only because this image has no
#                 parameter services to count it into).
_D12_ZERO_DIFF = (
    "RFC-0100 D12 names the shared runtime's descriptor on the multi-entry "
    "road (the last road this row named), and the W14 knob diff on "
    "`examples/workspaces/cpp` native is ZERO with this carrier dropped; what "
    "is left is the retirement itself -- the producer and the fallback rung"
)
_D12_UNMEASURED = (
    "RFC-0100 D12 names the shared runtime's descriptor on the multi-entry "
    "road; the retirement test is NOT yet run for this fact -- no in-tree "
    "multi-entry configure delivers it"
)

# The three BOARD capacities. Not waiting on any issue: they are RFC-0100 D1
# *target* facts owned by `[knobs.params]`, so they have no descriptor
# spelling BY DESIGN and never will -- an MCU and a PC want different string
# lengths for the same node, so a contract cannot name the number. What the
# descriptor carries is the NEED (`needs_max_*`), which is the half the contract
# owns; these carry the RESOLVED number for the cmake road. They pointed at
# issue 1408 while it was open, which was a reason that would have decayed the
# day it closed -- hence `ByDesign`.
# RFC-0100 ruling of 2026-10-03 (issue 1655): what earned a descriptor FILE was
# a stated entity fact. Its 2026-10-10 successor ("a stated fact earns a file,
# whatever it came from") retired the two carriers this ruling kept for a
# contract-less image (phase-486 W9); the feature token below is the one left.
_BOARD_CAPACITY = (
    "a BOARD capacity (RFC-0100 D1 target fact), deliberately absent from the "
    "descriptor -- the contract states the NEED, never the size"
)

KEPT = {
    # ---- the queryable raw inputs ----------------------------------------
    # `NROS_DECLARED_NODES`, `NROS_DECLARED_SUBSCRIPTION_BUFFER_SIZE` (phase-486
    # W9) and `NROS_DECLARED_INFRA_QUERYABLES` (phase-486) are RETIRED above.
    # ---- the parameter store (was 1408, then 1407; the road is D12's) ----
    "NROS_DECLARED_MAX_STRING_VALUE_LEN": ByDesign(100, "D1", _BOARD_CAPACITY),
    "NROS_DECLARED_MAX_ARRAY_LEN": ByDesign(100, "D1", _BOARD_CAPACITY),
    "NROS_DECLARED_MAX_STRING_ARRAY_LEN": ByDesign(100, "D1", _BOARD_CAPACITY),
    "NROS_DECLARED_MAX_BYTE_ARRAY_LEN": ByDesign(100, "D1", _BOARD_CAPACITY),
    # ---- QoS depth ---------------------------------------------------------
    # `NROS_DECLARED_MAX_QOS_DEPTH` is RETIRED above (issue 1655). Its sibling
    # `NROS_ENTITY_DECLARED_DEPTHS` is deliberately UNIONED with the descriptor
    # rather than ranked (phase-454 W10/W13).
}


def declared_carriers() -> set[str]:
    """The `NROS_DECLARED_*` names cmake actually produces.

    Imported from the gate that owns that harvest rather than re-grepped, for
    the reason `ladder_knobs_from_census` gives one rule up: two hand-kept
    lists of one fact is the drift this file exists to refuse.
    """
    import importlib.util

    src = REPO / "scripts" / "check-declared-fact-carriers.py"
    spec = importlib.util.spec_from_file_location("declared_fact_carriers", src)
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(mod)
    return mod.produced()


def rust_block(text: str, header: str) -> str | None:
    """The brace-balanced body following `header`, or None if it is absent."""
    i = text.find(header)
    if i < 0:
        return None
    i += len(header)
    depth, out = 1, []
    for ch in text[i:]:
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                break
        out.append(ch)
    return "".join(out)


def retired_hits(entry: Retired, read):
    """Every forbidden match for one retired mechanism.

    `read` is `(relpath) -> text | None`, injected so the self-test drives this
    on synthetic input rather than on the tree -- the control must not depend
    on the thing it controls.
    """
    hits = []
    if entry.block is not None:
        rel, header = entry.block
        text = read(rel)
        if text is not None:
            body = rust_block(strip_comments(text), header)
            if body is not None:
                for _glob, rx in entry.forbid:
                    if re.search(rx, body, re.M):
                        hits.append((rel, rx))
        return hits
    for glob, rx in entry.forbid:
        for rel in tracked(glob):
            if rel in entry.cite:
                continue
            text = read(rel)
            if text is None:
                continue
            if re.search(rx, strip_comments_hash(text), re.M):
                hits.append((rel, rx))
    return hits


@functools.lru_cache(maxsize=None)
def strip_comments_hash(src: str) -> str:
    """`#` comments, for the CMake half. Same concession, other language.

    Memoised on the TEXT (phase-489 W5): eleven retired entries glob
    overlapping file sets, so one file was stripped up to eleven times. The
    key is the whole input string, so a hit can only ever return the strip of
    identical text -- there is nothing for it to go stale against.
    """
    # phase-472 W3 — the shared stripper (scripts/lib/comments.py).
    return comments.strip_comments(src, "cmake")


def tracked(glob: str):
    listing = subprocess.run(
        ["git", "ls-files", "-z", "--", glob],
        cwd=REPO,
        capture_output=True,
        check=True,
    )
    return [r for r in listing.stdout.decode("utf-8", "ignore").split("\0") if r]


def check_ledger() -> list[str]:
    """The retirement ledger: nothing retired resolves, nothing kept is unaccounted."""
    failures = []

    def read(rel):
        try:
            return (REPO / rel).read_text(encoding="utf-8", errors="ignore")
        except OSError:
            return None

    for name, entry in sorted(RETIRED.items()):
        # A forbid rule whose glob reaches no file is a rule that can never
        # fire, and it reports OK forever. W9 shipped one by accident (see the
        # `:(glob)` note in RETIRED) and only the negative control found it.
        for glob, rx in entry.forbid:
            if glob is not None and not tracked(glob):
                failures.append(
                    f"  {name}: the forbid rule `{rx}` is scoped to `{glob}`,\n"
                    "      which matches NO tracked file. A rule with no reach\n"
                    "      cannot fail, so it reports this mechanism retired on\n"
                    "      evidence it never gathered. Fix the pathspec -- note\n"
                    "      git's default wildmatch has no `WM_PATHNAME`, so\n"
                    "      `a/**/*.x` means \"at least one directory deep\"."
                )
        if entry.block is not None:
            rel, header = entry.block
            text = read(rel)
            if text is None or rust_block(strip_comments(text), header) is None:
                failures.append(
                    f"  {name}: the block this rule reads -- `{header}` in\n"
                    f"      {rel} -- is gone. The rule is scoped to an item that\n"
                    "      no longer exists, so it can never fire. Re-scope it or\n"
                    "      retire the row."
                )
        for rel, rx in retired_hits(entry, read):
            failures.append(
                f"  {name} was RETIRED ({entry.wave}) and {rel} matches `{rx}`.\n"
                f"      What answers this now: {entry.resolves_now}.\n"
                "      A mechanism that still resolves is a mechanism people still\n"
                "      use, and two declaration surfaces nobody joins is how one\n"
                "      of them comes to be silently ignored. Remove the second\n"
                "      reader, or -- if the retirement is being reversed -- take\n"
                "      the row out of RETIRED and say so in the wave that does it."
            )

    produced = declared_carriers()
    for knob in sorted(produced - set(KEPT)):
        failures.append(
            f"  {knob} is a declared-fact carrier with no row in the phase-454 W9\n"
            "      ledger. Every carrier is either RETIRED (and registered above)\n"
            "      or KEPT with the issue that tracks closing the gap. A carrier\n"
            "      with neither is one nobody has asked the retirement question\n"
            "      about: can the sizing descriptor state this fact, on ALL THREE\n"
            "      roads, today? Add a `Kept(<issue>, \"<why>\")` row."
        )
    for knob in sorted(set(KEPT) - produced):
        failures.append(
            f"  {knob} has a KEPT row here and no cmake file produces it. Either\n"
            "      it retired -- then move it to RETIRED with its forbidden\n"
            "      pattern -- or the ledger is stale."
        )

    for knob, kept in sorted(KEPT.items()):
        if isinstance(kept, ByDesign):
            why = by_design_failure(knob, kept, rfc_text)
            if why:
                failures.append(why)
            continue
        issues = list((REPO / "docs" / "issues").glob(f"{kept.blocked_by}-*.md"))
        if not issues:
            failures.append(
                f"  {knob} is KEPT against issue {kept.blocked_by} and no such\n"
                "      issue file exists. A reason with no tracked issue behind it\n"
                "      is a reason nobody re-examines."
            )
            continue
        head = issues[0].read_text(encoding="utf-8", errors="ignore")[:800]
        if not re.search(r"^status:\s*open\s*$", head, re.M):
            failures.append(
                f"  {knob} is KEPT against issue {kept.blocked_by}, which is no\n"
                "      longer `status: open`. If the blocker closed, this carrier\n"
                "      is due for retirement -- re-run the per-fact test rather\n"
                "      than re-pointing the row at another issue."
            )
    return failures


def ledger_self_test() -> None:
    """Negative control for the ledger, on SYNTHETIC input.

    Three mutations, one per rule. The retired-path case is driven through an
    injected reader so it proves the DETECTOR rather than the current tree --
    the tree being clean is what the normal run reports, and a control that
    only asserts that can never fail.
    """
    field = Retired(
        what="x", resolves_now="y", wave="w",
        block=("fake.rs", "pub struct Held {"),
        forbid=[(None, r"^\s*pub entities\s*:")],
    )
    clean = "pub struct Held {\n    pub name: String,\n}\npub struct Other {\n    pub entities: Vec<String>,\n}\n"
    dirty = "pub struct Held {\n    pub entities: Vec<String>,\n}\n"
    assert not retired_hits(field, lambda _r: clean), (
        "ledger selftest: a sibling struct's field registered as a retired one"
    )
    assert retired_hits(field, lambda _r: dirty), (
        "ledger selftest: a planted second reader was not detected"
    )
    # A mention in a COMMENT is how a retirement gets explained, and must not
    # register -- the same concession the reader rule makes.
    commented = "pub struct Held {\n    // pub entities: Vec<String>, retired in W9\n}\n"
    assert not retired_hits(field, lambda _r: commented), (
        "ledger selftest: comment stripping ate the explanation allowance"
    )
    # And a header that is gone entirely is not a silent pass for the glob
    # form: `rust_block` returning None means the struct was renamed, which
    # the tree-level run reports through the carrier completeness check.
    assert rust_block("struct Q {}", "pub struct Held {") is None

    # A BY-DESIGN row is held to its decision existing: a missing RFC and a
    # missing decision label each fail, and a present one passes -- three
    # cases, so the control cannot pass by the predicate being constant.
    design = ByDesign(100, "D1", "w")
    assert by_design_failure("K", design, lambda _n: None), (
        "ledger selftest: a by-design row citing no RFC passed"
    )
    assert by_design_failure("K", design, lambda _n: "## D2 only"), (
        "ledger selftest: a by-design row whose decision label is gone passed"
    )
    assert by_design_failure("K", design, lambda _n: "### D1 — target facts") is None, (
        "ledger selftest: a by-design row citing a real decision failed"
    )


# The resolver itself names every knob in its front-end table; that is the map,
# not a second reader.
EXEMPT = {
    "packages/tooling/nros-platform-config/src/platform_config.rs",
}

READ_IDIOMS = [
    r'env_usize\(\s*"{k}"',
    r'env_bool\(\s*"{k}"',
    r'env::var\(\s*"{k}"',
    r'env::var_os\(\s*"{k}"',
    r'std::env::var\(\s*"{k}"',
    r'std::env::var_os\(\s*"{k}"',
]


def strip_comments(src: str) -> str:
    """Drop `//` and `/* */` comments.

    The docstring promises a knob may be "mentioned freely in comments", and the
    gate has to actually honour that: prose explaining WHY a read was removed
    naturally quotes the idiom verbatim, and matching it would make writing the
    explanation trip the check. The shared Rust stripper (phase-472 W3), so a
    `//` inside a string literal no longer over-strips.
    """
    # phase-472 W3 — the shared stripper (scripts/lib/comments.py).
    return comments.strip_comments(src, "rust")


def readers_in(text: str, knob: str) -> bool:
    """Does this source TEXT read `knob` through one of the env idioms?

    Factored out so the selftest can drive it on synthetic input rather than on
    the tree, which would make the control depend on the very thing it checks.
    """
    return reads_stripped(strip_comments(text), knob)


def reads_stripped(stripped: str, knob: str) -> bool:
    """`readers_in` over text ALREADY comment-stripped.

    phase-489 W5: `main` strips each file ONCE and asks every knob of the
    result. It used to strip inside `readers_in`, i.e. once per (file, knob,
    spelling) -- 45 158 strips of 684 files, 240 of the gate's 261 s. Same
    stripper, same text, same idioms: only the repetition is gone.
    """
    if knob not in stripped:
        return False
    return any(
        re.compile(i.format(k=re.escape(knob))).search(stripped) for i in READ_IDIOMS
    )


def self_test() -> None:
    """Negative control: prove the detector FAILS on a planted second reader.

    On the normal path, not behind a flag — `check-gate-selftests` requires it,
    on the reasoning that a control nobody runs decays into a comment. This gate
    earned that scepticism: its first draft matched a knob name inside a COMMENT
    and reported a reader that did not exist, so both directions are pinned here.
    """
    k = "NROS_EXECUTOR_MAX_CBS"

    # positive: each idiom the gate claims to detect
    for src in (
        f'let n = env_usize("{k}", 4);',
        f'std::env::var("{k}").ok()',
        f'env::var_os("{k}")',
    ):
        assert readers_in(src, k), f"selftest: missed a real reader in {src!r}"

    # negative: a mention that is NOT a read must not register
    for src in (
        f"// this used to be std::env::var(\"{k}\"), removed in phase-400",
        f'/* {k} is documented here */',
        f'panic!("set `{k}` to at least {{n}}")',
    ):
        assert not readers_in(src, k), f"selftest: false positive on {src!r}"

    # and the gate must still see a read that FOLLOWS a comment mentioning it
    mixed = f'// {k} note\nlet n = env_usize("{k}", 4);'
    assert readers_in(mixed, k), "selftest: comment stripping ate a real read"


def main() -> int:
    # The ladder's membership comes from the census; the owner comes from here.
    # A knob in one and not the other is the drift this pairing removes.
    spellings = registry_spellings()
    ladder = {canonical(k, spellings) for k in ladder_knobs_from_census()}
    unowned = sorted(ladder - OWNERS.keys())
    # A `derived` knob may legitimately keep an owner: it is on the ladder as a
    # fallback while another campaign takes over its value. What must not
    # happen is an owner for a knob the census does not know at all.
    derived = {canonical(k, spellings) for k in census_class(("derived",))}
    stale = sorted(OWNERS.keys() - ladder - derived)
    MIGRATED = {k: v for k, v in OWNERS.items() if k in ladder}

    # Single pass over the sources: read each file once and test every knob
    # against it. The naive shape (a pass per knob) re-reads several thousand
    # files eight times and takes minutes, which is a gate nobody will run.
    names = {knob: spellings.get(knob, [knob]) for knob in MIGRATED}
    readers: dict[str, set[str]] = {k: set() for k in MIGRATED}

    # `git ls-files`, not a filesystem walk: an index lookup skips the vendored
    # trees and build outputs for free, and `check-no-tracked-file-find` forbids
    # the walk outright -- it measured 7m36s versus 0.8s for the same paths, and
    # notes that pruning does not help because find still stats every directory
    # it considers pruning. It caught this script's first draft.
    listing = subprocess.run(
        ["git", "ls-files", "-z", "--", "*.rs"],
        cwd=REPO,
        capture_output=True,
        check=True,
    )
    tracked_rs = {r for r in listing.stdout.decode("utf-8", "ignore").split("\0") if r}

    # An owner or exemption naming a file that is not tracked matches nothing,
    # so the gate stays green while it has stopped checking that knob. Six
    # rows pointed at `nros-board-common/src/platform_config.rs` for weeks
    # after `b05096bfb0` moved the resolver to `nros-platform-config`.
    dangling = sorted(
        {(k, v) for k, vs in OWNERS.items() for v in owner_files(vs) if v not in tracked_rs}
        | {("(exempt)", e) for e in EXEMPT if e not in tracked_rs}
    )
    if dangling:
        print("check-knob-single-reader: a path in OWNERS or EXEMPT is not a tracked file\n")
        for knob, rel in dangling:
            print(f"  {knob}: {rel}")
        print("\nMove the row to the file that reads the knob now.")
        return 1

    for rel in sorted(tracked_rs):
        if rel in EXEMPT:
            continue
        path = REPO / rel
        try:
            text = path.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        if "NROS_" not in text:
            continue

        stripped = strip_comments(text)
        for knob, spelled in names.items():
            if any(reads_stripped(stripped, n) for n in spelled):
                readers[knob].add(rel)

    # Drift between the two halves, reported before the reader check so the
    # message names the cause rather than a symptom.
    if unowned or stale:
        print("check-knob-single-reader: the ladder and its owners disagree\n")
        for knob in unowned:
            print(
                f"  {knob}: in the ladder (census class `ladder`) and names no\n"
                f"      owning reader here. Migrating a knob has TWO halves — the\n"
                f"      rung, and the single reader. Add it to OWNERS."
            )
        for knob in stale:
            print(
                f"  {knob}: names an owner here, but the census no longer classes\n"
                f"      it `ladder`. If it left the ladder, drop the row; if it was\n"
                f"      reclassified, the reason column there should say why."
            )
        return 1

    failures = []
    for knob, owner in sorted(MIGRATED.items()):
        extra = sorted(readers[knob] - set(owner_files(owner)))
        if extra:
            failures.append(
                f"  {knob}: migrated, owner is {owner}, but also read by:\n"
                + "".join(f"      {r}\n" for r in extra)
            )

    if failures:
        print("check-knob-single-reader: a migrated knob has more than one reader\n")
        print("".join(failures))
        print(
            "A second reader is not a fallback, it is a disagreement waiting to\n"
            "happen: the two can resolve different values and nothing reports it\n"
            "(issues 0135, 0316). Delete the second reader, or -- if it is the\n"
            "legitimate owner -- update OWNERS in this script."
        )
        return 1

    print(
        f"check-knob-single-reader: OK - {len(MIGRATED)} migrated knob(s), "
        "one reader each"
    )

    # phase-454 W9 -- the retirement ledger, reported after the reader rule
    # because it is the same rule at wave scale and reads as its continuation.
    ledger = check_ledger()
    if ledger:
        print("\ncheck-knob-single-reader: the retirement ledger is violated\n")
        print("\n".join(ledger))
        return 1
    # LISTED on the success path, not just counted. The ledger's job is to say
    # what was retired and what answers the fact now; a gate that prints only
    # a number makes the reader open the source to learn either.
    print(f"\ncheck-knob-single-reader: {len(RETIRED)} retired path(s) resolve nowhere")
    for name, entry in sorted(RETIRED.items()):
        print(f"  - {name} ({entry.wave}) -- {entry.what}")
        print(f"      now: {entry.resolves_now}")
    by_issue: dict[int, list[str]] = {}
    by_design: dict[str, list[str]] = {}
    for knob, kept in KEPT.items():
        if isinstance(kept, ByDesign):
            by_design.setdefault(f"RFC-{kept.rfc:04d} {kept.decision}", []).append(knob)
        else:
            by_issue.setdefault(kept.blocked_by, []).append(knob)
    print(
        f"check-knob-single-reader: {len(KEPT)} carrier(s) KEPT -- the retirement\n"
        "  question was asked and the answer was no, per issue:"
    )
    for issue in sorted(by_issue):
        print(f"  - issue {issue}: {len(by_issue[issue])} carrier(s)")
    for decision in sorted(by_design):
        print(f"  - by design, {decision}: {len(by_design[decision])} carrier(s)")
    return 0


if __name__ == "__main__":
    # Normal path, every run. A control nobody runs decays into a comment.
    self_test()
    ledger_self_test()
    sys.exit(main())
