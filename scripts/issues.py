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
    rows = list(m.issues.values())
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
    st = (a.status or "").upper()
    if st:
        rows = [r for r in rows if r["state"] == st]
    elif not a.all and not a.id:
        rows = [r for r in rows if r["state"] == "OPEN"]
    if a.area:
        rows = [r for r in rows if any(lb.startswith("A-") and a.area.lower() in lb.lower()
                                       for lb in r["labels"])]
    for term in a.terms:
        rows = [r for r in rows if term.lower() in r["title"].lower()
                or term.lower() in (r.get("body") or "").lower()]
    for r in sorted(rows, key=lambda r: r["number"]):
        areas = ",".join(lb for lb in r["labels"] if lb.startswith("A-"))
        mark = "OPEN" if r["state"] == "OPEN" else "done"
        print(f"#{r['number']:<5} {mark:<4}  {areas[:22]:<22}  {r['title'][:96]}")
    print(f"\n{len(rows)} issue(s).", file=sys.stderr)
    return 0


def main():
    ap = argparse.ArgumentParser(description="Query the issues (the GitHub mirror; --ledger for the old files).")
    ap.add_argument("terms", nargs="*", help="free text over title and body")
    ap.add_argument("--all", action="store_true", help="include archived")
    ap.add_argument("--status", help="open | resolved | wontfix")
    ap.add_argument("--area", help="substring match on area")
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
