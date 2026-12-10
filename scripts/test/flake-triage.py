#!/usr/bin/env python3
"""Classify a red run's failures by their SOLO re-run, and draft quarantine entries.

#5204 (dev-workflow migration). The 2026-11-02 ruling stands: no retries.
A red is never re-rolled into a green. The solo re-run that
`just retest-failures-solo` performs classifies the failure and nothing else:

  * FAILED SOLO TOO  — a DEFECT. It blocks, and nobody quarantines it.
  * PASSED SOLO      — a start race or a load flake. The red verdict STANDS
    (the batch is still ejected), and within the hour the test gets a
    `.config/flake-quarantine.toml` entry, so it stops blocking the next batch
    while the race is fixed. The solo pass IS the entry's evidence, which is
    what that file asks of an entry. PASSED SOLO means "not reproduced
    alone", never "harmless": GitHub #6090 passed solo every time and was a
    real bash `wait -n` race, 1 in 2,400 rounds under 8-way load. A test that
    touches processes or timing gets a loaded repro before it is quarantined.
  * NOT RE-RUN       — the solo run has no result for it (a build failure, a
    filter that matched nothing). No classification; read the log.

This prints a Markdown report, and for every PASSED SOLO test a TOML entry
ready to paste. The `issue` field is left as the placeholder `#N`, because
the issue is a GitHub issue (the lane triage's, phase-596 W8, or one opened by
hand) and a number is never invented here. `check-flake-quarantine` refuses
the placeholder (it takes `#<digits>` or an old 4-digit id), so an entry
cannot land without a real one.

Usage:
  flake-triage.py RED_JUNIT SOLO_JUNIT [--lane NAME] [--run URL] [--today YYYY-MM-DD]
                  [--scope TEXT]   (what the re-run was scoped by; #6226)
  flake-triage.py --self-test
Exits 0. The verdict belongs to the red run, not to this report.
"""
from __future__ import annotations

import datetime
import importlib.util
import os
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)  # failed-filterset.py imports skip_marker from here
# The ONE reader of "which failures are real" (skip markers, issue 0658), so
# this report and `retest-failures-solo`'s re-run select the same set.
_spec = importlib.util.spec_from_file_location("failed_filterset",
                                               os.path.join(HERE, "failed-filterset.py"))
ff = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(ff)

# How long a fresh entry stays before the gate makes someone decide again.
EXPIRY_DAYS = 14


def _cases(junit: str) -> dict[tuple[str, str], ET.Element]:
    try:
        root = ET.parse(junit).getroot()
    except (FileNotFoundError, ET.ParseError):
        return {}
    return {(tc.get("classname") or "", tc.get("name") or ""): tc
            for tc in root.iter("testcase")}


def _secs(tc: ET.Element | None) -> str:
    try:
        return f"{float(tc.get('time')):.1f} s" if tc is not None else "?"
    except (TypeError, ValueError):
        return "?"


def classify(red: str, solo: str):
    """`[(binary, test, verdict, red_case, solo_case)]` for every real failure in `red`."""
    red_cases = _cases(red)
    solo_cases = _cases(solo)
    out = []
    for cls, name in ff.real_failures(red):
        s = solo_cases.get((cls, name))
        if s is None or s.find("skipped") is not None:
            verdict = "NOT RE-RUN"
        elif s.find("failure") is not None or s.find("error") is not None:
            verdict = "DEFECT"
        else:
            verdict = "FLAKE"
        out.append((cls, name, verdict, red_cases.get((cls, name)), s))
    return out


UNSCOPED = "unscoped"


def report(rows, lane: str, run: str, today: datetime.date, scope: str = "") -> str:
    if not rows:
        return "### Flake triage\n\nNo real failures in the red run's junit.\n"
    lines = ["### Flake triage (solo re-run; the red verdict stands)", ""]
    # #6226 -- a solo verdict is only about the red run if both ran under one
    # scope. Say which, and say it louder when the re-run had none: there an
    # out-of-lane fixture is an UNMET red, which reads as a DEFECT.
    if scope:
        lines += [f"Re-run scope: {scope}.", ""]
        if scope.startswith(UNSCOPED):
            lines += ["The red run recorded no scope, so the re-run claimed every coordinate: "
                      "a DEFECT below may be a fixture its lane never built. Read its message "
                      "before filing.", ""]
    lines += ["| test | verdict | red | solo |", "| --- | --- | --- | --- |"]
    for cls, name, v, r, s in rows:
        lines.append(f"| `{cls}` `{name}` | **{v}** | {_secs(r)} | {_secs(s)} |")
    flakes = [x for x in rows if x[2] == "FLAKE"]
    defects = [x for x in rows if x[2] == "DEFECT"]
    unrun = [x for x in rows if x[2] == "NOT RE-RUN"]
    if defects:
        lines += ["", f"{len(defects)} DEFECT(S): failed solo too. Fix them; never quarantine."]
    # #6196 -- the closing verdict comes from these rows, never from the solo
    # run's exit code: a re-run that failed to BUILD exits non-zero too, and
    # its tests were never run, so calling them defects was false.
    if unrun:
        lines += ["", f"{len(unrun)} NOT RE-RUN: the solo run has no result for them (it "
                  "failed to build, or matched nothing). Neither flake nor defect: read "
                  "the solo run's log above."]
    if flakes:
        exp = today + datetime.timedelta(days=EXPIRY_DAYS)
        where = f" in {lane}" if lane else ""
        at = f" ({run})" if run else ""
        lines += ["", f"{len(flakes)} FLAKE(S): passed solo, which means not reproduced alone, "
                  "not harmless: a test that touches processes or timing gets a loaded "
                  "repro (many copies in parallel) before it is quarantined. Within the "
                  "hour, put the "
                  "GitHub issue's number in `issue` (the lane triage's issue, or open "
                  "one), and land these entries in `.config/flake-quarantine.toml`. Then fix the race: the 2026-11-02 "
                  "ruling is to fix it, never re-roll it.", "", "```toml"]
        for cls, name, _, r, s in flakes:
            lines += [
                "[[quarantined]]",
                f'test = "{name}"',
                f'binary = "{cls}"',
                'issue = "#N"',
                f'added = "{today.isoformat()}"',
                f'expires = "{exp.isoformat()}"',
                f'evidence = "failed{where}{at} after {_secs(r)}; passed solo '
                f'(--test-threads=1) in {_secs(s)}"',
                'reason = "start race or load flake: passes solo, fails under load"',
                "",
            ]
        lines += ["```", "", "Record the MARGIN (solo duration against the lane's timeout) "
                  "in each entry's `evidence`: a 16x margin means starved, a 1.2x margin "
                  "means the budget is too tight and quarantine is the wrong fix."]
    return "\n".join(lines) + "\n"


