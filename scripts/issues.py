#!/usr/bin/env python3
"""Query the issues: the GitHub issues mirror, or (transitional) the old ledger.

#5208 W11c. By default this reads the MIRROR, `issues.jsonl` on the
`issues-mirror` branch (scripts/lib/issues_mirror.py), with a git fetch: no
API call, so it costs no API quota and works offline from the last fetched
copy, naming its age. It never falls back to docs/issues/ by itself.

    scripts/issues.py                  # open issues
    scripts/issues.py --all            # open + closed
    scripts/issues.py --area ci        # an `A-` label containing "ci"
    scripts/issues.py zenoh router     # free text over title AND body
    scripts/issues.py --id 5211        # one issue: a GitHub number, `#N`, or a
                                       # migrated old id (MIGRATED.jsonl)
    scripts/issues.py --max-age-min 15 # exit 1 if the mirror is older
    scripts/issues.py --remaining 596  # phase 596's items not Done (W11l)
    scripts/issues.py --status "In review"   # a board Status, or open|closed
    scripts/issues.py --phase 596      # every item of phase 596
    scripts/issues.py --untriaged      # open issues awaiting triage (W12)
    scripts/issues.py --ledger ...     # the OLD reader over docs/issues/,
                                       # until W11g retires it

The rest of this docstring describes the old ledger reader (`--ledger`).

Query the issue ledger — the files ARE the database.

issue 0884 / RFC-free by design. There is no service to ask and no index to
trust: every issue file carries `id`, `title`, `status`, `type` and `area` in
its frontmatter, so a query is a directory read. Measured on this repo, listing
every open issue takes ~3 ms — which is the whole argument for keeping issues in
the repo rather than in a tracker.

    scripts/issues.py                  # open issues
    scripts/issues.py --all            # open + archived
    scripts/issues.py --status resolved
    scripts/issues.py --area cmake
    scripts/issues.py zenoh router     # free-text over title AND body
    scripts/issues.py --id 870         # one issue, by number

Grep still works and is not discouraged — this exists because `status` and
`area` live in frontmatter, so filtering on them with grep alone is awkward.
"""

import argparse
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
from issue_purpose import PURPOSES, purposes  # noqa: E402
from issue_roles import ROLES, defaults_in  # noqa: E402

DIRS = [os.path.join(ROOT, "docs", "issues"),
        os.path.join(ROOT, "docs", "issues", "archived")]


def field(text, name):
    m = re.search(rf"^{name}:\s*(.+?)\s*$", text, re.M)
    if not m:
        return ""
    v = m.group(1).strip().strip('"').strip("'")
    # A folded YAML title continues on the following indented lines.
    if name == "title":
        rest = text[m.end():]
        for line in rest.split("\n"):
            if re.match(r"^\s+\S", line) and not re.match(r"^\s*\w+:", line):
                v += " " + line.strip().strip('"')
            else:
                break
    return v


def load(include_archived):
    out = []
    for d in (DIRS if include_archived else DIRS[:1]):
        if not os.path.isdir(d):
            continue
        for fn in sorted(os.listdir(d)):
            if not re.match(r"^\d{4}-.*\.md$", fn):
                continue
            path = os.path.join(d, fn)
            with open(path, encoding="utf8") as fh:
                text = fh.read()
            out.append({
                "file": os.path.relpath(path, ROOT),
                "id": fn[:4],
                "title": field(text, "title"),
                "status": field(text, "status"),
                "type": field(text, "type"),
                "area": field(text, "area"),
                # RFC-0116 D9 — an adoption-probe stop names the purpose(s) that
                # hit it (industrial, field, education); absent on every other
                # issue. A list when several probes hit one stop.
                "purposes": purposes(field(text, "purpose")),
                "body": text,
            })
    return out


def migrated_number(old_id):
    """The GitHub number a migrated old id moved to, or None (W11e's record)."""
    path = os.path.join(ROOT, "docs", "issues", "MIGRATED.jsonl")
    if not os.path.isfile(path):
        return None
    import json
    want = str(old_id).zfill(4)
    with open(path, encoding="utf8") as fh:
        for line in fh:
            if not line.strip():
                continue
            rec = json.loads(line)
            if str(rec.get("old", rec.get("id", ""))).zfill(4) == want:
                n = rec.get("number", rec.get("new"))
                return int(n) if n is not None else None
    return None


# RFC-0149 D3 (2026-12-05 amendment): the board's Status values, in order.
BOARD_STATUSES = ("Todo", "In progress", "In review", "Held", "Done")
PHASE_TITLE = re.compile(r"^phase-(\d+) ")


