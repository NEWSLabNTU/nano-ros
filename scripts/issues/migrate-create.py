#!/usr/bin/env python3
"""#5208 W11e -- create the planned GitHub issues, resumably.

Reads the plan that scripts/issues/migrate-plan.py prints (JSON lines; kind
`issue` with `old_id`, or kind `tracking` with `phase`), and creates one GitHub
issue per record, in plan order, ONE EVERY 3 SECONDS. After each creation it
appends a line to docs/issues/MIGRATED.jsonl and flushes, so a stop at any
point resumes where it left off:

    {"old": "0776", "number": 5301, "title": "..."}       an issue file
    {"phase": 596, "number": 5302, "title": "..."}        a tracking issue

IDEMPOTENT. Every created body ends with a marker,
`<!-- nros-migrated: issue 0776 -->` or `<!-- nros-migrated: phase 596 -->`.
Before creating anything, a run lists every issue in the repository (GraphQL,
the mirror exporter's query) and records each marker it finds, so a run killed
between the creation and the MIGRATED.jsonl line never creates a duplicate.

It STOPS on the first error. A rate limit (403, "secondary rate limit") is
reported as such, and the next run resumes. It also stops when a planned label
does not exist in the repository: label creation is a separate decision, and
`gh issue create --label` with an unknown label fails per issue anyway.

The plan's links pin the commit migrate-plan.py ran at (`blob/<sha>/...`).
`--apply` refuses a plan pinned to a commit that is not on origin/main (a
local or rebased commit), since every one of those links would 404 forever
on the created issues; regenerate the plan from a checkout at origin/main.

It also refuses while a tracked file other than an issue `.md` sits under
docs/issues (`MIGRATED.jsonl` excepted): the migration carries an issue's
text and nothing beside it, so a `.patch` an issue names would be left at a
path that goes stale when the `.md` retires. Move it somewhere stable first
(docs/patches/) and point the issue at it.

Dry run is the DEFAULT: it writes nothing anywhere and prints the count, the
labels it needs, and the first rendered records. `--apply` creates.

    migrate-plan.py > plan.jsonl                # must exit 0: an incomplete
                                                # mapping is not a plan
    migrate-create.py plan.jsonl                # dry run
    migrate-create.py plan.jsonl --apply        # create, resumably
    migrate-create.py plan.jsonl --apply --limit 5
    migrate-create.py --self-test

User approval (2026-12-02, in nros 118's session): 159 issues, after the W11c
mirror, #5229 /claim, nros wtf's `issue #N` sweep and #5234 have merged.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
OUT = ROOT / "docs" / "issues" / "MIGRATED.jsonl"
REPO = "NEWSLabNTU/nano-ros"
PAUSE_S = 3.0
BLOB = re.compile(r"/blob/([0-9a-f]{40})/")
MARK = re.compile(r"<!-- nros-migrated: (issue (\d{4})|phase (\d+)) -->")


def key(rec: dict) -> str:
    if rec["kind"] == "issue":
        return f"issue {int(rec['old_id']):04d}"
    if rec["kind"] == "tracking":
        return f"phase {int(rec['phase'])}"
    raise ValueError(f"unknown record kind {rec.get('kind')!r}")


def marker(rec: dict) -> str:
    return f"<!-- nros-migrated: {key(rec)} -->"


def out_line(rec: dict, number: int) -> dict:
    if rec["kind"] == "issue":
        return {"old": f"{int(rec['old_id']):04d}", "number": number, "title": rec["title"]}
    return {"phase": int(rec["phase"]), "number": number, "title": rec["title"]}


def line_key(line: dict) -> str:
    return f"issue {line['old']}" if "old" in line else f"phase {int(line['phase'])}"


def read_done(path: Path) -> dict[str, dict]:
    done = {}
    if path.is_file():
        for ln in path.read_text(encoding="utf-8").splitlines():
            if ln.strip():
                d = json.loads(ln)
                done[line_key(d)] = d
    return done


def markers_on_github(repo: str) -> dict[str, tuple[int, str]]:
    """{key: (number, title)} for every existing issue that carries a marker."""
    sys.path.insert(0, str(ROOT / "scripts" / "issues"))
    import importlib.util
    spec = importlib.util.spec_from_file_location("mirror_export", ROOT / "scripts/issues/mirror-export.py")
    me = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(me)
    found = {}
    for n in me.fetch(repo):
        m = MARK.search(n.get("body") or "")
        if m:
            found[m.group(1)] = (n["number"], n["title"])
    return found


def repo_labels(repo: str) -> set[str]:
    out = subprocess.run(["gh", "label", "list", "--repo", repo, "--limit", "1000",
                          "--json", "name", "-q", ".[].name"],
                         capture_output=True, text=True, check=True).stdout
    return {x for x in out.splitlines() if x}


def create(repo: str, rec: dict) -> int:
    with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False, encoding="utf-8") as fh:
        fh.write(rec["body"].rstrip("\n") + "\n\n" + marker(rec) + "\n")
        body = fh.name
    try:
        args = ["gh", "issue", "create", "--repo", repo, "--title", rec["title"],
                "--body-file", body]
        for lb in rec.get("labels", []):
            args += ["--label", lb]
        r = subprocess.run(args, capture_output=True, text=True)
    finally:
        os.unlink(body)
    if r.returncode != 0:
        raise RuntimeError(r.stderr.strip() or f"gh exited {r.returncode}")
    m = re.search(r"/issues/(\d+)\s*$", r.stdout.strip())
    if not m:
        raise RuntimeError(f"no issue URL in gh's output: {r.stdout.strip()!r}")
    return int(m.group(1))


def append(path: Path, line: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "a", encoding="utf-8") as fh:
        fh.write(json.dumps(line, ensure_ascii=False, sort_keys=True) + "\n")
        fh.flush()
        os.fsync(fh.fileno())


# Tracked under docs/issues and not an issue: what the migration leaves behind.
ALLOWED_NON_MD = {"MIGRATED.jsonl"}


def _git_env() -> dict:
    """The environment for a git call that must ask `root`, not whatever
    repository an inherited GIT_DIR names (issues 0986/0988)."""
    sys.path.insert(0, str(ROOT / "scripts" / "lib"))
    from git_hook_env import nros_clear_inherited_git_env
    return nros_clear_inherited_git_env(dict(os.environ))


def stray_files(root: Path = ROOT) -> list[str]:
    """Tracked files under docs/issues that are neither an issue `.md` nor
    allowed. `git ls-files`, so a gitignored build product (open.md) or an
    untracked scratch file never counts (issue 1565)."""
    out = subprocess.run(["git", "-C", str(root), "ls-files", "--", "docs/issues"],
                         capture_output=True, text=True, check=True, env=_git_env()).stdout
    return sorted(p for p in out.splitlines()
                  if not p.endswith(".md") and Path(p).name not in ALLOWED_NON_MD)


def pinned_shas(plan: list[dict]) -> set[str]:
    return {m for r in plan for m in BLOB.findall(r.get("body", ""))}


def on_origin_main(sha: str) -> bool:
    """Is `sha` in origin/main's history? Only a measured yes counts: an
    absent object or a shallow clone is not a verdict, so it refuses too."""
    sys.path.insert(0, str(ROOT / "scripts" / "lib"))
    from git_history import ancestry  # noqa: E402
    return ancestry(str(ROOT), sha, "origin/main") is True


def run(plan: list[dict], apply: bool, limit: int | None, repo: str = REPO, out: Path = OUT,
        creator=create, labels_fn=repo_labels, markers_fn=markers_on_github, pause=PAUSE_S,
        published_fn=on_origin_main, strays_fn=stray_files) -> int:
    keys = [key(r) for r in plan]
    if len(set(keys)) != len(keys):
        print("migrate-create: the plan names one issue twice", file=sys.stderr)
        return 1
    done = read_done(out)
    need_labels = sorted({lb for r in plan for lb in r.get("labels", [])})
    todo = [r for r in plan if key(r) not in done]
    print(f"migrate-create: {len(plan)} planned, {len(done)} already in {out.name}, "
          f"{len(todo)} to create; labels needed: {', '.join(need_labels)}")
    unpublished = sorted(sha for sha in pinned_shas(plan) if not published_fn(sha))
    if unpublished:
        print(f"migrate-create: the plan's links pin {', '.join(x[:10] for x in unpublished)}, "
              "which is not on origin/main, so every link would 404. Regenerate the plan from a "
              "checkout at origin/main (git fetch, then migrate-plan.py there).",
              file=sys.stderr)
        if apply:
            print("migrate-create: STOP, nothing created.", file=sys.stderr)
            return 1
    strays = strays_fn()
    if strays:
        print("migrate-create: docs/issues holds files the migration does not carry: "
              f"{', '.join(strays)}. Move each to a stable path (docs/patches/) and update "
              "the issue that names it, or its link goes stale when the .md retires.",
              file=sys.stderr)
        if apply:
            print("migrate-create: STOP, nothing created.", file=sys.stderr)
            return 1
    if not apply:
        for r in todo[:3]:
            print(f"\n--- {key(r)}: {r['title']}  [{', '.join(r.get('labels', []))}]")
            print("\n".join(r["body"].splitlines()[:8]))
        print("\nmigrate-create: DRY RUN, nothing written. --apply creates.")
        return 0
    missing = [lb for lb in need_labels if lb not in labels_fn(repo)]
    if missing:
        print(f"migrate-create: STOP, labels missing in {repo}: {', '.join(missing)}", file=sys.stderr)
        return 1
    # Reconcile first: an issue created by a killed run carries its marker.
    for k, (num, title) in markers_fn(repo).items():
        if k not in done and k in keys:
            line = ({"old": k.split()[1], "number": num, "title": title} if k.startswith("issue")
                    else {"phase": int(k.split()[1]), "number": num, "title": title})
            append(out, line)
            done[k] = line
            print(f"migrate-create: reconciled {k} -> #{num} (created by an earlier run)")
    todo = [r for r in plan if key(r) not in done]
    if limit is not None:
        todo = todo[:limit]
    made = 0
    for r in todo:
        try:
            num = creator(repo, r)
        except RuntimeError as e:
            kind = "RATE LIMITED" if re.search(r"rate limit|403|secondary", str(e), re.I) else "FAILED"
            print(f"migrate-create: {kind} at {key(r)} after {made} created: {e}\n"
                  f"  Re-run the same command to resume.", file=sys.stderr)
            return 1
        append(out, out_line(r, num))
        made += 1
        print(f"migrate-create: {key(r)} -> #{num}  {r['title'][:80]}")
        time.sleep(pause)
    left = len([r for r in plan if key(r) not in read_done(out)])
    print(f"migrate-create: created {made}; {left} left.")
    return 0


def self_test() -> int:
    plan = [
        {"kind": "issue", "old_id": 776, "title": "a", "labels": ["A-ci"], "body": "x"},
        {"kind": "tracking", "phase": 596, "title": "t", "labels": ["C-tracking"], "body": "y"},
        {"kind": "issue", "old_id": 12, "title": "b", "labels": [], "body": "z"},
    ]
    bad = []
    nostray = lambda: []  # noqa: E731
    with tempfile.TemporaryDirectory() as d:
        out = Path(d) / "MIGRATED.jsonl"
        made = []

        def fake_create(repo, rec):
            if rec["title"] == "b" and not made_ok[0]:
                raise RuntimeError("HTTP 403: You have exceeded a secondary rate limit")
            made.append(marker(rec))
            return 100 + len(made)
        made_ok = [False]
        labels = lambda repo: {"A-ci", "C-tracking"}  # noqa: E731
        none = lambda repo: {}  # noqa: E731
        quiet = open(os.devnull, "w")
        old_out, old_err = sys.stdout, sys.stderr
        sys.stdout = sys.stderr = quiet
        try:
            rc_dry = run(plan, False, None, out=out, creator=fake_create, labels_fn=labels, markers_fn=none, pause=0, strays_fn=nostray)
            if out.exists() or made:
                bad.append("a dry run writes nothing")
            rc1 = run(plan, True, None, out=out, creator=fake_create, labels_fn=labels, markers_fn=none, pause=0, strays_fn=nostray)
            made_ok[0] = True
            rc2 = run(plan, True, None, out=out, creator=fake_create, labels_fn=labels, markers_fn=none, pause=0, strays_fn=nostray)
            rc3 = run(plan, True, None, out=out, creator=fake_create, labels_fn=labels, markers_fn=none, pause=0, strays_fn=nostray)
            rc_lab = run(plan, True, None, out=Path(d) / "x.jsonl", creator=fake_create,
                         labels_fn=lambda r: set(), markers_fn=none, pause=0, strays_fn=nostray)
            # A creation whose MIGRATED line was lost is reconciled from its marker.
            out2 = Path(d) / "y.jsonl"
            rc_rec = run(plan[:1], True, None, out=out2, creator=lambda r, x: 1 / 0,
                         labels_fn=labels, markers_fn=lambda r: {"issue 0776": (555, "a")}, pause=0, strays_fn=nostray)
        finally:
            sys.stdout, sys.stderr = old_out, old_err
            quiet.close()
        lines = [json.loads(x) for x in out.read_text().splitlines()]
        if rc_dry != 0:
            bad.append("dry run rc 0")
        if rc1 != 1 or [line_key(x) for x in lines] != ["issue 0776", "phase 596", "issue 0012"]:
            bad.append("a rate limit stops, and the resume finishes in plan order")
        if rc2 != 0 or rc3 != 0 or len(made) != 3:
            bad.append("a resumed run creates nothing twice")
        if lines[0] != {"old": "0776", "number": 101, "title": "a"} or lines[1] != {"phase": 596, "number": 102, "title": "t"}:
            bad.append("MIGRATED.jsonl line shape")
        if rc_lab != 1:
            bad.append("a missing label stops before any creation")
        if rc_rec != 0 or read_done(out2).get("issue 0776", {}).get("number") != 555:
            bad.append("an issue found by its marker is recorded, not created again")
        pinned = [dict(plan[0], body="see https://x/blob/" + "a" * 40 + "/docs/f.md")]
        made_before = len(made)
        quiet2 = open(os.devnull, "w")
        sys.stdout = sys.stderr = quiet2
        try:
            rc_pin = run(pinned, True, None, out=Path(d) / "p.jsonl", creator=fake_create,
                         labels_fn=labels, markers_fn=none, pause=0,
                         published_fn=lambda sha: False, strays_fn=nostray)
            rc_pub = run(pinned, False, None, out=Path(d) / "q.jsonl", creator=fake_create,
                         labels_fn=labels, markers_fn=none, pause=0,
                         published_fn=lambda sha: True, strays_fn=nostray)
        finally:
            sys.stdout, sys.stderr = old_out, old_err
            quiet2.close()
        if rc_pin != 1 or len(made) != made_before or (Path(d) / "p.jsonl").exists():
            bad.append("a plan pinned to an unpublished commit stops before any creation")
        if rc_pub != 0:
            bad.append("a plan pinned to a published commit passes")
        # A stray file under docs/issues stops --apply and is named on a dry run.
        made_before = len(made)
        err = []
        sys.stdout = open(os.devnull, "w")
        sys.stderr = _Capture(err)
        try:
            stray = lambda: ["docs/issues/1822-x.patch"]  # noqa: E731
            rc_stray = run(plan[:1], True, None, out=Path(d) / "s.jsonl", creator=fake_create,
                           labels_fn=labels, markers_fn=none, pause=0, strays_fn=stray)
            rc_stray_dry = run(plan[:1], False, None, out=Path(d) / "t.jsonl", creator=fake_create,
                               labels_fn=labels, markers_fn=none, pause=0, strays_fn=stray)
        finally:
            sys.stdout.close()
            sys.stdout, sys.stderr = old_out, old_err
        if rc_stray != 1 or len(made) != made_before or (Path(d) / "s.jsonl").exists():
            bad.append("a non-.md file under docs/issues stops --apply before any creation")
        if rc_stray_dry != 0 or not any("1822-x.patch" in x for x in err):
            bad.append("a dry run names the non-.md file and still exits 0")
    # stray_files itself, on a scratch repository: a tracked .patch counts, an
    # issue .md, MIGRATED.jsonl and an untracked file do not.
    with tempfile.TemporaryDirectory() as d:
        r = Path(d)
        (r / "docs" / "issues" / "archived").mkdir(parents=True)
        for f in ("docs/issues/sample-issue.md", "docs/issues/MIGRATED.jsonl",
                  "docs/issues/archived/sample.patch"):
            (r / f).write_text("x\n")
        (r / "docs" / "issues" / "scratch.txt").write_text("x\n")
        env = _git_env()
        subprocess.run(["git", "init", "-q", str(r)], check=True, env=env)
        subprocess.run(["git", "-C", str(r), "add", "docs/issues/sample-issue.md", "docs/issues/MIGRATED.jsonl",
                        "docs/issues/archived/sample.patch"], check=True, env=env)
        if stray_files(r) != ["docs/issues/archived/sample.patch"]:
            bad.append("stray_files counts only tracked non-issue files")
    if bad:
        print("migrate-create self-test: FAILED: " + "; ".join(bad), file=sys.stderr)
        return 1
    print("migrate-create self-test: OK (11 checks)")
    return 0


class _Capture:
    def __init__(self, sink: list[str]):
        self.sink = sink

    def write(self, text: str) -> int:
        self.sink.append(text)
        return len(text)

    def flush(self) -> None:
        pass


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    if self_test() != 0:
        return 1
    if not argv:
        print(__doc__, file=sys.stderr)
        return 2
    apply = "--apply" in argv
    limit = None
    if "--limit" in argv:
        limit = int(argv[argv.index("--limit") + 1])
    # migrate-plan.py prints its self-test line first; records are the `{` lines.
    plan = [json.loads(x) for x in Path(argv[0]).read_text(encoding="utf-8").splitlines()
            if x.startswith("{")]
    plan = [r for r in plan if r.get("kind") in ("issue", "tracking")]
    return run(plan, apply, limit)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
