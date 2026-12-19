#!/usr/bin/env python3
"""A live-peer cell that has never produced a VERDICT — issue 1127, phase-433 W5.

`nros_tests::interop::CELLS` declares the cells whose subject is a LIVE ROS 2
peer. Phase-433 W4 closed "nothing can be AIMED at this cell"
(`check-interop-cell-runners`). This closes the half that outlives it:

    a `skip!` is not a verdict, and nothing distinguishes a cell that has
    skipped on every host since the day it was written from one that passes.

`_rewrite-skipped-junit` turns the skip into `<skipped>`, every consumer counts
that as not-a-failure, and the lane is green. Six checks surround such a cell
(`matrix_fixture_coverage.rs` G1-G5, plus W4's runner gate) and all six are
statements about DECLARATIONS. This is issue 0445's absorbing-verdict class one
level up: there a STALE fixture replaces the runtime's answer with a message
that explains itself, and 0444 hid behind it for exactly that long; here a green
tick does the same job. W1 measured what it costs — `graph_interop` had been
green since it was written, and the first time it was aimed at a live peer,
zenoh passed and Cyclone failed nine of twelve slots (issue 1137).

WHAT IS RECORDED, AND WHY ABSENCE IS THE DEFAULT

`.config/interop-verdicts.toml` holds one entry per cell that has actually
produced a result: date, the case names, pass or fail, the command, where it
ran, the observed output. **A cell with no entry has NEVER produced a verdict**,
and that is the default on purpose. A new cell needs no ledger line and starts
life honestly unproven; nothing can be satisfied by a cell that never runs,
which is the property the mechanism has to have. It also keeps the file out of
the merge queue's way: it holds only POSITIVE claims, written at most once per
cell — 17 edits ever, not one per pull request, so it is not the committed
generated file that serialised the queue in issues 0883/0884.

THE LOAD-BEARING RULE: A BINDING TEST IS NOT EVIDENCE

Every one of the eleven live-peer binaries also carries a test that calls
`interop::assert_test_bound` and nothing else (`cases_bound_to_interop_cells`
and its siblings). Those pass on any host, with no peer, forever. So "did this
binary produce a non-skip result" is TRUE for all eleven on a machine with no
ROS at all — which is why a junit-derived skip streak cannot work, and why an
entry citing only such a case is REFUSED here. Letting one count as evidence
would re-create, inside the mechanism, the exact defect it exists to catch.

A VERDICT BELONGS TO A CELL, NOT TO A BINARY (issue 1191)

Eleven binaries host nineteen cells, and four host more than one: `interop_e2e`
alone hosts five. This tool used to key everything on the BINARY, so every case
of `interop_e2e` was evidence — and counter-evidence — for all five of its
cells at once. Measured 2026-09-07: nine cases ran, eight passed and one failed
(issue 1190), and the four cells whose own cases had all passed were refused a
recording five times over, with the same message about someone else's case.

The map that fixes it is `interop::CASE_CELLS` — one row per case of a shared
binary, naming the cell it is evidence for (or `unowned(...)`, evidence for
none). It is AUTHORED, because nothing derives it: `ros2_action_e2e`'s two cells
are ONE coordinate and differ only by direction. What makes it trustworthy is
that `map_problems` checks it against the cases the binary really runs —
derived from `#[test]` / `#[rstest]` and rstest's own case naming — in both
directions, and `--record` refuses a junit carrying a case the map does not
name. Attribution by SUBSTRING (a cell id inside a case name) is deliberately
not done: they are different vocabularies, and it reads as working until a
rename.

WHAT THIS CANNOT DO

It cannot know that a hand-written entry is TRUE — only that it is well-formed,
names a real Runtime cell, and cites cases that exist in that cell's declared
test binary, are not binding-only, and belong to that cell rather than to a
sibling sharing its binary. `--record` is the honest path: it writes
an entry from a junit and refuses one in which the cell's binary only skipped.
Nor does it know when a verdict goes stale; a cell verified today can break
tomorrow, and only phase-433 W5's scheduled lane will say so. The age is
reported in days rather than expired, because an expiry over cells that only a
ROS-carrying lane can refresh would go red for every contributor and stay red
(CLAUDE.md: a uniformly-red lane has no signal capacity).

Usage::

    check-interop-verdicts.py                      # the gate
    check-interop-verdicts.py --report             # every cell, verdict or not
    check-interop-verdicts.py --after-run [JUNIT]  # one line at a sweep's tail
    check-interop-verdicts.py --record CELL --junit F --where TEXT [--issue N]
    check-interop-verdicts.py --self-test          # the negative controls
"""

from __future__ import annotations

import argparse
import contextlib
import datetime
import importlib.util
import io
import json
import functools
import re
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # python < 3.11
    import tomli as tomllib  # type: ignore

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
from population import require_population  # noqa: E402  phase-472 W4
import git_history  # noqa: E402  GitHub #6700: a closed issue main already answered
import issue_status as issue_resolver  # noqa: E402  phase-596 W11f: the one issue lookup
sys.path.insert(0, str(ROOT / "scripts" / "test"))
import skip_marker  # noqa: E402  GitHub #6580: one "is this quarantined" predicate
LEDGER = ROOT / ".config" / "interop-verdicts.toml"
TESTS_DIR = ROOT / "packages" / "testing" / "nros-tests" / "tests"
DEFAULT_JUNIT = ROOT / "target" / "nextest" / "default" / "junit.xml"

# The cell table has exactly one parser, in the sibling gate — the repo rule
# (`row_coord()` in fixtures-manifest.py is the canonical statement of it: a
# second derivation left 67 of 240 rows in no lane at all). Importing it also
# means a shape change in `interop.rs` fails ONE parser loudly rather than
# leaving this one quietly reading fewer rows.
_spec = importlib.util.spec_from_file_location(
    "_interop_cell_runners", ROOT / "scripts" / "check-interop-cell-runners.py"
)
_sib = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_sib)  # type: ignore[union-attr]

REQUIRED = ("cell", "date", "verdict", "tests", "run", "where", "evidence")
OPTIONAL = ("issue", "note", "excluded")
VERDICTS = ("pass", "fail")
DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
FN_RE = re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(")
USE_RE = re.compile(r"^\s*use\s[^;]*;", re.M)
ATTR_RE = re.compile(r"^\s*#!?\[[^\]]*\]", re.M)


class LedgerError(Exception):
    pass


def _fixture_rows():
    """scripts/lib/fixture_rows.py: the manifest with its DERIVED rows
    (check-fixture-row-readers)."""
    import sys as _s
    from pathlib import Path as _P

    _lib = str(_P(__file__).resolve().parent / "lib")
    if _lib not in _s.path:
        _s.path.insert(0, _lib)
    import fixture_rows

    return fixture_rows


def read_ledger(path: Path, *, required: bool) -> str:
    """The ledger's text. A MISSING tracked ledger is an error, never "".

    phase-472 W4: this read `LEDGER.read_text() if LEDGER.exists() else ""`,
    so deleting (or failing to check out) `.config/interop-verdicts.toml` read
    as an EMPTY ledger — 25 recorded verdicts erased, `live-peer.yml`'s
    membership gone, and the gate printing "OK — 0/28 … have ever produced a
    verdict". An empty ledger is a legitimate state only for a `--ledger`
    override (a self-test or demo creating one), which passes required=False.
    """
    if path.exists():
        return path.read_text(encoding="utf-8")
    if required:
        raise LedgerError(
            f"{_rel(path)} is MISSING. It is a tracked file, and a missing ledger\n"
            f"  is not an empty one: reading it as empty erases every recorded\n"
            f"  verdict and empties the live-peer lane that derives from it.\n"
            f"  Restore it:  git checkout -- {_rel(path)}"
        )
    return ""


def _rel(p: Path) -> str:
    """Repo-relative if it is inside the repo, else as given (`--ledger` demos)."""
    try:
        return str(p.resolve().relative_to(ROOT))
    except ValueError:
        return str(p)


# --- the cells -----------------------------------------------------------


def runtime_cells() -> list[dict]:
    """[{id, tier, test, line}] for every `Tier::Runtime` interop cell."""
    cells = _sib.parse_cells(_sib.INTEROP_RS.read_text(encoding="utf-8"))
    return [c for c in cells if c["tier"] == "Runtime"]


def test_sources(cells: list[dict]) -> dict[str, str | None]:
    """{test binary: source text or None if the file is gone}."""
    out: dict[str, str | None] = {}
    for c in cells:
        test = c["test"]
        if test is None or test in out:
            continue
        path = TESTS_DIR / f"{test}.rs"
        out[test] = path.read_text(encoding="utf-8") if path.is_file() else None
    return out


# --- which RUNNER a cell needs (phase-441 W4) ----------------------------
#
# `live-peer.yml` derives its membership from this ledger, so a cell joins the
# lane the moment a verdict is recorded. What does NOT follow is the RUNNER: a
# cell on a board needs that board's SDK, its cross toolchain and — off
# native_sim — an emulator, and the container the host cells run in has none of
# them.
#
# The ledger is the wrong place to say so. It records that a cell PASSED; what
# it takes to run one is a property of the cell's COORDINATE, which
# `interop::CELLS` already states. A `needs_qemu = true` field beside the
# verdict would be a second source for that fact, drifting the moment a cell
# moves board — the shape `row_coord()` exists to prevent. So the split is
# computed from the platform token, here, once.
#
# Two classes, and the vocabulary is deliberately NOT "on-target" (phase-441
# W5): `ZephyrNativeSim` is `native_sim/native/64`, whose sockets are the
# host's, and calling its lane on-target claims what the artifact does not
# support. The question this split actually asks is whether the cell's BOARD is
# the runner itself.
HOST_PLATFORM = "Linux"
RUNNERS = ("host", "board", "board-zephyr", "board-ci", "all")

# platform -> the CI image whose job can build and run its cells: `zephyr` is
# `nano-ros-zephyr-ci` (the Zephyr SDK, west), `ci` is `nano-ros-ci` (the ARM
# and RISC-V cross compilers with their libc, which the Zephyr image does not
# carry). A `board-<image>` runner selects one image's rows, so each image's
# job builds only what it can (issue 1758's FreeRTOS row: the Zephyr-image job
# refused `freertos`, correctly, and the board half had no verdict).
#
# A platform with a `BOARD_SCOPES` entry and no image here is an ERROR at
# selection time, for the reason that map gives: a row no job owns would run
# nowhere and report nothing.
BOARD_IMAGES: "dict[str, str]" = {
    "ZephyrNativeSim": "zephyr",
    "ZephyrQemuCortexM": "zephyr",
    "ZephyrNucleoF767zi": "zephyr",
    "FreertosMps2": "ci",
    "FreertosPosix": "ci",
    "NuttxArm": "ci",
    "NuttxRiscv": "ci",
    "ThreadxLinux": "ci",
    "ThreadxRiscv64": "ci",
    "QemuBaremetal": "ci",
}

# platform -> the `just setup <scope>` tokens that provision it, or None for a
# platform no lane can provision today.
#
# AUTHORED, because it is a judgement and not a lookup: `ZephyrQemuCortexM`
# needs the Zephyr SDK *and* an emulator, which no single existing table says.
# Two things keep it from drifting quietly — every token is checked against
# `scripts/build/scope.sh`'s own platform list (a renamed scope fails here), and
# a platform missing from this map is an ERROR rather than an empty scope set,
# so recording a verdict for a board nothing provisions tells the next person
# what to add instead of silently running nothing.
# Two roles, because they are two different questions and a board can answer
# them differently: `setup` provisions (the SDK, the cross toolchain, the
# emulator), `build` owns the fixtures the cells resolve. `ZephyrQemuCortexM`
# is provisioned by `zephyr` AND `qemu` and its fixtures are `zephyr`'s;
# collapsing the two would make the lane build QEMU's own baremetal fixtures to
# run a Zephyr cell.
BOARD_SCOPES: "dict[str, dict[str, tuple[str, ...]] | None]" = {
    "ZephyrNativeSim": {"setup": ("zephyr",), "build": ("zephyr",)},
    "ZephyrQemuCortexM": {"setup": ("zephyr", "qemu"), "build": ("zephyr",)},
    # phase-524 W4c -- the Renode twin: `just zephyr setup` provisions Renode
    # (`nros setup --tool renode`) with the rest of the scope, so no second
    # scope is named.
    "ZephyrNucleoF767zi": {"setup": ("zephyr",), "build": ("zephyr",)},
    "FreertosMps2": {"setup": ("freertos", "qemu"), "build": ("freertos",)},
    "FreertosPosix": {"setup": ("freertos",), "build": ("freertos",)},
    "NuttxArm": {"setup": ("nuttx", "qemu"), "build": ("nuttx",)},
    "NuttxRiscv": {"setup": ("nuttx", "qemu"), "build": ("nuttx",)},
    "ThreadxLinux": {"setup": ("threadx_linux",), "build": ("threadx_linux",)},
    "ThreadxRiscv64": {
        "setup": ("threadx_riscv64", "qemu"), "build": ("threadx_riscv64",),
    },
    "QemuBaremetal": {"setup": ("qemu",), "build": ("qemu",)},
    # Neither has a CI story in this tree (phase-441 "What this phase does NOT
    # promise"): the FVP is x86_64-only and maintainer-run, PX4-SITL is built by
    # no runner. `None` is not "no provisioning needed" — it is "decide, and
    # write the decision here".
    "Fvp": None,
    "Px4": None,
    # ESP32 is DORMANT (issue 1525): its `just` module is unmounted, so it has no
    # scope to provision or build through. Revive the two tuples with it.
    "Esp32Qemu": None,
}

# cell id -> the (env var, value) that narrows a scope's fixture build to the
# leaf THAT cell resolves.
#
# Needed because `just build zephyr` is the whole west lane, and the tree
# already says why that is not the answer (`just/zephyr-dev.just`, on this very
# cell: "running the whole west lane to reach one cell is not something anyone
# would type"). Nightly builds ONE zephyr example per job for the same reason.
#
# Keyed by CELL, because the leaf is a property of the cell and not of its
# board. A recorded board cell missing from here is an ERROR — the alternative
# is a lane that builds everything or builds nothing, and both were tried.
# The value is cross-checked against `examples/fixtures.toml`, so a renamed
# west build name fails here instead of silently narrowing to nothing.
BOARD_FIXTURE_NARROWING: "dict[str, tuple[str, str]]" = {
    "zephyr-qos-rust-zenoh": (
        "NROS_ZEPHYR_FIXTURE_FILTER", "build-ws-rs-qos-entry-zenoh",
    ),
    "zephyr-cortex-m-pubsub-c-zenoh": (
        "NROS_ZEPHYR_FIXTURE_FILTER", "build-cortex-m-c-talker-zenoh",
    ),
    # `NROS_FIXTURE_ID` narrows the workspace and compile-check stages of
    # `just build freertos` to this row. The single-node Rust examples are
    # built by `fixtures-build.sh`, which takes `--id` and says so, so those 8
    # rows still build (about 2 min warm, measured 2026-10-11).
    "freertos-mps2-pubsub-c-zenoh-n2r": (
        "NROS_FIXTURE_ID", "workspace-c-freertos",
    ),
    # phase-441 W6 — the slirp Cyclone guest, the same `just build freertos`
    # narrowed to its one workspace row.
    "freertos-an536-pubsub-cpp-cyclone-n2r": (
        "NROS_FIXTURE_ID", "workspace-cpp-mps3-an536-freertos-slirp",
    ),
    # Its fragmented leg (issue 0917): the same bringup's listener image.
    "freertos-an536-pubsub-cpp-cyclone-r2n": (
        "NROS_FIXTURE_ID", "workspace-cpp-mps3-an536-freertos-slirp-bulk",
    ),
}

FIXTURES_TOML = ROOT / "examples" / "fixtures.toml"

SCOPE_SH = ROOT / "scripts" / "build" / "scope.sh"


def known_scopes() -> set[str]:
    """The scope tokens `just setup <scope>` accepts, read from their source."""
    m = re.search(
        r'^_NROS_SCOPE_PLATFORMS="([^"]*)"',
        SCOPE_SH.read_text(encoding="utf-8"),
        re.M,
    )
    if not m:
        raise LedgerError(
            f"{_rel(SCOPE_SH)}: no `_NROS_SCOPE_PLATFORMS=\"...\"` line — the "
            f"scope vocabulary moved, and this tool validates BOARD_SCOPES "
            f"against it"
        )
    return set(m.group(1).split())


def runner_of(platform: str) -> str:
    """`host` if the cell runs on the runner itself, else `board`."""
    return "host" if platform == HOST_PLATFORM else "board"


def runs_on(platform: str, runner: str) -> bool:
    """Whether a cell on `platform` belongs to `runner`'s rows.

    `board-<image>` is a board cell whose platform `BOARD_IMAGES` gives to that
    image. A board platform with no image raises, naming it.
    """
    if runner == "all":
        return True
    if runner in ("host", "board"):
        return runner_of(platform) == runner
    if runner_of(platform) != "board":
        return False
    image = BOARD_IMAGES.get(platform)
    if image is None:
        raise LedgerError(
            f"a cell on `{platform}` has a recorded PASS, and BOARD_IMAGES in "
            f"scripts/check-interop-verdicts.py does not say which CI image's "
            f"job builds it — so no `board-<image>` job would run it"
        )
    return runner == f"board-{image}"


def scopes_for(platforms, role: str = "setup") -> list[str]:
    """The `just <role> <scope>` tokens these platforms need, sorted.

    Raises `LedgerError` naming the platform when the map has no answer — a
    lane that provisions nothing must say so, not run nothing.
    """
    known = known_scopes()
    out: set[str] = set()
    for plat in sorted(set(platforms)):
        if plat == HOST_PLATFORM:
            continue
        if BOARD_SCOPES.get(plat) is None:
            raise LedgerError(
                f"a cell on `{plat}` has a recorded PASS, and BOARD_SCOPES in "
                f"scripts/check-interop-verdicts.py does not say what provisions "
                f"it. Add the `just setup <scope>` tokens for that board (and "
                f"give the lane a runner that can) — an empty scope set would "
                f"run nothing and report green."
            )
        for tok in BOARD_SCOPES[plat][role]:
            if tok not in known:
                raise LedgerError(
                    f"BOARD_SCOPES maps `{plat}` to scope `{tok}`, which is not a "
                    f"scope token in {_rel(SCOPE_SH)} ({' '.join(sorted(known))})"
                )
            out.add(tok)
    return sorted(out)


# Which narrowing keys are a REGEX, so that several cells' values can be joined
# into ONE build pass as an alternation. Every other key is an EXACT value
# (`NROS_FIXTURE_ID` names one row), and several cells sharing it need one build
# pass EACH: joined with `|` it named a row nobody has, and the board-ci job
# stopped in its build every night once a second FreeRTOS cell was recorded
# (run 39721379635, issue 1758). `scripts/ci/live-peer-board-build.sh` runs a
# repeated key as one pass per value.
NARROWING_REGEX_KEYS = frozenset({"NROS_ZEPHYR_FIXTURE_FILTER"})


def narrowing_for(ids) -> list[str]:
    """`KEY=value` lines narrowing a fixture build to these cells' leaves.

    Several cells sharing a REGEX key (`NARROWING_REGEX_KEYS`) are joined with
    `|`, since an alternation is a regex's union. An exact key gets one line per
    distinct value, and the build runs once per value.
    """
    fixtures = FIXTURES_TOML.read_text(encoding="utf-8")
    merged: dict[str, list[str]] = {}
    for cid in sorted(set(ids)):
        if cid not in BOARD_FIXTURE_NARROWING:
            raise LedgerError(
                f"`{cid}` has a recorded PASS on a board runner and "
                f"BOARD_FIXTURE_NARROWING in scripts/check-interop-verdicts.py "
                f"does not say which fixture leaf it resolves. Add it — the lane "
                f"would otherwise build every leaf of that scope (hours) or none "
                f"of them (a green over nothing)."
            )
        key, value = BOARD_FIXTURE_NARROWING[cid]
        if value not in fixtures:
            raise LedgerError(
                f"BOARD_FIXTURE_NARROWING[{cid}] narrows to `{value}`, which "
                f"appears nowhere in {_rel(FIXTURES_TOML)} — a renamed leaf "
                f"would narrow the build to nothing and read as done"
            )
        merged.setdefault(key, []).append(value)
    out = []
    for k, v in sorted(merged.items()):
        if k in NARROWING_REGEX_KEYS:
            out.append(f"{k}={'|'.join(sorted(set(v)))}")
        else:
            out.extend(f"{k}={x}" for x in sorted(set(v)))
    return out


# Which `fixtures-build.sh linux <lang> <rmw>` the HOST cells need, DERIVED from
# their coordinates. The lane used to name three builds by hand; the C Cyclone
# cells joined the ledger when phase-433 W3 corrected that half to C and the list
# never followed, so they skipped for fixtures no step built — and the XRCE cells
# would have been next, once their Agent ran (run 34497290149). Only pairs the
# manifest has rows for are emitted, read through the ONE row-coordinate
# computation (`fixtures-manifest.py coords` / `row_coord()`), never re-derived.
HOST_BUILD_LANG = {"Rust": "rust", "C": "c", "Cpp": "cpp"}
HOST_BUILD_RMW = {"Zenoh": "zenoh", "Cyclonedds": "cyclonedds", "Xrce": "xrce"}
MANIFEST_PY = ROOT / "scripts" / "build" / "fixtures-manifest.py"


def _linux_fixture_pairs() -> set:
    """(lang, rmw) of every `fixture` row on `linux`, from the manifest itself."""
    out = subprocess.run(
        [sys.executable, str(MANIFEST_PY), "coords"], capture_output=True, text=True
    )
    if out.returncode != 0:
        raise LedgerError(
            f"{_rel(MANIFEST_PY)} coords failed (exit {out.returncode}): "
            f"{out.stderr.strip()[:200]}"
        )
    pairs = set()
    for line in out.stdout.splitlines():
        f = line.split("\x1f")
        if len(f) >= 4 and f[0] == "fixture" and f[1] == "linux":
            pairs.add((f[2], f[3]))
    if not pairs:
        raise LedgerError(
            f"{_rel(MANIFEST_PY)} coords listed no linux fixture rows — refusing "
            f"to derive an empty build set, which would build nothing and read "
            f"as done"
        )
    return pairs


def host_builds_for(cells, ids) -> list[str]:
    """`linux <lang> <rmw>` lines, one per pair these HOST cells run on."""
    by_id = {c["id"]: c for c in cells}
    have = _linux_fixture_pairs()
    out: set[str] = set()
    for cid in sorted(set(ids)):
        c = by_id[cid]
        if runner_of(c["platform"]) != "host":
            continue
        lang = HOST_BUILD_LANG.get(c["lang"])
        rmw = HOST_BUILD_RMW.get(c["rmw"])
        if lang is None or rmw is None:
            raise LedgerError(
                f"`{cid}` is a host cell on ({c['lang']}, {c['rmw']}), which "
                f"HOST_BUILD_LANG / HOST_BUILD_RMW do not map to a fixtures-build.sh "
                f"token — add it; an unmapped pair would build nothing and the "
                f"cell would skip"
            )
        if (lang, rmw) in have:
            out.add(f"linux {lang} {rmw}")
    return sorted(out)


# Which `[[compile_check_fixture]]` rows the HOST cells' tests consume — the
# half `host_builds_for` cannot see. `fixtures-build.sh linux <lang> <rmw>`
# builds `[[fixture]]` rows only, so a cell whose test resolves a compile-check
# artifact (`cpp_multi_node_entry` -> `cpp_robot_entry`, a cmake workspace
# template) failed `FixtureNotBuilt` on every live-peer run (2026-10-06, run
# 37413064249) and was reported as a regression of a cell with a recorded PASS.
# DERIVED from the test source: a row id that the test file names as a quoted
# string literal is a row it resolves. A false match costs one extra build; a
# missed one is that red, so the reading errs toward building.
def _table_ids(table: str) -> set[str]:
    data = _fixture_rows().load_manifest(FIXTURES_TOML)
    return {r["id"] for r in data.get(table, []) if "id" in r}


def _compile_check_ids() -> set[str]:
    return _table_ids("compile_check_fixture")


NROS_TESTS_SRC = ROOT / "packages" / "testing" / "nros-tests" / "src"
_FN = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)", re.M)


