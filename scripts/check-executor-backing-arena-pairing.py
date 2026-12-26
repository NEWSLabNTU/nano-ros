#!/usr/bin/env python3
"""issue 1171 — the picolibc arena and the executor backing are ONE decision.

WHY THIS EXISTS. phase-392 W6 moved the executor's per-entry storage into the
named `.bss` static `nros_node::executor::backing::EXECUTOR_BACKING`. On Zephyr
the Rust global allocator is picolibc malloc, whose arena is itself a fixed
static sized by `CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE`, and before W6 the
backing was a `Box::leak` out of it. So an image that turns the static on
without lowering that arena reserves the same bytes TWICE.

Issue 1145 paired them on one leaf by copying the size out of `nm` output:

    CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE=961320   # 1048576 - 87256

That subtrahend is `ExecutorSizing::DEFAULT.u64_len() * 8`, derived from the
executor knobs. Move `MAX_CBS`, the arena or the rx buffer and it is silently
wrong, in whichever direction, and nothing said so. It was also wrong on the
OTHER board the same conf builds for: the derived size is 87,256 B on
mps2_an385 and 88,328 B on native_sim/native/64, so the second board kept
double-reserving 1,072 bytes.

THE MECHANISM this gate backs. `CONFIG_NROS_EXECUTOR_BACKING_BYTES` (zephyr/
Kconfig) lets the image STATE the reservation instead of measuring it. The
reservation is then exactly `8 * words` bytes on every target, `nros-node`
refuses to compile if that is below what the executor needs, and the arena's
lowering is arithmetic anyone can check — which is what this does.

THE RULE. A `.conf` that states `CONFIG_NROS_EXECUTOR_BACKING_BYTES=<words>`
with `words > 0` must also

  * set `CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE`, and
  * record what it lowered that arena FROM, as `# nros-arena-base: <bytes>`,

and the three numbers must satisfy

    arena + 8 * words == base

The marker is required because "how much was this lowered by?" has no other
answer in the file: the pre-W6 number is gone the moment it is edited, and a
reviewer cannot tell a paired arena from an arbitrary one. It is checked both
ways — a marker with no pairing is as broken as a pairing with no marker.

The gate also refuses a `CONFIG_NROS_EXECUTOR_BACKING_BYTES` line in a conf when
`zephyr/Kconfig` does not declare that symbol. Kconfig silently ignores an
assignment to an undeclared symbol, so such a line reads as a decision and
reaches nothing — issue 0460's failure mode, one layer up.

THE OTHER HALF (issue 1284). `arena + 8 * words == base` says the three numbers
SUM. It says nothing about whether `words` is enough, and that is the half that
drifted: twelve leaves stayed exactly paired at 11041, then 11045, while the
executor grew to 11065 and then 11069 under them, and this gate stayed green
because the sum held. `executor::backing`'s const assertion catches it, but it
is a COMPILE error and no merge-gating lane builds a Zephyr Rust image.

So a stated backing is a CLAIM, and the claim is checked against the MEASURED
default in `just check node-std-tests` (pull_request AND merge_group):

  * host-width boards — `nros-node/tests/executor_backing_claims.rs` compares
    `words` with `ExecutorSizing::DEFAULT.u64_len()` as compiled on the host,
    naming the conf and both numbers;
  * every other board — the recipe compiles `nros-node` for that board's own
    target with `NROS_EXECUTOR_BACKING_BYTES=<words>`, so the crate's const
    assertion rules on it at the board's pointer width.

This file owns the conf side of both: which confs claim, for which boards, and
which of them no measurement can vouch for. `--claims` prints that for the two
consumers above. A claim is REFUSED — a failure with a reason, never a skip —
when

  * no fixture row builds the conf, so nothing names the board it is for;
  * a row names a board this file has no pointer width / measurement for;
  * any fragment the image merges sets an EXECUTOR-SIZING knob, so the default
    measured without it is not the image's default;
  * `nros-node/build.rs` reads a knob this file has not classified (the knob
    table cannot go stale toward OK).

THE OTHER PORTS (phase-448 W5, issue 1145). Zephyr is not the only RTOS whose
allocator is a fixed static, and the mechanism differs per port because the
KNOB does. `PORTS` below is the ledger: for each one, either what this gate
checks or WHY it cannot check it. A port with no entry is itself a failure —
"nobody has looked at this port" and "this port needs nothing" must not read
the same, which is the shape issue 1145 left behind for five weeks.

The ThreadX arm has no arithmetic since issue 2624: the byte pool is DERIVED
from peaks measured with the executor's backing already in `.bss`, so it
holds no backing and nothing is subtracted from it. What it checks is that
inversion, in both directions: the pool is the derived figure (named, and
forwarded by the board build), and it does NOT subtract `backing_bytes`,
which would leave a measured pool short by the backing.

NOT IN SCOPE: the spawned sched_tasks' backing (issue 1571). A sched-task Rust entry's
`SchedTaskExecutorBacking` static is sized by TYPE (`EXECUTOR_BACKING_DEFAULT_U64S`
words a slot, one slot per spawned sched_task) and is emitted by `nros::main!`, not
stated by `CONFIG_NROS_EXECUTOR_BACKING_BYTES` — so a conf's stated words, and
therefore this gate's `arena + 8 * words == base`, are unchanged by it. It is a
move out of the allocator arena like the boot reservation; no in-tree conf
lowers an arena for it, and one that does is not checkable here because there
is no stated number to add up.

ZEPHYR'S ARENA HALF IS RETIRED (issue 1611). Everything above about
`arena + 8 * words == base` was true while a Zephyr Rust image's `alloc` went
to picolibc `malloc`. Issue 1324 moved it onto the nros heap
(`CONFIG_NROS_MEMORY_HEAP_BYTES`, an rlsf arena in `nros-platform`), so the libc
arena holds no Rust allocation to give back: measured on native_sim
rust/talker with gdb on Zephyr's common-libc `malloc`, zero calls in a 6 s
publishing run, and the image's only static caller is NSOS `getaddrinfo`'s
`strdup`. The six zenoh confs that reserved ~940 KiB for it now state no arena
and no backing. The heap Rust DOES use is not paired by arithmetic either: the
backing is a `.bss` static and never comes out of it, and its size is scored
against a MEASURED boot peak by issue 1424's gate. So the zephyr port is
recorded `none`, and the only conf rule left is that the retired marker
`# nros-arena-base:` must not come back -- it would assert a pairing nothing
honours. A stated `CONFIG_NROS_EXECUTOR_BACKING_BYTES` is still a CLAIM and the
claim half below still checks it.

Usage:
    python3 scripts/check-executor-backing-arena-pairing.py [--self-test | --claims]
"""

