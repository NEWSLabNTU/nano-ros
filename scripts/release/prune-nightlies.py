#!/usr/bin/env python3
"""prune-nightlies — delete nightlies older than the window (RFC-0148 D1, phase-595 W3).

A dated nightly is the GitHub prerelease tagged `nros-nightly-YYYY-MM-DD`
(`publish-nightly.sh`). One older than KEEP_DAYS is deleted, release AND tag.
Never pruned:

  * the rolling `nros-nightly`, which carries no date and always holds the
    newest build;
  * the newest dated nightly, however old: if nights stop publishing, the last
    one stays installable (release-nightly's `watch` job is what reports the
    gap);
  * any tag that does not parse as `nros-nightly-<ISO date>` -- a name this
    did not write is not this job's to delete.

A project pinned to a pruned nightly is told so by `install.sh`, with the
newest nightly and the newest stable release, when the launcher fetches it.

  prune-nightlies.py --repo O/R [--keep-days N] [--today YYYY-MM-DD] [--dry-run]
  prune-nightlies.py --self-test
"""
import argparse
import datetime as dt
import json
import subprocess
import sys

PREFIX = "nros-nightly-"
KEEP_DAYS = 30


def nightly_date(tag):
    """The date of a dated nightly's tag, or None for any other tag."""
    if not tag.startswith(PREFIX):
        return None
    try:
        return dt.date.fromisoformat(tag[len(PREFIX):])
    except ValueError:
        return None


def to_prune(tags, today, keep_days=KEEP_DAYS):
    """The dated nightlies past the window, oldest first; never the newest one."""
    dated = sorted((d, t) for t in tags if (d := nightly_date(t)) is not None)
    if not dated:
        return []
    newest = dated[-1][1]
    cutoff = today - dt.timedelta(days=keep_days)
    return [t for d, t in dated if d < cutoff and t != newest]


def gh(args):
    r = subprocess.run(["gh", *args], capture_output=True, text=True, timeout=180)
    if r.returncode != 0:
        raise SystemExit(f"::error::gh {' '.join(args[:3])} failed: {r.stderr.strip()[:300]}")
    return r.stdout


def release_tags(repo):
    out = gh(["api", "--paginate", f"repos/{repo}/releases?per_page=100", "--jq", ".[].tag_name"])
    return [line for line in out.splitlines() if line]


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    # The negative control runs on the normal path too: this job deletes
    # published releases, so a rule that drifted must stop it before it lists
    # anything.
    if self_test() != 0:
        return 1
    p = argparse.ArgumentParser()
    p.add_argument("--repo", required=True)
    p.add_argument("--keep-days", type=int, default=KEEP_DAYS)
    p.add_argument("--today", default="")
    p.add_argument("--dry-run", action="store_true")
    a = p.parse_args(argv)
    if a.keep_days < 1:
        raise SystemExit(f"--keep-days {a.keep_days}: must be at least 1")
    today = dt.date.fromisoformat(a.today) if a.today else dt.datetime.now(dt.timezone.utc).date()
    tags = release_tags(a.repo)
    doomed = to_prune(tags, today, a.keep_days)
    kept = sorted(t for t in tags if nightly_date(t) is not None and t not in doomed)
    print(f"prune-nightlies: {len(doomed)} past {a.keep_days} days (before "
          f"{today - dt.timedelta(days=a.keep_days)}); keeping {len(kept)} dated nightlies"
          + (f", newest {kept[-1]}" if kept else ""))
    for t in doomed:
        if a.dry_run:
            print(f"  would delete {t} (release and tag)")
        else:
            gh(["release", "delete", t, "--repo", a.repo, "--cleanup-tag", "--yes"])
            print(f"  deleted {t} (release and tag)")
    return 0


def self_test():
    today = dt.date(2026, 12, 31)
    tags = ["nros-nightly", "nros-0.6.0-nros11", "nros-nightly-2026-11-30",
            "nros-nightly-2026-12-01", "nros-nightly-2026-11-01", "nros-nightly-bad"]
    cases = [
        ("a dated nightly parses", nightly_date("nros-nightly-2026-12-03") == dt.date(2026, 12, 3)),
        ("the rolling tag is not dated", nightly_date("nros-nightly") is None),
        ("a stable tag is not a nightly", nightly_date("nros-0.6.0-nros11") is None),
        ("a malformed date is not a nightly", nightly_date("nros-nightly-bad") is None),
        ("exactly the nightlies before the window, oldest first",
         to_prune(tags, today) == ["nros-nightly-2026-11-01", "nros-nightly-2026-11-30"]),
        ("the window's first day is kept",
         "nros-nightly-2026-12-01" not in to_prune(tags, today)),
        ("the newest nightly is never pruned, however old",
         to_prune(["nros-nightly-2026-01-01", "nros-nightly-2026-02-01"], today)
         == ["nros-nightly-2026-01-01"]),
        ("a lone old nightly stays", to_prune(["nros-nightly-2025-01-01"], today) == []),
        ("no nightlies, nothing to prune", to_prune(["nros-0.6.0-nros11", "nros-nightly"], today) == []),
        ("the rolling and stable tags are never listed",
         not {"nros-nightly", "nros-0.6.0-nros11"} & set(to_prune(tags, today, keep_days=1))),
    ]
    failed = [n for n, good in cases if not good]
    if failed:
        print("prune-nightlies: SELFTEST FAILED -- " + "; ".join(failed), file=sys.stderr)
        return 1
    print(f"prune-nightlies: selftest OK ({len(cases)} cases)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