def board_status(value):
    """The board Status `value` names (case-insensitive), or None."""
    for st in BOARD_STATUSES:
        if value.strip().lower() == st.lower():
            return st
    return None


def phase_of(r):
    """The phase an issue belongs to: the board's Phase, else its title.

    A work item's title is `phase-NNN Wn — ...` (W11e), so a mirror read
    without the board still answers --phase; a tracking issue is found by its
    board Phase only.
    """
    ph = (r.get("fields") or {}).get("Phase")
    if isinstance(ph, (int, float)):
        return int(ph)
    m = PHASE_TITLE.match(r["title"])
    return int(m.group(1)) if m else None


def status_of(r, board):
    """The Status to show: the board's, else the issue's state.

    With no board read, an open issue is `open` and a closed one `closed`:
    never `Todo` or `Done`, which would claim a board answer nobody read.
    """
    if board:
        st = (r.get("fields") or {}).get("Status")
        if st:
            return st
        if r.get("fields") is None:
            return "(off board)"
    return "open" if r["state"] == "OPEN" else "closed"


# Applied by the issue forms and by issue-triage.yml (phase-596 W12); a
# maintainer's triage removes it.


def select(m, a):
    """(rows, error) for the mirror filters; an error is a usage refusal."""
    rows = list(m.issues.values())
    board = m.board is not None
    if a.id:
        # `#N` is a GitHub number. Bare digits are an old ledger id when
        # MIGRATED.jsonl records one, else a GitHub number.
        ref = a.id.lstrip("#")
        n = None
        if not a.id.startswith("#") and ref.isdigit():
            n = migrated_number(ref)
        if n is None and ref.isdigit():
            n = int(ref)
        rows = [r for r in rows if r["number"] == n]
    want_board = None
    if a.status:
        want_board = board_status(a.status)
        if want_board is None and a.status.lower() not in ("open", "closed"):
            return [], (f"--status takes a board Status ({', '.join(BOARD_STATUSES)}) "
                        f"or an issue state (open, closed); got {a.status!r}")
        if want_board is not None and not board:
            return [], (f"--status {want_board!r} is a board Status, and this mirror "
                        f"carries no board fields (the board is not read yet); "
                        f"--status open|closed works without it")
    phase = a.remaining if a.remaining is not None else a.phase
    if phase is not None:
        rows = [r for r in rows if phase_of(r) == phase and ROLES.tracking not in r["labels"]]
    if a.remaining is not None:
        if board:
            rows = [r for r in rows if (r.get("fields") or {}).get("Status") != "Done"
                    and not (r.get("fields") is None and r["state"] != "OPEN")]
        else:
            rows = [r for r in rows if r["state"] == "OPEN"]
    if want_board is not None:
        rows = [r for r in rows if (r.get("fields") or {}).get("Status") == want_board]
    elif a.status:
        rows = [r for r in rows if r["state"] == a.status.upper()]
    elif not a.all and not a.id and a.phase is None and a.remaining is None:
        rows = [r for r in rows if r["state"] == "OPEN"]
    if getattr(a, "untriaged", False):
        # The triage queue (phase-596 W12): open issues still labelled
        # `needs-triage`. Open only, whatever --all says: a closed issue
        # needs no first reply.
        rows = [r for r in rows if r["state"] == "OPEN" and ROLES.triage in r["labels"]]
    if a.area:
        rows = [r for r in rows if any(ROLES.is_area(lb) and a.area.lower() in lb.lower()
                                       for lb in r["labels"])]
    for term in a.terms:
        rows = [r for r in rows if term.lower() in r["title"].lower()
                or term.lower() in (r.get("body") or "").lower()]
    return sorted(rows, key=lambda r: r["number"]), None


def render(rows, board):
    out = []
    for r in rows:
        areas = ",".join(lb for lb in r["labels"] if ROLES.is_area(lb))
        owner = (r.get("fields") or {}).get("Owner") or ""
        out.append(f"#{r['number']:<5} {status_of(r, board):<11}  {owner[:16]:<16}  "
                   f"{areas[:22]:<22}  {r['title'][:96]}".rstrip())
    if not board and rows:
        out.append("(no board fields in this mirror: the status column is the issue's state)")
    out.append(f"\n{len(rows)} issue(s).")
    return out


