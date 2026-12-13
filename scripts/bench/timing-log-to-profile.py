#!/usr/bin/env python3
"""Write a board's timing profile from a run of the timing suite (#6328, E1).

RFC-0151 D9: each kernel overhead has a benchmark in an in-tree timing suite,
and running the suite on a board writes that board's timing profile, with the
run's identity, the build and the load. The suite runs on the board and can
only print, so it prints its numbers as `NROS_TIMING_V1`-marked lines, the way
the WCET bench does (`wcet-log-to-json.py`). This script is the other half: it
reads those lines plus the run record the harness wrote, and writes

  * the profile, a `[timing.profiles.<name>]` table for `system.toml`, with
    `source = "measured"`, `run = <the run's id>` and a `conditions` table;
  * the run's raw observations (min, max, iterations, in cycles, per term),
    as JSON under the run's id, so a reader can audit the high-water mark
    behind each microsecond figure.

# Log lines (tab-separated)

    NROS_TIMING_V1  condition  <key>  <value>     key: cpu, clock_hz, kernel,
                                                  counter_valid (0/1), tick_us
    NROS_TIMING_V1  term  <term>  <min_cycles>  <max_cycles>  <iterations>

`<term>` is one of the profile's overheads: release, scheduling,
context_switch, tick_handler, interrupt, ipi, crpd. A term the suite did not
measure is absent from the profile, which the analysis reports as a gap.

# Run record (JSON, written by the harness that launched the run)

    {"run": "...", "board": "...", "runner": "hardware" | "emulator",
     "commit": "...", "build": "...", "load": "..."}

# What it refuses, writing nothing

  * **An emulator run.** QEMU's icount timing, Renode's and an FVP's are the
    emulator's, not the board's. A QEMU run tests this script, never the
    board: the profile's own validation refuses `source = "measured"` from an
    emulator too, so a hand-edited profile cannot claim it either.
  * **A dead counter** (`counter_valid 0`): zero is the most optimistic value
    an overhead can take, so a counter that never advanced must not read as
    "free".
  * **No clock rate:** cycles convert to microseconds only through one, and
    inventing a plausible rate manufactures the fact.
  * **No measured term**, a malformed line, an unknown term or condition, or
    a run record missing a field the profile's conditions require.

Each term's microseconds are its observed MAXIMUM, rounded UP — a high-water
mark over `iterations` runs, not a bound. The run JSON keeps the spread.

Usage:
    timing-log-to-profile.py LOG RUN_RECORD PROFILE_NAME OUT_TOML OUT_RUN_JSON
    timing-log-to-profile.py --self-test
"""

import json
import os
import sys
import tempfile

MARKER = "NROS_TIMING_V1"
RUN_SCHEMA = "nros.timing.run/1"
TERMS = (
    "release",
    "scheduling",
    "context_switch",
    "tick_handler",
    "interrupt",
    "ipi",
    "crpd",
    # The executor's contract-monitor check (RFC-0150 S8.R5r's C_check): the
    # realized FTTI check charges it to a detection. Not a kernel overhead.
    "monitor_check",
)
CONDITIONS = ("cpu", "clock_hz", "kernel", "counter_valid", "tick_us")
RUN_FIELDS = ("run", "board", "runner", "commit", "build", "load")

# The profile the self-test writes, parsed by the Rust profile type's own test
# (`nros-orchestration-ir`, `timing_profile`), so the two cannot drift apart.
GOLDEN = os.path.join(
    os.path.dirname(os.path.abspath(__file__)),
    "..",
    "..",
    "packages",
    "core",
    "nros-orchestration-ir",
    "tests",
    "data",
    "timing-profile-measured.toml",
)


class Refused(Exception):
    """The run cannot become a measured profile; nothing is written."""


def parse(text):
    """`(conditions, terms)` from the marked lines of a suite log."""
    conditions = {}
    terms = {}
    for lineno, raw in enumerate(text.splitlines(), 1):
        idx = raw.find(MARKER)
        if idx < 0:
            continue
        fields = raw[idx:].rstrip("\r").split("\t")
        kind = fields[1] if len(fields) > 1 else ""
        if kind == "condition":
            if len(fields) != 4 or fields[2] not in CONDITIONS:
                raise Refused(f"line {lineno}: not a known condition line: {raw!r}")
            conditions[fields[2]] = fields[3]
        elif kind == "term":
            if len(fields) != 6 or fields[2] not in TERMS:
                raise Refused(f"line {lineno}: not a known term line: {raw!r}")
            try:
                mn, mx, it = (int(v) for v in fields[3:6])
            except ValueError:
                raise Refused(f"line {lineno}: cycles and iterations are integers: {raw!r}")
            if it <= 0 or mn < 0 or mx < mn:
                raise Refused(f"line {lineno}: min <= max and iterations > 0: {raw!r}")
            if fields[2] in terms:
                raise Refused(f"line {lineno}: `{fields[2]}` measured twice")
            terms[fields[2]] = {"min_cycles": mn, "max_cycles": mx, "iterations": it}
        else:
            raise Refused(f"line {lineno}: unknown `{MARKER}` line: {raw!r}")
    return conditions, terms


