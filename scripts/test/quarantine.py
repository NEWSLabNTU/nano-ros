#!/usr/bin/env python3
"""Flake quarantine — phase-395 W5.

A quarantined test still RUNS and still RECORDS; it stops BLOCKING. This is the
prerequisite for batching, because a batch red is ambiguous between a defect and
a flake and bisection multiplies the cost — one flake ejects and re-tests every
innocent PR in the batch.

Two halves, and the second is the one that keeps this honest:

`--demote JUNIT`
    Rewrite a quarantined `<failure>` into `<skipped type="nros:quarantine">`,
    keeping the original failure text inside the node. Rewriting rather than
    filtering is deliberate, and it is the same reason `rewrite-skipped-junit.py`
    rewrites: every downstream consumer (`_count-real-failures`, `_test-summary`,
    `failed-filterset.py`, any CI dashboard) then agrees about what happened,
    instead of each re-deriving it and drifting.

`--check`
    The gate. An entry is refused when it has EXPIRED, when its issue is not
    open, or when a required field is missing.

WHY EXPIRY IS A HARD FAILURE

Quarantine without expiry is deletion with extra steps: the test stops blocking,
everyone stops looking, and nobody can later say whether it still describes a
real behaviour. Extending a date is a perfectly good decision; making it
silently is not. So the gate forces the decision to be taken again, by a person,
on a date they chose.

WHY A DEMOTION THAT MATCHED NOTHING IS REPORTED

An entry naming a test that no longer exists — renamed, deleted, or simply
mistyped — is INERT while reading as "we are tracking this flake". That is the
issue-0743 class exactly: a stale `.config/nextest.toml` `test()` override is
silently dead, and five of them were. It cannot be checked statically here
either, because rstest case names (`fn::case_1`) appear in no source file. So
`--demote` reports every entry that saw NO result in the run it just examined,
which is the one moment the information exists.

WHY NOT WILDCARDS

An entry matches a test name exactly, or as an rstest case parent (`name::case`).
Nothing broader. A pattern quarantine silences tests nobody chose to silence,
and the whole cost of this mechanism is paid to avoid exactly that.

Usage::

    quarantine.py --check
    quarantine.py --demote [JUNIT]
"""

import argparse
import datetime
import os
import re
import subprocess
import sys
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                                "lib"))
import git_history  # noqa: E402  GitHub #6700: main's registry, read once and bounded
import issue_status as issue_resolver  # noqa: E402  phase-596 W11f
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import skip_marker  # noqa: E402  GitHub #6580: the quarantine type has one spelling: the one issue lookup

try:
    import tomllib
except ModuleNotFoundError:  # python < 3.11
    import tomli as tomllib

# `scripts/test/quarantine.py` -> repo root is THREE levels up. Getting this
# wrong loads no registry and the gate reports OK over an empty list — a gate
# that cannot fail, which is worse than no gate. Asserted below.
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
# NROS_QUARANTINE_REGISTRY points a TEST at its own registry
# (tests/gate-nextest-tests.sh); nothing else sets it.
REGISTRY = os.environ.get("NROS_QUARANTINE_REGISTRY") or os.path.join(ROOT, ".config", "flake-quarantine.toml")
DEFAULT_JUNIT = os.path.join("target", "nextest", "default", "junit.xml")

REQUIRED = ("test", "binary", "issue", "added", "expires", "evidence", "reason")
DATE = re.compile(r"^\d{4}-\d{2}-\d{2}$")


def load():
    if not os.path.exists(REGISTRY):
        # Not "no entries" — the registry is tracked, so its absence means the
        # path is wrong and every caller would silently see an empty quarantine.
        raise SystemExit(
            f"quarantine: registry not found at {REGISTRY}.\n"
            f"  This is a PATH bug, not an empty quarantine: the file is tracked."
        )
    with open(REGISTRY, "rb") as fh:
        return tomllib.load(fh).get("quarantined", [])


def matches(entry, classname, name):
    """Exact test name, or an rstest case under it. Never a pattern.

    GitHub #7907 -- an entry with a `row` quarantines one row of a
    consolidated matrix test, which the test's own tally reads
    (`nros-tests/src/matrix_tally.rs`): the testcase still fails for every
    other row, so the junit demotion never matches it."""
    if entry.get("row"):
        return False
    if entry.get("binary") and entry["binary"] != classname:
        return False
    t = entry.get("test", "")
    return name == t or name.startswith(t + "::")


