#!/usr/bin/env python3
"""Assert a run's skips instead of merely counting them — issue 0584.

Classes made skips COUNTABLE (`[SKIPPED:lane]`, `<skipped type="nros:lane">`).
This makes them CHECKABLE. Until now `170 skipped` was indistinguishable from
`170 tests silently did not run`, and nobody eyeballs that number — which is how
a lane greens over a coverage hole (0445's absorbing STALE verdict, 0350's
compile-check lane failing wholesale while reporting skips).

Two assertions, both DERIVED from facts the run already has, so there is no
declaration file to drift:

1.  **No `lane` skip for a coordinate the lane SELECTED.** A lane skip says
    "out of lane: … is at coordinate p,l,r"; the run's coordinate file says what
    it selected. A test skipping as out-of-lane for a coordinate that IS in the
    lane means the resolver and the selector disagree, and the run quietly did
    less than it claimed.

2.  **No skip whose reason is a missing fixture.** Since 0584 part 2 an absent
    in-lane fixture is a hard failure, not a skip. Three `Err`-to-`[SKIPPED]`
    laundering sites survive in `fixtures/binaries` (they match on
    `"not prebuilt"`); they are unreachable in a gated run, but they encode the
    old rule and will be copied. If one ever fires again, this says so.

    The matcher reads `not prebuilt` AND `not built` (issue 1129). It read only
    the first until 2026-09-11, while 57 of the tree's 61 laundering sites used
    the second — so the rule was stated fully and enforced on 4 of 61.

3.  **No skip that is not a lane deselection** (issue 1758). The only legitimate
    skip is `[SKIPPED:lane]` — the test is outside the run's declared SCOPE
    (its coordinates, or a host capability the lane does not claim via
    `NROS_TEST_UNCLAIMED`). An unmet precondition inside the scope FAILS
    (`nros_tests::unmet!`), so a `capability`/`resource`/bare `[SKIPPED]`
    reaching the junit means something still turns "this host lacks X" into a
    pass. There is no allowlist: issue 1161's capability baseline was one, and
    its two router entries are what let a lane without `rmw_zenohd` stay green.

Deliberately NOT asserted: an expected COUNT per class. Counts drift with the
host's toolchains and with every added test, so they would be edited to match
reality on every red — which is the failure mode `#0196` describes for gates
whose coverage is narrower than the rule they enforce. Both rules above are
properties, not numbers.

Usage::

    check-skip-budget.py [junit] [--coords FILE]

`junit` defaults to the `junit-real.xml` snapshot (issue 0527), falling back to
the live file. Coordinates default to `$NROS_TEST_COORDS`; without them,
assertion 1 is reported as not-checked rather than silently passing.
"""

import os
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import skip_marker  # noqa: E402  -- one spelling for the marker (issue 0658)

# `out_of_lane_coord` in packages/testing/nros-tests/src/fixtures/lane.rs.
COORD_RE = re.compile(r"is at coordinate ([^,]+),([^,]+),([^\s,]+)")
# issue 1129 / phase-450 W1 — the SPELLINGS, not one spelling.
#
# This matched `not prebuilt` only. Measured 2026-09-11 over
# `packages/testing/nros-tests/tests`: **61** sites launder a fixture-resolver
# `Err` into a `skip!`, and only **4** say `not prebuilt`. The other **57** say
# `not built`, so the gate written to catch this laundering could not see 93 %
# of it — the 0196 shape, landed on the gate rather than on the rule.
#
# `not built` is matched on its own rather than requiring the word "fixture"
# nearby: 14 of the 57 name the ARTIFACT instead ("nros-launch-resolve not
# built", "riscv-nuttx C talker not built", "zephyr qos workspace entry not
# built (west)"), and a fixture named by its artifact is still a fixture. A
# reason that legitimately says "not built" about something else is what the
# per-site conversion and the baseline are for, not what a narrower regex is
# for — narrowing is how this gate got here.
FIXTURE_RE = re.compile(r"not prebuilt|not built|fixture binary MISSING", re.I)