import re
import subprocess
import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # python < 3.11
    import tomli as tomllib

BACKING_KEY = "CONFIG_NROS_EXECUTOR_BACKING_BYTES"
# The same claim as BACKING_KEY, spelled for a port with no Kconfig (issue 1388).
BOARD_BACKING_KEY = "[knobs.executor] backing_bytes"
ARENA_KEY = "CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE"
BASE_MARKER = "nros-arena-base"

# A word of the reservation is a `MaybeUninit<u64>`, so it is 8 bytes on every
# target nano-ros builds for -- which is the whole reason the knob is spelled in
# words rather than bytes: the DERIVED size is target-dependent and a stated one
# is not.
BYTES_PER_WORD = 8

BACKING_RE = re.compile(rf"^\s*{BACKING_KEY}\s*=\s*(-?\d+)\s*$", re.M)
ARENA_RE = re.compile(rf"^\s*{ARENA_KEY}\s*=\s*(\d+)\s*$", re.M)
BASE_RE = re.compile(rf"#\s*{BASE_MARKER}\s*:\s*(\d+)")

# --- phase-448 W5 / issue 1145: every port, and what is true of it ---------
#
# The RUNG spelling of the same statement, for the ports with no Kconfig. A
# board states it once; `nros-node/build.rs` sizes `EXECUTOR_BACKING` from it
# and the port's allocator declaration subtracts `8 *` it. There is deliberately
# no second place to write the subtrahend.
RUNG_KEY = "backing_bytes"
RUNG_RE = re.compile(rf"^\s*{RUNG_KEY}\s*=\s*(\d+)\s*$", re.M)

# Where each port's allocator reservation is declared, and the token that proves
# the declaration consumes the statement. `None` = this port has no fixed
# reservation to pair, with the measurement that says so.
#
# A port is keyed by the `platform =` its board descriptors declare, because
# that is what the descriptor and the build rungs both use.
PORTS = {
    # issue 1611 -- was `kconfig` (issue 1171's arithmetic). Since issue 1324
    # no Rust allocation reaches picolibc's arena, so there is nothing in it to
    # give back; see the module docstring for the measurement.
    "zephyr": {
        "kind": "none",
        "why": (
            "Rust allocates from the nros heap (CONFIG_NROS_MEMORY_HEAP_BYTES, "
            "issue 1324), which the `.bss` backing never came out of and whose "
            "size issue 1424 scores against a measured peak; picolibc's arena "
            "holds no Rust allocation (issue 1611, measured: zero `malloc` "
            "calls on native_sim rust/talker)"
        ),
    },
    "threadx-linux": {"kind": "rung", "site": "threadx"},
    "threadx-riscv64": {"kind": "rung", "site": "threadx"},
    # phase-448 W5, MEASURED 2026-09-12 on `examples/qemu-armv7a-nuttx/rust/
    # talker` (armv7a-nuttx-eabihf), by building it twice:
    #
    #   NROS_EXECUTOR_BACKING_BYTES unset:  EXECUTOR_BACKING 87,496   heap 131,616,768
    #   NROS_EXECUTOR_BACKING_BYTES=0:      EXECUTOR_BACKING      0   heap 131,702,784
    #
    # NuttX's flat-build heap is `CONFIG_RAM_END - g_idle_topstack`
    # (`arch/arm/src/common/arm_allocateheap.c:112`, and the RISC-V twin at
    # `arch/risc-v/src/common/riscv_allocateheap.c:69`) -- a LEFTOVER, computed
    # at boot from where `.bss` ended, not a reservation anybody sized. So the
    # backing is already paid for exactly once and there is no knob to lower.
    # The 86,016 B the heap actually moved is the 87,496 rounded to the 4 KiB
    # `_ebss` alignment, not a discrepancy.
    "nuttx": {"kind": "none", "why": (
        "the heap is CONFIG_RAM_END - g_idle_topstack, a boot-time leftover "
        "after .bss, so a byte added to .bss is a byte removed from the heap "
        "-- measured, see the comment above this table"
    )},
    "nuttx-riscv": {"kind": "none", "why": "same allocator as `nuttx`"},
    "px4-nuttx": {"kind": "none", "why": "same allocator as `nuttx`"},
    # ffc614252 (2026-09-10) paired this one, by RUNNING the whole esp32 QEMU
    # suite: `esp_alloc::heap_allocator!(size: 48 * 1024)` -> `16 * 1024` in
    # `nros-board-esp32-qemu/src/node.rs`, against a measured 29,400 B backing
    # on `esp32_entry`.
    #
    # It is NOT expressible as `base - 8 * words`, and that is a fact about the
    # fix rather than a gap in this gate: 32,768 was chosen as a RETURN to the
    # pre-phase-271 heap -- the value whose only recorded failure was the
    # allocation that is now the static -- not as the backing's size. It is
    # 3,368 B LARGER than the backing, so a gate asserting the identity would
    # have to be told to expect an inequality, and an inequality gate here
    # cannot tell a deliberate margin from a stale number.
    #
    # What makes that safe rather than lucky is the FAILURE MODE: on esp32-c3
    # the executor takes the heap arm only when its backing does not fit the
    # reservation, and that arm dies loudly at `Executor::open` ("memory
    # allocation of N bytes failed"). `check-stack-floor` is the standing gate
    # -- `.stack` is the linker leftover after `.bss` on this part, so it
    # catches the over-reservation direction on every build.
    "esp32": {"kind": "stated-heap", "why": (
        "the heap is a Rust literal in the board crate and was lowered by a "
        "chosen return-to-known-good value, not by the backing's size; "
        "`check-stack-floor` is what holds it (see the comment above)"
    )},
    # W3/W4 of this phase, DONE (issue 1197). Nothing to pair by arithmetic: the
    # zenoh heap is a derivation with no backing term. The cyclone/XRCE lanes'
    # 3 MiB `FreeRTOSConfig.h` default reaches only the s32z270 hardware image,
    # so it cannot be measured here -- issue 1624 (split from 1557).
    "freertos": {"kind": "derived", "why": (
        "the zenoh heap is `default_heap_bytes(app_stack_bytes)` with no "
        "backing term, because `backing::take` latches the first executor onto "
        "the .bss static (issue 1197); the non-zenoh 3 MiB base is issue 1624"
    )},
    # GitHub #7726 -- ChibiOS's heap is its memcore with
    # `CH_CFG_MEMCORE_SIZE 0`: the `.heap` section from the end of `.bss` to the
    # end of ram0 (rules_data.ld), a LEFTOVER like NuttX's, so a byte added to
    # `.bss` is a byte removed from it. Measured on the conformance image:
    # `.bss` 9,412 + `.heap` 514,876 = ram0's free span.
    "chibios": {"kind": "none", "why": (
        "the heap is the memcore leftover from the end of .bss to the end of "
        "ram0 (CH_CFG_MEMCORE_SIZE 0), so a byte added to .bss is a byte "
        "removed from the heap"
    )},
    "freertos-posix": {"kind": "none", "why": (
        "heap_3 wraps the host malloc, so configTOTAL_HEAP_SIZE is not a "
        "budget this port enforces"
    )},
    # NOT `none`: these boards DO have a fixed `FreeListHeap` static, and the
    # pairing question is open for them exactly as it is for esp32 — it is just
    # not W5's, which names NuttX, ThreadX and ESP32. Recorded rather than
    # silently omitted, which is the whole point of this table.
    "bare-metal": {"kind": "open", "why": (
        "`nros-platform-mps2-an385`'s `FreeListHeap` is a fixed static and no "
        "measurement of its pairing exists; not in phase-448 W5's scope"
    )},
    "posix": {"kind": "none", "why": (
        "hosted: the global allocator is the OS heap, which has no fixed "
        "reservation, so the static is the only copy of those bytes "
        "(measured in phase-392 W6 on the native zenoh talker)"
    )},
}

