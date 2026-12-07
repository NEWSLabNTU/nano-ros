#!/usr/bin/env python3
"""#5201 -- count disk incidents, and list where the weekly sweep runs.

Reads the event file scripts/lib/disk_incidents.py writes (one per user and
host) and prints:

  default   incidents (refused / stopped / sweep-loss) per host per ISO week,
            newest week first, with the total;
  --hosts   one row per host that has run the weekly sweep: its last run, its
            owner, and how many runs are recorded. A host that never ran it is
            absent, which is the point: the list comes from the timer itself.

  disk-incidents.py [--hosts] [--weeks N] [--file F]... [--json]
  disk-incidents.py --self-test

`--file` may repeat, to read several hosts' files together (each line names
its host); without it the reader uses this user's own file. A line that is not
an event is counted as unreadable and skipped, never fatal: the file is
appended to by tools that run when the disk is nearly full.
"""
from __future__ import annotations

import contextlib
import datetime as _dt
import json
import os
import sys
import tempfile
from collections import Counter, defaultdict
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "scripts" / "lib"))
import disk_incidents as di  # noqa: E402


def read(files: list[Path]) -> tuple[list[dict], int]:
    events, bad = [], 0
    for f in files:
        try:
            text = f.read_text(errors="replace")
        except FileNotFoundError:
            continue
        for ln in text.splitlines():
            if not ln.strip():
                continue
            try:
                e = json.loads(ln)
                _dt.datetime.strptime(e["ts"], "%Y-%m-%dT%H:%M:%SZ")
                e["host"], e["kind"]  # noqa: B018 -- required keys
            except (ValueError, KeyError, TypeError):
                bad += 1
                continue
            events.append(e)
    return events, bad


def week_of(ts: str) -> str:
    d = _dt.datetime.strptime(ts, "%Y-%m-%dT%H:%M:%SZ")
    y, w, _ = d.isocalendar()
    return f"{y}-W{w:02d}"


def incidents(events: list[dict], weeks: int | None = None) -> dict:
    """{week: Counter({(host, kind): n})}, newest `weeks` weeks."""
    by_week: dict[str, Counter] = defaultdict(Counter)
    for e in events:
        if e["kind"] in di.INCIDENT_KINDS:
            by_week[week_of(e["ts"])][(e["host"], e["kind"])] += 1
    keep = sorted(by_week, reverse=True)[:weeks] if weeks else sorted(by_week, reverse=True)
    return {w: by_week[w] for w in keep}


def hosts(events: list[dict]) -> dict:
    """{host: {"last": ts, "owner": str, "runs": n}} from sweep-run events."""
    out: dict[str, dict] = {}
    for e in events:
        if e["kind"] != "sweep-run":
            continue
        row = out.setdefault(e["host"], {"last": "", "owner": "", "runs": 0})
        row["runs"] += 1
        if e["ts"] >= row["last"]:
            row["last"], row["owner"] = e["ts"], str(e.get("owner", ""))
    return out


def report(argv: list[str]) -> int:
    files = [Path(argv[i + 1]) for i, a in enumerate(argv) if a == "--file"]
    files = files or [di.state_file()]
    weeks = int(argv[argv.index("--weeks") + 1]) if "--weeks" in argv else None
    events, bad = read(files)
    as_json = "--json" in argv
    if "--hosts" in argv:
        h = hosts(events)
        if as_json:
            print(json.dumps(h, indent=2, sort_keys=True))
            return 0
        if not h:
            print("No sweep run recorded in " + ", ".join(map(str, files)) + ".")
        for host, row in sorted(h.items()):
            print(f"{host}\tlast {row['last']}\towner {row['owner']}\truns {row['runs']}")
    else:
        inc = incidents(events, weeks)
        if as_json:
            print(json.dumps({w: [{"host": h, "kind": k, "n": n} for (h, k), n in sorted(c.items())]
                              for w, c in inc.items()}, indent=2, sort_keys=True))
            return 0
        total = sum(sum(c.values()) for c in inc.values())
        for w, c in inc.items():
            for (host, kind), n in sorted(c.items()):
                print(f"{w}\t{host}\t{kind}\t{n}")
        print(f"{total} disk incident(s) in {len(inc)} week(s) "
              f"({', '.join(map(str, files))}).")
    if bad:
        print(f"({bad} unreadable line(s) skipped)", file=sys.stderr)
    return 0


def self_test(quiet: bool = False) -> int:
    fails = []

    def check(name, ok):
        if not (quiet and ok):
            print(f"  {'ok  ' if ok else 'FAIL'} {name}")
        if not ok:
            fails.append(name)

    with tempfile.TemporaryDirectory() as t:
        f = Path(t) / "sub" / "events.jsonl"
        check("a record creates the file and its directory",
              di.record("refused", path=f, who="ci gate", free_gib=3, floor_gib=30) and f.exists())
        di.record("stopped", path=f, who="build", free_gib=9, floor_gib=10)
        di.record("sweep-run", path=f, owner="me", swept=2)
        check("an unknown kind is not recorded", not di.record("bogus", path=f))
        with f.open("a") as fh:
            fh.write("not json\n{\"kind\": \"refused\"}\n\n")
        a = Path(t) / "a.jsonl"
        a.write_text(json.dumps({"ts": "2026-11-30T10:00:00Z", "host": "h1", "kind": "refused"}) + "\n"
                     + json.dumps({"ts": "2026-12-01T10:00:00Z", "host": "h1", "kind": "sweep-run",
                                   "owner": "o"}) + "\n")
        events, bad = read([f, a, Path(t) / "missing.jsonl"])
        check("unreadable lines are skipped and counted, a missing file is no error",
              bad == 2 and len(events) == 5)
        inc = incidents(events)
        n = sum(sum(c.values()) for c in inc.values())
        check("refused and stopped count as incidents, a sweep run does not", n == 3)
        check("weeks are ISO weeks, newest first",
              list(inc)[-1] == "2026-W49" and inc["2026-W49"][("h1", "refused")] == 1)
        check("--weeks keeps only the newest", len(incidents(events, 1)) == 1)
        h = hosts(events)
        check("the host list comes from sweep runs, one row per host",
              set(h) == {"h1", di.socket.gethostname()} and h["h1"]["owner"] == "o")
        # A file that cannot be written never fails the caller.
        blocker = Path(t) / "blocker"
        blocker.write_text("x")
        check("an unwritable state file returns False and does not raise",
              di.record("refused", path=blocker / "x.jsonl") is False)
    if not (quiet and not fails):
        print(f"disk-incidents self-test: {'OK' if not fails else 'FAILED'} "
              f"({len(fails)} failed)")
    return 1 if fails else 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    # The counting rules' own negative control runs on every report, so a
    # report can never come from rules that no longer hold.
    with open(os.devnull, "w") as null, contextlib.redirect_stderr(null):
        broken = self_test(quiet=True)
    if broken:
        print("disk-incidents: the self-test failed; refusing to report", file=sys.stderr)
        return 1
    return report(argv)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