def mirror_main(a):
    import issues_mirror
    m = issues_mirror.load(fetch=not a.no_fetch)
    if not m.ok:
        print(f"issues: the mirror is unavailable: {m.why}", file=sys.stderr)
        print("  (the old ledger is still readable with --ledger until W11g)", file=sys.stderr)
        return 1
    age = "unknown age" if m.age_s is None else f"{m.age_s / 60:.0f} min old"
    if m.stale_fetch:
        print(f"issues: fetch failed ({m.fetch_error}); this is the last fetched mirror, {age}",
              file=sys.stderr)
    else:
        print(f"issues: mirror generated {m.generated_at}, {age}", file=sys.stderr)
    if a.max_age_min is not None:
        if m.age_s is None or m.age_s > a.max_age_min * 60:
            print(f"issues: the mirror is older than {a.max_age_min} min", file=sys.stderr)
            return 1
        return 0
    if a.purpose:
        print("issues: --purpose is dropped on the mirror, deliberately: no open issue file "
              "carried a `purpose:` field when they migrated (#5208). The adoption-probe stops "
              "that do are archived and stay readable with --ledger --purpose.", file=sys.stderr)
        return 2
    if a.files:
        print("issues: --files lists ledger files; use --ledger --files", file=sys.stderr)
        return 2
    rows, err = select(m, a)
    if err:
        print(f"issues: {err}", file=sys.stderr)
        return 2
    lines = render(rows, board=m.board is not None)
    for line in lines[:-1]:
        print(line)
    print(lines[-1], file=sys.stderr)
    return 0
    print(f"\n{len(rows)} issue(s).", file=sys.stderr)
    return 0


def self_test(quiet=False):
    with defaults_in(globals()):
        return _self_test(quiet)


def _self_test(quiet=False):
    """The mirror filters over a fixture mirror (phase-596 W11l), offline.

    Also run, quietly, before every query (check-gate-selftests): a filter
    that answers wrong would otherwise answer wrong silently. It costs a
    few milliseconds and prints only on a failure."""
    import argparse as _ap
    import issues_mirror
    head2 = ('{"board": {"number": 1, "owner": "o", "title": "nano-ros work"}, "count": 8, '
             '"generatedAt": "2026-12-05T00:00:00Z", "mirror": 2, "repo": "o/r"}')
    def row(n, title, state="OPEN", labels=(), fields=None, parent=None):
        import json
        return json.dumps({"number": n, "title": title, "state": state, "labels": list(labels),
                           "body": "", "parent": parent,
                           "subIssues": {"total": 0, "completed": 0}, "fields": fields})
    rows = [
        row(5211, "Tracking: migrate", labels=["C-tracking"],
            fields={"Status": "In progress", "Phase": 596, "Release": None, "Owner": None}),
        row(5204, "phase-596 W7 — flakes", labels=["C-work-item"], parent=5211,
            fields={"Status": "In review", "Phase": 596, "Release": None, "Owner": "nros 118"}),
        row(5300, "phase-596 W11c — The local mirror", labels=["C-work-item"], parent=5208,
            fields={"Status": "Todo", "Phase": 596, "Release": None, "Owner": None}),
        row(5210, "phase-596 W9 — review agent", state="CLOSED", labels=["C-work-item"],
            fields={"Status": "Done", "Phase": 596, "Release": None, "Owner": None}),
        row(5301, "phase-578 W3 — other", labels=["C-work-item"],
            fields={"Status": "Held", "Phase": 578, "Release": "nros13", "Owner": "nros 139"}),
        row(5400, "a bug off the board", labels=["C-bug", "A-ci"]),
        row(5500, "an outside report", labels=["needs-triage"]),
        row(5501, "an outside report, closed", state="CLOSED", labels=["needs-triage"]),
    ]
    m2 = issues_mirror.parse("\n".join([head2, *rows]) + "\n")
    m1 = issues_mirror.parse("\n".join([head2.replace('"mirror": 2', '"mirror": 1')
                                         .replace('"board": {"number": 1, "owner": "o", '
                                                  '"title": "nano-ros work"}, ', ''), *rows]) + "\n")
    m1.board = None

    def q(m, **kw):
        ns = _ap.Namespace(id=None, status=None, phase=None, remaining=None, all=False,
                           area=None, terms=[], untriaged=False)
        for k, v in kw.items():
            setattr(ns, k, v)
        got, err = select(m, ns)
        return err or [r["number"] for r in got]

    checks = [
        ("--remaining 596: open items, not Done, no tracking issue",
         q(m2, remaining=596) == [5204, 5300]),
        ("--phase 596: every item, Done included", q(m2, phase=596) == [5204, 5210, 5300]),
        ("--status 'in review' (any case)", q(m2, status="in review") == [5204]),
        ("--status Held across phases", q(m2, status="Held") == [5301]),
        ("--status open is the issue state", q(m2, status="open") == [5204, 5211, 5300, 5301, 5400, 5500]),
        ("an unknown --status is refused", isinstance(q(m2, status="Review"), str)),
        ("a board Status without board fields is refused, not answered empty",
         isinstance(q(m1, status="Todo"), str)),
        ("--remaining without the board falls back to open, by title",
         q(m1, remaining=596) == [5204, 5300]),
        ("the default is open issues", q(m2) == [5204, 5211, 5300, 5301, 5400, 5500]),
        ("--area still matches A- labels", q(m2, area="ci") == [5400]),
        ("--untriaged: open needs-triage issues only", q(m2, untriaged=True) == [5500]),
        ("--untriaged ignores --all (a closed issue needs no reply)",
         q(m2, untriaged=True, all=True) == [5500]),
    ]
    out2 = "\n".join(render([m2.get(5204), m2.get(5400)], board=True))
    out1 = "\n".join(render([m1.get(5204)], board=False))
    checks += [
        ("the board columns: Status and Owner", "In review" in out2 and "nros 118" in out2),
        ("an issue not on the board says so", "(off board)" in out2),
        ("no board: the state is shown and labelled as such",
         "open" in out1 and "no board fields" in out1 and "In review" not in out1),
    ]
    bad = [n for n, ok in checks if not ok]
    out = sys.stderr if quiet else sys.stdout
    for n, ok in checks:
        if not (quiet and ok):
            print(f"  {'ok  ' if ok else 'FAIL'} {n}", file=out)
    if bad:
        print(f"issues self-test: FAILED ({len(bad)})", file=out)
        return 1
    if not quiet:
        print(f"issues self-test: OK ({len(checks)} checks)")
    return 0