# ------------------------------------------------------------------- --check

def issue_status(num):
    """(exists, status) of the issue `num` names: `#N` or an old `NNNN`.

    The answer is `scripts/lib/issue_status.py`'s, the one lookup (phase-596
    W11f); `issue_resolver.UNVERIFIED` when the issues mirror is unreadable.
    """
    st = issue_resolver.issue_status(num)
    return st is not None, st


def main_entries():
    """The registry's entries on upstream main, or None when they cannot be read.

    GitHub #6700. A merge that fixes a quarantined flake closes its issue and
    removes its entry together, so a tree based before that merge holds an
    entry whose issue is now closed. Whether that is THIS tree's defect is a
    question about main: if main no longer holds the entry, the next rebase
    removes it here too. Read through `git_history.read_at_main`. None (fail closed: the closed issue stays a failure) when
    the ref, its tree or the file is not here, or when a test points
    `NROS_QUARANTINE_REGISTRY` at a registry that is not the tracked one.
    """
    if os.environ.get("NROS_QUARANTINE_REGISTRY"):
        return None
    text = git_history.read_at_main(ROOT, ".config/flake-quarantine.toml")
    if text is None:
        return None
    try:
        return tomllib.loads(text).get("quarantined", [])
    except tomllib.TOMLDecodeError:
        return None


def issue_closed_at(num):
    """The issue's `closedAt` from the mirror, or None (see `issue_status.closed_at`)."""
    return issue_resolver.closed_at(num)