RED = """<?xml version="1.0"?><testsuites><testsuite name="s">
<testcase classname="nros-tests::a" name="flaky" time="61.0"><failure message="timeout">t</failure></testcase>
<testcase classname="nros-tests::a" name="broken" time="0.5"><failure message="assert">x</failure></testcase>
<testcase classname="nros-tests::a" name="unbuilt" time="1.0"><failure message="x">y</failure></testcase>
<testcase classname="nros-tests::a" name="laneskip" time="0.1"><failure message="[SKIPPED:lane] out of scope">s</failure></testcase>
<testcase classname="nros-tests::a" name="green" time="0.2"/>
</testsuite></testsuites>"""
SOLO = """<?xml version="1.0"?><testsuites><testsuite name="s">
<testcase classname="nros-tests::a" name="flaky" time="3.8"/>
<testcase classname="nros-tests::a" name="broken" time="0.4"><failure message="assert">x</failure></testcase>
</testsuite></testsuites>"""


def self_test(quiet: bool = False) -> int:
    with tempfile.TemporaryDirectory() as d:
        red, solo = os.path.join(d, "red.xml"), os.path.join(d, "solo.xml")
        open(red, "w").write(RED)
        open(solo, "w").write(SOLO)
        rows = classify(red, solo)
        got = {n: v for _, n, v, _, _ in rows}
        text = report(rows, "queue", "", datetime.date(2026, 12, 2))
    want = {"flaky": "FLAKE", "broken": "DEFECT", "unbuilt": "NOT RE-RUN"}
    checks = [
        ("solo pass is a flake, solo fail a defect, no result not re-run", got == want),
        ("a lane skip is not a failure to triage", "laneskip" not in got),
        ("a green test is not triaged", "green" not in got),
        ("an entry is drafted for the flake only",
         text.count("[[quarantined]]") == 1 and 'test = "flaky"' in text),
        ("the entry carries the issue placeholder, never an invented id",
         'issue = "#N"' in text),
        ("the entry expires 14 days out", 'expires = "2026-12-16"' in text),
        ("the evidence names both timings", "after 61.0 s" in text and "in 3.8 s" in text),
        ("a test with no solo result is reported as not re-run",
         "1 NOT RE-RUN" in text),
        ("the re-run's scope is stated",
         "Re-run scope: the red run's (NROS_FIXTURE_LANE=tier2)." in
         report(rows, "", "", datetime.date(2026, 12, 2),
                "the red run's (NROS_FIXTURE_LANE=tier2)")),
        ("an unscoped re-run warns that a defect may be out of lane",
         "may be a fixture its lane never built" in
         report(rows, "", "", datetime.date(2026, 12, 2),
                UNSCOPED + ": no scope was recorded")),
        ("a scoped re-run does not warn",
         "never built" not in report(rows, "", "", datetime.date(2026, 12, 2),
                                     "the red run's")),
        ("a run where nothing was re-run claims no defect",
         "DEFECT" not in report([("c", "unbuilt", "NOT RE-RUN", None, None)], "", "",
                                datetime.date(2026, 12, 2))),
    ]
    bad = [n for n, ok in checks if not ok]
    for n, ok in checks:
        if not quiet or not ok:
            print(f"  {'ok  ' if ok else 'FAIL'} {n}", file=sys.stderr if quiet else sys.stdout)
    if bad:
        print(f"flake-triage self-test: FAILED ({len(bad)})", file=sys.stderr)
        return 1
    if not quiet:
        print(f"flake-triage self-test: OK ({len(checks)} checks)")
    return 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    # The negative control runs on the normal path: a triage that has drifted
    # (calling a defect a flake) must not get to draft an entry.
    if self_test(quiet=True) != 0:
        print("### Flake triage\n\nNOT RUN: the flake-triage self-test failed.")
        return 0
    pos, opts, it = [], {}, iter(argv)
    for a in it:
        if a in ("--lane", "--run", "--today", "--scope"):
            opts[a] = next(it, "")
        else:
            pos.append(a)
    if len(pos) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    today = datetime.date.fromisoformat(opts["--today"]) if "--today" in opts \
        else datetime.date.today()
    sys.stdout.write(report(classify(pos[0], pos[1]), opts.get("--lane", ""),
                            opts.get("--run", ""), today, opts.get("--scope", "")))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