def main():
    ap = argparse.ArgumentParser(description="Query the issues (the GitHub mirror; --ledger for the old files).")
    ap.add_argument("terms", nargs="*", help="free text over title and body")
    ap.add_argument("--all", action="store_true", help="include archived")
    ap.add_argument("--status", help="a board Status (Todo, 'In progress', 'In review', Held, "
                    "Done) or open|closed; with --ledger: open|resolved|wontfix")
    ap.add_argument("--phase", type=int, help="every item of phase N (the mirror)")
    ap.add_argument("--remaining", type=int,
                    help="phase N's items whose Status is not Done (the mirror)")
    ap.add_argument("--self-test", action="store_true", help="the mirror filters, offline")
    ap.add_argument("--area", help="substring match on area")
    ap.add_argument("--untriaged", action="store_true",
                    help="open issues labelled needs-triage: the triage queue (the mirror)")
    ap.add_argument("--purpose", choices=PURPOSES,
                    help="adoption-probe stops of one purpose (RFC-0116 D9)")
    ap.add_argument("--id", help="a single issue number")
    ap.add_argument("--files", action="store_true", help="print paths only (--ledger)")
    ap.add_argument("--ledger", action="store_true",
                    help="read the OLD docs/issues/ files (transitional, until W11g)")
    ap.add_argument("--no-fetch", action="store_true", help="read the last fetched mirror")
    ap.add_argument("--max-age-min", type=float,
                    help="only check the mirror's age: exit 1 if older than this")
    a = ap.parse_args()
    if a.self_test:
        return self_test()
    if self_test(quiet=True):
        print("issues: the mirror filters fail their own self-test; not answering", file=sys.stderr)
        return 2
    if a.ledger and (a.phase is not None or a.remaining is not None or a.untriaged):
        print("issues: --phase/--remaining/--untriaged read the mirror, not the ledger",
              file=sys.stderr)
        return 2
    if not a.ledger:
        return mirror_main(a)

    rows = load(a.all or bool(a.id) or (a.status and a.status != "open"))
    if a.id:
        want = a.id.zfill(4)
        rows = [r for r in rows if r["id"] == want]
    if a.status:
        rows = [r for r in rows if r["status"] == a.status]
    elif not a.all and not a.id:
        rows = [r for r in rows if r["status"] == "open"]
    if a.area:
        rows = [r for r in rows if a.area.lower() in r["area"].lower()]
    if a.purpose:
        rows = [r for r in rows if a.purpose in r["purposes"]]
    for t in a.terms:
        rows = [r for r in rows
                if t.lower() in r["title"].lower() or t.lower() in r["body"].lower()]

    if a.files:
        for r in rows:
            print(r["file"])
        return 0
    for r in rows:
        mark = {"open": "OPEN", "resolved": "done", "wontfix": "wont"}.get(r["status"], r["status"][:4])
        print(f"#{r['id']}  {mark:<4}  {r['area'][:22]:<22}  {r['title'][:96]}")
    print(f"\n{len(rows)} issue(s).", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