_BRACE = re.compile(r"[{}]")
_CFG_TEST_MOD = re.compile(r"#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{")


def _strip_cfg_test_mods(text: str) -> str:
    """`text` without its `#[cfg(test)] mod … { … }` blocks.

    A unit test inside the nros-tests library is not a helper any test binary
    calls, but its functions have ordinary names: `evidence.rs`'s test fixture
    `fn row()` names `threadx-linux-c-zenoh-talker`, and every cell test that
    says `row` then "reached" it, so live-peer's host job tried to build a
    threadx-linux row as `linux` and stopped (run 45110360962). Braces are
    matched by count, which a brace inside a string can fool; that errs toward
    keeping text, i.e. toward naming more rows, never fewer.
    """
    out, pos = [], 0
    for m in _CFG_TEST_MOD.finditer(text):
        if m.start() < pos:
            continue
        # Count braces brace to brace, not character by character (~12 s of
        # this gate's CPU): the same count, ending just past the one that
        # closes the module.
        depth, i = 1, len(text)
        for b in _BRACE.finditer(text, m.end()):
            depth += 1 if b.group() == "{" else -1
            if not depth:
                i = b.end()
                break
        if depth:  # unbalanced: keep the rest rather than guess
            break
        out.append(text[pos:m.start()])
        pos = i
    out.append(text[pos:])
    return "".join(out)


@functools.lru_cache(maxsize=None)
def _helper_bodies(src_dir: Path = NROS_TESTS_SRC) -> dict[str, str]:
    """{fn name: its text} for every function in the nros-tests library.

    A test reaches most fixtures through a helper
    (`build_native_workspace_rust_qos_entry()` names
    `"workspace-features-rust-qos"` in ITS body, not the test's), so the
    derivation has to follow that one hop. A body is the text from one `fn`
    to the next — coarse, and it errs toward naming MORE rows, which costs a
    build; naming fewer costs the red this exists to prevent.

    Read once per run: ~70 derivations ask, and every caller only reads it.
    """
    # The sources are TRACKED, so ask the index, never walk the tree
    # (`check-no-tracked-file-find`).
    listed = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "-z", "--", str(src_dir.relative_to(ROOT))],
        capture_output=True, text=True, check=True,
    ).stdout
    out: dict[str, str] = {}
    for f in sorted(ROOT / p for p in listed.split("\0") if p.endswith(".rs")):
        if not f.is_file():  # tracked, but deleted in this worktree
            continue
        text = _strip_line_comments(_strip_cfg_test_mods(f.read_text(encoding="utf-8")))
        marks = list(_FN.finditer(text))
        for i, m in enumerate(marks):
            end = marks[i + 1].start() if i + 1 < len(marks) else len(text)
            out[m.group(1)] = out.get(m.group(1), "") + text[m.start():end]
    return out


_IDENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")

# Issue 3001 — a whole-line `//` or `///` comment. A row id or an example
# directory named in prose (`/// e.g. "linux/rust/talker"`) is not a resolve,
# and counting it made every test that reached `build_dir` derive the Rust
# talker's rows. Only WHOLE-line comments go: a `//` inside a string literal
# (`"tcp://..."`) is never at the start of a line.
_LINE_COMMENT = re.compile(r"^[ \t]*//[^\n]*$", re.M)


def _strip_line_comments(text: str) -> str:
    return _LINE_COMMENT.sub("", text)


# Issue 3001 — what a body CALLS, for the transitive reach: a free-function
# call (`name(`, `path::name(`, `name::<T>(`), never a method (`.stop()`),
# plus an rstest fixture parameter (`xrce_listener_binary: PathBuf`), which
# rstest calls for the test. Every identifier was the call graph before, so
# helpers named `stop`, `create`, `value` or `main` linked a test to the whole
# fixture resolver, and a lifecycle-pair cell derived 16 leaf rows it never
# launches.
_CALL_SITE = re.compile(r"(?<![.\w])([A-Za-z_]\w*)\s*(?:::<[^()]*?>)?\s*\(")
_FIXTURE_PARAM = re.compile(r"\b([a-z_]\w*)\s*:\s*(?:std::path::)?PathBuf\b")


def _calls_in(text: str) -> "set[str]":
    return set(_CALL_SITE.findall(text)) | set(_FIXTURE_PARAM.findall(text))


def _one_hop(text: str, helpers: "dict[str, str]") -> str:
    """`text` plus the body of every helper it names. A helper name is an
    identifier, so naming one is an identifier token of `text` -- the same
    test as a `\\b<name>\\b` search, at one tokenisation instead of a regex
    per helper (that was 100,000 searches, 30 s, per invocation)."""
    named = set(_IDENT.findall(text))
    return text + "".join(body for name, body in helpers.items() if name in named)


def host_rows_for(cells, ids, known, read=None, helpers=None) -> list[str]:
    """Row ids (from `known`) the HOST cells' test binaries resolve.

    Named directly as a quoted literal in the test file, or by a nros-tests
    helper the test calls by name.
    """
    by_id = {c["id"]: c for c in cells}
    read = (lambda t: (TESTS_DIR / f"{t}.rs").read_text()) if read is None else read
    helpers = _helper_bodies() if helpers is None else helpers
    out: set[str] = set()
    for test in sorted({by_id[c]["test"] for c in set(ids)
                        if c in by_id and runner_of(by_id[c]["platform"]) == "host"}):
        try:
            text = read(test)
        except OSError:
            continue
        reached = _one_hop(text, helpers)
        out |= {i for i in known if f'"{i}"' in reached}
    return sorted(out)


def host_compile_checks_for(cells, ids, known=None, read=None, helpers=None) -> list[str]:
    """Compile-check row ids the HOST cells' test binaries resolve."""
    known = _compile_check_ids() if known is None else known
    return host_rows_for(cells, ids, known, read, helpers)


# The workspace rows the host cells resolve — issue: live-peer's host job built
# EVERY native workspace row (`just linux build-workspace-fixtures`, 121 rows)
# for a membership that reaches a handful, and filled a 146 G disk with 111 G
# free after the reclaim (run 37883358718, 2026-10-09).
def host_workspace_fixtures_for(cells, ids, known=None, read=None, helpers=None,
                                pairs=None, leaves=None) -> list[str]:
    known = _table_ids("workspace_fixture") if known is None else known
    pairs = _linux_pair_rows() if pairs is None else pairs
    leaves = _linux_migrated_leaf_rows() if leaves is None else leaves
    out = set(host_rows_for(cells, ids, known, read, helpers))
    out |= _leaf_rows_named(cells, ids, leaves, read, helpers)
    out |= _pair_rows_named(cells, ids, pairs, read, helpers)
    return sorted(out)


# Issue 2383 — phase-535 W4 (RFC-0122 D1) moved the linux example PAIRS out of
# `[[fixture]]` leaves into images of the workspace behaviour bringups, so
# `fixtures-build.sh linux <lang> <rmw>` (`host_builds_for`) stopped building
# them, and no test names a pair row's id as a literal (they resolve through
# `nros_tests::fixtures::workspace_image`, which COMPUTES it). The two halves
# above therefore both missed the pair images, and live-peer's bridge and C
# Cyclone cells came up UNMET every night from 2026-11-07.
#
# By NAME only, read from the manifest, never a hand list: a resolver call the
# cell's test makes, or a helper it reaches TRANSITIVELY (an rstest fixture
# argument such as `xrce_listener_binary` reaches `linux_pair_image` two
# helpers down). A cell may resolve a pair image OFF its own coordinate (the
# Rust/Zenoh bridge cell's Cyclone listener is `linux/c/listener`). A variable
# argument is a wildcard: it errs toward building, which costs a build; a
# missed row costs the red.
#
# Issue 3001 — there was a second rule, by COORDINATE: a host cell on
# (lang, rmw) got every linux pair image of that pair, as
# `fixtures-build.sh linux <lang> <rmw>` built before the move. It stood in
# for the resolver spellings the name rule could not read, and it supplied 47
# of the 97 rows the host job built on 2026-11-27, of which 6 were used in
# three green runs. Those 6 are read by name now, and the post-run
# `--check-resolved` refuses any row a run resolves that was not derived.
PAIR_BRINGUPS = ("src/pubsub_bringup", "src/service_bringup", "src/action_bringup")
# Issue 3001 — the three shapes a test (or a helper it reaches) asks for a pair
# image in. Each argument is a string literal or, for anything else, a
# wildcard. The RMW is any path ending `Rmw::<Variant>` (`Rmw::Xrce`,
# `fixtures::Rmw::Cyclonedds`, `FixtureRmw::Cyclonedds`); a call spread over
# several lines may end in a trailing comma.
_ARG = r'(?:"(?P<{n}>[\w-]+)"|[A-Za-z_][\w.]*)'
_RMW_ARG = r'(?:(?:\w+::)*\w*Rmw::(?P<rmw>\w+)|[A-Za-z_][\w.]*)'
_CALL_END = r'\s*,?\s*\)'
_PAIR_CALLS = (
    # linux_pair_image("<lang>", "<role>", Rmw::<R>)
    re.compile(r'linux_pair_image\(\s*' + _ARG.format(n="lang") + r'\s*,\s*'
               + _ARG.format(n="role") + r'\s*,\s*' + _RMW_ARG + _CALL_END),
    # build_native_<lang>_example_rmw("<role>", <binary>, Rmw::<R>)
    re.compile(r'build_native_(?P<lang>rust|c|cpp)_example_rmw\(\s*'
               + _ARG.format(n="role") + r'\s*,\s*[^,()]+,\s*' + _RMW_ARG + _CALL_END),
    # build_example[_cmake]_rmw("linux/<lang>/<role>", <binary>, Rmw::<R>)
    re.compile(r'build_example(?:_cmake)?_rmw\(\s*"linux/(?P<lang>rust|c|cpp)/(?P<role>[\w-]+)"'
               r'\s*,\s*[^,()]+,\s*' + _RMW_ARG + _CALL_END),
)


def _linux_pair_rows(rows=None) -> "list[dict]":
    """[{id, lang, rmw, role}] for every linux pair image in the manifest."""
    if rows is None:
        rows = _fixture_rows().load_manifest(FIXTURES_TOML).get("workspace_fixture", [])
    out = []
    for r in rows:
        if r.get("platform") != "linux" or r.get("bringup") not in PAIR_BRINGUPS:
            continue
        image, rmw = r.get("image", ""), r.get("rmw", "zenoh")
        if not image.startswith("linux_"):
            continue
        role = image[len("linux_"):]
        if rmw != "zenoh" and role.endswith(f"_{rmw}"):
            role = role[: -len(rmw) - 1]
        out.append({"id": r["id"], "lang": r.get("lang"), "rmw": rmw,
                    "role": role.replace("_", "-")})
    return out


