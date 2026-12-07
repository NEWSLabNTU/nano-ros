"""#5208 W11c -- the ONE reader of the issues mirror.

The mirror is `issues.jsonl` on the `issues-mirror` branch, rewritten every
10 minutes and on issue events by .github/workflows/issues-mirror.yml
(schema: scripts/issues/mirror-export.py). It is read with a git fetch, never
an API call, so no session spends the shared API quota to read issues.

    m = issues_mirror.load()          # fetch (bounded), then read
    if not m.ok: ...                  # m.why says why; the CALLER decides
                                      # (a gate reports NOT VERIFIED)
    m.get(5211) -> dict | None
    m.issues     -> {number: dict}
    m.age_s, m.generated_at, m.stale_fetch (True: the fetch failed and this is
    the last fetched copy)
    m.board      -> {"owner", "number", "title"} | None: None when the mirror
                    carries no board fields (schema 1, or no board read), so
                    a reader can tell "not on the board" from "not read"

Schemas 1 and 2 both read. A schema-1 row is given schema 2's keys with
their empty values (`parent` None, `subIssues` 0/0, `fields` None), so every
caller sees one shape (phase-596 W11l).

It never raises for an absent or unreadable mirror, and it never falls back to
docs/issues/.
"""
from __future__ import annotations

import datetime as dt
import json
import os
import subprocess
from dataclasses import dataclass, field

BRANCH = "issues-mirror"
FILE = "issues.jsonl"
REF = f"refs/remotes/origin/{BRANCH}"
SCHEMAS = (1, 2)
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


@dataclass
class Mirror:
    ok: bool = False
    why: str = ""
    issues: dict = field(default_factory=dict)
    generated_at: str | None = None
    age_s: float | None = None
    stale_fetch: bool = False
    fetch_error: str = ""
    board: dict | None = None

    def get(self, number):
        try:
            return self.issues.get(int(str(number).lstrip("#")))
        except ValueError:
            return None


def _git(root, *args, timeout=None):
    env = dict(os.environ)
    # A hook or a linked worktree exports GIT_DIR & co (issues 0986/0988).
    for k in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY",
              "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_COMMON_DIR"):
        env.pop(k, None)
    return subprocess.run(["git", "-C", str(root), *args], capture_output=True,
                          text=True, timeout=timeout, env=env)


def parse(text: str, now: dt.datetime | None = None) -> Mirror:
    lines = [ln for ln in text.splitlines() if ln.strip()]
    if not lines:
        return Mirror(why=f"{FILE} is empty")
    try:
        head = json.loads(lines[0])
        rows = [json.loads(ln) for ln in lines[1:]]
    except json.JSONDecodeError as e:
        return Mirror(why=f"{FILE} is not JSON lines: {e}")
    if head.get("mirror") not in SCHEMAS:
        return Mirror(why=f"{FILE} has no schema {'/'.join(map(str, SCHEMAS))} header "
                          f"(got {lines[0][:80]!r})")
    if head.get("count") != len(rows):
        return Mirror(why=f"{FILE} header says {head.get('count')} issues, it holds {len(rows)}")
    for r in rows:
        r.setdefault("parent", None)
        r.setdefault("subIssues", {"total": 0, "completed": 0})
        r.setdefault("fields", None)
    m = Mirror(ok=True, issues={r["number"]: r for r in rows}, generated_at=head.get("generatedAt"),
               board=head.get("board"))
    try:
        t = dt.datetime.strptime(m.generated_at, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=dt.timezone.utc)
        m.age_s = ((now or dt.datetime.now(dt.timezone.utc)) - t).total_seconds()
    except (TypeError, ValueError):
        m.age_s = None
    return m


def load(repo_root=None, fetch: bool = True, timeout: int = 20) -> Mirror:
    root = repo_root or ROOT
    err = ""
    if fetch:
        try:
            r = _git(root, "fetch", "--quiet", "--no-tags", "origin",
                     f"+refs/heads/{BRANCH}:{REF}", timeout=timeout)
            if r.returncode != 0:
                err = (r.stderr.strip().splitlines() or ["git fetch failed"])[-1]
        except subprocess.TimeoutExpired:
            err = f"git fetch timed out after {timeout} s"
    # One path at one commit, through the bounded history helper (issue 2442):
    # in a treeless clone the blob arrives with a lazy fetch, within a timeout.
    import sys as _sys
    _sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from git_history import HistoryUnknown, history_git
    try:
        r = history_git(str(root), "show", f"{REF}:{FILE}", check=False, fetch=True)
    except HistoryUnknown as e:
        return Mirror(why=f"reading {REF}:{FILE} did not finish: {e}", fetch_error=err)
    if r.returncode != 0:
        why = (f"no mirror has ever been fetched here ({REF} is absent); "
               f"run `git fetch origin {BRANCH}`")
        if err:
            why += f" -- the fetch just now failed: {err}"
        return Mirror(why=why, fetch_error=err)
    m = parse(r.stdout)
    m.stale_fetch = bool(err)
    m.fetch_error = err
    return m


def self_test() -> int:
    now = dt.datetime(2026, 12, 2, 4, 0, 0, tzinfo=dt.timezone.utc)
    good = ('{"count": 1, "generatedAt": "2026-12-02T03:50:00Z", "mirror": 1, "repo": "o/r"}\n'
            '{"number": 5, "title": "t", "state": "OPEN"}\n')
    bad = []
    m = parse(good, now)
    if not (m.ok and m.get(5)["title"] == "t" and m.get("#5") and m.get(6) is None):
        bad.append("good mirror reads")
    if m.age_s != 600:
        bad.append(f"age is 600 s (got {m.age_s})")
    if parse("", now).ok or parse("x\n", now).ok:
        bad.append("empty or non-JSON is not ok")
    if parse(good.replace('"count": 1', '"count": 2'), now).ok:
        bad.append("a count mismatch is not ok (a truncated file)")
    if parse(good.replace('"mirror": 1', '"mirror": 3'), now).ok:
        bad.append("an unknown schema is not ok")
    m1 = parse(good, now).get(5)
    if (m1["parent"], m1["subIssues"], m1["fields"]) != (None, {"total": 0, "completed": 0}, None) \
            or parse(good, now).board is not None:
        bad.append("a schema-1 row reads with schema 2's empty keys, and no board")
    v2 = ('{"board": {"number": 1, "owner": "o", "title": "b"}, "count": 1, '
          '"generatedAt": "2026-12-02T03:50:00Z", "mirror": 2, "repo": "o/r"}\n'
          '{"number": 5, "title": "t", "state": "OPEN", "parent": 4, '
          '"subIssues": {"total": 0, "completed": 0}, "fields": {"Status": "Todo"}}\n')
    m2 = parse(v2, now)
    if not (m2.ok and m2.board["number"] == 1 and m2.get(5)["parent"] == 4
            and m2.get(5)["fields"]["Status"] == "Todo"):
        bad.append("a schema-2 mirror reads its board, parent and fields")
    if bad:
        print("issues_mirror self-test: FAILED: " + ", ".join(bad))
        return 1
    print("issues_mirror self-test: OK (7 checks)")
    return 0


if __name__ == "__main__":
    import sys
    sys.exit(self_test())