def skips(root: ET.Element):
    for case in root.iter("testcase"):
        node = case.find("skipped")
        if node is None:
            continue
        # GitHub #6580 -- a quarantined failure RAN; it is not a skip of any
        # class, so it is no part of this gate's budget.
        if skip_marker.is_quarantined(case):
            continue
        cls = (node.get("type") or "nros:unclassed").removeprefix("nros:")
        text = f"{node.get('message') or ''} {node.text or ''}"
        # issue 1377 — for some harness invocations nextest emits a `<failure>`
        # with NO message and NO body, and the panic text reaches the junit only
        # in `<system-err>`. The rewriter classifies such a case correctly (it
        # already reads the streams) but writes the bare marker as the message,
        # so what arrives here is `[SKIPPED]` and nothing else. The reason is
        # still on the testcase; read it from there rather than reporting an
        # empty one, which no baseline pattern can ever match.
        if not SKIP_LINE.search(text):
            text = f"{text} {' '.join(skip_marker.testcase_streams(case))}"
        yield case, cls, text



# The reason a test skipped is the `[SKIPPED] …` line inside the panic text —
# `nros_tests::skip!` panics, and the junit rewriter keeps the whole panic
# verbatim. Everything around it (the `thread '…' panicked at file:line` header,
# the RUST_BACKTRACE note) is machinery, identical for every skip, and grouping
# on it would put every skip in one bucket.
# Three things this pattern has to get right, each of which it got wrong at some
# point (issues 0658, 1377):
#
# * the CLASSED marker `[SKIPPED:<class>]` does not contain the bare `[SKIPPED]`;
# * the separator is `[^\S\n]*`, NOT `\s*` — `\s` matches a newline, so a bare
#   `[SKIPPED]` on one line would swallow the line break and capture the NEXT
#   line as its reason, which is how a panic header came to be reported as one;
# * the reason must start with a non-space character, so a bare `[SKIPPED] `
#   with nothing after it does not match with a single space as its "reason" and
#   suppress the stream fallback below.
SKIP_LINE = re.compile(r"^[^\S\n]*\[SKIPPED(?::[a-z_]+)?\][^\S\n]*(\S.*?)[^\S\n]*$", re.M)


def reason_of(text: str) -> str:
    m = SKIP_LINE.search(text or "")
    if m:
        return " ".join(m.group(1).split())
    # No marker: fall back to the first line that is not panic machinery, so a
    # skip raised some other way still says something rather than nothing.
    for line in (text or "").split("\n"):
        line = line.strip()
        if not line or line.startswith(("thread '", "note:")) or " panicked at " in line:
            continue
        return " ".join(line.split())
    return "(no reason recorded)"


def report_reasons(rows, out) -> None:
    """Print the DISTINCT reasons, most frequent first.

    Without this the lane says "provision what the skips name" and then does not
    name them. The reasons are already in the junit — every caller was reading
    the file and throwing them away, so triaging a red nightly meant guessing
    which precondition was missing from a count.
    """
    from collections import Counter
    counted = Counter(reason_of(t) for _, t in rows)
    shown = counted.most_common(12)
    for reason, n in shown:
        if len(reason) > 150:
            reason = reason[:147] + "..."
        print(f"      {n:4}x {reason}", file=out)
    rest = len(counted) - len(shown)
    if rest > 0:
        print(f"      … and {rest} further distinct reason(s)", file=out)


# Issue 2548 — set by `scripts/feature-lanes.py run` on each feature lane it
# runs. A feature lane is one PART of an enclosing run (`test-all`), and a run
# narrowed to one merge shard legitimately holds none of a lane's coordinates:
# the tier-1 `threadx_linux` shard deselected all of `custom_transport_loopback`,
# a Linux target. The zero-ran floor is the ENCLOSING run's, which still
# applies to its own sweep.
SUBLANE_ENV = "NROS_SKIP_BUDGET_SUBLANE"


def zero_ran_is_error(executed: int, total: int, actionable: int, sublane: str) -> bool:
    """The zero-ran floor: nothing executed and something skipped.

    One exemption: a feature lane (`sublane` set) whose every skip is an
    out-of-lane deselection. An unmet precondition never qualifies, and a
    standalone run never does either.
    """
    if executed or not total:
        return False
    return not (sublane and actionable == 0)