def head_time():
    """When this tree's HEAD was committed, ISO-8601 with offset, or None."""
    try:
        out = subprocess.run(["git", "-C", ROOT, "log", "-1", "--format=%cI", "HEAD"],
                             capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return out.stdout.strip() or None if out.returncode == 0 else None


def closed_after_head(num):
    """(closed, head) when the issue closed AFTER this tree's HEAD was committed,
    else None. The issues mirror is live and the tree is fixed: a run that
    started on a base before the merge that closed the issue and removed its
    entry still holds the entry, and nothing it can do makes that its defect.
    Unknown either way (no `closedAt`, no HEAD time) is None, so the closed
    issue stays a failure."""
    closed, head = issue_closed_at(num), head_time()
    if not closed or not head:
        return None
    try:
        c = datetime.datetime.fromisoformat(closed.replace("Z", "+00:00"))
        h = datetime.datetime.fromisoformat(head.replace("Z", "+00:00"))
    except ValueError:
        return None
    return (closed, head) if c > h else None


def _same_entry(a, b):
    return (a.get("test"), a.get("binary"), a.get("issue"), a.get("row")) == \
        (b.get("test"), b.get("binary"), b.get("issue"), b.get("row"))


def _crate_dir(crate):
    """The directory of the cargo package named `crate`, or None."""
    try:
        out = subprocess.run(["git", "-C", ROOT, "ls-files", "-z", "--", "*Cargo.toml"],
                             capture_output=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired):
        return None
    want = re.compile(r'^name\s*=\s*"' + re.escape(crate) + r'"\s*$', re.M)
    for rel in out.stdout.decode().split("\0"):
        if not rel:
            continue
        try:
            with open(os.path.join(ROOT, rel), encoding="utf-8") as fh:
                head = fh.read().split("\n[", 1)[0]  # the [package] table only
        except OSError:
            continue
        if want.search(head):
            return os.path.dirname(rel)
    return None


def test_source(entry):
    """The source file (repo-relative) that should define `entry`'s test, or
    None when it cannot be named. GitHub #7907: a doctest (`<crate>::doc`)
    names a line, not a fn, and is not checked."""
    binary = str(entry.get("binary", ""))
    crate, _, target = binary.partition("::")
    if not crate or target == "doc":
        return None
    d = _crate_dir(crate)
    if d is None:
        return None
    if target:
        f = os.path.join(d, "tests", f"{target}.rs")
        if os.path.exists(os.path.join(ROOT, f)):
            return f
    return d


def test_defined(entry):
    """GitHub #7907 -- whether `entry` names a test that exists: `fn <test>`
    (the part before an rstest `::case`) in its binary's source. None when the
    source cannot be named (not checked); a renamed or typo'd test is False,
    where before it stayed green and quarantined nothing."""
    src = test_source(entry)
    if src is None:
        return None
    name = str(entry.get("test", "")).split("::", 1)[0]
    if not name:
        return False
    out = subprocess.run(["git", "-C", ROOT, "grep", "-qE", rf"fn {re.escape(name)}\b",
                          "--", src], capture_output=True)
    return out.returncode == 0


def row_reader(entry):
    """GitHub #7907 -- whether a `row` entry's binary keeps a matrix tally,
    the only reader of `row`. None when the source cannot be named."""
    src = test_source(entry)
    if src is None:
        return None
    out = subprocess.run(["git", "-C", ROOT, "grep", "-q", "matrix_tally::Tally", "--", src],
                         capture_output=True)
    return out.returncode == 0


# The selftest exercises `check()`, and `check()` runs the selftest — so the
# re-entry has to be broken explicitly or the two call each other forever.
_IN_SELFTEST = False


def check():
    # Always, not only behind a flag: a negative control nobody runs decays into
    # a comment, and this gate's whole job is to fire.
    if not _IN_SELFTEST:
        selftest(quiet=True)
    entries = load()
    today = datetime.date.today()
    errs = []
    upstream = []  # [main's entries] once read; read only if an issue is not open
    stale_base = []

    for i, e in enumerate(entries):
        who = e.get("test") or f"<entry {i}>"
        for field in REQUIRED:
            if not str(e.get(field, "")).strip():
                errs.append(f"{who}: missing required field `{field}`")
        for field in ("added", "expires"):
            v = str(e.get(field, ""))
            if v and not DATE.match(v):
                errs.append(f"{who}: `{field}` must be YYYY-MM-DD, got {v!r}")

        if str(e.get("test", "")).strip() and str(e.get("binary", "")).strip():
            if test_defined(e) is False:
                errs.append(
                    f"{who}: `{e.get('binary')}` defines no `fn {who.split('::', 1)[0]}`.\n"
                    f"      An entry for a test that does not exist quarantines nothing:\n"
                    f"      fix the name, or delete the entry if the test is gone."
                )
            elif "row" in e:
                if not str(e.get("row", "")).strip():
                    errs.append(f"{who}: `row` is empty")
                elif row_reader(e) is False:
                    errs.append(
                        f"{who}: `row = {e.get('row')!r}`, but `{e.get('binary')}` keeps no\n"
                        f"      matrix tally, the only reader of `row`, so it would quarantine nothing."
                    )

        exp = str(e.get("expires", ""))
        if DATE.match(exp):
            when = datetime.date.fromisoformat(exp)
            if when < today:
                errs.append(
                    f"{who}: quarantine EXPIRED on {exp} ({(today - when).days} days ago).\n"
                    f"      Decide again — this is not a formality:\n"
                    f"        * fixed, or no longer flaky?  delete the entry.\n"
                    f"        * still flaky and still not worth fixing?  extend `expires`\n"
                    f"          and say in issue {e.get('issue', '?')} what changed.\n"
                    f"      An entry that never expires is a deleted test that still\n"
                    f"      looks like a tracked one."
                )
            elif (when - today).days <= 14:
                print(
                    f"[warn] {who}: quarantine expires in {(when - today).days} day(s) "
                    f"({exp}) — issue {e.get('issue', '?')}"
                )

        num = str(e.get("issue", ""))
        if num:
            if not re.fullmatch(r"#\d+|\d{4}", num):
                errs.append(f"{who}: `issue` must be a GitHub issue `#N` (or an old "
                            f"4-digit id), got {num!r}")
            else:
                exists, status = issue_status(num)
                if status == issue_resolver.UNVERIFIED:
                    issue_resolver.why_not_open(num, lambda _n: status)
                elif not exists:
                    errs.append(
                        f"{who}: issue {num} names no issue (no docs/issues file, and not "
                        f"in the issues mirror).\n"
                        f"      A quarantine records that we chose not to fix something YET;\n"
                        f"      without an issue that choice has no owner."
                    )
                elif status != "open":
                    if not upstream:
                        upstream.append(main_entries())
                    on_main = upstream[0]
                    if on_main is not None and not any(_same_entry(e, m) for m in on_main):
                        stale_base.append(f"{who}: issue {num} is `{status}`, and main "
                                          f"({git_history.main_ref()}) no longer quarantines it")
                        continue
                    # The local main ref is only as new as this checkout's last
                    # fetch, so a run that started before the merge cannot see
                    # it. The closure time can: an issue closed after HEAD was
                    # committed was closed by a change this tree predates.
                    after = closed_after_head(num)
                    if after is not None:
                        stale_base.append(f"{who}: issue {num} closed at {after[0]}, after "
                                          f"this tree's HEAD was committed ({after[1]})")
                        continue
                    errs.append(
                        f"{who}: issue {num} is `{status}`, not open. If the defect is\n"
                        f"      resolved the test should be unquarantined, not left non-blocking."
                    )

    for note in stale_base:
        # GitHub #6700: not this tree's defect, and not silent either.
        print(f"[stale-base] {note}.\n"
              "      A merge on main closed the issue and removed the entry; this tree\n"
              "      predates it, and a rebase onto main removes it here too.")
    if errs:
        print(f"check-flake-quarantine: {len(errs)} problem(s):\n", file=sys.stderr)
        for e in errs:
            print(f"  - {e}", file=sys.stderr)
        return 1

    if not entries:
        print("check-flake-quarantine OK — nothing quarantined.")
        return 0
    print(
        f"check-flake-quarantine OK — {len(entries)} quarantined test(s), "
        + ("each with an open issue and an unexpired review date."
           if not stale_base else
           f"{len(stale_base)} of them closed by a merge this tree predates (stale base), the rest "
           "each with an open issue and an unexpired review date.")
    )
    for e in entries:
        row = f" row {e['row']}" if e.get("row") else ""
        print(f"    {e['binary']} {e['test']}{row}  (issue {e['issue']}, expires {e['expires']})")
    return 0


# ------------------------------------------------------------------ --demote

def demote(junit):
    entries = load()
    if not entries:
        return 0
    try:
        tree = ET.parse(junit)
    except (FileNotFoundError, ET.ParseError):
        return 0
    root = tree.getroot()

    seen = {id(e): 0 for e in entries}
    passed = {id(e): 0 for e in entries}
    demoted = []

    ran = set()  # every binary this junit holds a test of
    for case in root.iter("testcase"):
        cls = case.get("classname") or ""
        ran.add(cls)
        name = case.get("name") or ""
        entry = next((e for e in entries if matches(e, cls, name)), None)
        if entry is None:
            continue
        seen[id(entry)] += 1
        fail = case.find("failure")
        if fail is None:
            if case.find("skipped") is None:
                passed[id(entry)] += 1
            continue
        # Keep the failure TEXT — "still records" is the whole distinction
        # between this and deleting the test.
        original = (fail.get("message") or "") + "\n" + (fail.text or "")
        case.remove(fail)
        node = ET.SubElement(case, "skipped")
        node.set("type", skip_marker.QUARANTINE_TYPE)
        node.set("message", f"QUARANTINED (issue {entry['issue']}, expires {entry['expires']})")
        node.text = f"quarantined, NOT blocking. Original failure:\n{original}"
        demoted.append(f"{cls} {name}")

    if demoted:
        print(
            f"\n[quarantine] {len(demoted)} failure(s) DEMOTED — recorded, not blocking:",
            file=sys.stderr,
        )
        for d in demoted:
            print(f"    {d}", file=sys.stderr)
        print(
            "    These do not fail the lane. They are still in the junit as\n"
            "    <skipped type=\"nros:quarantine\"> with the original failure text.",
            file=sys.stderr,
        )

    for e in entries:
        if seen[id(e)] == 0:
            continue
        if passed[id(e)] == seen[id(e)]:
            print(
                f"[quarantine] {e['test']} PASSED {passed[id(e)]}/{seen[id(e)]} in this run.\n"
                f"    If that holds, delete the entry — issue {e['issue']}. A quarantine\n"
                f"    kept past its usefulness is a test nobody is watching.",
                file=sys.stderr,
            )

    # An entry that matched NOTHING is inert while reading as tracked — the
    # issue-0743 class. This run is the only moment that is knowable, and only
    # for an entry whose BINARY ran here: then the name is stale (renamed,
    # deleted, mistyped). A binary this run did not build says only that the
    # lane does not run it, which is every entry in every other lane: the
    # live-peer lane printed the rt-sched entry once per cell, 25 times a run
    # (2026-12-05), and a note on every run is a note nobody reads.
    absent = [e for e in entries
              if seen[id(e)] == 0 and (not e.get("binary") or e["binary"] in ran)]
    if absent:
        print(
            f"[quarantine] {len(absent)} entr(y/ies) matched NO test in a binary this run ran:",
            file=sys.stderr,
        )
        for e in absent:
            print(f"    {e['binary']} {e['test']}", file=sys.stderr)
        print(
            "    The name is stale — renamed, deleted, or mistyped. A stale entry\n"
            "    protects nothing while reading as though it does.",
            file=sys.stderr,
        )

    if demoted:
        tree.write(junit, encoding="utf-8", xml_declaration=True)
    return 0


# ----------------------------------------------------------------- --selftest

SYNTHETIC = """<?xml version="1.0"?>
<testsuites><testsuite name="s">
  <testcase classname="nros-tests::action_raw_goal_e2e"
            name="action_raw_goal_ships_one_cdr_header">
    <failure message="timeout">test timed out after 60s</failure>
  </testcase>
  <testcase classname="nros-tests::action_raw_goal_e2e" name="some_other_test">
    <failure message="assert">left != right</failure>
  </testcase>
  <testcase classname="nros-tests::other_suite"
            name="action_raw_goal_ships_one_cdr_header">
    <failure message="assert">different BINARY, must not be demoted</failure>
  </testcase>
</testsuite></testsuites>
"""


def selftest(quiet=False):
    """Prove the failure paths. A gate that cannot fail reads as coverage."""
    global _IN_SELFTEST
    _IN_SELFTEST = True
    try:
        return _selftest_body(quiet)
    finally:
        _IN_SELFTEST = False


def _selftest_body(quiet=False):
    import copy
    import tempfile

    passed = failed = 0

    def ok(desc, cond, detail=""):
        nonlocal passed, failed
        if cond:
            if not quiet:
                print(f"  ok    {desc}")
            passed += 1
        else:
            print(f"  FAIL  {desc}{(': ' + detail) if detail else ''}")
            failed += 1

    # Issues are a FAKE table, not the tree: a named real id goes stale the day
    # it is resolved (0854 was named here, and closing it turned this self-test
    # red), and after the move to GitHub issues the tree holds no open file.
    global issue_status
    real_issue_status = issue_status
    fake = {"0001": "open", "0002": "resolved", "#901": "open", "#902": "closed",
            "#903": issue_resolver.UNVERIFIED}
    issue_status = lambda n: (n in fake, fake.get(n))  # noqa: E731
    # No closure time unless a case gives one: every case below keeps its
    # verdict whatever the live mirror and this checkout's HEAD say.
    global issue_closed_at, head_time
    real_issue_closed_at, real_head_time = issue_closed_at, head_time
    issue_closed_at = lambda n: None  # noqa: E731
    head_time = lambda: "2026-06-01T00:00:00+00:00"  # noqa: E731
    issue_resolver._REPORTED.add("#903")  # keep the skip ledger out of the self-test
    # GitHub #7907 -- which tests exist is a FAKE too: `t` does, `gone` does
    # not, and only binary `tallied` keeps a matrix tally.
    global test_defined, row_reader
    real_test_defined, real_row_reader = test_defined, row_reader
    test_defined = lambda e: e.get("test") != "gone"  # noqa: E731
    row_reader = lambda e: e.get("binary") == "tallied"  # noqa: E731
    base = {
        "test": "t", "binary": "b", "issue": "0001",
        "added": "2026-01-01", "expires": "2099-01-01",
        "evidence": "e", "reason": "r",
    }
    today = datetime.date.today()

    (None if quiet else print("--check refuses what it must"))
    global load, main_entries
    real_load = load
    real_main_entries = main_entries
    # Main still holds every entry the cases below build, so a closed issue in
    # them is this tree's defect, exactly as before GitHub #6700.
    main_entries = lambda: [dict(base, issue=i) for i in fake] + [dict(base)]  # noqa: E731
    for desc, mutate, want in [
        ("an EXPIRED entry fails", {"expires": "2000-01-01"}, 1),
        ("a missing `evidence` fails", {"evidence": ""}, 1),
        ("a missing `reason` fails", {"reason": ""}, 1),
        ("a malformed date fails", {"expires": "next tuesday"}, 1),
        ("a non-4-digit issue fails", {"issue": "12"}, 1),
        ("an issue that does not exist fails", {"issue": "9999"}, 1),
        ("a closed GitHub issue fails", {"issue": "#902"}, 1),
        ("a GitHub issue not in the mirror fails", {"issue": "#9999"}, 1),
        ("a bare GitHub number is not an issue", {"issue": "901"}, 1),
        ("an open GitHub issue passes", {"issue": "#901"}, 0),
        ("an unreadable mirror is NOT VERIFIED, not a failure", {"issue": "#903"}, 0),
        ("a well-formed entry passes", {}, 0),
        ("an entry naming no fn fails", {"test": "gone"}, 1),
        ("a row in a binary with no matrix tally fails", {"row": "zephyr/rust-a53"}, 1),
        ("an empty row fails", {"row": "", "binary": "tallied"}, 1),
        ("a row in a tallied binary passes", {"row": "zephyr/rust-a53", "binary": "tallied"}, 0),
    ]:
        e = dict(base); e.update(mutate)
        load = lambda _e=e: [_e]
        import io, contextlib
        buf = io.StringIO()
        with contextlib.redirect_stderr(buf), contextlib.redirect_stdout(io.StringIO()):
            rc = check()
        ok(desc, rc == want, f"rc={rc}")
    # An entry whose issue is RESOLVED must fail: if it is fixed, the test
    # should be unquarantined, not left permanently non-blocking.
    resolved = "0002"
    if resolved:
        e = dict(base); e["issue"] = resolved
        load = lambda _e=e: [_e]
        import io, contextlib
        with contextlib.redirect_stderr(io.StringIO()), contextlib.redirect_stdout(io.StringIO()):
            rc = check()
        ok(f"an entry on a RESOLVED issue ({resolved}) fails", rc == 1, f"rc={rc}")

    (None if quiet else print("\na closed issue whose entry main already removed (GitHub #6700)"))
    closed = dict(base, issue="#902")
    for desc, upstream, want in [
        ("main removed the entry: stale base, not a failure", [], 0),
        ("main still holds the entry: a failure", [dict(closed)], 1),
        ("main unreadable: a failure (fail closed)", None, 1),
        ("main re-quarantined the test under another issue: stale base (the rebase brings main's entry)",
         [dict(closed, issue="#901")], 0),
    ]:
        load = lambda _e=closed: [_e]
        main_entries = lambda _u=upstream: _u
        out = io.StringIO()
        with contextlib.redirect_stderr(io.StringIO()), contextlib.redirect_stdout(out):
            rc = check()
        ok(desc, rc == want, f"rc={rc}")
        if want == 0 and upstream == []:
            ok("...and says so", "[stale-base]" in out.getvalue(), out.getvalue()[:200])

    (None if quiet else print("\na merge closes the issue while a run on an older base is in flight"))
    # The live mirror says closed, and the run's local main ref predates the
    # merge, so it still holds the entry: only the closure time can tell.
    main_entries = lambda: [dict(closed)]  # noqa: E731
    for desc, at, want in [
        ("closed after HEAD was committed: stale base, not a failure", "2026-06-01T00:00:01Z", 0),
        ("closed before HEAD was committed: a failure", "2026-05-31T23:59:59Z", 1),
        ("closed at another offset, still after HEAD: stale base", "2026-06-01T09:00:01+09:00", 0),
        ("no closure time recorded: a failure (fail closed)", None, 1),
    ]:
        issue_closed_at = lambda _n, _a=at: _a  # noqa: E731
        load = lambda _e=closed: [_e]
        out = io.StringIO()
        with contextlib.redirect_stderr(io.StringIO()), contextlib.redirect_stdout(out):
            rc = check()
        ok(desc, rc == want, f"rc={rc}")
        if want == 0:
            ok("...and says so", "[stale-base]" in out.getvalue() and "after this tree's HEAD"
               in out.getvalue(), out.getvalue()[:200])
    issue_closed_at = lambda n: None  # noqa: E731
    main_entries = real_main_entries
    load = real_load

    (None if quiet else print("\n--demote rewrites exactly the quarantined failure"))
    e = {**base, "test": "action_raw_goal_ships_one_cdr_header",
         "binary": "nros-tests::action_raw_goal_e2e"}
    load = lambda: [e]
    import io, contextlib
    with tempfile.TemporaryDirectory() as d:
        j = os.path.join(d, "junit.xml")
        with open(j, "w", encoding="utf8") as fh:
            fh.write(SYNTHETIC)
        with contextlib.redirect_stderr(io.StringIO()):
            demote(j)
        root = ET.parse(j).getroot()
        cases = {(c.get("classname"), c.get("name")): c for c in root.iter("testcase")}
        q = cases[("nros-tests::action_raw_goal_e2e", "action_raw_goal_ships_one_cdr_header")]
        ok("the quarantined failure became <skipped>", q.find("skipped") is not None)
        ok("...and is no longer a <failure>", q.find("failure") is None)
        sk = q.find("skipped")
        ok("...typed so every junit reader knows it ran and failed (GitHub #6580)",
           skip_marker.is_quarantined(q))
        ok("...KEEPING the original failure text (it still RECORDS)",
           "timed out after 60s" in ((sk.text or "") if sk is not None else ""))
        other = cases[("nros-tests::action_raw_goal_e2e", "some_other_test")]
        ok("a DIFFERENT test in the same binary still fails",
           other.find("failure") is not None)
        same = cases[("nros-tests::other_suite", "action_raw_goal_ships_one_cdr_header")]
        ok("the SAME name in a different BINARY still fails (binary is part of the key)",
           same.find("failure") is not None)

        with contextlib.redirect_stderr(io.StringIO()):
            demote(j)
        root2 = ET.parse(j).getroot()
        ok("demote is idempotent",
           sum(1 for c in root2.iter("testcase") if c.find("failure") is not None) == 2)

    (None if quiet else print("\nan entry that matched nothing is reported only if its binary ran"))
    with tempfile.TemporaryDirectory() as d:
        j = os.path.join(d, "junit.xml")
        for desc, ent, want in [
            ("a stale name in a binary that ran is reported",
             {**base, "test": "renamed_away", "binary": "nros-tests::action_raw_goal_e2e"}, True),
            ("an entry for a binary this run did not build is silent",
             {**base, "test": "x", "binary": "nros-tests::not_in_this_lane"}, False),
        ]:
            with open(j, "w", encoding="utf8") as fh:
                fh.write(SYNTHETIC)
            load = lambda _e=ent: [_e]
            buf = io.StringIO()
            with contextlib.redirect_stderr(buf):
                demote(j)
            ok(desc, ("matched NO test" in buf.getvalue()) == want, buf.getvalue()[:200])

    (None if quiet else print("\nan rstest CASE under a quarantined parent is covered; a sibling is not"))
    e2 = {**base, "test": "parent", "binary": "b"}
    ok("`parent::case_1` matches", matches(e2, "b", "parent::case_1"))
    ok("`parent` matches", matches(e2, "b", "parent"))
    ok("`parent_other` does NOT match (no prefix wildcards)",
       not matches(e2, "b", "parent_other"))
    ok("a different binary does NOT match", not matches(e2, "other", "parent"))
    ok("a ROW entry never demotes the whole testcase (GitHub #7907)",
       not matches({**e2, "row": "zephyr/rust-a53"}, "b", "parent"))
    load = real_load
    issue_status = real_issue_status
    test_defined, row_reader = real_test_defined, real_row_reader
    # GitHub #7907 -- the real existence check, on this tree.
    (None if quiet else print("\nan entry's test is looked up in its binary's source"))
    ok("a binary that names no crate is not checked",
       test_defined({"binary": "no-such-crate::x", "test": "y"}) is None)
    ok("a doctest is not checked", test_defined({"binary": "nros-tests::doc", "test": "y"}) is None)
    lib = {"binary": "nros-tests::realtime_sched_tasks_e2e", "test": "realtime_sched_tasks"}
    ok("a real consolidated test is found", test_defined(lib) is True)
    ok("its rstest-style case is found by its fn",
       test_defined({**lib, "test": "realtime_sched_tasks::case_1"}) is True)
    ok("a made-up test in a real binary is NOT found",
       test_defined({**lib, "test": "no_such_test_anywhere_7907"}) is False)
    ok("a tallied binary reads rows", row_reader(lib) is True)

    issue_closed_at, head_time = real_issue_closed_at, real_head_time

    if not quiet:
        print(f"\n{passed} passed, {failed} failed")
    if failed:
        print("quarantine self-test: FAILED", file=sys.stderr)
        raise SystemExit(1)
    if quiet:
        return 0
    print("selftest: ok — expiry, a resolved issue and a missing field each FAIL;\n"
          "  demotion keeps the failure text, is idempotent, and is keyed on\n"
          "  binary+test so a same-named test elsewhere still blocks.")
    return 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--demote", nargs="?", const=DEFAULT_JUNIT, default=None)
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        return selftest()
    if a.check:
        return check()
    if a.demote is not None:
        return demote(a.demote)
    ap.print_help()
    return 1


if __name__ == "__main__":
    sys.exit(main())