# phase-531 W6 / phase-535 W6 — the same move one level down: a linux leaf
# (`examples/linux/<lang>/<role>`, a `packages/testing` bin) that
# `nros dev migrate-bringup` turned into a one-package workspace becomes
# `[[workspace_fixture]]` rows, so `fixtures-build.sh linux <lang> <rmw>` stops
# building it and the live-peer bridge cells came up UNMET for the linux Rust
# talker (run 42911987237, after #3473). A migrated row is any linux workspace
# row outside `examples/workspaces/` -- those are the language workspaces,
# reached by the pair and named-id rules above.
#
# By NAME, not by coordinate (B16). The coordinate rule gave a host cell on
# (lang, rmw) EVERY migrated leaf of that pair -- 80 of the 141 rows the host
# job built on 2026-11-23, 74 of them reached by nothing else -- because the
# leaf build it replaced was one build per pair. A test resolves a migrated
# leaf through its DIRECTORY (`migrated_leaf::select` keys on it, called from
# `build_example*`), so a row is derived when that directory is spelled in the
# test or in any helper it reaches: in full, without its `examples/` prefix
# (`build_example_cmake_rmw("linux/cpp/talker", ...)`), or without the
# nros-tests prefix (`bins/int32-sink`). Helpers are followed TRANSITIVELY here
# (`_reached`), unlike the one-hop id rule, because a leaf directory sits in
# the resolver at the bottom of a chain of `build_*` wrappers. A row this
# misses is refused after the run by `--check-resolved` (the evidence ledger
# names every workspace row a test resolved), never a silent drop.
def _linux_migrated_leaf_rows(rows=None) -> "list[dict]":
    """[{id, lang, rmw, dir}] for every migrated linux leaf row in the manifest."""
    if rows is None:
        rows = _fixture_rows().load_manifest(FIXTURES_TOML).get("workspace_fixture", [])
    return [
        {"id": r["id"], "lang": r.get("lang"), "rmw": r.get("rmw", "zenoh"),
         "dir": r.get("dir", "")}
        for r in rows
        if r.get("platform") == "linux"
        and not r.get("dir", "").startswith("examples/workspaces/")
    ]


def _pair_rows_named(cells, ids, pairs, read=None, helpers=None) -> set[str]:
    by_id = {c["id"]: c for c in cells}
    read = (lambda t: (TESTS_DIR / f"{t}.rs").read_text()) if read is None else read
    helpers = _helper_bodies() if helpers is None else helpers
    out: set[str] = set()
    for test in sorted({by_id[c]["test"] for c in set(ids)
                        if c in by_id and runner_of(by_id[c]["platform"]) == "host"}):
        try:
            text = read(test)
        except OSError:
            continue
        reached = _reached(text, helpers)
        for rx in _PAIR_CALLS:
            for m in rx.finditer(reached):
                g = m.groupdict()
                rmw = g.get("rmw") and HOST_BUILD_RMW.get(g["rmw"], g["rmw"].lower())
                out |= {p["id"] for p in pairs
                        if (g.get("lang") is None or p["lang"] == g["lang"])
                        and (g.get("role") is None or p["role"] == g["role"])
                        and (rmw is None or p["rmw"] == rmw)}
    return out


# B16 — the most workspace rows the host cells may derive (`self_test`).
HOST_WORKSPACE_ROWS_CEILING = 74

_CALLS: "dict[int, dict[str, set[str]]]" = {}


def _reached(text: str, helpers: "dict[str, str]") -> str:
    """`text` plus the body of every helper it reaches, TRANSITIVELY.

    The call graph is the helpers each body CALLS (`_calls_in`), so a whole
    closure costs one scan per body (cached per helper table).
    """
    names = set(helpers)
    text = _strip_line_comments(text)
    calls = _CALLS.get(id(helpers))
    if calls is None or set(calls) != names:
        calls = _CALLS[id(helpers)] = {
            n: _calls_in(b) & names for n, b in helpers.items()}
    seen = _calls_in(text) & names
    todo = list(seen)
    while todo:
        for c in calls[todo.pop()] - seen:
            seen.add(c)
            todo.append(c)
    return text + "".join(helpers[n] for n in sorted(seen))


_NROS_TESTS_PREFIX = "packages/testing/nros-tests/"


def _leaf_spellings(d: str) -> "list[str]":
    """The ways a test names a migrated leaf directory (see above)."""
    forms = [d]
    for prefix in ("examples/", _NROS_TESTS_PREFIX):
        if d.startswith(prefix):
            forms.append(d[len(prefix):])
    return forms


# A path-shaped run of characters, maximal on both sides, so
# `linux/rust/talker` never matches inside `linux/rust/talker-rtic` or
# `examples/threadx-linux/rust/talker`: one pass over the text, then set
# membership, instead of a search per directory.
_PATHISH = re.compile(r"[\w./-]+")


def _leaf_rows_named(cells, ids, leaves, read=None, helpers=None) -> set[str]:
    by_id = {c["id"]: c for c in cells}
    read = (lambda t: (TESTS_DIR / f"{t}.rs").read_text()) if read is None else read
    helpers = _helper_bodies() if helpers is None else helpers
    form_dir = {f: d for d in {l["dir"] for l in leaves if l["dir"]}
                for f in _leaf_spellings(d)}
    out: set[str] = set()
    for test in sorted({by_id[c]["test"] for c in set(ids)
                        if c in by_id and runner_of(by_id[c]["platform"]) == "host"}):
        try:
            text = read(test)
        except OSError:
            continue
        reached = _reached(text, helpers)
        dirs = {form_dir[w] for w in set(_PATHISH.findall(reached)) if w in form_dir}
        out |= {l["id"] for l in leaves if l["dir"] in dirs}
    return out


def resolved_rows_outside(evidence_dir: Path, derived: "set[str]") -> "list[str]":
    """`row (test)` for every workspace row the evidence ledger in
    `evidence_dir` says a test resolved that `derived` does not hold.

    The ledger line is written at the resolver's lane check, BEFORE the binary
    is looked for, so a row the derivation dropped is still named here.
    """
    out = set()
    for f in sorted(evidence_dir.glob("*.jsonl")):
        for line in f.read_text(encoding="utf-8").splitlines():
            try:
                o = json.loads(line)
            except ValueError:
                continue
            if o.get("kind") == "workspace_fixture" and o.get("row") not in derived:
                out.add(f'{o.get("row")} ({o.get("binary") or "?"}::{o.get("test") or "?"})')
    return sorted(out)


# Issue 1800 — ROS 2 tests that are not interop cells. Tiers 1, 2 and the
# nightly declare `NROS_TEST_UNCLAIMED=ros2`, so a test that calls
# `lane_scope::require_ros2_claimed()` runs only in a lane that claims ROS 2.
# Live-peer is that lane, but its membership is the ledger, and a test with no
# peer and no direction is not an `interop::CELLS` row. Each entry here is
# `(binary, case)`: the host job builds what the case resolves
# (`--host-compile-checks`), runs it (`--filters`) and asserts it produced a
# result (`--assert-ran`), beside the cells. No ledger verdict: the case was
# never an interop measurement, so a red is a red, not a regression.
#
# `cyclone_slirp_pair` needs unprivileged user + network namespaces and a TUN
# device. The SELF-HOSTED runner container (`--cap-drop ALL`) refuses them on
# purpose, but this lane's host job runs on a GitHub-hosted VM, where its
# container is started with `seccomp=unconfined` and `/dev/net/tun` instead
# (live-peer.yml, issue 1800). Its guest is the `cyclone_slirp_guest`
# compile-check row, which `--host-compile-checks` derives from the test source.
HOST_ROS2_TESTS: "list[tuple[str, str]]" = [
    ("workspace_shadowing", "workspace_std_msgs_shadows_ament_in_consumer_binary"),
    ("cyclone_slirp_pair", "a_tag_isolated_host_profile_reaches_a_slirp_guest_and_nothing_else"),
]


def host_ros2_tests(runner: str) -> "list[tuple[str, str]]":
    """The declared non-cell ROS 2 cases this runner owns (host and all)."""
    return list(HOST_ROS2_TESTS) if runner in ("host", "all") else []


def _host_ros2_pseudo_cells() -> list[dict]:
    """The declared tests, shaped like host cells so the fixture derivation
    (`host_rows_for`) reads their sources the same way it reads a cell's."""
    return [
        {"id": f"ros2-test:{b}", "platform": HOST_PLATFORM, "test": b}
        for b in sorted({b for b, _ in HOST_ROS2_TESTS})
    ]


def assert_ros2_tests_ran(junit_dir: Path, runner: str) -> int:
    """Did every declared ROS 2 test produce a pass or a fail? 0 yes, 3 no.

    Same rule as `assert_ran`: a skip is not a result. A failure is reported
    by the recipe's junit count, not here.
    """
    missing: list[str] = []
    for b, case in host_ros2_tests(runner):
        got = [o for _, n, o in junit_cases(junit_dir / f"{b}.xml", {b})
               if n.split("::")[-1] == case]
        if not got or got == ["skip"] * len(got):
            missing.append(f"{b}::{case} — " + ("skipped" if got else "no result in the junit"))
    if not missing:
        n = len(host_ros2_tests(runner))
        if n:
            print(f"Every declared ROS 2 test produced a result ({n} of {n}).")
        return 0
    print("Declared ROS 2 test(s) produced NO result in this run:")
    for m in missing:
        print(f"  {m}")
    return 3


def in_runner(cells: list[dict], ids, runner: str) -> list[str]:
    """The subset of `ids` whose cell runs on `runner` (`all` keeps every id).

    An id the cell table no longer names is dropped, for the reason
    `--list-passing` already gives: that is the ledger gate's problem, and
    crashing the regression lane over it helps nobody.
    """
    by_id = {c["id"]: c for c in cells}
    return [
        c for c in ids
        if c in by_id and runs_on(by_id[c]["platform"], runner)
    ]


# --- which cases can be EVIDENCE ----------------------------------------


def fn_bodies(src: str) -> dict[str, str]:
    """{fn name: its `{...}` body} for every function in a Rust source."""
    cat = _sib.categorize(src)
    out: dict[str, str] = {}
    for m in FN_RE.finditer(src):
        if cat[m.start()] != _sib.CODE:
            continue
        try:
            close = _sib._match(src, cat, m.end() - 1, ")")
        except ValueError:
            continue
        brace = src.find("{", close)
        if brace < 0:
            continue
        # `fn f() -> T;` in a trait — a declaration, not a body.
        if ";" in src[close + 1 : brace]:
            continue
        try:
            end = _sib._match(src, cat, brace, "}")
        except ValueError:
            continue
        out[m.group(1)] = src[brace : end + 1]
    return out


def is_binding_only(body: str) -> bool:
    """Does this body do NOTHING but bind the test to `interop::CELLS`?

    `cases_bound_to_interop_cells` (params, qos_override_e2e, and seven more) is
    a `use` line and one `assert_test_bound(...)` call. It needs no fixture, no
    peer and no ROS, so it PASSES on every host — which is exactly why it may
    not be cited as evidence that a cell met a peer.

    The test is "nothing else is here", not "no `skip!` is here": `graph_interop`
    and `interop_e2e` call `assert_test_bound` INSIDE the real case, and reading
    a keyword out of the body would drop the only cases those binaries have.
    """
    if "assert_test_bound" not in body:
        return False
    rest = "".join(
        " " if k != _sib.CODE else ch for ch, k in zip(body, _sib.categorize(body))
    )
    rest = ATTR_RE.sub(" ", USE_RE.sub(" ", rest))
    while True:
        at = rest.find("assert_test_bound")
        if at < 0:
            break
        # Take the whole path with it (`nros_tests::interop::assert_test_bound`),
        # or the leading `interop::` is what is left over and every binding test
        # reads as "does something else too".
        while at and (rest[at - 1].isalnum() or rest[at - 1] in "_:"):
            at -= 1
        cat = _sib.categorize(rest)
        paren = rest.find("(", at)
        if paren < 0:
            break
        try:
            close = _sib._match(rest, cat, paren, ")")
        except ValueError:
            break
        semi = rest.find(";", close)
        rest = rest[:at] + rest[(semi + 1 if semi >= 0 else close + 1) :]
    return not rest.strip(" \t\r\n{}")


def evidence_cases(src: str) -> tuple[set[str], set[str]]:
    """(every fn, the binding-only ones) for one test source."""
    bodies = fn_bodies(src)
    return set(bodies), {n for n, b in bodies.items() if is_binding_only(b)}


def base_case(name: str) -> str:
    """`interop::case_3_zenoh_service` -> `interop`. rstest names its cases
    under the parent fn, and only the parent appears in the source."""
    return name.split("::", 1)[0].strip()


# --- which cases a binary actually RUNS (issue 1191) ---------------------