# The ThreadX subtraction site, and the tokens that prove it is wired. Both
# files, because a knob that is stated and not forwarded is issue 0460's failure
# mode one layer up -- and on this port it is SILENT: the pool simply stays at
# its base and the image pays twice, which is exactly what this gate exists to
# notice.
# Issue 1388 — the ports with no Kconfig state the same claim in a BOARD
# descriptor instead of a conf. `claims()` reads both, because issue 1284's
# "is the number ENOUGH" half has to cover every way the claim can be spelled;
# it covered only the Zephyr spelling, and a ThreadX board's claim went
# unchecked until every ThreadX image stopped compiling.
BOARD_TOML_GLOB = "packages/boards/*/nros-board.toml"

# A board claim's pointer width and cross target, by board-descriptor path.
# AUTHORED, like BOARD_TARGETS and for the same reason: a width this file
# guessed is a measurement nobody made. A claiming descriptor with no entry
# here is REFUSED, not assumed.
BOARD_TOML_TARGETS = {
    "packages/boards/nros-board-threadx-linux/nros-board.toml": (64, None),
    # issue 1557 — riscv64gc-unknown-none-elf, 64-bit; its 11,069 was measured
    # with `nm -S` on the board's own zenoh listener image.
    "packages/boards/nros-board-threadx-qemu-riscv64/nros-board.toml": (64, "riscv64gc-unknown-none-elf"),
}

THREADX_POOL_C = "packages/boards/nros-board-common/c/threadx_hooks.c"
THREADX_FORWARDER = "packages/tooling/nros-board-build/src/threadx_sources.rs"
THREADX_POOL_TOKEN = "NROS_THREADX_BYTE_POOL_BYTES"
THREADX_FORWARD_TOKEN = "define_byte_pool"
THREADX_KNOB_TOKEN = "NROS_EXECUTOR_BACKING_BYTES"