def self_test() -> int:
    """`reason_of` must survive the shapes the junit actually carries.

    The reason is buried in a panic message, so every case here is a way that
    burial can go wrong. Getting it wrong is not a crash — it is a plausible
    wrong string in a triage report, which is worse.
    """
    cases = [
        (
            "thread 't' (1) panicked at a.rs:1:1:\n[SKIPPED] idlc not found on PATH\n"
            "note: run with `RUST_BACKTRACE=1`",
            "idlc not found on PATH",
        ),
        # whitespace and wrapping collapse, so two identical reasons group
        ("[SKIPPED]   spaced    out   reason  ", "spaced out reason"),
        # no marker: fall through to the first line that is not machinery
        (
            "thread 't' (1) panicked at a.rs:1:1:\nsome other assertion\nnote: x",
            "some other assertion",
        ),
        # machinery only
        ("thread 't' (1) panicked at a.rs:1:1:\nnote: run with `RUST_BACKTRACE=1`",
         "(no reason recorded)"),
        ("", "(no reason recorded)"),
        # issue 1377 — the CLASSED marker. `[SKIPPED:capability] …` does not
        # contain the bare `[SKIPPED]`, so the pattern that required it fell
        # through to the machinery scan and reported the panic header as the
        # reason. Same defect issue 0658 fixed one consumer over.
        (
            "thread 't' (1) panicked at a.rs:1:1:\n[SKIPPED:capability] no docker here\n",
            "no docker here",
        ),
    ]
    failures = 0

    # issue 2548 — the zero-ran floor, all four corners of the exemption.
    floor_cases = [
        ((0, 3, 0, ""), True),        # standalone, all deselected: still an error
        ((0, 3, 0, "lane x"), False),  # feature lane, all deselected: the run's floor
        ((0, 3, 1, "lane x"), True),   # feature lane with an unmet skip: an error
        ((1, 3, 0, ""), False),        # something ran
        ((0, 0, 0, ""), False),        # nothing skipped: nothing to say here
    ]
    for args, want in floor_cases:
        got = zero_ran_is_error(*args)
        if got != want:
            print(f"  self-test FAIL: zero_ran_is_error{args} -> {got}, want {want}")
            failures += 1

    # issue 1129 / phase-450 W1 — FIXTURE_RE, both directions. The matcher read
    # one of the two spellings for months while the rule named the class, so the
    # spelling it missed is asserted here rather than left to a future reader.
    fixture_cases = [
        ("linux_entry fixture not built: Io(...)", True),
        ("qos-override-pubsub fixture not prebuilt (Io)", True),
        ("nros-launch-resolve not built (run `just setup-launch-resolve`)", True),
        ("fixture binary MISSING at /x/y", True),
        # negative control: a precondition that is NOT a fixture. If this ever
        # starts matching, the widening has over-reached and the gate will
        # convert real capability skips into laundering reports.
        ("idlc not found on PATH", False),
        ("no ROS 2 installation detected", False),
    ]
    for text, want in fixture_cases:
        got = bool(FIXTURE_RE.search(text))
        if got != want:
            print(f"  self-test FAIL: FIXTURE_RE({text[:40]!r}) -> {got}, want {want}")
            failures += 1

    for text, want in cases:
        got = reason_of(text)
        if got != want:
            print(f"  self-test FAIL: reason_of({text[:34]!r}...) -> {got!r}, want {want!r}")
            failures += 1

    # Grouping: identical reasons collapse, distinct ones do not.
    import io
    buf = io.StringIO()
    report_reasons(
        [("a", "[SKIPPED] same"), ("b", "[SKIPPED] same"), ("c", "[SKIPPED] other")], buf
    )
    out = buf.getvalue()
    if "2x same" not in out.replace("   ", "") or "1x other" not in out.replace("   ", ""):
        print(f"  self-test FAIL: grouping produced:\n{out}")
        failures += 1

    # issue 1377 — the shape that made this gate fail on a host that HAS a
    # zenoh router: nextest emitted a `<failure>` with no message and no body,
    # the rewriter wrote the bare marker, and the reason survived only in
    # `<system-err>`. The baseline held the matching pattern and could never be
    # consulted, because the reason handed to it was empty.
    stream_only = ET.fromstring(
        '<testsuites><testsuite><testcase classname="c" name="n">'
        '<skipped message="[SKIPPED]" type="nros:capability" />'
        "<system-err>\nthread 'n' (1) panicked at a.rs:1:1:\n"
        "[SKIPPED] second session refused — shim built with ZPICO_MAX_SESSIONS=1\n"
        "</system-err></testcase></testsuite></testsuites>"
    )
    rows = [(case, cls, text) for case, cls, text in skips(stream_only)]
    got = reason_of(rows[0][2]) if rows else "(no rows)"
    if "second session refused" not in got:
        print(
            "  self-test FAIL: a reason reaching the junit only in <system-err> was "
            f"read as {got!r}"
        )
        failures += 1
    else:
        print("  %-52s %s" % ("a stream-only reason is recovered", "ok"))

    # GitHub #6580 -- the gate's VERDICT, end to end on a written junit: a
    # quarantined failure keeps the lane green (it ran; the quarantine stops it
    # blocking), and a real skip for an unmet precondition still fails it.
    import subprocess
    import tempfile

    def verdict(case_xml: str) -> int:
        doc = (
            '<testsuites><testsuite>'
            '<testcase classname="nros-tests::emulator" name="passes"/>'
            f"{case_xml}</testsuite></testsuites>"
        )
        with tempfile.TemporaryDirectory() as d:
            junit = Path(d) / "junit.xml"
            junit.write_text(doc)
            env = {k: v for k, v in os.environ.items() if k != SUBLANE_ENV}
            return subprocess.run(
                [sys.executable, os.path.abspath(__file__), str(junit)],
                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            ).returncode

    quarantined_case = (
        '<testcase classname="nros-tests::emulator" name="flaky">'
        f'<skipped type="{skip_marker.QUARANTINE_TYPE}" '
        'message="QUARANTINED (issue #6195, expires 2026-12-26)">'
        "thread 'flaky' panicked at e.rs:1:1:\npublisher refused</skipped></testcase>"
    )
    unmet_case = (
        '<testcase classname="nros-tests::emulator" name="needs_docker">'
        '<skipped type="nros:capability" message="[SKIPPED:capability] no docker"/>'
        "</testcase>"
    )
    for desc, case_xml, want_green in [
        ("a quarantined failure keeps the lane green", quarantined_case, True),
        ("a real unmet-precondition skip still fails it", unmet_case, False),
    ]:
        rc = verdict(case_xml)
        if (rc == 0) != want_green:
            print(f"  self-test FAIL: {desc}: exit {rc}")
            failures += 1
        else:
            print("  %-52s %s" % (desc, "ok"))

    if failures:
        print(f"check-skip-budget self-test: {failures} case(s) FAILED")
        return 1
    print(
        f"check-skip-budget self-test: OK ({len(cases)} extraction cases + grouping "
        "+ stream recovery + quarantine verdict)"
    )
    return 0