ATTR_OPEN = re.compile(r"#!?\[")
FN_DECL = re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*[(<]")
# `#[case::zenoh_pubsub_nano_to_ros2(...)]` and the undescribed `#[case(...)]`.
CASE_ATTR = re.compile(r"^#\[case(?:::([A-Za-z_][A-Za-z0-9_]*))?\s*\(", re.S)
TEST_ATTR = re.compile(r"^#\[(test|rstest)\b")
# rstest's matrix axis. It names cases `f::case_1::axis_1_value`, which this
# derivation does not model — raise rather than emit a name that is wrong.
VALUES_ATTR = re.compile(r"^#\[values\s*\(")


def _attributes(src: str, cat: list[int]) -> list[tuple[int, int, str]]:
    """(start, end, text) for every attribute at CODE — nesting-aware."""
    out = []
    for m in ATTR_OPEN.finditer(src):
        if cat[m.start()] != _sib.CODE:
            continue
        close = _sib._match(src, cat, m.end() - 1, "]")
        out.append((m.start(), close + 1, src[m.start() : close + 1]))
    return out


def source_cases(src: str, test: str) -> list[str]:
    """The junit case names `<test>.rs` runs, in source order.

    A plain `#[test] fn f` is `f`; an `#[rstest]` with `#[case::<desc>(...)]`
    attributes is `f::case_<n>_<desc>`, `n` left-zero-padded to the width of the
    case count — that is rstest 0.24's own `format_case_name`, not a convention
    of ours, and the recorded ledger entries (`interop::case_2_…`) are what it
    produces. An `#[rstest]` with no cases is a plain `f`.

    DERIVED, not authored: it is what makes `interop::CASE_CELLS` checkable — a
    renamed or added case turns the gate red instead of silently dropping or
    inventing evidence (issue 1191). A shape it cannot name raises.
    """
    cat = _sib.categorize(src)
    attrs = _attributes(src, cat)
    out: list[str] = []
    for m in FN_DECL.finditer(src):
        if cat[m.start()] != _sib.CODE:
            continue
        block: list[str] = []
        cursor = m.start()
        for start, end, text in reversed(attrs):
            if end > cursor:
                continue
            # Only comments and whitespace may sit between an attribute and
            # what it decorates; anything else ends the block.
            gap = "".join(
                " " if cat[k] != _sib.CODE else src[k] for k in range(end, cursor)
            )
            if gap.strip():
                break
            block.append(text)
            cursor = start
        block.reverse()
        if not any(TEST_ATTR.match(b) for b in block):
            continue
        fn = m.group(1)
        line = src.count("\n", 0, m.start()) + 1
        if any(VALUES_ATTR.match(b) for b in block):
            raise _sib.ParseError(
                f"{test}.rs:{line}: `fn {fn}` carries `#[values(...)]`, whose "
                f"generated case names this derivation does not model. Teach "
                f"`source_cases` the shape — a guessed name would attribute a "
                f"live result to the wrong cell (issue 1191)."
            )
        descs = [CASE_ATTR.match(b) for b in block]
        descs = [d for d in descs if d]
        if not descs:
            out.append(fn)
            continue
        width = len(str(len(descs)))
        for i, d in enumerate(descs, 1):
            suffix = f"_{d.group(1)}" if d.group(1) else ""
            out.append(f"{fn}::case_{i:0{width}d}{suffix}")
    return out


def runnable_cases(src: str, test: str) -> list[str]:
    """`source_cases` minus the binding-only ones — what can be EVIDENCE."""
    binding = evidence_cases(src)[1]
    return [c for c in source_cases(src, test) if base_case(c) not in binding]


# --- which cell a CASE is evidence for (issue 1191) ----------------------


def case_map(owners: list[dict]) -> dict[str, dict[str, str | None]]:
    """{test: {case: cell id or None}} — `interop::CASE_CELLS` as authored.

    `None` is an `unowned(...)` row: a case that runs and is evidence for no
    cell, written down so it cannot be silently dropped OR silently counted.
    A binary absent from this map has ONE Runtime cell (gated below), so every
    case of it is that cell's — which is what the ledger assumed for all of
    them before issue 1191.
    """
    out: dict[str, dict[str, str | None]] = {}
    for o in owners:
        out.setdefault(o["test"], {})[o["case"]] = o["cell"]
    return out


def map_problems(
    cells: list[dict], sources: dict[str, str | None], owners: list[dict]
) -> list[str]:
    """The case → cell map is EXHAUSTIVE, DISJOINT and current (issue 1191).

    The map is authored — nothing in the tree derives which cell a case belongs
    to, and for `ros2_action_e2e` nothing could: its two cells are one
    coordinate and differ only by direction, which `coords_for` collapses. What
    makes an authored map trustworthy is that it is checked against the cases
    the binary REALLY runs, in both directions, so a rename, an addition or a
    deletion turns this red rather than moving evidence quietly.
    """
    # Every message names its test binary: `record()` selects the ones about
    # the cell it is recording, and a message that named only a case would let
    # a broken map through for exactly the binary being attributed.
    problems: list[str] = []
    by_test: dict[str, list[dict]] = {}
    for c in cells:
        by_test.setdefault(c["test"], []).append(c)
    declared = case_map(owners)

    seen: set[tuple[str, str]] = set()
    for o in owners:
        key = (o["test"], o["case"])
        if key in seen:
            problems.append(
                f"  interop::CASE_CELLS: `{o['case']}` of `{o['test']}` is "
                f"claimed twice (line {o['line']}). One case, one owner — two "
                f"rows make one result count for two cells."
            )
        seen.add(key)
        if o["cell"] is None:
            if not o["reason"].strip():
                problems.append(
                    f"  interop::CASE_CELLS:{o['line']}: `{o['case']}` of "
                    f"`{o['test']}` owns no cell and says no why."
                )
            continue
        owner = next((c for c in cells if c["id"] == o["cell"]), None)
        if owner is None:
            problems.append(
                f"  interop::CASE_CELLS:{o['line']}: `{o['case']}` of "
                f"`{o['test']}` names `{o['cell']}`, which is not a "
                f"`Tier::Runtime` interop cell."
            )
        elif owner["test"] != o["test"]:
            problems.append(
                f"  interop::CASE_CELLS:{o['line']}: `{o['case']}` of "
                f"`{o['test']}` names `{o['cell']}`, whose test binary is "
                f"`{owner['test']}` — a case cannot be evidence for a cell "
                f"another binary runs."
            )

    for test, rows in sorted(by_test.items()):
        src = sources.get(test)
        shared = len(rows) > 1
        if test not in declared:
            if shared:
                problems.append(
                    f"  `{test}` runs {len(rows)} Runtime cells "
                    f"({', '.join(sorted(r['id'] for r in rows))}) and "
                    f"interop::CASE_CELLS says which case is whose for NONE of\n"
                    f"      them. Every case would be evidence — and "
                    f"counter-evidence — for every one of them, which is issue\n"
                    f"      1191: one failing case refused a recording for four "
                    f"cells whose own cases had all passed."
                )
            continue
        if src is None:
            problems.append(
                f"  interop::CASE_CELLS maps `{test}`, and "
                f"packages/testing/nros-tests/tests/{test}.rs does not exist."
            )
            continue
        try:
            real = runnable_cases(src, test)
        except _sib.ParseError as e:
            problems.append(f"  {e}")
            continue
        binding = evidence_cases(src)[1]
        mapped = declared[test]
        for case in sorted(set(mapped) - set(real)):
            why = (
                "is a BINDING test — it passes on any host with no peer, so it "
                "is evidence of nothing"
                if base_case(case) in binding
                else f"`{test}.rs` does not run any such case"
            )
            problems.append(
                f"  interop::CASE_CELLS: `{case}` of `{test}`: {why}.\n"
                f"      A stale row moves a live result to the wrong cell, or to "
                f"no cell at all (issue 1191)."
            )
        for case in sorted(set(real) - set(mapped)):
            problems.append(
                f"  `{test}` runs `{case}` and interop::CASE_CELLS does not name "
                f"it. Give it a cell,\n"
                f"      or an `unowned(...)` row saying why it is evidence for "
                f"none — a case in a mapped\n"
                f"      binary that nobody claims would silently stop counting."
            )
        if shared:
            for r in rows:
                if not any(v == r["id"] for v in mapped.values()):
                    problems.append(
                        f"  `{r['id']}` shares `{test}` with "
                        f"{len(rows) - 1} other cell(s) and owns no case — "
                        f"nothing could ever record it."
                    )
    return problems


# --- the ledger ----------------------------------------------------------


def load_ledger(text: str) -> list[dict]:
    try:
        data = tomllib.loads(text)
    except Exception as e:  # tomllib raises TOMLDecodeError
        raise LedgerError(f"{LEDGER.name}: not valid TOML: {e}") from None
    stray = sorted(k for k in data if k != "verdict")
    if stray:
        raise LedgerError(
            f"{LEDGER.name}: top-level key(s) {', '.join(stray)} — every entry is "
            f"a `[[verdict]]` table."
        )
    entries = data.get("verdict", [])
    if not isinstance(entries, list):
        raise LedgerError(f"{LEDGER.name}: `verdict` is not a `[[verdict]]` array.")
    return entries


def issue_status(num: str) -> tuple[bool, str | None]:
    """(exists, status) of the issue `num` names: an old id or `#N`.

    The answer is `scripts/lib/issue_status.py`'s, the one lookup (phase-596
    W11f); `issue_resolver.UNVERIFIED` when the issues mirror is unreadable.
    """
    st = issue_resolver.issue_status(num)
    return st is not None, st


def evaluate(
    cells: list[dict],
    ledger_text: str,
    sources: dict[str, str | None],
    issue_lookup=issue_status,
    today: datetime.date | None = None,
    owners: list[dict] | None = None,
    main_ledger=None,
) -> tuple[list[str], dict]:
    """(problems, stats). The whole rule, over data the caller supplied.

    `main_ledger`, when given, returns the ledger's text on upstream main (or
    None when unreadable); it is asked only when a failing verdict's issue is
    not open (GitHub #6700). If main no longer records that verdict, a merge
    on main closed the issue and replaced the verdict, and this tree is a
    stale base: listed in `stats["stale_base"]`, not a problem. Absent or
    unreadable, the closed issue stays a problem.
    """
    today = today or datetime.date.today()
    upstream: list = []
    stale_base: list[str] = []

    def removed_on_main(cell_id: str, num: str) -> bool:
        if main_ledger is None:
            return False
        if not upstream:
            text = main_ledger()
            try:
                upstream.append(None if text is None else load_ledger(text))
            except LedgerError:
                upstream.append(None)
        if upstream[0] is None:
            return False
        return not any(
            str(m.get("cell")) == cell_id and str(m.get("verdict")).strip() == "fail"
            and str(m.get("issue", "")).strip() == num
            for m in upstream[0]
        )
    owners = owners or []
    problems: list[str] = list(map_problems(cells, sources, owners))
    declared = case_map(owners)
    if not cells:
        problems.append(
            "  no Runtime cells in interop::CELLS — refusing to report OK over an "
            "empty set."
        )
    by_id = {c["id"]: c for c in cells}
    entries = load_ledger(ledger_text)

    seen: set[str] = set()
    verified: dict[str, dict] = {}
    for i, e in enumerate(entries):
        cid = str(e.get("cell", "")).strip()
        who = cid or f"<entry {i + 1}>"
        unknown = sorted(set(e) - set(REQUIRED) - set(OPTIONAL))
        if unknown:
            problems.append(
                f"  {who}: unknown field(s) {', '.join(unknown)}.\n"
                f"      A misspelt field is a field that silently carries nothing —\n"
                f"      the evidence would read as absent while looking present."
            )
        missing = [f for f in REQUIRED if not str(e.get(f, "")).strip()]
        if missing:
            problems.append(f"  {who}: missing or empty field(s): {', '.join(missing)}")
            continue
        if cid in seen:
            problems.append(
                f"  {who}: recorded twice. One entry per cell — the history is in "
                f"git, not in duplicate rows."
            )
            continue
        seen.add(cid)

        cell = by_id.get(cid)
        if cell is None:
            problems.append(
                f"  {who}: not a `Tier::Runtime` cell in interop::CELLS.\n"
                f"      A verdict for a cell that no longer exists is a claim of\n"
                f"      coverage nobody can act on, and the next cell to take that\n"
                f"      id inherits it silently."
            )
            continue

        if not DATE_RE.match(str(e["date"])):
            problems.append(f"  {who}: `date` is not YYYY-MM-DD: {e['date']!r}")
        else:
            when = datetime.date.fromisoformat(str(e["date"]))
            # ONE DAY of slack, and it is not laxity — it is the difference
            # between two clocks the ledger spans. `date.today()` is LOCAL, the
            # runner is UTC, and an author east of Greenwich writes tomorrow's
            # UTC date for eight to twelve hours of every day. This gate went
            # red on exactly that: `2026-09-08` recorded at 00:56 CST, read on a
            # runner where it was still `2026-09-07 16:56` UTC.
            #
            # The check exists to catch a date nobody could have run — a typo or
            # a fabricated verdict — and its own negative control uses
            # `2099-01-01`. A day of tolerance still catches that and stops
            # rejecting an honest entry for the timezone its author sits in.
            if when > today + datetime.timedelta(days=1):
                problems.append(
                    f"  {who}: `date` {when} is in the future — a typo, or a run "
                    f"that has not happened. (One day of slack is allowed for "
                    f"the local/UTC gap; this is beyond it.)"
                )

        verdict = str(e["verdict"]).strip()
        if verdict not in VERDICTS:
            problems.append(
                f"  {who}: `verdict` is {verdict!r}, not one of {'/'.join(VERDICTS)}."
            )
        elif verdict == "fail":
            num = str(e.get("issue", "")).strip()
            if not re.fullmatch(r"\d{3,4}|#\d+", num):
                problems.append(
                    f"  {who}: verdict `fail` with no `issue = \"#N\"` "
                    f"(or an old `\"NNNN\"`).\n"
                    f"      A failing cell is a FINDING, not a blocker (issue 1127\n"
                    f"      Direction item 2) — but an unattributed one is debt\n"
                    f"      nobody owns."
                )
            else:
                exists, status = issue_lookup(num)
                if status == issue_resolver.UNVERIFIED:
                    issue_resolver.why_not_open(num, lambda _n: status)
                elif not exists:
                    problems.append(
                        f"  {who}: issue {num} names no issue (no docs/issues file, "
                        f"and not in the issues mirror)."
                    )
                elif status != "open" and removed_on_main(cid, num):
                    stale_base.append(
                        f"{who}: issue {num} is `{status}`, and main no longer "
                        f"records this failing verdict"
                    )
                elif status != "open":
                    problems.append(
                        f"  {who}: issue {num} is `{status}`, not open. Re-run the "
                        f"cell and record the new verdict, or reopen the issue."
                    )

        tests = e["tests"]
        if not isinstance(tests, list) or not all(isinstance(t, str) for t in tests):
            problems.append(f"  {who}: `tests` is not a list of case names.")
            continue
        src = sources.get(cell["test"])
        if src is None:
            problems.append(
                f"  {who}: its cell names test binary `{cell['test']}`, and\n"
                f"      packages/testing/nros-tests/tests/{cell['test']}.rs does not\n"
                f"      exist — the evidence cites a binary nothing can run."
            )
            continue
        known, binding = evidence_cases(src)
        real = 0
        for t in tests:
            fn = base_case(t)
            if fn not in known:
                problems.append(
                    f"  {who}: cites `{t}`, and `{cell['test']}.rs` has no `fn {fn}`.\n"
                    f"      A renamed or deleted case leaves the entry INERT while it\n"
                    f"      still reads as coverage (the issue-0743 class)."
                )
            elif fn in binding:
                problems.append(
                    f"  {who}: cites `{t}`, which is a BINDING test — its whole body\n"
                    f"      is `interop::assert_test_bound(...)`. It passes on any\n"
                    f"      host, with no peer, forever, so it is evidence of nothing.\n"
                    f"      Cite the case that met the peer."
                )
            elif cell["test"] in declared and declared[cell["test"]].get(t) != cid:
                # Issue 1191 — a case of a shared binary is evidence for ONE
                # cell. Citing a sibling's case is the same false claim the
                # binary-wide attribution used to make, written down.
                whose = declared[cell["test"]].get(t)
                blame = (
                    f"it belongs to `{whose}`"
                    if whose
                    else (
                        "interop::CASE_CELLS declares it evidence for NO cell"
                        if t in declared[cell["test"]]
                        else "interop::CASE_CELLS does not name it at all"
                    )
                )
                problems.append(
                    f"  {who}: cites `{t}`, and {blame}.\n"
                    f"      `{cell['test']}` runs "
                    f"{len([c for c in cells if c['test'] == cell['test']])} cells; a "
                    f"case is evidence for the ONE\n"
                    f"      whose coordinate it exercises (issue 1191)."
                )
            else:
                real += 1
        if real == 0:
            problems.append(
                f"  {who}: no cited case can be evidence — the entry records a "
                f"verdict nothing produced."
            )
        else:
            verified[cid] = e
        problems.extend(unrecorded_case_problems(who, cid, cell, e, src, declared))

    return problems, {
        "runtime": len(cells),
        "verified": len(verified),
        "passed": sum(1 for e in verified.values() if e["verdict"] == "pass"),
        "failed": sum(1 for e in verified.values() if e["verdict"] == "fail"),
        "never": len(cells) - len(verified),
        "stale_base": stale_base,
    }



def owed_cases(cid: str, cell: dict, src: str, declared: dict) -> list[str]:
    """The cases a cell's verdict answers for: on a shared binary, the ones
    interop::CASE_CELLS gives the cell; otherwise every runnable case of the
    binary (it has one Runtime cell). Raises on a shape `source_cases` cannot
    name."""
    if cell["test"] in declared:
        return [c for c, owner in declared[cell["test"]].items() if owner == cid]
    return runnable_cases(src, cell["test"])


def unrecorded_case_problems(
    who: str, cid: str, cell: dict, e: dict, src: str, declared: dict
) -> list[str]:
    """A passing verdict names every case its cell owns, or EXCLUDES it with a
    reason (a `[verdict.excluded]` table of `"<case>" = "<why>"`).

    The live-peer lane runs only the cases a passing verdict recorded
    (`--list-passing --filters`, issue 1758), so a case assigned to the cell
    after its verdict was written is run by NO lane, while CASE_CELLS reads as
    if it were covered. Found 2026-12-03: native-params-per-node-rust-zenoh's
    verdict (2026-09-12) named two cases, and the `/parameter_events` and
    past-64 cases assigned to it since had never run anywhere (#4091's
    follow-up). A failing verdict is exempt: its cases are not run either way.
    """
    out: list[str] = []
    excluded = e.get("excluded", {})
    if not isinstance(excluded, dict) or not all(
        isinstance(k, str) and isinstance(v, str) for k, v in excluded.items()
    ):
        return [f"  {who}: `excluded` is not a table of `\"<case>\" = \"<why>\"`."]
    try:
        owed = owed_cases(cid, cell, src, declared)
    except _sib.ParseError:
        return out  # map_problems already reports the shape
    for case, why in sorted(excluded.items()):
        if not why.strip():
            out.append(f"  {who}: excludes `{case}` with an empty reason.")
        if case not in owed:
            out.append(
                f"  {who}: excludes `{case}`, which is not one of its cases.\n"
                f"      An exclusion that names nothing hides nothing, and reads as\n"
                f"      if it did."
            )
        if case in e["tests"]:
            out.append(f"  {who}: both records and excludes `{case}`.")
    if e.get("verdict") != "pass":
        return out
    recorded = {base_case(t) for t in e["tests"]} | set(e["tests"])
    missing = [c for c in owed if c not in recorded and c not in excluded]
    if missing:
        out.append(
            f"  {who}: passing, and its verdict names {len(missing)} of its cases\n"
            f"      nowhere: {', '.join(missing)}.\n"
            f"      The live-peer lane runs only recorded cases, so NO lane runs\n"
            f"      these. Re-run the cell and record it (`--record {cid} --junit\n"
            f"      ...`), or exclude it with a reason, after the entry's keys:\n"
            f"          [verdict.excluded]\n"
            f"          \"<case>\" = \"<why, naming the issue that records it>\""
        )
    return out

# --- the report ----------------------------------------------------------


def report_lines(
    cells: list[dict], entries: list[dict], runners: dict[str, list[str]], today
) -> list[str]:
    by_cell = {str(e.get("cell", "")): e for e in entries}
    width = max((len(c["id"]) for c in cells), default=10)
    out = [
        "Live-peer interop cells — has a real ROS 2 peer ever answered?",
        f"  {_rel(LEDGER)} — a cell with no entry has NEVER produced a",
        "  verdict. That is the default, not an omission (issue 1127).",
        "",
    ]
    for c in sorted(cells, key=lambda c: c["id"]):
        e = by_cell.get(c["id"])
        if e is None:
            where = runners.get(c["test"])
            hint = f"runner: {where[0]}" if where else "NO FOCUSED RUNNER"
            out.append(
                f"  NEVER  {'—':<16}  {c['id']:<{width}}  {c['test']}  ({hint})"
            )
            continue
        when = str(e.get("date", "?"))
        stamp = when
        if DATE_RE.match(when):
            stamp = f"{when} {(today - datetime.date.fromisoformat(when)).days}d ago"
        tag = str(e.get("verdict", "?")).upper()
        extra = f"  issue {e['issue']}" if e.get("issue") else ""
        out.append(
            f"  {tag:<5}  {stamp:<16}  {c['id']:<{width}}  {c['test']}{extra}"
        )
    n, tot = len(by_cell), len(cells)
    out += [
        "",
        f"  {n} of {tot} Runtime cells have ever produced a verdict; {tot - n} have not.",
    ]
    return out


# --- what a RUN saw ------------------------------------------------------


def junit_cases(junit: Path, wanted: set[str]) -> list[tuple[str, str, str]]:
    """(binary, case, "pass" | "fail" | "skip") for every case of a wanted
    binary. An unreadable or absent junit is an empty run, not an error."""
    out: list[tuple[str, str, str]] = []
    try:
        root = ET.parse(junit).getroot()
    except (OSError, ET.ParseError):
        return out
    for case in root.iter("testcase"):
        cls = (case.get("classname") or "").split("::")[-1]
        if cls not in wanted:
            continue
        sk = case.find("skipped")
        if skip_marker.is_quarantined(case):
            # #5204: a QUARANTINED failure (`quarantine.py --demote`) ran and
            # failed; the quarantine stops it blocking, it does not make it a
            # skip. Read as a skip, it made the cell "produce no result", and
            # `--assert-ran` failed the live-peer lane over the very entry
            # meant to stop it blocking.
            outcome = "fail"
        elif sk is not None:
            outcome = "skip"
        elif case.find("failure") is not None or case.find("error") is not None:
            outcome = "fail"
        else:
            outcome = "pass"
        out.append((cls, case.get("name") or "?", outcome))
    return out


def observed(
    junit: Path,
    cells: list[dict],
    sources: dict[str, str | None],
    owners: list[dict],
) -> tuple[dict, dict]:
    """({cell id: {"verdict", "skipped", "failed"}}, {test: unattributed cases}).

    Keyed by CELL, not by binary — issue 1191. `interop_e2e` hosts five cells
    and one run of it produced nine results; attributing all nine to all five
    made one failure (issue 1190's `case_2`) refuse a recording for the four
    cells whose own cases had passed.

    A case that is binding-only appears nowhere: it passes with no peer on
    every host, so counting it as a verdict is the defect this file exists to
    catch, and counting it as a skip would be a lie in the other direction. A
    case an `unowned(...)` row declares is likewise evidence for nobody. A case
    of a MAPPED binary that the map does not name is neither dropped nor
    spread: it is returned separately, and `--record` refuses on it.
    """
    wanted = {c["test"] for c in cells}
    by_test: dict[str, list[str]] = {}
    for c in cells:
        by_test.setdefault(c["test"], []).append(c["id"])
    binding = {
        t: (evidence_cases(s)[1] if s else set()) for t, s in sources.items()
    }
    declared = case_map(owners)
    out: dict[str, dict[str, list[str]]] = {}
    orphan: dict[str, list[str]] = {}
    for binary, name, outcome in junit_cases(junit, wanted):
        if base_case(name) in binding.get(binary, set()):
            continue
        if binary in declared:
            if name not in declared[binary]:
                orphan.setdefault(binary, []).append(name)
                continue
            owner = declared[binary][name]
            if owner is None:  # written down as evidence for no cell
                continue
            targets = [owner]
        else:
            targets = by_test.get(binary, [])
        for cid in targets:
            row = out.setdefault(
                cid, {"verdict": [], "skipped": [], "failed": []}
            )
            if outcome == "skip":
                row["skipped"].append(name)
            else:
                row["verdict"].append(name)
                if outcome == "fail":
                    row["failed"].append(name)
    return out, orphan


def after_run(junit: Path, cells: list[dict], sources, owners, entries) -> list[str]:
    """The one line a sweep's tail prints. Silent when no interop cell ran."""
    seen, orphan = observed(junit, cells, sources, owners)
    if not seen and not orphan:
        return []
    recorded = {str(e.get("cell", "")) for e in entries}
    ran = [cid for cid, r in seen.items() if r["verdict"]]
    dumb = [cid for cid, r in seen.items() if not r["verdict"]]
    out = [
        f"Live-peer interop: {len(recorded)}/{len(cells)} cells have ever produced a "
        f"verdict. This run reached {len(seen)} of them — {len(ran)} "
        f"produced a result, {len(dumb)} skipped wholesale (`just interop-verdicts`)."
    ]
    fresh = sorted(c["id"] for c in cells if c["id"] not in recorded and c["id"] in ran)
    if fresh:
        out.append(
            "  This run produced a result for cells with no recorded verdict: "
            + ", ".join(fresh)
        )
        out.append(
            "  Record it: python3 scripts/check-interop-verdicts.py --record "
            f"{fresh[0]} --junit {junit} --where '<host>'"
        )
    for binary, names in sorted(orphan.items()):
        out.append(
            f"  `{binary}` ran {len(names)} case(s) interop::CASE_CELLS does not "
            f"name ({', '.join(sorted(names)[:3])}…) — no cell can be recorded "
            f"from this run until the map covers them (issue 1191)."
        )
    return out


def assert_ran(
    junit_dir: Path,
    passing: list[str],
    cells: list[dict],
    sources,
    owners,
    runner: str,
) -> int:
    """Did every cell with a recorded PASS actually produce a result? — W4.

    The regression lane's failure mode is not a red. It is a GREEN over a run
    in which every case hit `skip!` for want of the peer or the fixture:
    `_rewrite-skipped-junit` turns those into `<skipped>`, `_test-focused` exits
    0 and prints that it did, and the lane reports that cells with a recorded
    PASS still pass. That is issue 0445's absorbing verdict in the one place it
    costs the most — the lane whose entire subject is "does what worked still
    work".

    So a skipped membership is NOT a verdict. Exit 3, which the recipe maps to
    "this lane could not run" rather than to a regression.
    """
    xmls = sorted(junit_dir.glob("*.xml")) if junit_dir.is_dir() else []
    ran: set[str] = set()
    skipped: dict[str, list[str]] = {}
    for x in xmls:
        seen, _ = observed(x, cells, sources, owners)
        for cid, row in seen.items():
            if row["verdict"]:
                ran.add(cid)
            for name in row["skipped"]:
                skipped.setdefault(cid, []).append(name)
    missing = [c for c in passing if c not in ran]
    scope = "" if runner == "all" else f" ({runner} runner)"
    if not missing:
        print(
            f"Every cell with a recorded PASS{scope} produced a result in this "
            f"run ({len(passing)} of {len(passing)}) — the pass/fail below IS "
            f"about the code."
        )
        return 0
    print(
        f"{len(missing)} of {len(passing)} cell(s) with a recorded PASS{scope} "
        f"produced NO result in this run:"
    )
    for cid in missing:
        why = skipped.get(cid)
        detail = (
            f"skipped: {', '.join(sorted(why)[:3])}" if why
            else "no case of its binary reached this junit"
        )
        print(f"  {cid} — {detail}")
    if not xmls:
        print(f"  (no junit at all under {_rel(junit_dir)})")
    print("")
    print("A skip is not evidence about the code, so this run is NOT a")
    print("regression verdict — it is a verdict about the lane. Fix what the")
    print("[SKIPPED] lines above name (the peer, or the fixture) and re-run.")
    return 3


# --- writing an entry ----------------------------------------------------


def _toml_str(s: str) -> str:
    return '"' + str(s).replace("\\", "\\\\").replace('"', '\\"') + '"'


def render(entries: list[dict], header: str) -> str:
    out = [header.rstrip("\n"), ""]
    for e in sorted(entries, key=lambda e: str(e.get("cell", ""))):
        out.append("[[verdict]]")
        tables = []
        for k in REQUIRED + OPTIONAL:
            if k not in e:
                continue
            v = e[k]
            if isinstance(v, dict):
                # A sub-table (`excluded`) goes after every key of the entry:
                # TOML ends the entry's own keys at its first `[header]`.
                tables.append((k, v))
            elif isinstance(v, list):
                out.append(f"{k} = [{', '.join(_toml_str(x) for x in v)}]")
            else:
                out.append(f"{k} = {_toml_str(v)}")
        for k, v in tables:
            out.append(f"[verdict.{k}]")
            out.extend(f"{_toml_str(a)} = {_toml_str(b)}" for a, b in sorted(v.items()))
        out.append("")
    return "\n".join(out).rstrip("\n") + "\n"


def header_of(text: str) -> str:
    at = text.find("[[verdict]]")
    return text if at < 0 else text[:at]


def record(args, cells, sources, owners) -> int:
    cell = next((c for c in cells if c["id"] == args.record), None)
    if cell is None:
        print(
            f"check-interop-verdicts: `{args.record}` is not a Tier::Runtime cell in "
            f"interop::CELLS.",
            file=sys.stderr,
        )
        return 1
    # The map has to hold before a single case is attributed through it: a
    # stale map is how a result reaches the wrong cell, which is worse than the
    # undercount it replaces (issue 1191).
    broken = [p for p in map_problems(cells, sources, owners) if cell["test"] in p]
    if broken:
        print(
            "check-interop-verdicts: the case → cell map for "
            f"`{cell['test']}` is wrong, so nothing can be attributed from this "
            "run:\n\n" + "\n\n".join(broken),
            file=sys.stderr,
        )
        return 1
    junit = Path(args.junit) if args.junit else DEFAULT_JUNIT
    all_seen, orphan = observed(junit, cells, sources, owners)
    if orphan.get(cell["test"]):
        print(
            f"check-interop-verdicts: {junit} carries case(s) of "
            f"`{cell['test']}` that interop::CASE_CELLS does not name — "
            f"{', '.join(sorted(orphan[cell['test']]))}. The binary that RAN "
            f"and the map disagree, so which cell produced what is unknown "
            f"(issue 1191). Update the map, then re-record.",
            file=sys.stderr,
        )
        return 1
    seen = all_seen.get(cell["id"])
    if not seen:
        mapped = sorted(
            c for c, o in case_map(owners).get(cell["test"], {}).items()
            if o == cell["id"]
        )
        print(
            f"check-interop-verdicts: {junit} contains no case attributed to "
            f"`{cell['id']}`"
            + (f" (its cases: {', '.join(mapped)})" if mapped else "")
            + f". Cases of `{cell['test']}` belonging to another cell, and "
            f"binding tests, are not this cell's evidence.",
            file=sys.stderr,
        )
        return 1
    if not seen["verdict"]:
        print(
            f"check-interop-verdicts: every case of `{cell['id']}` in {junit} "
            f"SKIPPED — that is no verdict, and it is exactly the absence this "
            f"ledger exists to make visible. Skipped: "
            f"{', '.join(seen['skipped'])}",
            file=sys.stderr,
        )
        return 1
    failed = set(seen["failed"])
    if failed and not args.issue:
        # Refuse HERE rather than let the gate reject the file afterwards: a
        # failing cell is a finding (issue 1127 Direction item 2), and the
        # moment to attribute it is while the output is still on screen.
        print(
            f"check-interop-verdicts: {', '.join(sorted(failed))} FAILED — record it "
            f"with --issue '#N', an open GitHub issue (an old docs/issues id NNNN "
            f"still resolves); a failing "
            f"cell is a finding, not a blocker, but an unattributed one is debt "
            f"nobody owns.",
            file=sys.stderr,
        )
        return 1
    entry = {
        "cell": cell["id"],
        "date": datetime.date.today().isoformat(),
        "verdict": "fail" if failed else "pass",
        "tests": sorted(seen["verdict"]),
        "run": args.run or f"cargo nextest run -p nros-tests --test {cell['test']}",
        "where": args.where,
        "evidence": args.evidence
        or (
            f"{len(seen['verdict'])} case(s) produced a result in {junit.name}"
            + (f"; FAILED: {', '.join(sorted(failed))}" if failed else "")
        ),
    }
    if args.issue:
        entry["issue"] = args.issue
    text = LEDGER.read_text(encoding="utf-8") if LEDGER.exists() else ""
    entries = [e for e in load_ledger(text) if e.get("cell") != cell["id"]]
    entries.append(entry)
    LEDGER.write_text(render(entries, header_of(text)), encoding="utf-8")
    print(f"check-interop-verdicts: recorded `{cell['id']}` as {entry['verdict']}")
    return 0


# --- negative controls ---------------------------------------------------

_MINI_RS = '''
pub const CELLS: &[InteropCell] = &[
    ic("cell-alpha",
       c(Linux, Rust, Zenoh, Pubsub, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "alpha_e2e"),
    ic("cell-beta",
       c(Linux, Rust, Zenoh, Service, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), BiDir, "beta_e2e"),
    // The shared binary — two cells, one file, which is issue 1191's shape.
    ic("cell-gamma-pubsub",
       c(Linux, Rust, Zenoh, Pubsub, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "gamma_e2e"),
    ic("cell-gamma-service",
       c(Linux, Rust, Zenoh, Service, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), BiDir, "gamma_e2e"),
];

pub const CASE_CELLS: &[CaseOwner] = &[
    co("gamma_e2e", "pair::case_1_pubsub", "cell-gamma-pubsub"),
    co("gamma_e2e", "pair::case_2_service", "cell-gamma-service"),
    unowned("gamma_e2e", "host_only_probe", "no peer in this case at all"),
];
'''

_ALPHA_RS = '''
#[test]
fn meets_a_peer() {
    interop::assert_test_bound("alpha_e2e", &CELLS);
    if !require_ros2() {
        nros_tests::skip!("ROS 2 not available");
    }
    assert!(talks_to(&peer));
}

/// The binding test — passes on any host, forever.
#[test]
fn cases_bound_to_interop_cells() {
    #[allow(unused_imports)]
    use nros_tests::matrix::{Lang::*, PlatformId::*};
    nros_tests::interop::assert_test_bound("alpha_e2e", &[(Linux, Rust, Zenoh, Pubsub)]);
}
'''

_BETA_RS = '''
#[test]
fn cases_bound_to_interop_cells() {
    nros_tests::interop::assert_test_bound("beta_e2e", &[(Linux, Rust, Zenoh, Service)]);
}
'''

# The shared binary: an rstest pair (one case per cell), a host-only case that
# is evidence for neither, and the binding test. `#[case]` also appears in the
# SIGNATURE, where it is a parameter marker and not a case.
_GAMMA_RS = '''
#[rstest]
#[case::pubsub(Cell { scenario: Scenario::Pubsub })]
#[case::service(Cell { scenario: Scenario::Service })]
fn pair(#[case] cell: Cell) {
    interop::assert_test_bound("gamma_e2e", &CELLS);
    assert!(talks_to(&peer, cell));
}

/// Runs here, needs no peer, and is evidence for no cell.
#[test]
fn host_only_probe() {
    assert!(parses_a_plan());
}

#[test]
fn cases_bound_to_interop_cells() {
    nros_tests::interop::assert_test_bound("gamma_e2e", &[(Linux, Rust, Zenoh, Pubsub)]);
}
'''


def _junit(rows: list[tuple[str, str, str]]) -> str:
    """rows of (binary, case, outcome in pass/fail/skip)."""
    body = []
    for binary, name, outcome in rows:
        inner = {
            "pass": "",
            "fail": "<failure message='boom'>boom</failure>",
            "skip": "<skipped type='nros:capability' message='[SKIPPED] no ROS'/>",
        }[outcome]
        body.append(
            f"<testcase classname='nros-tests::{binary}' name='{name}'>{inner}</testcase>"
        )
    return "<testsuites><testsuite name='s'>" + "".join(body) + "</testsuite></testsuites>"


_OK_LEDGER = """
[[verdict]]
cell = "cell-alpha"
date = "2026-09-06"
verdict = "pass"
tests = ["meets_a_peer"]
run = "cargo nextest run -p nros-tests --test alpha_e2e"
where = "ros2 distrobox"
evidence = "PASS [18.7s] alpha_e2e meets_a_peer"
"""


def self_test(verbose: bool = False, tmp: Path | None = None) -> None:
    """Both directions, on synthetic input, on the normal path.

    `check-gate-selftests` requires the call here rather than behind a flag: a
    negative control nobody runs decays into a comment.
    """
    cells = [c for c in _sib.parse_cells(_MINI_RS) if c["tier"] == "Runtime"]
    assert [c["id"] for c in cells] == [
        "cell-alpha", "cell-beta", "cell-gamma-pubsub", "cell-gamma-service",
    ], cells
    owners = _sib.parse_case_owners(_MINI_RS)
    src = {"alpha_e2e": _ALPHA_RS, "beta_e2e": _BETA_RS, "gamma_e2e": _GAMMA_RS}
    today = datetime.date(2026, 9, 6)
    issues = {"1137": (True, "open"), "0001": (True, "resolved"),
              "#5300": (True, "open"), "#5301": (True, "closed"),
              "#5302": (True, issue_resolver.UNVERIFIED)}
    look = lambda n: issues.get(n, (False, None))  # noqa: E731

    # The binding-only classifier, both directions — the load-bearing rule.
    known, binding = evidence_cases(_ALPHA_RS)
    assert known == {"meets_a_peer", "cases_bound_to_interop_cells"}, known
    assert binding == {"cases_bound_to_interop_cells"}, (
        f"selftest: binding-only classifier is wrong: {binding}"
    )
    assert "meets_a_peer" not in binding, (
        "selftest: a real case that ALSO binds its coordinate was classified as "
        "binding-only — that is graph_interop's and interop_e2e's shape"
    )

    _self_test_case_map(cells, owners, src)

    # phase-472 W4 — a missing TRACKED ledger is an error, not an empty one;
    # only an override may start empty.
    with tempfile.TemporaryDirectory() as td:
        gone = Path(td) / "interop-verdicts.toml"
        try:
            read_ledger(gone, required=True)
        except LedgerError:
            pass
        else:
            raise AssertionError("selftest: a missing tracked ledger read as empty")
        assert read_ledger(gone, required=False) == "", "selftest: an override must start empty"
        silent = io.StringIO()
        assert not require_population(len(load_ledger("")), "verdict(s)", gate="probe",
                                      out=silent, err=silent), \
            "selftest: a ledger with no verdicts read as a pass"

    problems, stats = evaluate(cells, _OK_LEDGER, src, look, today, owners)
    assert problems == [], f"selftest: rejected a well-formed ledger: {problems}"

    _self_test_unrecorded_cases(cells, src, look, today, owners)
    assert stats == {"runtime": 4, "verified": 1, "passed": 1, "failed": 0,
                     "never": 3, "stale_base": []}, stats

    def bad(text, want, why):
        got = evaluate(cells, text, src, look, today, owners)[0]
        assert any(want in p for p in got), f"selftest: {why} (got {got})"

    bad(
        _OK_LEDGER.replace('tests = ["meets_a_peer"]',
                           'tests = ["cases_bound_to_interop_cells"]'),
        "BINDING test",
        "a binding-only case was accepted as evidence",
    )
    bad(
        _OK_LEDGER.replace('tests = ["meets_a_peer"]', 'tests = ["gone_away"]'),
        "no `fn gone_away`",
        "a case that no longer exists was accepted",
    )
    bad(
        _OK_LEDGER.replace('cell = "cell-alpha"', 'cell = "cell-ghost"'),
        "not a `Tier::Runtime` cell",
        "a verdict for a cell that does not exist was accepted",
    )
    bad(
        _OK_LEDGER.replace('verdict = "pass"', 'verdict = "fail"'),
        "no `issue",
        "an unattributed failing verdict was accepted",
    )
    bad(
        _OK_LEDGER.replace('verdict = "pass"', 'verdict = "fail"\nissue = "0001"'),
        "is `resolved`, not open",
        "a failing verdict pointing at a closed issue was accepted",
    )
    bad(
        _OK_LEDGER.replace('verdict = "pass"', 'verdict = "fail"\nissue = "#5301"'),
        "is `closed`, not open",
        "a failing verdict pointing at a closed GitHub issue was accepted",
    )
    # GitHub #6700: a closed issue is excused only when main no longer records
    # that failing verdict; main still holding it, or unreadable, stays a red.
    closed = _OK_LEDGER.replace('verdict = "pass"', 'verdict = "fail"\nissue = "#5301"')
    for desc, upstream, refused in (
        ("main replaced the verdict", _OK_LEDGER, False),
        ("main still records the failing verdict", closed, True),
        ("main's ledger is unreadable", None, True),
    ):
        got, st = evaluate(cells, closed, src, look, today, owners,
                           main_ledger=lambda _u=upstream: _u)
        assert any("is `closed`, not open" in p for p in got) == refused, (
            f"selftest: closed issue, {desc}: want refused={refused}, got {got}")
        assert bool(st["stale_base"]) == (not refused), (
            f"selftest: closed issue, {desc}: stale_base={st['stale_base']}")
    bad(
        _OK_LEDGER.replace('verdict = "pass"', 'verdict = "fail"\nissue = "#9999"'),
        "names no issue",
        "a failing verdict pointing at no issue was accepted",
    )
    bad(
        _OK_LEDGER.replace('verdict = "pass"', 'verdict = "fail"\nissue = "5300"'),
        "names no issue",
        "a bare GitHub number was read as an old id that exists",
    )
    # An open GitHub issue attributes a fail, and an unreadable mirror is NOT
    # VERIFIED rather than a refusal.
    for num in ("#5300", "#5302"):
        issue_resolver._REPORTED.add(num)  # keep the skip ledger out of the self-test
        got = evaluate(cells, _OK_LEDGER.replace(
            'verdict = "pass"', f'verdict = "fail"\nissue = "{num}"'), src, look, today,
            owners)[0]
        assert not any("issue" in p and num in p for p in got), (
            f"selftest: a failing verdict attributed to {num} was refused: {got}")
    bad(
        _OK_LEDGER.replace('date = "2026-09-06"', 'date = "2099-01-01"'),
        "in the future",
        "a future date was accepted",
    )
    bad(
        _OK_LEDGER.replace("where =", "wehre ="),
        "unknown field",
        "a misspelt field was accepted",
    )
    bad(_OK_LEDGER + _OK_LEDGER, "recorded twice", "a duplicate entry was accepted")
    bad(_OK_LEDGER.replace('evidence = "PASS [18.7s] alpha_e2e meets_a_peer"', ""),
        "missing or empty", "an entry with no evidence was accepted")
    assert any("empty set" in p for p in evaluate([], "", src, look, today, [])[0]), (
        "selftest: reported OK over zero Runtime cells"
    )
    for text, want in (
        ("not = [toml", "not valid TOML"),
        ('[[verdit]]\ncell = "x"\n', "top-level key"),
    ):
        try:
            evaluate(cells, text, src, look, today, owners)
        except LedgerError as e:
            assert want in str(e), f"selftest: wrong error for {want!r}: {e}"
        else:
            raise AssertionError(f"selftest: accepted a malformed ledger ({want})")

    # --- what a run saw, on synthetic junit -----------------------------
    # A TemporaryDirectory, not mkdtemp: this runs on the normal path of every
    # invocation, `_test-summary` calls it at the tail of every sweep, and a
    # leaked directory per test run is a slow mess nobody would attribute here.
    with tempfile.TemporaryDirectory(prefix="nros-interop-verdicts-") as td:
        _self_test_junit(Path(td) if tmp is None else tmp, cells, src, owners)
    with tempfile.TemporaryDirectory(prefix="nros-interop-runner-") as td:
        _self_test_runner_split(Path(td), cells, src, owners)
    if verbose:
        print("check-interop-verdicts: self-test OK")


def _self_test_unrecorded_cases(cells, src, look, today, owners) -> None:
    """A passing cell owes every case it owns: one added after the verdict
    and neither recorded nor excluded is refused, and an exclusion must name
    a real case with a reason."""
    grown = dict(src, alpha_e2e=_ALPHA_RS + """
#[test]
fn meets_a_second_peer() {
    assert!(talks_to(&other));
}
""")
    problems, _ = evaluate(cells, _OK_LEDGER, grown, look, today, owners)
    assert any("meets_a_second_peer" in p and "NO lane runs" in p for p in problems), (
        f"selftest: a case added after a passing verdict went unreported: {problems}"
    )
    excluded = _OK_LEDGER + 'excluded = { "meets_a_second_peer" = "needs a second peer" }\n'
    problems, _ = evaluate(cells, excluded, grown, look, today, owners)
    assert problems == [], f"selftest: an excluded case with a reason was refused: {problems}"
    # `--record` rewrites the whole ledger through `render`: an exclusion must
    # survive that as a table, not as the str() of a dict.
    rendered = render(load_ledger(excluded), "# header\n")
    assert "[verdict.excluded]" in rendered, f"selftest: render lost the table:\n{rendered}"
    problems, _ = evaluate(cells, rendered, grown, look, today, owners)
    assert problems == [], f"selftest: a rendered exclusion was refused: {problems}"
    recorded = _OK_LEDGER.replace('tests = ["meets_a_peer"]',
                                  'tests = ["meets_a_peer", "meets_a_second_peer"]')
    problems, _ = evaluate(cells, recorded, grown, look, today, owners)
    assert problems == [], f"selftest: a fully recorded verdict was refused: {problems}"
    for bad, why in (
        ('excluded = { "meets_a_second_peer" = " " }\n', "an empty reason"),
        ('excluded = { "no_such_case" = "x" }\n', "a case the cell does not own"),
        ('excluded = { "meets_a_peer" = "x" }\n', "a case it also records"),
        ('excluded = ["meets_a_second_peer"]\n', "a list, not a table"),
    ):
        problems, _ = evaluate(cells, _OK_LEDGER + bad, grown, look, today, owners)
        assert problems, f"selftest: an exclusion with {why} was accepted"


def _self_test_runner_split(
    tmp: Path, cells: list[dict], src: dict[str, str | None], owners: list[dict]
) -> None:
    """phase-441 W4 — the runner split and the skipped-membership guard."""
    assert runner_of(HOST_PLATFORM) == "host", "selftest: the host board is not host"
    assert runner_of("ZephyrNativeSim") == "board", (
        "selftest: native_sim classified as the host runner. Its SOCKETS are "
        "the host's, but its image is built by the Zephyr SDK, which the host "
        "lane's container does not carry — that is what the split is about."
    )

    # Every scope this map names must be a scope `just setup` accepts. This is
    # the arm that catches a RENAMED scope, which an authored map cannot.
    for plat, roles in BOARD_SCOPES.items():
        if roles is None:
            continue
        for role, toks in roles.items():
            assert scopes_for([plat], role) == sorted(set(toks)), (
                f"selftest: BOARD_SCOPES[{plat}][{role}] does not survive scopes_for"
            )
    assert scopes_for(["ZephyrQemuCortexM", "ZephyrNativeSim"]) == ["qemu", "zephyr"], (
        "selftest: two boards' scopes did not merge"
    )
    assert scopes_for(["ZephyrQemuCortexM"], "build") == ["zephyr"], (
        "selftest: the emulator scope leaked into the BUILD role — that lane "
        "would build QEMU's own baremetal fixtures to run a Zephyr cell"
    )
    assert scopes_for([HOST_PLATFORM]) == [], "selftest: the host board asked for a scope"

    # The host-build derivation: mapped, deduplicated, board cells ignored, and
    # an unmapped language a LOUD error rather than a silently dropped build.
    # It reads the real manifest, and the expectations below are WRITTEN, not
    # derived from it, so a pair losing its last `[[fixture]]` row fails here:
    # `linux rust zenoh` and `linux rust xrce` still have rows. A host C or
    # C++ program is no `[[fixture]]` row since phase-531 W7 (every linux
    # C/C++ zenoh one is a `[[workspace_fixture]]` the host job builds through
    # `--host-workspace-fixtures`), so a C cell derives no `fixtures-build.sh`
    # token, which is asserted too: a row coming back would show up here.
    _hc = [
        {"id": "a", "platform": HOST_PLATFORM, "lang": "Rust", "rmw": "Zenoh"},
        {"id": "b", "platform": HOST_PLATFORM, "lang": "Rust", "rmw": "Xrce"},
        {"id": "c", "platform": HOST_PLATFORM, "lang": "Rust", "rmw": "Xrce"},
        {"id": "d", "platform": "ZephyrQemuCortexM", "lang": "C", "rmw": "Zenoh"},
        {"id": "e", "platform": HOST_PLATFORM, "lang": "C", "rmw": "Zenoh"},
    ]
    assert host_builds_for(_hc, ["a", "b", "c", "d", "e"]) == [
        "linux rust xrce", "linux rust zenoh"
    ], host_builds_for(_hc, ["a", "b", "c", "d", "e"])
    try:
        host_builds_for(
            [{"id": "x", "platform": HOST_PLATFORM, "lang": "Cobol", "rmw": "Zenoh"}],
            ["x"],
        )
    except LedgerError as e:
        assert "Cobol" in str(e), e
    else:
        raise AssertionError("selftest: an unmapped language was silently dropped")

    # Compile-check rows: a quoted id in a HOST cell's test source counts, a
    # bare mention does not, and a board cell's test is never read.
    _cc = [
        {"id": "h", "platform": HOST_PLATFORM, "test": "t_host"},
        {"id": "z", "platform": "ZephyrQemuCortexM", "test": "t_board"},
    ]
    _src = {"t_host": 'let x = "row_a"; // row_b', "t_board": '"row_c"'}
    assert host_compile_checks_for(
        _cc, ["h", "z"], known={"row_a", "row_b", "row_c"}, read=_src.__getitem__
    ) == ["row_a"], "selftest: compile-check derivation"
    # One hop through a helper: the test calls it, the helper names the row.
    # A helper the test does NOT call contributes nothing.
    assert host_rows_for(
        _cc, ["h"], known={"ws_a", "ws_b"},
        read={"t_host": "let p = build_ws_a_entry()?;"}.__getitem__,
        helpers={"build_ws_a_entry": 'fn build_ws_a_entry() { x("ws_a") }',
                 "build_ws_b_entry": 'fn build_ws_b_entry() { x("ws_b") }'},
    ) == ["ws_a"], "selftest: helper-hop derivation"
    # A `#[cfg(test)]` module's functions are not helpers: its `fn row()`
    # naming a row must not reach a test that merely says `row`.
    assert _strip_cfg_test_mods(
        'fn keep() { "a" }\n#[cfg(test)]\nmod tests {\n fn row() { "b" { } }\n}\nfn after() {}'
    ) == 'fn keep() { "a" }\n\nfn after() {}', "selftest: cfg(test) module stripped"
    # And on the real tree, the workspace half: the qos cell reaches its row
    # only through `build_native_workspace_rust_qos_entry`.
    _q = [c for c in runtime_cells() if c["id"] == "native-qos-override-rust-zenoh"]
    assert _q, "selftest: native-qos-override-rust-zenoh left CELLS — update this check"
    assert "workspace-features-rust-qos" in host_workspace_fixtures_for(_q, [_q[0]["id"]]), \
        "selftest: qos_override_e2e resolves workspace-features-rust-qos through its helper"

    # Issue 2383 — linux pair images, which no test names by id. The manifest
    # shape is parsed (rmw suffix stripped, `_` -> `-`), a named call reaches
    # OFF its coordinate, and a variable argument is a wildcard. A board cell
    # contributes nothing. Issue 3001: a host cell gets NO pair image by its
    # coordinate alone.
    _pairs = _linux_pair_rows([
        {"id": "c-l", "platform": "linux", "lang": "c", "bringup": "src/pubsub_bringup",
         "image": "linux_listener"},
        {"id": "c-l-cy", "platform": "linux", "lang": "c", "rmw": "cyclonedds",
         "bringup": "src/pubsub_bringup", "image": "linux_listener_cyclonedds"},
        {"id": "c-ss-cy", "platform": "linux", "lang": "c", "rmw": "cyclonedds",
         "bringup": "src/service_bringup", "image": "linux_service_server_cyclonedds"},
        {"id": "r-t", "platform": "linux", "lang": "rust", "bringup": "src/pubsub_bringup",
         "image": "linux_talker"},
        {"id": "demo", "platform": "linux", "lang": "c", "bringup": "src/demo_bringup",
         "image": "linux"},
        {"id": "nx", "platform": "nuttx", "lang": "c", "bringup": "src/pubsub_bringup",
         "image": "nuttx_listener"},
    ])
    assert {p["id"]: p["role"] for p in _pairs} == {
        "c-l": "listener", "c-l-cy": "listener", "c-ss-cy": "service-server", "r-t": "talker",
    }, _pairs
    _pc = [
        {"id": "rz", "platform": HOST_PLATFORM, "lang": "Rust", "rmw": "Zenoh", "test": "t_rz"},
        {"id": "bz", "platform": "ZephyrQemuCortexM", "lang": "C", "rmw": "Cyclonedds",
         "test": "t_bz"},
    ]
    assert host_workspace_fixtures_for(
        _pc, ["rz", "bz"], known=set(), pairs=_pairs, leaves=[], helpers={},
        read={"t_rz": 'linux_pair_image("c", "listener", Rmw::Cyclonedds)',
              "t_bz": 'linux_pair_image("c", case, Rmw::Cyclonedds)'}.__getitem__,
    ) == ["c-l-cy"], "selftest: pair rows by named call only, never by coordinate (issue 3001)"
    assert host_workspace_fixtures_for(
        _pc, ["rz"], known=set(), pairs=_pairs, leaves=[], helpers={},
        read={"t_rz": 'linux_pair_image("c", case, Rmw::Cyclonedds)'}.__getitem__,
    ) == ["c-l-cy", "c-ss-cy"], "selftest: a variable role is a wildcard"
    assert host_workspace_fixtures_for(
        _pc, ["rz"], known=set(), pairs=_pairs, leaves=[], helpers={},
        read={"t_rz": "fn t() {}"}.__getitem__,
    ) == [], "selftest: a cell whose test resolves no pair image derives none (issue 3001)"
    # Issue 3001 — the resolver spellings the coordinate rule used to cover:
    # a qualified RMW path, a trailing comma, the `build_native_<lang>` and
    # `build_example*_rmw("linux/...")` wrappers, and an rstest fixture that
    # reaches the resolver two helpers down.
    _resolvers = {
        "c_ss_binary": "fn c_ss_binary() -> PathBuf { build_c_ss().require() }",
        "build_c_ss": 'fn build_c_ss() { linux_pair_image("c", "service-server", Rmw::Cyclonedds) }',
    }
    for _text, _want in (
        ('linux_pair_image("c", "listener", FixtureRmw::Cyclonedds)', ["c-l-cy"]),
        ('fixtures::linux_pair_image(\n  "c",\n  "listener",\n  fixtures::Rmw::Cyclonedds,\n)',
         ["c-l-cy"]),
        ('build_native_rust_example_rmw("talker", "talker", Rmw::Zenoh)', ["r-t"]),
        ('build_native_c_example_rmw(\n  "listener",\n  "c_listener",\n  fixtures::Rmw::Cyclonedds,\n)',
         ["c-l-cy"]),
        ('build_example_cmake_rmw("linux/c/listener", "c_listener", Rmw::Zenoh)', ["c-l"]),
        ("fn t(c_ss_binary: PathBuf) {}", ["c-ss-cy"]),
    ):
        _got = host_workspace_fixtures_for(
            _pc, ["rz"], known=set(), pairs=_pairs, leaves=[], helpers=_resolvers,
            read={"t_rz": _text}.__getitem__)
        assert _got == _want, f"selftest: resolver spelling {_text!r} -> {_got}, want {_want}"
    # And on the real tree: the cell that was UNMET for this reason.
    _b = [c for c in runtime_cells() if c["id"] == "bridge-zenoh-to-cyclone-imperative"]
    assert _b, "selftest: bridge-zenoh-to-cyclone-imperative left CELLS — update this check"
    assert "workspace-c-native-listener-cyclonedds" in host_workspace_fixtures_for(
        _b, [_b[0]["id"]]
    ), "selftest: bridge_zenoh_to_cyclonedds resolves the C Cyclone listener pair image"

    # phase-531 W6 — migrated linux leaves; the language workspaces and other
    # platforms are not. B16 — by NAME: a host cell on the leaf's own
    # coordinate whose test never names the leaf gets nothing (the coordinate
    # rule built 80 rows for 41 cells), a leaf named two helpers down is
    # reached, and a sibling directory sharing the prefix is not.
    _leaves = _linux_migrated_leaf_rows([
        {"id": "rt", "platform": "linux", "lang": "rust", "dir": "examples/linux/rust/talker"},
        {"id": "rt-x", "platform": "linux", "lang": "rust", "rmw": "xrce",
         "dir": "examples/linux/rust/talker"},
        {"id": "rt-rtic", "platform": "linux", "lang": "rust",
         "dir": "examples/linux/rust/talker-rtic"},
        {"id": "sink", "platform": "linux", "lang": "rust",
         "dir": "packages/testing/nros-tests/bins/int32-sink"},
        {"id": "ws", "platform": "linux", "lang": "rust", "dir": "examples/workspaces/rust"},
        {"id": "tx", "platform": "threadx-linux", "lang": "rust", "dir": "examples/threadx-linux/rust/talker"},
    ])
    assert [l["id"] for l in _leaves] == ["rt", "rt-x", "rt-rtic", "sink"], _leaves
    assert host_workspace_fixtures_for(
        _pc, ["rz"], known=set(), pairs=[], leaves=_leaves, helpers={},
        read={"t_rz": ""}.__getitem__,
    ) == [], "selftest: a migrated leaf is NOT derived by coordinate (B16)"
    _hops = {
        "talker_pair": "fn talker_pair() { let t = build_talker()?; }",
        "build_talker": 'fn build_talker() { build_example_cmake_rmw("linux/rust/talker", "t") }',
        "build_sink": 'fn build_sink() { let dir = "packages/testing/nros-tests/bins/int32-sink"; }',
        "build_rtic": 'fn build_rtic() { x("examples/linux/rust/talker-rtic") }',
    }
    assert host_workspace_fixtures_for(
        _pc, ["rz", "bz"], known=set(), pairs=[], leaves=_leaves, helpers=_hops,
        read={"t_rz": "talker_pair(); build_sink();", "t_bz": "build_rtic();"}.__getitem__,
    ) == ["rt", "rt-x", "sink"], "selftest: a migrated leaf by name, through helpers"
    assert _reached("a()", {"a": "fn a() { b() }", "b": "fn b() { c() }",
                            "c": "fn c() {}", "d": "fn d() {}"}) == \
        "a()fn a() { b() }fn b() { c() }fn c() {}", "selftest: helper reach is transitive"
    # The guard: a resolved row the derivation did not build is named, and a
    # row of another kind (a group row, a west leaf) is not its business.
    with tempfile.TemporaryDirectory() as _ev:
        Path(_ev, "1.jsonl").write_text(
            '{"test": "t1", "binary": "b", "row": "rt", "kind": "workspace_fixture"}\n'
            '{"test": "t2", "binary": "b", "row": "rt-rtic", "kind": "workspace_fixture"}\n'
            '{"test": "t3", "binary": "b", "row": "grp", "kind": "fixture"}\n'
            'not json\n', encoding="utf-8")
        assert resolved_rows_outside(Path(_ev), {"rt"}) == ["rt-rtic (b::t2)"], \
            "selftest: the guard names a resolved row the derivation dropped"
    # And on the real tree: the cell that was UNMET for this reason.
    assert "native-rust-talker" in host_workspace_fixtures_for(
        _b, [_b[0]["id"]]
    ), "selftest: bridge_zenoh_to_cyclonedds builds the migrated linux Rust talker"
    # Issue 3001 — narrowing may never drop a row a passing run USED. The
    # snapshot holds what each host test binary resolved in green live-peer
    # runs; the derivation over the recorded cells must still hold every row
    # of it, per binary where the binary is a cell's test.
    _snap = tomllib.loads((ROOT / ".config" / "live-peer-resolved-rows.toml").read_text())
    _host_cells = runtime_cells()
    _rec = in_runner(_host_cells, sorted(
        e["cell"] for e in load_ledger(read_ledger(
            ROOT / ".config" / "interop-verdicts.toml", required=True))
        if e.get("verdict") == "pass"), "host")
    _all = set(host_workspace_fixtures_for(_host_cells, _rec))
    _missing = sorted({r for rows in _snap.values() for r in rows} - _all)
    assert not _missing, (
        f"selftest: the host derivation drops row(s) a green live-peer run resolved "
        f"(.config/live-peer-resolved-rows.toml): {_missing}")
    for _bin, _rows in sorted(_snap.items()):
        _ids = [c for c in _rec if any(x["id"] == c and x["test"] == _bin for x in _host_cells)]
        if _ids:
            _short = sorted(set(_rows) - set(host_workspace_fixtures_for(_host_cells, _ids)))
            assert not _short, f"selftest: {_bin}'s own cells no longer derive {_short}"
    # And a cell derives what it launches, not its coordinate's pair images:
    # each lifecycle-pair cell resolves its rows by literal id, and must not
    # pull in the talker/listener/service/action images of its (lang, rmw).
    for _lp in [c for c in _host_cells if c["id"].startswith("native-lifecycle-pair-")]:
        _got = set(host_workspace_fixtures_for(_host_cells, [_lp["id"]]))
        assert _got == {"c-lifecycle-pair", "c-lifecycle-pair-xrce", "c-lifecycle-pair-cyclonedds",
                        "cpp-lifecycle-pair", "cpp-lifecycle-pair-xrce",
                        "cpp-lifecycle-pair-cyclonedds"}, (
            f"selftest: {_lp['id']} derives {sorted(_got)}, not the six lifecycle-pair rows "
            f"lifecycle_pair_interop launches (issue 3001)")

    # And the size of the whole host set, pinned so a rule that re-widens it
    # shows up here and not as a cancelled 350-min job. 97 on 2026-11-23,
    # against 141 under the coordinate rule for leaves; 66 on 2026-11-27 once
    # pair images were derived by name too (issue 3001), of which 39 were
    # resolved in three green runs. Raise it deliberately when cells are
    # added, with the new count.
    # 73 on 2026-12-16: #6840's four `native-action-layout-rust-*` cells add
    # the four NestedMessage probe rows (server + client x zenoh + cyclone),
    # 14-18 s each on a warm local build.
    _real_cells = runtime_cells()
    _passing = in_runner(_real_cells, sorted(
        e["cell"] for e in load_ledger(read_ledger(
            ROOT / ".config" / "interop-verdicts.toml", required=True))
        if e.get("verdict") == "pass"), "host")
    _n = len(host_workspace_fixtures_for(_real_cells, _passing))
    assert _n <= HOST_WORKSPACE_ROWS_CEILING, (
        f"selftest: the host cells derive {_n} workspace rows, over the ceiling "
        f"{HOST_WORKSPACE_ROWS_CEILING} (B16: each is a from-scratch build in a 350-min job)")

    # And on the real tree: the cell that was red for this reason.
    _real = [c for c in runtime_cells() if c["id"] == "native-multinode-cpp-zenoh"]
    assert _real, "selftest: native-multinode-cpp-zenoh left CELLS — update this check"
    assert "cpp_robot_entry" in host_compile_checks_for(_real, [_real[0]["id"]]), \
        "selftest: cpp_multi_node_entry resolves cpp_robot_entry"

    # The narrowing map: present, and pointing at something that exists.
    assert narrowing_for(["zephyr-qos-rust-zenoh"]) == [
        "NROS_ZEPHYR_FIXTURE_FILTER=build-ws-rs-qos-entry-zenoh"
    ], narrowing_for(["zephyr-qos-rust-zenoh"])
    # Issue 1758 — an EXACT key is never joined: two FreeRTOS cells are two
    # build passes, not one id nobody has.
    _two = narrowing_for([
        "freertos-mps2-pubsub-c-zenoh-n2r",
        "freertos-an536-pubsub-cpp-cyclone-n2r",
    ])
    assert _two == [
        "NROS_FIXTURE_ID=workspace-c-freertos",
        "NROS_FIXTURE_ID=workspace-cpp-mps3-an536-freertos-slirp",
    ], _two
    assert narrowing_for([
        "zephyr-qos-rust-zenoh", "zephyr-cortex-m-pubsub-c-zenoh",
    ]) == [
        "NROS_ZEPHYR_FIXTURE_FILTER="
        "build-cortex-m-c-talker-zenoh|build-ws-rs-qos-entry-zenoh"
    ]
    try:
        narrowing_for(["a-board-cell-nobody-mapped"])
    except LedgerError as e:
        assert "a-board-cell-nobody-mapped" in str(e), e
    else:
        raise AssertionError(
            "selftest: an unmapped board cell was given no fixture narrowing, "
            "which builds every leaf of its scope or none of them"
        )
    for plat, why in (
        ("Fvp", "a platform mapped to None"),
        ("Bicycle", "a platform the map has never heard of"),
    ):
        try:
            scopes_for([plat])
        except LedgerError as e:
            assert plat in str(e), f"selftest: the error does not name {plat}: {e}"
        else:
            raise AssertionError(f"selftest: {why} was given an empty scope set")

    synth = [
        {"id": "h", "platform": "Linux", "test": "alpha_e2e", "tier": "Runtime"},
        {"id": "b", "platform": "ZephyrNativeSim", "test": "zed_e2e", "tier": "Runtime"},
    ]
    assert in_runner(synth, ["h", "b"], "host") == ["h"], "selftest: host filter"
    assert in_runner(synth, ["h", "b"], "board") == ["b"], "selftest: board filter"
    # Issue 1758 — a board row belongs to exactly one image's job.
    for plat in BOARD_SCOPES:
        if BOARD_SCOPES[plat] is not None:
            assert plat in BOARD_IMAGES, f"selftest: {plat} has scopes and no image"
    assert runs_on("FreertosMps2", "board-ci"), "selftest: freertos is a ci-image row"
    assert not runs_on("FreertosMps2", "board-zephyr"), "selftest: freertos in zephyr"
    assert runs_on("ZephyrNativeSim", "board-zephyr"), "selftest: zephyr row"
    assert not runs_on(HOST_PLATFORM, "board-ci"), "selftest: host is no board row"
    assert in_runner(synth, ["h", "b"], "all") == ["h", "b"], "selftest: all filter"
    assert in_runner(synth, ["h", "gone"], "all") == ["h"], (
        "selftest: an id no longer in CELLS crashed the lane instead of being "
        "dropped"
    )

    # The guard: a run in which the membership only SKIPPED is not a verdict.
    (tmp / "skips.xml").write_text(
        _junit([("alpha_e2e", "meets_a_peer", "skip"),
                ("alpha_e2e", "cases_bound_to_interop_cells", "pass")])
    )
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = assert_ran(tmp, ["cell-alpha"], cells, src, owners, "host")
    assert rc == 3, "selftest: a wholly-skipped membership reported a verdict"
    assert "cell-alpha" in buf.getvalue(), buf.getvalue()

    (tmp / "real.xml").write_text(
        _junit([("alpha_e2e", "meets_a_peer", "pass")])
    )
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = assert_ran(tmp, ["cell-alpha"], cells, src, owners, "host")
    assert rc == 0, (
        f"selftest: a cell that DID produce a result was called a skip: "
        f"{buf.getvalue()}"
    )

    # #5204: a quarantined case RAN. `quarantine.py --demote` writes it as
    # `<skipped type="nros:quarantine">`; it is a (failed) result, not a skip.
    qdir = tmp / "quarantined"
    qdir.mkdir()
    (qdir / "q.xml").write_text(
        '<?xml version="1.0"?><testsuites><testsuite name="nros-tests::alpha_e2e">'
        '<testcase classname="nros-tests::alpha_e2e" name="meets_a_peer">'
        '<skipped type="nros:quarantine" message="quarantined">x</skipped>'
        '</testcase></testsuite></testsuites>'
    )
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = assert_ran(qdir, ["cell-alpha"], cells, src, owners, "host")
    assert rc == 0, (
        f"selftest: a quarantined case was called a skip, so the quarantine "
        f"failed the lane it exists to unblock: {buf.getvalue()}"
    )
    seen_q, _ = observed(qdir / "q.xml", cells, src, owners)
    assert seen_q.get("cell-alpha", {}).get("failed") == ["meets_a_peer"], (
        f"selftest: a quarantined case was not kept as a failure: {seen_q}"
    )

    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = assert_ran(tmp / "nowhere", ["cell-alpha"], cells, src, owners, "board")
    assert rc == 3 and "no junit at all" in buf.getvalue(), (
        f"selftest: an absent junit dir passed the guard: {buf.getvalue()}"
    )

    # Issue 1800 — a declared ROS 2 test must produce a result on the host
    # runner; a skip or an absent case is not one, and the board runner owns
    # none of them.
    for b, case in HOST_ROS2_TESTS:
        assert (TESTS_DIR / f"{b}.rs").is_file(), f"selftest: {b}.rs is gone"
        assert re.search(rf"\bfn\s+{re.escape(case)}\b", (TESTS_DIR / f"{b}.rs").read_text()), (
            f"selftest: HOST_ROS2_TESTS names {b}::{case}, which the source no longer defines"
        )
    d = tmp / "ros2-tests"
    d.mkdir(exist_ok=True)
    # Every other declared test passes, so the verdict is the first one's alone.
    for ob, ocase in HOST_ROS2_TESTS[1:]:
        (d / f"{ob}.xml").write_text(_junit([(ob, ocase, "pass")]))
    b, case = HOST_ROS2_TESTS[0]
    for outcome, want in (("pass", 0), ("fail", 0), ("skip", 3)):
        (d / f"{b}.xml").write_text(_junit([(b, case, outcome)]))
        with contextlib.redirect_stdout(io.StringIO()):
            rc = assert_ros2_tests_ran(d, "host")
        assert rc == want, f"selftest: a declared ROS 2 test that {outcome}ed gave {rc}"
    (d / f"{b}.xml").unlink()
    with contextlib.redirect_stdout(io.StringIO()):
        assert assert_ros2_tests_ran(d, "host") == 3, "selftest: an absent junit passed"
        assert assert_ros2_tests_ran(d, "board") == 0, "selftest: the board runner owns a ROS 2 test"


def _self_test_case_map(
    cells: list[dict], owners: list[dict], src: dict[str, str | None]
) -> None:
    """The case → cell map's negative controls (issue 1191).

    Two halves: the case names are DERIVED from the source (so the map cannot
    quietly go stale), and the map is exhaustive and disjoint over them (so no
    case is evidence twice, and none stops being evidence unnoticed).
    """
    # rstest's naming, including the padding rule — `case_{i:0width}`, width =
    # the digit count of the case TOTAL, which is why nine cases are `case_1`
    # and ten would be `case_01`.
    assert source_cases(_GAMMA_RS, "gamma_e2e") == [
        "pair::case_1_pubsub", "pair::case_2_service",
        "host_only_probe", "cases_bound_to_interop_cells",
    ], source_cases(_GAMMA_RS, "gamma_e2e")
    wide = "#[rstest]\n" + "".join(
        f"#[case::v{i}(x)]\n" for i in range(1, 11)
    ) + "fn many(#[case] x: u8) { }\n"
    assert source_cases(wide, "wide")[:2] == ["many::case_01_v1", "many::case_02_v2"], (
        f"selftest: rstest's zero-padding is not modelled: {source_cases(wide, 'wide')[:2]}"
    )
    assert source_cases("#[rstest]\nfn solo(f: Fix) { }\n", "solo") == ["solo"], (
        "selftest: an rstest with no cases is not the plain fn name"
    )
    assert source_cases("fn helper(#[case] x: u8) { }\n", "h") == [], (
        "selftest: an un-annotated fn was read as a test case"
    )
    try:
        source_cases("#[rstest]\n#[values(1, 2)]\nfn m(x: u8) { }\n", "m")
    except _sib.ParseError as e:
        assert "values" in str(e), e
    else:
        raise AssertionError(
            "selftest: a case-naming shape the derivation cannot model was "
            "given a guessed name instead of raising"
        )
    assert runnable_cases(_GAMMA_RS, "gamma_e2e") == [
        "pair::case_1_pubsub", "pair::case_2_service", "host_only_probe",
    ], "selftest: the binding test was left in the evidence set"

    assert map_problems(cells, src, owners) == [], (
        f"selftest: rejected a correct map: {map_problems(cells, src, owners)}"
    )

    def bad_map(rows, want, why):
        got = map_problems(cells, src, rows)
        assert any(want in p for p in got), f"selftest: {why} (got {got})"

    bad_map([], "says which case is whose for NONE", "an unmapped shared binary")
    bad_map(
        [o for o in owners if o["case"] != "pair::case_2_service"],
        "owns no case",
        "a cell of a shared binary owning no case",
    )
    bad_map(
        [o for o in owners if o["case"] != "host_only_probe"],
        "does not name it",
        "a case the map forgot",
    )
    renamed = [dict(o) for o in owners]
    renamed[0]["case"] = "pair::case_1_renamed"
    bad_map(renamed, "does not run any such case", "a stale case name")
    twice = owners + [dict(owners[0], cell="cell-gamma-service")]
    bad_map(twice, "claimed twice", "one case owned by two cells")
    elsewhere = [dict(o) for o in owners]
    elsewhere[0] = dict(elsewhere[0], cell="cell-alpha")
    bad_map(elsewhere, "whose test binary is", "a case naming another binary's cell")
    ghost = [dict(o) for o in owners]
    ghost[0] = dict(ghost[0], cell="cell-nowhere")
    bad_map(ghost, "not a `Tier::Runtime` interop cell", "a case naming no cell")
    reasonless = [dict(o, reason="") if o["cell"] is None else o for o in owners]
    bad_map(reasonless, "owns no cell and says no why", "an unexplained unowned case")
    binding_cited = owners + [
        dict(owners[0], case="cases_bound_to_interop_cells", cell="cell-gamma-pubsub")
    ]
    bad_map(binding_cited, "BINDING test", "a binding test named as a cell's case")
    # `record()` filters these by the binary they name, so every message must
    # name one — a map problem invisible to that filter is a broken map used.
    for rows in (
        [], renamed, twice, elsewhere, ghost, reasonless, binding_cited,
        [o for o in owners if o["case"] != "host_only_probe"],
    ):
        for p in map_problems(cells, src, rows):
            assert "gamma_e2e" in p, (
                f"selftest: a map problem names no test binary, so `--record` "
                f"would not see it: {p!r}"
            )


def _self_test_junit(
    tmp: Path, cells: list[dict], src: dict[str, str | None], owners: list[dict]
) -> None:
    """The junit half of the negative controls — one temp dir, cleaned up."""
    only_skips = tmp / "skips.xml"
    only_skips.write_text(
        _junit([("alpha_e2e", "meets_a_peer", "skip"),
                ("alpha_e2e", "cases_bound_to_interop_cells", "pass")])
    )
    seen, orphan = observed(only_skips, cells, src, owners)
    assert seen["cell-alpha"]["verdict"] == [], (
        "selftest: a binding test was counted as a verdict — the whole defect"
    )
    assert seen["cell-alpha"]["skipped"] == ["meets_a_peer"], seen
    assert not orphan, orphan
    assert after_run(only_skips, cells, src, owners, load_ledger(_OK_LEDGER)), (
        "selftest: a wholly-skipped interop binary printed nothing"
    )

    real = tmp / "real.xml"
    real.write_text(_junit([("beta_e2e", "delivers", "pass"),
                            ("beta_e2e", "cases_bound_to_interop_cells", "pass")]))
    src2 = dict(src, beta_e2e=_BETA_RS + "\n#[test]\nfn delivers() { assert!(x); }\n")
    seen, _ = observed(real, cells, src2, owners)
    assert seen["cell-beta"]["verdict"] == ["delivers"], seen
    lines = after_run(real, cells, src2, owners, load_ledger(_OK_LEDGER))
    assert any("cell-beta" in ln for ln in lines), (
        f"selftest: a cell that produced a verdict with no record was not named: {lines}"
    )

    assert observed(tmp / "nope.xml", cells, src, owners) == ({}, {}), (
        "selftest: invented results from a junit that does not exist"
    )

    # --- issue 1191: one binary, two cells, one failure -------------------
    # The measured shape, in miniature: a run where one cell's case FAILS and
    # the other's PASSES. Before the map, the failure vetoed both.
    mixed = tmp / "mixed.xml"
    mixed.write_text(
        _junit([("gamma_e2e", "pair::case_1_pubsub", "pass"),
                ("gamma_e2e", "pair::case_2_service", "fail"),
                ("gamma_e2e", "host_only_probe", "pass"),
                ("gamma_e2e", "cases_bound_to_interop_cells", "pass")])
    )
    seen, orphan = observed(mixed, cells, src, owners)
    assert not orphan, f"selftest: a mapped case read as unattributed: {orphan}"
    assert seen["cell-gamma-pubsub"] == {
        "verdict": ["pair::case_1_pubsub"], "skipped": [], "failed": []
    }, seen["cell-gamma-pubsub"]
    assert seen["cell-gamma-service"]["failed"] == ["pair::case_2_service"], seen
    assert "host_only_probe" not in str(seen), (
        "selftest: an `unowned(...)` case was counted as some cell's evidence"
    )

    def rec(cell, junit, issue=""):
        """`--record`, against a ledger of its own, output captured.

        Captured because this runs on the NORMAL path of every invocation
        (`_test-summary` calls it at the tail of every sweep): a negative
        control must not print `recorded ...` where a real recording would.
        """
        global LEDGER
        keep, LEDGER = LEDGER, tmp / f"ledger-{cell}.toml"
        out, err = io.StringIO(), io.StringIO()
        try:
            args = argparse.Namespace(
                record=cell, junit=str(junit), where="selftest", run="",
                evidence="", issue=issue,
            )
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                rc = record(args, cells, src, owners)
            said = out.getvalue() + err.getvalue()
            return rc, (LEDGER.read_text() if LEDGER.exists() else ""), said
        finally:
            LEDGER = keep

    rc, text, _ = rec("cell-gamma-pubsub", mixed)
    assert rc == 0 and "cell-gamma-pubsub" in text, (
        f"selftest: a cell whose OWN case passed was refused a verdict because a "
        f"sibling cell's case failed — that is issue 1191 (rc={rc})"
    )
    assert "pair::case_2_service" not in text, (
        "selftest: recorded another cell's case as this cell's evidence"
    )
    rc, _, said = rec("cell-gamma-service", mixed)
    assert rc == 1 and "pair::case_2_service FAILED" in said, (
        f"selftest: recorded a FAILING cell with no --issue — attribution must "
        f"still refuse in the failing direction ({said!r})"
    )
    rc, text, _ = rec("cell-gamma-service", mixed, issue="1137")
    assert rc == 0 and 'issue = "1137"' in text, (
        f"selftest: a failing cell with an issue was refused (rc={rc})"
    )

    # A junit whose binary ran a case the map does not name: neither dropped
    # nor spread — the recording is refused until the map covers it.
    strange = tmp / "strange.xml"
    strange.write_text(
        _junit([("gamma_e2e", "pair::case_1_pubsub", "pass"),
                ("gamma_e2e", "pair::case_3_lifecycle", "pass")])
    )
    seen, orphan = observed(strange, cells, src, owners)
    assert orphan == {"gamma_e2e": ["pair::case_3_lifecycle"]}, orphan
    rc, _, said = rec("cell-gamma-pubsub", strange)
    assert rc == 1 and "does not name" in said, (
        f"selftest: recorded from a junit carrying a case interop::CASE_CELLS "
        f"does not name — the map and the binary that RAN disagree ({said!r})"
    )

    # And a cell whose own cases all skipped is still refused, even though a
    # sibling cell in the same binary produced a result.
    half = tmp / "half.xml"
    half.write_text(
        _junit([("gamma_e2e", "pair::case_1_pubsub", "pass"),
                ("gamma_e2e", "pair::case_2_service", "skip")])
    )
    rc, _, said = rec("cell-gamma-service", half)
    assert rc == 1 and "SKIPPED" in said, (
        f"selftest: recorded a verdict for a cell whose every case SKIPPED, on "
        f"the strength of a sibling's pass ({said!r})"
    )


# --- entry point ---------------------------------------------------------


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(add_help=True)
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--report", action="store_true")
    ap.add_argument("--after-run", nargs="?", const=str(DEFAULT_JUNIT), default=None)
    ap.add_argument("--record", metavar="CELL")
    ap.add_argument("--junit")
    ap.add_argument("--where", default="")
    ap.add_argument("--run", default="")
    ap.add_argument("--evidence", default="")
    ap.add_argument("--issue", default="")
    ap.add_argument("--ledger", default=None, help="override (self-test / demos)")
    ap.add_argument(
        "--list-passing",
        action="store_true",
        help="cell ids with a recorded PASS, one per line — the membership of "
        "phase-433 W5's regression lane, which is the ledger and not a "
        "hand-kept list",
    )
    ap.add_argument(
        "--by-binary",
        action="store_true",
        help="with --list-passing, emit the distinct TEST BINARIES those cells "
        "live in instead of the cell ids (several cells share one binary)",
    )
    ap.add_argument(
        "--filters",
        action="store_true",
        help="with --list-passing, emit one `<binary>\\t<nextest filter>` line "
        "per test binary, selecting ONLY the cases the passing cells recorded "
        "(issue 1758): `binary(=x)` alone also runs the binary's unrecorded "
        "cases, whose fixtures this lane's build never selected",
    )
    ap.add_argument(
        "--runner",
        choices=RUNNERS,
        default="all",
        help="phase-441 W4 — narrow to the cells whose BOARD is the runner "
        "itself (`host`) or is not (`board`). Derived from the cell's platform "
        "coordinate, never from the ledger",
    )
    ap.add_argument(
        "--scopes",
        choices=("setup", "build"),
        help="with --list-passing --runner board, emit the scope tokens those "
        "cells need for that verb (`just setup <scope>` / `just build <scope>`) "
        "instead of the cell ids",
    )
    ap.add_argument(
        "--narrowing",
        action="store_true",
        help="with --list-passing --runner board, emit the `KEY=value` env "
        "assignments that narrow the fixture build to the leaves those cells "
        "resolve",
    )
    ap.add_argument(
        "--host-builds",
        action="store_true",
        help="with --list-passing --runner host, emit the `linux <lang> <rmw>` "
        "fixture builds those cells need, derived from their coordinates and "
        "narrowed to pairs the manifest has rows for",
    )
    ap.add_argument(
        "--host-compile-checks",
        action="store_true",
        help="with --list-passing --runner host, emit the `[[compile_check_fixture]]` "
        "ids those cells' tests resolve (a quoted id in the test source), which "
        "`--host-builds` cannot express",
    )
    ap.add_argument(
        "--host-workspace-fixtures",
        action="store_true",
        help="with --list-passing --runner host, emit the `[[workspace_fixture]]` "
        "ids those cells' tests resolve, directly or through a nros-tests helper",
    )
    ap.add_argument(
        "--check-resolved",
        metavar="DIR",
        help="with --list-passing --runner host --host-workspace-fixtures, "
        "after the cells ran: exit 1 naming every workspace row the evidence "
        "ledger in DIR says a test resolved that the derivation did not "
        "build, so a narrowed derivation can never drop a row silently",
    )
    ap.add_argument(
        "--workspace-fixtures-of-test",
        metavar="TEST",
        help="the `[[workspace_fixture]]` ids one nros-tests test binary "
        "resolves, directly or through a nros-tests helper, whatever the "
        "ledger says: for a lane that runs one test outside the cell matrix "
        "(host-tests' rt-sched job)",
    )
    ap.add_argument(
        "--assert-ran",
        metavar="DIR",
        help="phase-441 W4 — every junit in DIR, together: exit 3 naming the "
        "cells with a recorded PASS (in --runner scope) that produced no "
        "non-skip result. A skip is not a verdict, so a lane that skips its "
        "membership has not guarded it",
    )
    args = ap.parse_args(argv)

    if args.self_test:
        self_test(verbose=True)
        return 0
    # Always, not behind a flag: a negative control nobody runs is a comment.
    self_test()

    if args.workspace_fixtures_of_test:
        test = args.workspace_fixtures_of_test
        if not (TESTS_DIR / f"{test}.rs").is_file():
            print(f"check-interop-verdicts: no test {test} in {_rel(TESTS_DIR)}", file=sys.stderr)
            return 1
        pseudo = [{"id": test, "test": test, "platform": HOST_PLATFORM}]
        rows = host_rows_for(pseudo, [test], _table_ids("workspace_fixture"))
        if not rows:
            print(f"check-interop-verdicts: {test} resolves no workspace fixture", file=sys.stderr)
            return 1
        print("\n".join(rows))
        return 0

    global LEDGER
    if args.ledger:
        LEDGER = Path(args.ledger).resolve()

    try:
        cells = runtime_cells()
        owners = _sib.parse_case_owners(_sib.INTEROP_RS.read_text(encoding="utf-8"))
    except _sib.ParseError as e:
        print(f"check-interop-verdicts: {e}", file=sys.stderr)
        return 1
    sources = test_sources(cells)
    try:
        text = read_ledger(LEDGER, required=args.ledger is None)
    except LedgerError as e:
        print(f"check-interop-verdicts: {e}", file=sys.stderr)
        return 1
    today = datetime.date.today()

    if args.record:
        if not args.where:
            print(
                "check-interop-verdicts: --record needs --where (which host, which "
                "box, which lane produced this). A verdict with no provenance is "
                "the claim, not the evidence.",
                file=sys.stderr,
            )
            return 1
        return record(args, cells, sources, owners)

    if args.after_run is not None:
        try:
            entries = load_ledger(text)
        except LedgerError:
            entries = []
        for line in after_run(
            Path(args.after_run), cells, sources, owners, entries
        ):
            print(line)
        return 0

    if args.list_passing or args.assert_ran:
        try:
            entries = load_ledger(text)
        except LedgerError as e:
            print(f"check-interop-verdicts: {e}", file=sys.stderr)
            return 1
        passing = sorted(
            e["cell"] for e in entries if e.get("verdict") == "pass"
        )
        try:
            passing = in_runner(cells, passing, args.runner)
        except LedgerError as e:
            print(f"check-interop-verdicts: {e}", file=sys.stderr)
            return 1

    if args.assert_ran:
        rc = assert_ran(
            Path(args.assert_ran), passing, cells, sources, owners, args.runner
        )
        return max(rc, assert_ros2_tests_ran(Path(args.assert_ran), args.runner))

    if args.list_passing:
        by_id = {c["id"]: c for c in cells}
        if args.host_workspace_fixtures:
            try:
                rows = host_workspace_fixtures_for(cells, passing)
                platform = {r["id"]: r.get("platform") for r in _fixture_rows().load_manifest(
                    FIXTURES_TOML).get("workspace_fixture", [])}
            except (LedgerError, OSError, tomllib.TOMLDecodeError) as e:
                print(f"check-interop-verdicts: {e}", file=sys.stderr)
                return 1
            # The host job builds every row as `linux`, so a row of another
            # platform here is a derivation that over-reached (run
            # 45110360962: a unit test's fixture in nros-tests). Say which,
            # rather than letting the builder stop 70 rows in.
            foreign = [f"{i} ({platform.get(i)})" for i in rows if platform.get(i) != "linux"]
            if foreign:
                print("check-interop-verdicts: the host cells' derivation names workspace "
                      f"rows of another platform: {', '.join(foreign)}", file=sys.stderr)
                return 1
            if args.check_resolved:
                missed = resolved_rows_outside(Path(args.check_resolved), set(rows))
                if missed:
                    print("check-interop-verdicts: the host cells resolved workspace rows "
                          "their derivation did not build (B16 -- teach the derivation "
                          "the spelling, never re-widen it):\n  " + "\n  ".join(missed),
                          file=sys.stderr)
                    return 1
                print(f"check-interop-verdicts: every resolved workspace row was derived "
                      f"({len(rows)} built)")
                return 0
            print("\n".join(rows))
            return 0
        if args.host_compile_checks:
            try:
                extra = [] if args.runner.startswith("board") else _host_ros2_pseudo_cells()
                print("\n".join(host_compile_checks_for(
                    cells + extra, passing + [c["id"] for c in extra]
                )))
            except (LedgerError, OSError, tomllib.TOMLDecodeError) as e:
                print(f"check-interop-verdicts: {e}", file=sys.stderr)
                return 1
            return 0
        if args.host_builds:
            try:
                print("\n".join(host_builds_for(cells, passing)))
            except LedgerError as e:
                print(f"check-interop-verdicts: {e}", file=sys.stderr)
                return 1
            return 0
        if args.scopes or args.narrowing:
            try:
                if args.scopes:
                    print("\n".join(
                        scopes_for(
                            (by_id[c]["platform"] for c in passing), args.scopes
                        )
                    ))
                if args.narrowing:
                    print("\n".join(narrowing_for(passing)))
            except LedgerError as e:
                print(f"check-interop-verdicts: {e}", file=sys.stderr)
                return 1
        elif args.filters:
            # Issue 1758 — the lane's RUN scope is the cases it RECORDED. Its
            # build is derived from the same passing cells (`--host-builds`),
            # so a case the ledger never recorded may need a fixture nothing
            # built. Before #1758 that case skipped and the lane read green;
            # now it fails, which is right of the case and wrong of the lane.
            cases: dict[str, set[str]] = {}
            for e in entries:
                if e.get("verdict") != "pass" or e["cell"] not in passing:
                    continue
                b = by_id[e["cell"]].get("test")
                if b:
                    cases.setdefault(b, set()).update(e["tests"])
            for b, t in host_ros2_tests(args.runner):
                cases.setdefault(b, set()).add(t)
            for b in sorted(cases):
                expr = " or ".join(f"test(={t})" for t in sorted(cases[b]))
                print(f"{b}\tbinary(={b}) and ({expr})")
        elif args.by_binary:
            # A cell whose id is no longer in CELLS is the ledger gate's problem,
            # not this lane's — skip it here rather than crash the run that is
            # supposed to detect regressions. (`in_runner` has already dropped
            # those, so this reads only the cells that survived it.)
            #
            # A binary hosting cells of BOTH runners cannot be narrowed by
            # binary at all — `binary(=x)` runs every case in it — so it is a
            # hard error rather than a silent mis-assignment. Nothing in the
            # tree is shaped that way today; a future cell that shares a binary
            # across boards needs a case-level filter, and this says so at the
            # moment it is written.
            mixed = sorted(
                {
                    by_id[c]["test"]
                    for c in passing
                    if by_id[c].get("test")
                }
                & {
                    by_id[c]["test"]
                    for c in in_runner(
                        cells,
                        [e["cell"] for e in entries if e.get("verdict") == "pass"],
                        "board" if args.runner == "host" else "host",
                    )
                    if by_id[c].get("test")
                }
            )
            if args.runner != "all" and mixed:
                print(
                    f"check-interop-verdicts: {', '.join(mixed)} host(s) passing "
                    f"cells on BOTH runners; `binary(=…)` cannot express that "
                    f"split. Give the board cell its own test binary, or filter "
                    f"by case.",
                    file=sys.stderr,
                )
                return 1
            bins = sorted(
                {by_id[c]["test"] for c in passing if by_id[c].get("test")}
            )
            print("\n".join(bins))
        else:
            print("\n".join(passing))
        return 0

    if args.report:
        try:
            entries = load_ledger(text)
        except LedgerError as e:
            print(f"check-interop-verdicts: {e}", file=sys.stderr)
            return 1
        print("\n".join(report_lines(cells, entries, _sib.runners(), today)))
        return 0

    try:
        # GitHub #6700: only the tracked ledger has a "main" to ask.
        tracked = LEDGER == ROOT / ".config" / "interop-verdicts.toml"
        problems, stats = evaluate(
            cells, text, sources, issue_status, today, owners,
            main_ledger=(lambda: git_history.read_at_main(
                ROOT, ".config/interop-verdicts.toml")) if tracked else None,
        )
    except LedgerError as e:
        print(f"check-interop-verdicts: {e}", file=sys.stderr)
        return 1
    # phase-472 W4 — print both populations; an empty one is not a pass. A
    # ledger with no entries is the missing-ledger hole in a different shape
    # (the lane that derives from it has no membership), so it must be
    # declared rather than read as OK.
    ok = require_population(stats["runtime"], "Runtime interop cell(s)",
                            gate="check-interop-verdicts")
    ok = require_population(len(load_ledger(text)), f"recorded verdict(s) in {_rel(LEDGER)}",
                            gate="check-interop-verdicts") and ok
    if not ok:
        return 1
    for note in stats["stale_base"]:
        print(f"[stale-base] {note}. A merge on main closed the issue and replaced\n"
              f"      the verdict; this tree predates it, and a rebase onto main\n"
              f"      brings main's entry.")
    if problems:
        print("check-interop-verdicts: the live-peer verdict ledger is wrong\n")
        print("\n\n".join(problems))
        print(
            f"\n{_rel(LEDGER)} records that a cell HAS met a peer. A cell "
            f"with no entry has never produced a verdict, which is the default and "
            f"needs no line."
        )
        return 1
    print(
        f"check-interop-verdicts OK — {stats['verified']}/{stats['runtime']} Runtime "
        f"interop cells have ever produced a verdict against a live peer "
        f"({stats['passed']} pass, {stats['failed']} fail, {stats['never']} NEVER RUN; "
        f"`just interop-verdicts`)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