# --- issue 1284: the claim half -------------------------------------------
#
# Every `NROS_*` name `packages/core/nros-node/build.rs` reads, classified. The
# gate harvests the names from build.rs and fails on one that is in neither
# table, and on a table entry build.rs no longer reads — both directions, so the
# table cannot drift toward OK.
#
# SIZING: feeds `ExecutorSizing::DEFAULT` (cbs / sc / nodes / arena). An image
# that sets one has a default the host build did not measure. The Zephyr
# spelling is `CONFIG_<name>`, read from `$DOTCONFIG` (issue 0460).
SIZING_KNOBS = {
    "NROS_EXECUTOR_MAX_CBS": "`cbs`, and every per-slot arena term",
    "NROS_EXECUTOR_MAX_SC": "`sc`",
    "NROS_EXECUTOR_MAX_NODES": "`nodes`",
    "NROS_EXECUTOR_ARENA_BYTES": "`arena`, directly",
    "NROS_EXECUTOR_ACTION_CLIENTS": "the arena's action-client term",
    "NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES": "the arena's rx-buffer terms",
    "NROS_SUBSCRIBER_BUFFER_BYTES": "the arena's pub/sub region",
    "NROS_PUBSUB_QOS_DEPTH": "the arena's pub/sub region depth (issue 1190)",
    "NROS_ENTITY_COUNT_SUBSCRIPTION": "the per-kind arena sum (phase-403)",
    "NROS_ENTITY_COUNT_TIMER": "the per-kind arena sum",
    "NROS_ENTITY_COUNT_SERVICE_SERVER": "the per-kind arena sum",
    "NROS_ENTITY_COUNT_ACTION_CLIENT": "the per-kind arena sum",
    "NROS_ENTITY_COUNT_ACTION_SERVER": "the per-kind arena sum",
    "NROS_ENTITY_COUNT_SERVICE_CLIENT": "the per-kind arena sum (issue 0810)",
    "NROS_ENTITY_COUNT_GUARD_CONDITION": "the per-kind arena sum (issue 0810)",
    "NROS_ENTITY_DECLARED_DEPTHS": "the per-kind subscription region sum",
    "NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION": "the same sum's guard",
    "NROS_EXECUTOR_MAX_VIOLATIONS": "the carved violation ring (phase-474 I1)",
    "NROS_EXECUTOR_RUNTIME_REMAPS": "the carved runtime remap table (issue 1971)",
    "NROS_EXECUTOR_EXTRA_SESSIONS": "the carved extra-session tables (issue 1982)",
    "NROS_SUBSCRIBED_TYPE_BOUNDS": "each subscription's own region (issue 1255)",
}
NOT_SIZING = {
    # phase-496 W1 -- the contract-monitor state tables are INLINE in the
    # `Executor` value (the spin loop indexes them beside a `&'static` spec
    # table), not carved from the backing, so they move no backing word.
    "NROS_EXECUTOR_MAX_MONITORS": "inline in the Executor value, not the backing",
    "NROS_EXECUTOR_MAX_AGE_MONITORS": "inline in the Executor value, not the backing",
    "NROS_EXECUTOR_BACKING_BYTES": "the claim itself",
    # phase-579 W3p -- the core slot pool is its own .bss statics, not the
    # executor's backing.
    "NROS_SLOT_SMALL_SLOT_BYTES": "the core slot pool's own static, not the backing",
    "NROS_SLOT_SMALL_COUNT": "the core slot pool's own static, not the backing",
    "NROS_SLOT_LARGE_SLOT_BYTES": "the core slot pool's own static, not the backing",
    "NROS_SLOT_LARGE_COUNT": "the core slot pool's own static, not the backing",
    "NROS_EXECUTOR_BACKING_SECTION": "placement only, not size",
    "NROS_BOOT_REPORT": "a cfg, no size",
    # GitHub #6820 -- a measurement switch for the pass-tail lock.
    "NROS_EXECUTOR_MEASURE_WHOLE_TAIL": "a cfg, no size",
    "NROS_ARENA_EXHAUSTION_IS_FATAL": "a cfg, no size (issue 1036)",
    "NROS_VIOLATION_DRAIN_REPORT": "a const bool, no size (phase-474 I1)",
    "NROS_MONITOR_ARM_ON_CALL": "a const bool, no size (phase-474 I2)",
    "NROS_MONITOR_ARM_GRACE_MS": "a time, no size (phase-474 I2)",
    "NROS_TRACE_TAKES": "a callback-trace switch, no size (phase-474 I3)",
    "NROS_TRACE_RING_BYTES": "the trace ring's own static, outside the executor's storage (GitHub #7073)",
    "NROS_TRACE_TIMER_EVERY": "a callback-trace sampling ratio, no size (phase-474 I3)",
    "NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES": "emitted as a const, not in the arena sum",
    "NROS_EXECUTOR_MAX_SHUTDOWN_CBS": "sizes the Executor HEADER, not the backing",
    "NROS_PARAMS_SERVICE_INBOX_BYTES":
        "phase-461 W2: the parameter family's INBOX ring, a `static` beside the "
        "parameter services (`PARAM_INBOX`), not a term of the arena sum -- the "
        "arena holds callback slots and RX buffers and no service inbox",
    "NROS_PARAMS_SERVICE_INBOX_DEPTH": "the same ring's depth; see the pair above",
    "NROS_RMW_LOCAL_QUERYABLE":
        "issue 1549: a 0/1 feature flag the boot record reports; it compiles "
        "zenoh-pico's same-session query path in or out and sizes nothing here",
    "NROS_DOMAIN_ID":
        "issue 1550: build.rs reads only the RUNG the configure recorded for "
        "it (`NROS_KNOB_SOURCE_NROS_DOMAIN_ID`), for the boot record; a "
        "domain id sizes nothing",
}
# Not knobs, but inputs that move a knob's resolution in build.rs: the Kconfig
# reader and the board/platform descriptor rung (`BuildRungs::from_build_env`).
# The host measurement is only the image's when none of these reached it.
BUILD_ENV_RUNGS = (
    "DOTCONFIG",
    "NROS_PLATFORM_NAME",
    "NROS_BOARD_TOML",
    "NROS_BOARD",
    "NROS_PLATFORMS_DIR",
)
# The descriptor rung, per knob name, as `BuildRungs::executor_rungs` spells it.
DESCRIPTOR_KNOB_RE = re.compile(
    r"^\s*(max_cbs|max_sc|max_nodes|arena_size|action_clients|"
    r"subscription_buffer_size)\s*=",
    re.M,
)
ZEPHYR_PLATFORM_DESCRIPTOR = "packages/platform/nros-platform-zephyr/nros-platform.toml"

# A board's pointer width, and the Rust target that measures it when that width
# is not the host's (None: only a host of that width can measure it). A board
# absent from this table is REFUSED, never guessed.
BOARD_TARGETS = {
    "native_sim/native/64": (64, None),
    "mps2/an385": (32, "thumbv7m-none-eabi"),
}

# Fragments EVERY Zephyr image may merge after the leaf's own (the board / line
# tails `scripts/build/zephyr-fixture-leaves.sh` appends). All of them are read,
# not the one a board picks: a sizing knob in any of them is refused, which is
# the conservative direction and needs no second copy of that script's `case`.
SHARED_FRAGMENT_GLOBS = ("cmake/zephyr/*.conf", "zephyr/*.conf")

NAME_LITERAL_RE = re.compile(r'"(NROS_[A-Z0-9_]+)"')


def sizing_assignments(text):
    """-> [(key, value)] for every executor-sizing knob a fragment assigns."""
    out = []
    for knob in SIZING_KNOBS:
        for m in re.finditer(rf"^\s*CONFIG_{knob}\s*=\s*(\S+)", text, re.M):
            out.append((f"CONFIG_{knob}", m.group(1)))
    return out