def us_up(cycles, clock_hz):
    """Cycles to whole microseconds, rounded up (never optimistic)."""
    return -(-cycles * 1_000_000 // clock_hz)


def toml_str(s):
    # A JSON string is a TOML basic string for every value written here.
    return json.dumps(s, ensure_ascii=False)


def build(conditions, terms, record, name):
    """`(profile_toml, run_json)`, or `Refused`."""
    missing = [f for f in RUN_FIELDS if not str(record.get(f, "")).strip()]
    if missing:
        raise Refused(f"the run record has no {', '.join(missing)}")
    if record["runner"] not in ("hardware", "emulator"):
        raise Refused(f"runner `{record['runner']}`: write `hardware` or `emulator`")
    if record["runner"] == "emulator":
        raise Refused(
            "the run was on an emulator; its timing is the emulator's, not the board's, "
            "so it is not a measured fact about the board (measure on the board, or state "
            "the facts by hand with `source = \"stated\"`)"
        )
    if conditions.get("counter_valid") != "1":
        raise Refused("the cycle counter did not advance (`counter_valid` is not 1)")
    try:
        clock_hz = int(conditions.get("clock_hz", ""))
    except ValueError:
        clock_hz = 0
    if clock_hz <= 0:
        raise Refused("no clock rate: cycles convert to microseconds only through one")
    if not terms:
        raise Refused("the log measured no term")

    lines = [
        f"[timing.profiles.{toml_str(name)}]",
        f"board = {toml_str(record['board'])}",
        'source = "measured"',
        f"run = {toml_str(record['run'])}",
    ]
    if "tick_us" in conditions:
        lines.append(f"tick_us = {int(conditions['tick_us'])}")
    for t in TERMS:
        if t in terms:
            lines.append(f"{t}_us = {us_up(terms[t]['max_cycles'], clock_hz)}")
    lines += [
        "",
        f"[timing.profiles.{toml_str(name)}.conditions]",
        'runner = "hardware"',
        f"commit = {toml_str(record['commit'])}",
        f"build = {toml_str(record['build'])}",
        f"load = {toml_str(record['load'])}",
    ]
    for key in ("kernel", "cpu"):
        if key in conditions:
            lines.append(f"{key} = {toml_str(conditions[key])}")
    lines.append(f"clock_hz = {clock_hz}")
    profile = "\n".join(lines) + "\n"

    run = {
        "schema": RUN_SCHEMA,
        "run": record["run"],
        "board": record["board"],
        "runner": record["runner"],
        "commit": record["commit"],
        "build": record["build"],
        "load": record["load"],
        "conditions": conditions,
        "terms": terms,
    }
    return profile, json.dumps(run, indent=2, sort_keys=True) + "\n"


def convert(log_path, record_path, name, out_toml, out_json):
    with open(log_path, encoding="utf-8", errors="replace") as f:
        conditions, terms = parse(f.read())
    with open(record_path, encoding="utf-8") as f:
        record = json.load(f)
    profile, run = build(conditions, terms, record, name)
    for path, body in ((out_toml, profile), (out_json, run)):
        d = os.path.dirname(os.path.abspath(path))
        os.makedirs(d, exist_ok=True)
        with open(path, "w", encoding="utf-8") as f:
            f.write(body)


SAMPLE_LOG = "\n".join(
    [
        "boot banner, prose for a human",
        f"{MARKER}\tcondition\tcpu\tcortex-m3",
        f"{MARKER}\tcondition\tclock_hz\t25000000",
        f"{MARKER}\tcondition\tkernel\tFreeRTOS 10.6.2, configTICK_RATE_HZ=1000",
        f"{MARKER}\tcondition\tcounter_valid\t1",
        f"{MARKER}\tcondition\ttick_us\t1000",
        f"{MARKER}\tterm\trelease\t80\t101\t1000",
        f"{MARKER}\tterm\tcontext_switch\t50\t75\t1000",
        f"{MARKER}\tterm\tinterrupt\t12\t25\t1000",
        "done",
    ]
)
SAMPLE_RECORD = {
    "run": "an385-2026-12-13-a",
    "board": "mps2-an385",
    "runner": "hardware",
    "commit": "c0ffee",
    "build": "release",
    "load": "the suite alone",
}


def self_test(quiet=False):
    failed = 0
    checks = 0

    def check(cond, what):
        nonlocal failed, checks
        checks += 1
        if not cond:
            failed += 1
            sys.stderr.write(f"self-test: FAIL: {what}\n")

    def refused(log, record, what):
        try:
            build(*parse(log), record, "p")
        except Refused:
            check(True, what)
            return
        check(False, f"must refuse: {what}")

    # The golden profile: what this script writes for the sample, byte for byte.
    profile, run = build(*parse(SAMPLE_LOG), SAMPLE_RECORD, "an385-measured")
    with open(GOLDEN, encoding="utf-8") as f:
        check(profile == f.read(), f"output differs from {GOLDEN}")
    # 101 cycles at 25 MHz is 4.04 us: up, to 5, never 4.
    check("release_us = 5\n" in profile, "the maximum rounds up")
    check("context_switch_us = 3\n" in profile, "75 cycles is 3 us exactly")
    check("scheduling_us" not in profile, "an unmeasured term stays absent")
    r = json.loads(run)
    check(r["terms"]["release"]["min_cycles"] == 80, "the run keeps the spread")
    # The monitor check is a profile term like the kernel's: 250 cycles at
    # 25 MHz is 10 us.
    with_check = SAMPLE_LOG.replace(
        "done", f"{MARKER}\tterm\tmonitor_check\t200\t250\t1000\ndone"
    )
    profile_c, _ = build(*parse(with_check), SAMPLE_RECORD, "c")
    check("monitor_check_us = 10\n" in profile_c, "the monitor check is a measured term")

    refused(SAMPLE_LOG, dict(SAMPLE_RECORD, runner="emulator"), "an emulator run")
    refused(SAMPLE_LOG.replace("counter_valid\t1", "counter_valid\t0"), SAMPLE_RECORD,
            "a dead counter")
    refused(SAMPLE_LOG.replace("clock_hz\t25000000", "clock_hz\t0"), SAMPLE_RECORD,
            "no clock rate")
    refused("\n".join(l for l in SAMPLE_LOG.splitlines() if "\tterm\t" not in l),
            SAMPLE_RECORD, "no measured term")
    for f in RUN_FIELDS:
        refused(SAMPLE_LOG, {k: v for k, v in SAMPLE_RECORD.items() if k != f},
                f"a run record without `{f}`")
    refused(SAMPLE_LOG + f"\n{MARKER}\tterm\tcache_flush\t1\t2\t3", SAMPLE_RECORD,
            "an unknown term")
    refused(SAMPLE_LOG + f"\n{MARKER}\tterm\trelease\t1\t2\t3", SAMPLE_RECORD,
            "a term measured twice")
    refused(SAMPLE_LOG.replace("\t80\t101\t", "\t101\t80\t"), SAMPLE_RECORD,
            "max below min")

    # A refused run writes nothing.
    with tempfile.TemporaryDirectory() as d:
        log = os.path.join(d, "log")
        rec = os.path.join(d, "rec.json")
        with open(log, "w") as f:
            f.write(SAMPLE_LOG)
        with open(rec, "w") as f:
            json.dump(dict(SAMPLE_RECORD, runner="emulator"), f)
        try:
            convert(log, rec, "p", os.path.join(d, "o.toml"), os.path.join(d, "o.json"))
            check(False, "convert must refuse an emulator run")
        except Refused:
            pass
        check(sorted(os.listdir(d)) == ["log", "rec.json"], "a refused run writes nothing")

    if failed:
        sys.stderr.write(f"timing-log-to-profile self-test: {failed} failed\n")
        return 1
    if not quiet:
        print(f"timing-log-to-profile self-test: OK ({checks} checks)")
    return 0


def main(argv):
    if argv[1:] == ["--self-test"]:
        return self_test()
    # Always, not only behind the flag: a refusal nobody exercises decays into
    # a comment, and a writer whose refusals rotted would turn an emulator run
    # into a measured profile.
    if self_test(quiet=True) != 0:
        sys.stderr.write("timing-log-to-profile: the self-test failed; refusing to write\n")
        return 1
    if len(argv) != 6:
        sys.stderr.write((__doc__ or "").split("Usage:")[-1])
        return 2
    try:
        convert(*argv[1:])
    except Refused as e:
        sys.stderr.write(f"timing-log-to-profile: refused, nothing written: {e}\n")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