def main(argv: list[str]) -> int:
    if "--self-test" in argv[1:]:
        return self_test()

    args = [a for a in argv[1:] if not a.startswith("--")]
    coords_path = None
    for a in argv[1:]:
        if a.startswith("--coords="):
            coords_path = a.split("=", 1)[1]
    coords_path = coords_path or os.environ.get("NROS_TEST_COORDS")

    candidates = [Path(args[0])] if args else [
        Path("target/nextest/default/junit-real.xml"),
        Path("target/nextest/default/junit.xml"),
    ]
    junit = next((p for p in candidates if p.is_file()), None)
    if junit is None:
        # Issue 1758 — this runs after a test run; a run with no junit is one
        # this gate cannot vouch for, and "nothing to check" used to read as OK.
        print(
            "check-skip-budget: no junit at " + ", ".join(map(str, candidates))
            + " — the run's skips cannot be asserted, so this is NOT a pass",
            file=sys.stderr,
        )
        return 1

    try:
        root = ET.parse(junit).getroot()
    except ET.ParseError as exc:
        print(f"check-skip-budget: cannot parse {junit}: {exc}", file=sys.stderr)
        return 2

    selected = set()
    if coords_path and Path(coords_path).is_file():
        for line in Path(coords_path).read_text().splitlines():
            line = line.strip()
            if line:
                selected.add(tuple(p.strip() for p in line.split(",")))

    by_class: dict[str, int] = {}
    surprises: list[str] = []
    laundered: list[str] = []
    # issue 1758 — every skip that is not a lane deselection.
    out_of_scope_skips: list[tuple[str, str]] = []

    actionable: list[tuple[str, str]] = []
    for case, cls, text in skips(root):
        by_class[cls] = by_class.get(cls, 0) + 1
        ident = f"{case.get('classname')} {case.get('name')}"
        # `lane` means out of scope by design; everything else is a precondition
        # this host did not meet, which is the only class anyone can act on.
        if cls != "lane":
            actionable.append((ident, text))
        if cls == "lane" and selected:
            m = COORD_RE.search(text)
            if m and tuple(g.strip() for g in m.groups()) in selected:
                surprises.append(f"{ident}  (coordinate {','.join(m.groups())} IS in this lane)")
        if FIXTURE_RE.search(text):
            laundered.append(ident)
        # issue 1758 — inside the scope, an unmet precondition FAILS; a skip
        # of any other class means the run did less than it claimed.
        if cls != "lane":
            out_of_scope_skips.append((ident, reason_of(text)))

    total = sum(by_class.values())
    breakdown = "  ".join(f"{k}={v}" for k, v in sorted(by_class.items())) or "none"

    # The ZERO-RAN FLOOR. Everything above asserts PROPERTIES of the skips, on
    # purpose — an expected COUNT drifts with the host's toolchains and gets
    # edited to match reality on every red, which is the failure #0196
    # describes. But there is one bound that never drifts and was missing: a run
    # in which NOTHING actually executed is not a pass.
    #
    # `_nextest-tolerant`'s own comment names the hazard — "'all failures were
    # skips' is the sentence a lane that ran nothing also prints" — and the
    # response stopped at properties. So a lane whose every precondition was
    # absent printed `treating as pass` having verified nothing at all, which is
    # the vacuous green this whole family of gates exists to prevent.
    #
    # A FLOOR, not a budget: "at least one test really ran". It cannot be
    # tuned, so it cannot rot.
    executed = 0
    quarantined = 0
    for case in root.iter("testcase"):
        if skip_marker.is_quarantined(case):
            # GitHub #6580 -- it ran (and failed, demoted): count it as run.
            quarantined += 1
            executed += 1
        elif case.find("skipped") is None and case.find("failure") is None:
            executed += 1
    # DESELECTION is not a skip, and reporting them as one number makes "lots of
    # skips" unreadable. They mean opposite things to a reader:
    #
    #   lane        this test was never in this lane's scope. BY DESIGN wherever
    #               the scope is not name-expressible — tier 2 is 1-wise over
    #               platform, so the lang×rmw narrowing can only happen at the
    #               fixture binding, and the resolver IS the selector there
    #               (issues 0357/0482). Nobody should act on these.
    #   capability  the test WAS in scope and this host could not run it. That is
    #               a provisioning gap and the only class anyone can act on.
    #   resource    in scope, host lacks a runtime resource (ports, devices).
    #
    # Burying the second in the first is how a lane with a real provisioning hole
    # reads the same as one that simply narrowed its scope.
    deselected = by_class.get("lane", 0)
    unprovisioned = total - deselected
    print(f"check-skip-budget: {executed} ran, {deselected} deselected (out of lane), "
          f"{unprovisioned} skipped for an unmet precondition — {breakdown}")
    if quarantined:
        print(f"  {quarantined} quarantined failure(s) ran and failed; the quarantine "
              f"keeps them from blocking and they are not skips (GitHub #6580)")
    if unprovisioned:
        print(f"  {unprovisioned} skip(s) name something this host lacks; "
              f"those are the actionable ones:")
        report_reasons(actionable, sys.stdout)
    if not selected:
        print("  (no coordinate file; the out-of-lane assertion was NOT checked)")

    rc = 0
    # Deterministic ordering: stderr is unbuffered and stdout is not, so without
    # this the error block lands ABOVE the summary it says to read above.
    sys.stdout.flush()
    sublane = os.environ.get(SUBLANE_ENV, "")
    if executed == 0 and total > 0 and not zero_ran_is_error(
        executed, total, len(actionable), sublane
    ):
        print(
            f"  {sublane}: every test is out of this run's lane, so this feature lane "
            "runs nothing here; the enclosing run's own sweep must still run one."
        )
    if zero_ran_is_error(executed, total, len(actionable), sublane):
        print("", file=sys.stderr)
        print(
            f"ERROR: {total} skip(s) and NOT ONE test actually ran.\n"
            "  This lane verified nothing. 'All failures were [SKIPPED] preconditions'\n"
            "  is true and means only that every precondition was absent — it is the\n"
            "  same sentence a correctly-provisioned lane prints, which is what makes\n"
            "  it dangerous.\n"
            "  Provision what the skips name, or run a lane this host can satisfy.",
            file=sys.stderr,
        )
        if actionable:
            # Named once, in the summary above — repeating them here would put
            # the same list on stdout and stderr and make the interleaved CI log
            # read as two different findings.
            print(
                "  The reasons are listed above, most frequent first.",
                file=sys.stderr,
            )
        else:
            # Every skip was an out-of-lane DESELECTION, so there is nothing to
            # provision: the lane selected no test it could run. That is a
            # scoping fault, not a missing tool, and the remedies are opposite.
            print(
                "  Every skip was out-of-lane deselection, so there is nothing to\n"
                "  provision — this lane selected no test it could run. Check the\n"
                "  lane's coordinates, not the host.",
                file=sys.stderr,
            )
        rc = 1
    if surprises:
        print("", file=sys.stderr)
        print(
            f"ERROR: {len(surprises)} test(s) skipped as OUT OF LANE for a coordinate "
            "this lane selected:", file=sys.stderr,
        )
        for s in surprises:
            print(f"  {s}", file=sys.stderr)
        print(
            "  The resolver and the lane selector disagree, so the run did less\n"
            "  than it reported. Neither number is wrong on its own, which is why\n"
            "  this is invisible without the comparison.", file=sys.stderr,
        )
        rc = 1
    if out_of_scope_skips:
        print("", file=sys.stderr)
        print(
            f"ERROR: {len(out_of_scope_skips)} test(s) SKIPPED for something other than "
            "the lane's scope:", file=sys.stderr,
        )
        seen = set()
        for ident, reason in out_of_scope_skips:
            if reason in seen:
                continue
            seen.add(reason)
            print(f"  {reason}", file=sys.stderr)
            print(f"      first seen: {ident}", file=sys.stderr)
        print(
            "  A test never skips because something it needs is absent (issue 1758):\n"
            "  in scope and unmet is `nros_tests::unmet!` (a FAILURE); out of scope is\n"
            "  `lane_skip!`, reached only from the lane's coordinates or its\n"
            "  NROS_TEST_UNCLAIMED capabilities. Provision what is named, or narrow\n"
            "  the lane so it does not claim these tests.",
            file=sys.stderr,
        )
        rc = 1
    if laundered:
        print("", file=sys.stderr)
        print(
            f"ERROR: {len(laundered)} test(s) SKIPPED for a missing fixture:", file=sys.stderr
        )
        for s in laundered:
            print(f"  {s}", file=sys.stderr)
        print(
            "  Since issue 0584 an absent in-lane fixture is a hard failure, not a\n"
            "  skip — a gated run already asserted the lane's fixtures are built.\n"
            "  Something is still laundering the resolver's Err into a [SKIPPED]\n"
            "  (see the `not prebuilt` matches in fixtures/binaries).", file=sys.stderr,
        )
        rc = 1
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv))