def classify(build_rs_names):
    """-> complaints: a name build.rs reads that no table classifies, or a table
    entry build.rs no longer reads."""
    bad = []
    known = set(SIZING_KNOBS) | set(NOT_SIZING)
    for name in sorted(build_rs_names - known):
        bad.append(
            f"nros-node/build.rs reads `{name}`, which this gate has not "
            f"classified. Add it to SIZING_KNOBS if it feeds "
            f"ExecutorSizing::DEFAULT, else to NOT_SIZING with a reason."
        )
    for name in sorted(known - build_rs_names):
        bad.append(
            f"`{name}` is classified here but nros-node/build.rs no longer "
            f"reads it — delete the entry"
        )
    return bad


def last_int(pattern, text):
    """The LAST assignment wins, the way Kconfig merges fragments (issue 0876)."""
    found = pattern.findall(text)
    return int(found[-1]) if found else None


def check_conf(text):
    """-> list of complaint strings for one conf file's body.

    issue 1611 -- the pairing this used to check (`arena + 8 * words == base`,
    issues 1145/1171) is retired with its premise, so the one thing left to
    refuse is its MARKER: `# nros-arena-base:` says "this arena was lowered by
    the executor backing", and on Zephyr nothing has made that true since issue
    1324. A conf may still state the backing -- that is a claim the claim half
    checks -- and may size the arena for whatever C code really allocates there
    (Cyclone's ddsrt heap), with no arithmetic between the two.
    """
    base = last_int(BASE_RE, text)
    if base is None:
        return []
    return [
        f"carries `# {BASE_MARKER}: {base}`, the retired executor-backing "
        f"pairing marker. Since issue 1324 no Rust allocation reaches "
        f"{ARENA_KEY}, so no arena is lowered BY the backing any more (issue "
        f"1611). Drop the marker, and size the arena for what really allocates "
        f"there"
    ]


def board_platform(text):
    """-> the `platform = "..."` a board descriptor declares, or None."""
    m = re.search(r'^\s*platform\s*=\s*"([^"]+)"', text, re.M)
    return m.group(1) if m else None


def check_board_rung(rel, text):
    """-> complaints for one `nros-board.toml`.

    The rung half of the pairing (phase-448 W5). A board may state
    `[knobs.executor] backing_bytes` only where something SUBTRACTS it:
    a statement that reaches no subtraction reserves the backing and gives
    nothing back, which is a bigger image than not stating it at all -- and it
    fails silently, because `nros-node` honours the statement either way.
    """
    words = last_int(RUNG_RE, text)
    if words is None:
        return []
    platform = board_platform(text)
    if platform is None:
        return [
            f"states {RUNG_KEY}={words} but declares no `platform = \"...\"`, so "
            f"nothing says which port is supposed to give those bytes back"
        ]
    port = PORTS.get(platform)
    if port is None:
        return [
            f"declares platform `{platform}`, which this gate's PORTS ledger does "
            f"not know. Add it with what is true of its allocator -- a port with "
            f"no entry and a port that needs nothing must not read the same"
        ]
    if port["kind"] != "rung":
        return [
            f"states {RUNG_KEY}={words}, but port `{platform}` is recorded as "
            f"`{port['kind']}`: {port.get('why', '')}. Nothing on this port "
            f"subtracts the rung, so the statement makes the reservation and "
            f"gives nothing back"
        ]
    if words <= 0:
        return [
            f"states {RUNG_KEY}={words}. A rung is a SIZE; `0` (decline the "
            f"static) is the env front-end's spelling and belongs there, not in "
            f"a board fact"
        ]
    return []


def check_threadx_site(pool_c, forwarder_rs):
    """-> complaints about the ThreadX pool site (issue 2624).

    The pool is derived from peaks measured with the executor's backing in
    `.bss`, so it must be the derived figure and must not subtract the backing.
    Two texts, because the derivation has two hops: the C file sizes the pool
    from `NROS_THREADX_BYTE_POOL_BYTES`, and the build-script helper that
    compiles it for a Rust image forwards that number.
    """
    bad = []
    pool_line = next(
        (l for l in pool_c.splitlines() if l.strip().startswith("#define BYTE_POOL_SIZE")), ""
    )
    if THREADX_POOL_TOKEN not in pool_line:
        bad.append(
            f"{THREADX_POOL_C}: `BYTE_POOL_SIZE` is not `{THREADX_POOL_TOKEN}` — the "
            f"pool has to be the derived figure (issue 2624), not a literal"
        )
    if THREADX_KNOB_TOKEN in pool_line:
        bad.append(
            f"{THREADX_POOL_C}: the pool subtracts `{THREADX_KNOB_TOKEN}`, but its size "
            f"was measured with the backing already in `.bss`: the subtraction leaves "
            f"it short by the backing (issue 2624)"
        )
    if THREADX_FORWARD_TOKEN not in forwarder_rs:
        bad.append(
            f"{THREADX_FORWARDER}: does not call `{THREADX_FORWARD_TOKEN}`, so a Rust "
            f"image's pool ignores the stated `[knobs.memory] heap_bytes` and its RMW"
        )
    return bad


SELF_TESTS = [
    # (name, body, expected number of complaints)
    # issue 1611 -- the marker is retired, whatever surrounds it.
    ("the retired pairing, exactly as it used to be written",
     f"# {BASE_MARKER}: 1048576\n{BACKING_KEY}=11041\n{ARENA_KEY}=960248\n", 1),
    ("the marker alone", f"# {BASE_MARKER}: 1048576\n", 1),
    ("silent about both", f"{ARENA_KEY}=1048576\n", 0),
    # a stated backing is a claim, not a pairing: no arena is required beside it
    ("a stated backing needs no arena", f"{BACKING_KEY}=11041\n", 0),
    ("a backing beside an arena C code uses",
     f"{BACKING_KEY}=11069\n{ARENA_KEY}=16777216\n", 0),
    ("declined", f"{BACKING_KEY}=0\n{ARENA_KEY}=1048576\n", 0),
    ("derived", f"{BACKING_KEY}=-1\n", 0),
    ("nothing at all", "CONFIG_NET_TCP=y\n", 0),
]


SIZING_SELF_TESTS = [
    # (name, fragment body, expected number of sizing assignments)
    ("a sizing knob", "CONFIG_NROS_EXECUTOR_MAX_CBS=8\n", 1),
    ("the arena knob, even as the derive sentinel",
     "CONFIG_NROS_EXECUTOR_ARENA_BYTES=0\n", 1),
    ("the claim itself is not a sizing knob", f"{BACKING_KEY}=11069\n", 0),
    ("a commented-out knob", "# CONFIG_NROS_EXECUTOR_MAX_SC=16\n", 0),
    ("a prefix is not the knob", "CONFIG_NROS_EXECUTOR_MAX_CBS_EXTRA=1\n", 0),
]

_RUNG_BOARD = '[[board]]\nplatform = "threadx-linux"\n'
_RUNG_BLOCK = f"[knobs.executor]\n{RUNG_KEY} = 4494\n"

RUNG_SELF_TESTS = [
    # (name, board descriptor body, expected number of complaints)
    ("a paired port states it", _RUNG_BOARD + _RUNG_BLOCK, 0),
    ("silence is always fine", _RUNG_BOARD, 0),
    # the failure this arm exists for: the reservation is made and nothing on
    # this port gives it back.
    ("a port with no subtraction site",
     '[[board]]\nplatform = "nuttx"\n' + _RUNG_BLOCK, 1),
    ("a port nobody has classified",
     '[[board]]\nplatform = "vxworks"\n' + _RUNG_BLOCK, 1),
    ("no platform named", _RUNG_BLOCK, 1),
    ("zero is the env front-end's spelling, not a board fact",
     _RUNG_BOARD + f"[knobs.executor]\n{RUNG_KEY} = 0\n", 1),
    # a knob that merely SHARES the prefix is not this one
    ("a different executor knob",
     _RUNG_BOARD + "[knobs.executor]\narena_size = 16384\n", 0),
]

THREADX_SITE_SELF_TESTS = [
    # (name, pool C body, forwarder body, expected complaints)
    ("derived",
     "#define BYTE_POOL_SIZE (NROS_THREADX_BYTE_POOL_BYTES)\n",
     "define_byte_pool(build, app_stack_bytes);\n", 0),
    ("back to a literal",
     "#define BYTE_POOL_SIZE (4*1024*1024)\n",
     "define_byte_pool(build, app_stack_bytes);\n", 1),
    ("subtracts the backing again",
     "#define BYTE_POOL_SIZE (NROS_THREADX_BYTE_POOL_BYTES - 8*(NROS_EXECUTOR_BACKING_BYTES))\n",
     "define_byte_pool(build, app_stack_bytes);\n", 1),
    ("the forwarder dropped it",
     "#define BYTE_POOL_SIZE (NROS_THREADX_BYTE_POOL_BYTES)\n",
     "build.file(&dest);\n", 1),
]

CLASSIFY_SELF_TESTS = [
    # (name, names build.rs reads, expected number of complaints)
    ("exactly the tables", set(SIZING_KNOBS) | set(NOT_SIZING), 0),
    ("an unclassified read",
     set(SIZING_KNOBS) | set(NOT_SIZING) | {"NROS_EXECUTOR_NEW_TABLE"}, 1),
    ("a stale entry", (set(SIZING_KNOBS) | set(NOT_SIZING)) - {"NROS_EXECUTOR_MAX_SC"}, 1),
]


def self_test():
    bad = 0
    for name, body, expect in SELF_TESTS:
        got = check_conf(body)
        if len(got) != expect:
            print(f"  {name}: expected {expect} complaint(s), got {len(got)}: {got}")
            bad += 1
    for name, body, expect in SIZING_SELF_TESTS:
        got = sizing_assignments(body)
        if len(got) != expect:
            print(f"  {name}: expected {expect} sizing assignment(s), got {got}")
            bad += 1
    for name, names, expect in CLASSIFY_SELF_TESTS:
        got = classify(names)
        if len(got) != expect:
            print(f"  {name}: expected {expect} complaint(s), got {len(got)}: {got}")
            bad += 1
    for name, body, expect in RUNG_SELF_TESTS:
        got = check_board_rung("<self-test>", body)
        if len(got) != expect:
            print(f"  {name}: expected {expect} complaint(s), got {len(got)}: {got}")
            bad += 1
    for name, pool_c, fwd, expect in THREADX_SITE_SELF_TESTS:
        got = check_threadx_site(pool_c, fwd)
        if len(got) != expect:
            print(f"  {name}: expected {expect} complaint(s), got {len(got)}: {got}")
            bad += 1
    total = (
        len(SELF_TESTS)
        + len(SIZING_SELF_TESTS)
        + len(CLASSIFY_SELF_TESTS)
        + len(RUNG_SELF_TESTS)
        + len(THREADX_SITE_SELF_TESTS)
    )
    if bad:
        print(f"check-executor-backing-arena-pairing --self-test: {bad} case(s) FAILED")
        return 1
    print(f"check-executor-backing-arena-pairing --self-test: {total} case(s) OK")
    return 0


def self_test_quiet():
    """`self_test` with its report on stderr, for `--claims` whose stdout is data."""
    real, sys.stdout = sys.stdout, sys.stderr
    try:
        return self_test()
    finally:
        sys.stdout = real


def tracked(repo, *globs):
    out = subprocess.run(
        ["git", "ls-files", "-z", "--", *globs],
        capture_output=True, text=True, check=True, cwd=repo,
    ).stdout.split("\0")
    return [f for f in out if f]


def kconfig_defaults(kconfig):
    """{knob: default} for every SIZING knob `zephyr/Kconfig` declares."""
    out = {}
    for knob in SIZING_KNOBS:
        m = re.search(
            rf"^config\s+{knob}\s*$(.*?)(?=^config\s|\Z)", kconfig, re.M | re.S
        )
        if not m:
            continue
        d = re.search(r"^\s*default\s+(-?\d+)\s*$", m.group(1), re.M)
        if d:
            out[knob] = int(d.group(1))
    return out


def claims(repo, stating):
    """-> (claims, refusals) for `stating` = {rel conf: words}.

    A claim is (conf, words, board, width, cross_target); a refusal is
    (conf, reason)."""
    rows = tomllib.loads(
        (repo / "examples" / "fixtures.toml").read_text(errors="replace")
    ).get("fixture", [])
    shared = tracked(repo, *SHARED_FRAGMENT_GLOBS)
    out, refused = [], []

    descriptor = repo / ZEPHYR_PLATFORM_DESCRIPTOR
    if descriptor.is_file():
        for m in DESCRIPTOR_KNOB_RE.finditer(descriptor.read_text(errors="replace")):
            refused.append((
                ZEPHYR_PLATFORM_DESCRIPTOR,
                f"sets executor knob `{m.group(1)}` for every Zephyr image, so "
                f"no Zephyr image's default is the one the host measured",
            ))

    for rel, words in sorted(stating.items()):
        leaf, name = rel.rsplit("/", 1)
        building = [
            r for r in rows
            if r.get("dir") == leaf and name in (r.get("conf_files") or [])
        ]
        if not building:
            refused.append((rel, (
                "no examples/fixtures.toml row builds this conf, so nothing names "
                "the board -- and so the pointer width -- the stated backing is for"
            )))
            continue
        for row in building:
            board = row.get("board", "")
            if board not in BOARD_TARGETS:
                refused.append((rel, (
                    f"built for board `{board}`, which has no entry in "
                    f"BOARD_TARGETS: no pointer width and no measurement is "
                    f"known for it. Add one; do not guess."
                )))
                continue
            width, cross = BOARD_TARGETS[board]
            fragments = [f"{leaf}/{c}" for c in row.get("conf_files") or []]
            fragments += tracked(repo, f"{leaf}/boards/*.conf") + shared
            for frag in dict.fromkeys(fragments):
                path = repo / frag
                if not path.is_file():
                    continue
                for key, value in sizing_assignments(path.read_text(errors="replace")):
                    refused.append((rel, (
                        f"its `{board}` image merges {frag}, which sets "
                        f"{key}={value}: the executor default measured without "
                        f"that knob is not this image's, so the stated backing "
                        f"cannot be checked against it"
                    )))
            out.append((rel, words, board, width, cross))
    return out, refused


def board_toml_claims(repo):
    """-> (claims, refusals) for `[knobs.executor] backing_bytes` claims.

    Same shape as a conf claim — (source, words, board, width, cross) — so the
    consumers need no second code path.

    This claim is judged against the UNNARROWED default, and that is not an
    approximation: a board states ONE number, and units compiled with it do not
    all get the image's knob narrowing. Measured on threadx-linux (issue 1388),
    `nros-node` resolves defaults of 2917, 3626, 4494 and 11069 in one build —
    the last from the synthesised `nros_ws_runtime` umbrella, which is compiled
    per CARGO ROOT rather than per image. The claim has to cover the largest, so
    the right comparison is the same `ExecutorSizing::DEFAULT` every conf claim
    is checked against.
    """
    out, refused = [], []
    for path in sorted(repo.glob(BOARD_TOML_GLOB)):
        rel = path.relative_to(repo).as_posix()
        try:
            doc = tomllib.loads(path.read_text(errors="replace"))
        except Exception as exc:  # a descriptor this gate cannot read is a refusal
            refused.append((rel, f"could not be parsed as TOML: {exc}"))
            continue
        # RFC-0103 D6 — the rung is the top-level `[knobs]`, applying to every
        # `[[board]]` in the file. The per-entry `[board.knobs]` is retired
        # (phase-484 W8) and both parsers refuse it, so it is no rung here.
        top = doc.get("knobs")
        for board in doc.get("board", []):
            if not isinstance(board, dict):
                continue
            knobs = top if isinstance(top, dict) else {}
            stated = knobs.get("executor", {}).get("backing_bytes")
            if not isinstance(stated, int) or stated <= 0:
                continue  # absent derives, 0 declines — neither is a claim
            # The knob is BYTES (phase-581 W5); a claim is compared in words.
            words = stated // 8
            if rel not in BOARD_TOML_TARGETS:
                refused.append((rel, (
                    f"states {BOARD_BACKING_KEY}={words} and has no entry in "
                    f"BOARD_TOML_TARGETS: no pointer width is known for it, so "
                    f"nothing can say whether the claim is enough. Add one; do "
                    f"not guess."
                )))
                continue
            width, cross = BOARD_TOML_TARGETS[rel]
            out.append((rel, words, board.get("names", ["?"])[0], width, cross))
    return out, refused


def claim_half(repo, confs):
    """-> (claims, refusals, knob complaints) over the tracked `confs`."""
    stating = {}
    for rel in confs:
        path = repo / rel
        if not path.is_file():
            continue
        stated = last_int(BACKING_RE, path.read_text(errors="replace"))
        if stated is not None and stated > 0:
            stating[rel] = stated // 8  # bytes (phase-581 W5) -> words
    build_rs = (repo / "packages/core/nros-node/build.rs").read_text(errors="replace")
    complaints = classify(set(NAME_LITERAL_RE.findall(build_rs)))
    got, refused = claims(repo, stating)
    board_got, board_refused = board_toml_claims(repo)
    return got + board_got, refused + board_refused, complaints


def print_claims(repo, confs):
    """`--claims`: the TSV the two claim consumers read (see the docstring)."""
    got, refused, complaints = claim_half(repo, confs)
    kconfig = (repo / "zephyr" / "Kconfig").read_text(errors="replace")
    print(f"scanned\t{len(confs)}")
    for knob in SIZING_KNOBS:
        print(f"knob\t{knob}")
    for rung in BUILD_ENV_RUNGS:
        print(f"rung\t{rung}")
    for knob, default in sorted(kconfig_defaults(kconfig).items()):
        print(f"kconfig\t{knob}\t{default}")
    for conf, words, board, width, cross in got:
        print(f"claim\t{conf}\t{words}\t{board}\t{width}\t{cross or '-'}")
    for conf, reason in refused:
        print(f"refuse\t{conf}\t{reason}")
    for complaint in complaints:
        print(f"refuse\tpackages/core/nros-node/build.rs\t{complaint}")
    return 1 if (refused or complaints) else 0


def main():
    repo = Path(
        subprocess.run(
            ["git", "rev-parse", "--show-toplevel"],
            capture_output=True, text=True, check=True,
        ).stdout.strip()
    )
    if "--self-test" in sys.argv:
        return self_test()

    # Tracked files only -- a filesystem walk reaches build output and other
    # checkouts' worktrees (issues 1157/1166).
    confs = tracked(repo, "*.conf")

    if "--claims" in sys.argv:
        # Machine output for `just check node-std-tests` and the nros-node
        # claims test. The self-test still runs, on stderr, so a consumer never
        # reads claims from a parser that no longer parses.
        if self_test_quiet():
            return 1
        return print_claims(repo, confs)

    # On the NORMAL path too, never behind a flag: a negative control nobody
    # runs decays into a comment (AGENTS.md "a gate must run its own selftest").
    if self_test():
        return 1

    kconfig = (repo / "zephyr" / "Kconfig").read_text(errors="replace")
    declared = re.search(
        r"^config\s+NROS_EXECUTOR_BACKING_BYTES\s*$", kconfig, re.M
    ) is not None

    failures, paired = [], 0
    for rel in confs:
        path = repo / rel
        if not path.is_file():
            continue
        text = path.read_text(errors="replace")
        if BACKING_KEY not in text and BASE_MARKER not in text:
            continue
        if BACKING_KEY in text and not declared:
            failures.append(
                f"  {rel}: sets {BACKING_KEY}, which zephyr/Kconfig does not "
                f"declare — Kconfig ignores an assignment to an unknown symbol, "
                f"so the line reads as a decision and reaches nothing"
            )
            continue
        bad = check_conf(text)
        words = last_int(BACKING_RE, text)
        if not bad and words is not None and words > 0:
            paired += 1
        for complaint in bad:
            failures.append(f"  {rel}: {complaint}")

    # phase-448 W5 — the RUNG half, for the ports with no Kconfig. Every board
    # descriptor, not only the ones that state a rung: an unknown `platform =`
    # is a failure in itself, so that "this port needs nothing" can never be
    # confused with "nobody has looked at this port" (issue 1145's own history).
    boards = tracked(repo, "*/nros-board.toml", "nros-board.toml")
    rung_stated = 0
    for rel in boards:
        path = repo / rel
        if not path.is_file():
            continue
        text = path.read_text(errors="replace")
        platform = board_platform(text)
        if platform is not None and platform not in PORTS:
            failures.append(
                f"  {rel}: declares platform `{platform}`, which this gate's "
                f"PORTS ledger does not know. Add it with what is true of its "
                f"allocator — issue 1145 sat open for five weeks because "
                f"\"untouched\" and \"needs nothing\" looked identical"
            )
            continue
        bad = check_board_rung(rel, text)
        if not bad and last_int(RUNG_RE, text) is not None:
            rung_stated += 1
        for complaint in bad:
            failures.append(f"  {rel}: {complaint}")

    # The ThreadX pool site is checked whenever a ThreadX board states the rung:
    # the rung still sizes the `.bss` backing, and the pool must not subtract it
    # (issue 2624).
    threadx_stated = any(
        last_int(RUNG_RE, (repo / rel).read_text(errors="replace")) is not None
        and PORTS.get(board_platform((repo / rel).read_text(errors="replace")), {}).get("site")
        == "threadx"
        for rel in boards
        if (repo / rel).is_file()
    )
    if threadx_stated:
        pool = repo / THREADX_POOL_C
        fwd = repo / THREADX_FORWARDER
        for missing in (p for p in (pool, fwd) if not p.is_file()):
            failures.append(
                f"  {missing.relative_to(repo)}: a ThreadX board states "
                f"`{RUNG_KEY}` and this file — the one that is supposed to "
                f"subtract it — does not exist"
            )
        if pool.is_file() and fwd.is_file():
            for complaint in check_threadx_site(
                pool.read_text(errors="replace"), fwd.read_text(errors="replace")
            ):
                failures.append(f"  {complaint}")

    # issue 1284 — the claim half's STATIC refusals belong on the fast line too:
    # they are text facts, and a conf nothing can vouch for should be refused
    # on the pull request, not only where the measurement runs.
    got, refused, complaints = claim_half(repo, confs)
    refusals = [f"  {conf}: {reason}" for conf, reason in refused]
    refusals += [f"  packages/core/nros-node/build.rs: {c}" for c in complaints]

    if failures:
        print("check-executor-backing-arena-pairing: FAIL\n")
        print("\n".join(failures))
        print(
            "\nThe executor backing is a `.bss` static since phase-392 W6. A port\n"
            "whose allocator reservation is a fixed static must give the same\n"
            "bytes back (issues 1145/1171) -- on ThreadX through the stated\n"
            "rung. Zephyr's arm is retired (issue 1611): since issue 1324 Rust\n"
            "allocates from the nros heap, and picolibc's arena holds nothing\n"
            "the backing could be paired with. Whether a stated <words> MEETS\n"
            "the executor's default is `just check node-std-tests` (issue 1284)."
        )
        return 1

    if refusals:
        print("check-executor-backing-arena-pairing: FAIL (unverifiable claim)\n")
        print("\n".join(refusals))
        print(
            f"\nA conf stating {BACKING_KEY} claims the executor needs at most that\n"
            "many words. `just check node-std-tests` checks the claim against the\n"
            "MEASURED default, and can only do that for an image whose default is\n"
            "the one it measures. The claims above it cannot vouch for, so they\n"
            "fail here rather than pass unchecked (issue 1284)."
        )
        return 1

    print(
        "check-executor-backing-arena-pairing: OK "
        f"({paired} conf(s) state a backing, no arena paired with it (issue 1611); "
        f"{rung_stated} board(s) pair it through `{RUNG_KEY}`; "
        f"{len(got)} (conf, board) claim(s) attributed for node-std-tests; "
        f"{len(confs)} conf(s) + {len(boards)} board descriptor(s) scanned)"
    )
    # The ledger itself, so a reader can see WHICH ports are not checked here and
    # why, without opening the script. Silence would read as coverage.
    for name, port in sorted(PORTS.items()):
        if port["kind"] in ("rung", "kconfig"):
            continue
        print(f"  {name}: not checked here ({port['kind']}) — {port['why']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
