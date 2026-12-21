#!/usr/bin/env python3
"""#5208 W11e -- create the planned GitHub issues, resumably.

Reads the plan that scripts/issues/migrate-plan.py prints (JSON lines; kind
`issue` with `old_id`, or kind `tracking` with `phase`), and creates one GitHub
issue per record, in plan order, ONE EVERY 3 SECONDS. After each creation it
appends a line to docs/issues/MIGRATED.jsonl and flushes, so a stop at any
point resumes where it left off:

    {"old": "0776", "number": 5301, "title": "..."}       an issue file
    {"phase": 596, "number": 5302, "title": "..."}        a tracking issue
    {"phase": 596, "item": "W11c", "number": 5303, ...}   a work item (W11i)

WORK ITEMS (RFC-0149 D3's 2026-12-05 amendment; phase-596 W11e over the
record shape migrate-plan.py emits for W11i). A `work-item` record names
its `parent` (the tracking issue, or the numbered item a lettered one sits
under), which the plan puts before it; a record with `reuse: N` (an item, or
a phase, whose doc already names its issue) renames and marks issue N
instead of creating one, reopening it only when the record says `reopen`.
A work item with an Owner is assigned to the account, as `/claim` does.
Once every record has its issue, two more stages run, each idempotent:
  - sub-issues: each work item is attached to its parent; one already
    attached is skipped, and one under ANOTHER parent stops the run;
  - the board (only with NROS_BOARD_NUMBER and BOARD_GH_TOKEN, the App's
    token): every tracking issue and work item is added, with its Phase and
    a work item's starting Status and Owner. A field that already has a
    value is left alone. Without the two variables this stage is skipped
    and the same command does it later.
A plan is refused before anything is written when a child precedes its
parent, a status is unknown, or a record carries an unresolved decision.
`--create-labels` creates the one label W11i needs, C-work-item, and no
other.

WHO AUTHORS. Issues are created and edited by the operator's own `gh`
login (repo scope), so that account is the author of every migrated issue;
only the board stage uses the App token (BOARD_GH_TOKEN).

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
    migrate-create.py plan.jsonl --apply --create-labels
    migrate-create.py --self-test

The 2026-12-02 approval (159 issues) was superseded by RFC-0149 D3's
2026-12-05 amendment. `--apply` runs only after the user approves the new
dry-run counts and grants the merge-queue App Projects access, relayed by
the manager to nros 118 naming W11e (phase-596 W11d/W11e).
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
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import repo_identity  # noqa: E402

OUT = ROOT / "docs" / "issues" / "MIGRATED.jsonl"
REPO = repo_identity.home_slug()
PAUSE_S = 3.0
BLOB = re.compile(r"/blob/([0-9a-f]{40})/")
# An item id is any letter and number the plan emits (`W11c`, a checklist's
# `I46`, phase-512's `H2`, phase-466's lanes `L1`), never W alone: a marker
# this cannot read never reconciles, and a resumed run files that item twice.
MARK = re.compile(r"<!-- nros-migrated: (issue (\d{4})|phase (\d+)(?: ([A-Z]\d+[a-z]?))?) -->")
# RFC-0149 D3 (2026-12-05 amendment): the board's starting Status per record.
STATUSES = ("Todo", "In progress", "Held", "Done")
# The labels this script may create (`--create-labels`), and nothing else:
# label creation is a decision, and W11i's work items need exactly this one.
CREATABLE = {"C-work-item": ("1d76db", "A phase work item, a sub-issue of its tracking issue")}


def key(rec: dict) -> str:
    if rec["kind"] == "issue":
        return f"issue {int(rec['old_id']):04d}"
    if rec["kind"] == "tracking":
        return f"phase {int(rec['phase'])}"
    if rec["kind"] == "work-item":
        return f"phase {int(rec['phase'])} {rec['item']}"
    raise ValueError(f"unknown record kind {rec.get('kind')!r}")


def parent_key(rec: dict) -> str | None:
    """The key of a record's parent: a work item's tracking issue or numbered
    item, or the work item an issue file sits under (migrate-plan.py: an item
    whose Issue line names the file). A tracking issue has none."""
    if rec["kind"] == "tracking" or not rec.get("parent"):
        return None
    par = rec["parent"]
    return f"phase {int(par['phase'])}" + (f" {par['item']}" if par.get("item") else "")


def plan_problems(plan: list[dict], done: dict) -> list[str]:
    """What makes a plan unsafe to apply, before anything is written."""
    out, seen, nums = [], set(done), {}
    for r in plan:
        k = key(r)
        if r.get("reuse") is not None:
            n = int(r["reuse"])
            if n in nums:
                out.append(f"{k}: reuses #{n}, which {nums[n]} reuses too")
            nums.setdefault(n, k)
        if r.get("decide"):
            out.append(f"{k}: carries an unresolved hand decision")
        if r["kind"] == "work-item":
            if r.get("status") not in STATUSES:
                out.append(f"{k}: status {r.get('status')!r} is not one of {', '.join(STATUSES)}")
        pk = parent_key(r)
        if (r["kind"] == "work-item" or pk) and pk not in seen:
            out.append(f"{k}: its parent {pk} comes later in the plan, or nowhere")
        if r.get("reopen") and r.get("reuse") is None:
            out.append(f"{k}: `reopen` without an issue to reuse")
        seen.add(k)
    return out


def marker(rec: dict) -> str:
    return f"<!-- nros-migrated: {key(rec)} -->"


def out_line(rec: dict, number: int) -> dict:
    if rec["kind"] == "issue":
        return {"old": f"{int(rec['old_id']):04d}", "number": number, "title": rec["title"]}
    if rec["kind"] == "work-item":
        line = {"phase": int(rec["phase"]), "item": rec["item"], "number": number,
                "title": rec["title"]}
        if rec.get("old_id") is not None:
            # a work item that IS an issue file (migrate-plan.py): its old id
            # resolves to this issue too
            line["old"] = f"{int(rec['old_id']):04d}"
        return line
    return {"phase": int(rec["phase"]), "number": number, "title": rec["title"]}


def line_key(line: dict) -> str:
    # a work item that is an issue file carries both; it is keyed as the item
    if "item" in line:
        return f"phase {int(line['phase'])} {line['item']}"
    if "old" in line:
        return f"issue {line['old']}"
    return f"phase {int(line['phase'])}"




def read_done(path: Path) -> dict[str, dict]:
    done = {}
    if path.is_file():
        for ln in path.read_text(encoding="utf-8").splitlines():
            if ln.strip():
                d = json.loads(ln)
                done[line_key(d)] = d
                # An issue file folded into a work item is done under BOTH
                # names: once its phase doc is mapped, the planner sees the
                # file alone and plans it as a plain issue, which would file
                # it twice (seven did in the 2026-12-10 sweep's dry run) or
                # rename the work item it was folded into (2633 -> #4012).
                if "item" in d and "old" in d:
                    done.setdefault(f"issue {int(d['old']):04d}", d)
    return done


def markers_on_github(repo: str) -> dict[str, tuple[int, str]]:
    """{key: (number, title)} for every existing issue that carries a marker."""
    sys.path.insert(0, str(ROOT / "scripts" / "issues"))
    import importlib.util
    spec = importlib.util.spec_from_file_location("mirror_export", ROOT / "scripts/issues/mirror-export.py")
    me = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(me)
    return markers_of(me.fetch(repo))


def markers_of(nodes) -> dict[str, tuple[int, str]]:
    """{key: (number, title)} from issue nodes. Two issues carrying one key
    are a duplicate that already exists: raise, naming every number, rather
    than record one and hide the other."""
    found: dict[str, list[tuple[int, str]]] = {}
    for n in nodes:
        # The LAST marker is the record's: this script appends it, and a body
        # may quote marker syntax above it (phase-596 W11e's own text does).
        ms = list(MARK.finditer(n.get("body") or ""))
        if ms:
            found.setdefault(ms[-1].group(1), []).append((n["number"], n["title"]))
    dups = {k: v for k, v in found.items() if len(v) > 1}
    if dups:
        raise RuntimeError("issues share a migration marker (a duplicate already exists; close "
                           "all but one, then re-run): " + "; ".join(
                               f"{k}: " + ", ".join(f"#{n}" for n, _ in sorted(v))
                               for k, v in sorted(dups.items())))
    return {k: v[0] for k, v in found.items()}


def repo_labels(repo: str) -> set[str]:
    out = subprocess.run(["gh", "label", "list", "--repo", repo, "--limit", "1000",
                          "--json", "name", "-q", ".[].name"],
                         capture_output=True, text=True, check=True).stdout
    return {x for x in out.splitlines() if x}


def assign_account(rec: dict) -> bool:
    """A work item with an Owner is assigned to the account, as `/claim` does.

    Every session acts through one GitHub account (D3), so an item the plan
    gives an Owner is assigned to it; otherwise the Status automation
    (W11k), which reads the assignee, would move it back to Todo.
    """
    return rec["kind"] == "work-item" and bool(rec.get("owner")) and rec.get("status") != "Done"


def create(repo: str, rec: dict) -> int:
    with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False, encoding="utf-8") as fh:
        fh.write(rec["body"].rstrip("\n") + "\n\n" + marker(rec) + "\n")
        body = fh.name
    try:
        args = ["gh", "issue", "create", "--repo", repo, "--title", rec["title"],
                "--body-file", body]
        for lb in rec.get("labels", []):
            args += ["--label", lb]
        if assign_account(rec):
            args += ["--assignee", "@me"]
        r = subprocess.run(args, capture_output=True, text=True)
    finally:
        os.unlink(body)
    if r.returncode != 0:
        raise RuntimeError(r.stderr.strip() or f"gh exited {r.returncode}")
    m = re.search(r"/issues/(\d+)\s*$", r.stdout.strip())
    if not m:
        raise RuntimeError(f"no issue URL in gh's output: {r.stdout.strip()!r}")
    return int(m.group(1))


def _gh(args: list[str], stdin: str | None = None) -> str:
    r = subprocess.run(["gh", *args], input=stdin, capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(r.stderr.strip() or f"gh exited {r.returncode}")
    return r.stdout


def reuse(repo: str, rec: dict) -> int:
    """Make an existing issue the record's: rename it, label it, mark it.

    An item whose doc already names its issue (`- **Issue:** #N`), and a
    phase whose doc already names its tracking issue, keep that issue (D3).
    Its open or closed state is left alone unless the record says `reopen`.
    An issue FILE already on GitHub (`github: N`), alone or as the work item
    it is, gets the file's body appended above its marker, so #N carries what
    the file said and nothing is filed twice.
    A work item the plan calls Done is closed if it is open (see settle()).
    """
    n = int(rec["reuse"])
    view = json.loads(_gh(["issue", "view", str(n), "--repo", repo, "--json", "body,state"]))
    body = view["body"]
    extra = rec["body"].rstrip("\n") + "\n\n" if rec.get("old_id") is not None else ""
    args = ["issue", "edit", str(n), "--repo", repo, "--title", rec["title"]]
    for lb in rec.get("labels", []):
        args += ["--add-label", lb]
    if assign_account(rec):
        args += ["--add-assignee", "@me"]
    if marker(rec) not in (body or ""):
        args += ["--body-file", "-"]
        _gh(args, stdin=(body or "").rstrip("\n") + "\n\n" + extra + marker(rec) + "\n")
    else:
        _gh(args)
    if rec.get("reopen"):
        _gh(["issue", "reopen", str(n), "--repo", repo])
    elif view.get("state") == "OPEN":
        settle(repo, rec, n)
    return n


def settle(repo: str, rec: dict, n: int) -> None:
    """Close a work item the plan calls Done. The board's Status sweep
    (board-status.py) derives Status from the issue's state, so a Done item
    left OPEN (created open, or reusing an open issue under a follow_doc
    decision) would be moved back to Todo on the first sweep."""
    if rec["kind"] == "work-item" and rec.get("status") == "Done":
        _gh(["issue", "close", str(n), "--repo", repo, "--reason", "completed"])


def settle_if_open(repo: str, rec: dict, n: int) -> None:
    """settle(), for an issue whose state is not known here: a reconciled one,
    created by a run killed between its create and its MIGRATED.jsonl line,
    which may never have been closed. Idempotent: a closed issue is left."""
    if rec["kind"] == "work-item" and rec.get("status") == "Done":
        st = json.loads(_gh(["issue", "view", str(n), "--repo", repo, "--json", "state"]))
        if st.get("state") == "OPEN":
            settle(repo, rec, n)


def materialise(repo: str, rec: dict) -> int:
    if rec.get("reuse") is not None:
        return reuse(repo, rec)
    n = create(repo, rec)
    settle(repo, rec, n)
    return n


ISSUE_NODE = """query($o: String!, $r: String!, $n: Int!) { repository(owner: $o, name: $r) {
  issue(number: $n) { id parent { number } } } }"""


def attach(repo: str, child: int, parent: int) -> str:
    """Make `child` a sub-issue of `parent`; "attached", "already", or raise.

    A child already under ANOTHER parent is refused, never moved: that is a
    decision the plan did not make.
    """
    o, r = repo.split("/", 1)

    def node(n):
        out = json.loads(_gh(["api", "graphql", "-f", f"query={ISSUE_NODE}", "-F", f"o={o}",
                              "-F", f"r={r}", "-F", f"n={n}"]))
        return out["data"]["repository"]["issue"]
    c = node(child)
    have = (c.get("parent") or {}).get("number")
    if have == parent:
        return "already"
    if have is not None:
        raise RuntimeError(f"#{child} is already a sub-issue of #{have}, not #{parent}")
    p = node(parent)
    _gh(["api", "graphql", "-f",
         "query=mutation($p: ID!, $c: ID!) { addSubIssue(input: {issueId: $p, subIssueId: $c}) "
         "{ issue { number } } }", "-F", f"p={p['id']}", "-F", f"c={c['id']}"])
    return "attached"


def link_stage(plan: list[dict], done: dict, repo: str, attach_fn, pause: float) -> int:
    """Attach every record that has a parent (each work item, and an issue file
    an item names) to it, in plan order; 0, or 1 on a stop."""
    n_new = n_old = 0
    for r in plan:
        if parent_key(r) is None:
            continue
        k, pk = key(r), parent_key(r)
        try:
            how = attach_fn(repo, done[k]["number"], done[pk]["number"])
        except RuntimeError as e:
            print(f"migrate-create: STOP attaching {k} (#{done[k]['number']}) to {pk}: {e}\n"
                  f"  Re-run the same command to resume.", file=sys.stderr)
            return 1
        if how == "attached":
            n_new += 1
            time.sleep(pause)
        else:
            n_old += 1
    print(f"migrate-create: sub-issues: {n_new} attached, {n_old} already attached")
    return 0


def board_stage(plan: list[dict], done: dict, repo: str, pause: float = 1.0) -> int:
    """Put every tracking issue and work item on the board, with its Phase,
    and a work item's starting Status and Owner (phase-596 W11j/W11k).

    Idempotent: adding an issue that is on the board returns its item, and a
    field that already has a value is left alone, since by then `/claim` or
    the Status automation may have set it. Needs the board (NROS_BOARD_NUMBER)
    and the App token (BOARD_GH_TOKEN); without them this stage is skipped
    and a later run does it.

    It pauses between items (3-4 GraphQL calls each), since it runs in the
    same hour as ~300 creations and the attach stage, and a GraphQL error
    stops it with the resume hint rather than a bare traceback.
    """
    at = [None]
    try:
        return _board_stage(plan, done, repo, pause, at)
    except (RuntimeError, SystemExit) as e:
        print(f"migrate-create: STOP in the board stage at {at[0] or 'the board read'}: {e}\n"
              "  Re-run the same command to resume; items already on the board are skipped.",
              file=sys.stderr)
        return 1


# An item's field values, as the board stage reads them (a field a value names
# is one /claim or the Status automation may already have set).
VALUES = """ fieldValues(first: 30) { nodes {
              ... on ProjectV2ItemFieldSingleSelectValue { name field { ... on ProjectV2FieldCommon { name } } }
              ... on ProjectV2ItemFieldNumberValue { number field { ... on ProjectV2FieldCommon { name } } }
              ... on ProjectV2ItemFieldTextValue { text field { ... on ProjectV2FieldCommon { name } } }
              } }"""


def _board_stage(plan: list[dict], done: dict, repo: str, pause: float, at: list) -> int:
    import importlib.util
    spec = importlib.util.spec_from_file_location("board_status",
                                                  ROOT / "scripts/ci/board-status.py")
    bs = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bs)
    owner_login = repo.split("/", 1)[0]
    number = int(os.environ["NROS_BOARD_NUMBER"])
    board = bs.gql(bs.BOARD, owner=owner_login, number=number,
                   cursor=None)["organization"]["projectV2"]
    fields = bs.board_fields(board["fields"]["nodes"])
    o, name = repo.split("/", 1)
    n_set = 0
    for r in plan:
        if r["kind"] not in ("tracking", "work-item"):
            continue
        num = done[key(r)]["number"]
        at[0] = f"{key(r)} (#{num})"
        # Ask the issue for its item on THIS board first: addProjectV2ItemById
        # refuses an issue already on the board ("Content already exists in
        # this project"), and the board's Auto-add workflow puts every
        # C-tracking/C-work-item issue there on its own (2026-12-10: 96 items
        # before this stage ran).
        node = bs.gql("""query($o: String!, $r: String!, $n: Int!) { repository(owner: $o,
              name: $r) { issue(number: $n) { id projectItems(first: 20) { nodes {
              id project { id }""" + VALUES + """ } } } } }""", o=o, r=name, n=num)
        issue = node["repository"]["issue"]
        it = next((x for x in issue["projectItems"]["nodes"]
                   if x["project"]["id"] == board["id"]), None)
        if it is None:
            item = bs.gql("""mutation($p: ID!, $c: ID!) { addProjectV2ItemById(input:
                  {projectId: $p, contentId: $c}) { item { id""" + VALUES + """ } } }""",
                          p=board["id"], c=issue["id"])
            it = item["addProjectV2ItemById"]["item"]
        have = {((v or {}).get("field") or {}).get("name"): (v.get("name") or v.get("text") or v.get("number"))
                for v in it["fieldValues"]["nodes"] if v}
        if "Phase" not in have:
            bs.gql("""mutation($p: ID!, $i: ID!, $f: ID!, $v: Float!) {
                  updateProjectV2ItemFieldValue(input: {projectId: $p, itemId: $i, fieldId: $f,
                  value: {number: $v}}) { clientMutationId } }""",
                   p=board["id"], i=it["id"], f=fields["Phase"]["id"], v=float(r["phase"]))
        start = {}
        if r["kind"] == "work-item":
            # Todo is what the board's "Item added" workflow sets, not a
            # choice anybody made: the plan's status replaces it. Any other
            # value (set by /claim or the automation) stays.
            if have.get("Status") in (None, "Todo") and r["status"] != have.get("Status"):
                start["Status"] = r["status"]
            if "Owner" not in have and r.get("owner"):
                start["Owner"] = r["owner"]
        bs.write(board["id"], it["id"], fields, start)
        n_set += 1
        time.sleep(pause)
    print(f"migrate-create: board: {n_set} item(s) on board {number}")
    return 0


def create_labels(repo: str, missing: list[str]) -> list[str]:
    """Create the missing labels this script may create; return the rest."""
    rest = []
    for lb in missing:
        if lb in CREATABLE:
            color, desc = CREATABLE[lb]
            _gh(["label", "create", lb, "--repo", repo, "--color", color, "--description", desc])
            print(f"migrate-create: created label {lb}")
        else:
            rest.append(lb)
    return rest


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
        creator=materialise, labels_fn=repo_labels, markers_fn=markers_on_github, pause=PAUSE_S,
        published_fn=on_origin_main, strays_fn=stray_files, attach_fn=attach,
        board_fn=board_stage, label_maker=create_labels, make_labels=False,
        settle_fn=settle_if_open) -> int:
    keys = [key(r) for r in plan]
    if len(set(keys)) != len(keys):
        print("migrate-create: the plan names one issue twice", file=sys.stderr)
        return 1
    done = read_done(out)
    problems = plan_problems(plan, done)
    if problems:
        print("migrate-create: STOP, the plan is not safe to apply:\n  "
              + "\n  ".join(problems), file=sys.stderr)
        return 1
    reused = [r for r in plan if r.get("reuse") is not None]
    assigned = [r for r in plan if assign_account(r)]
    print(f"migrate-create: {sum(r['kind'] == 'work-item' for r in plan)} work item(s), "
          f"{len(reused)} reusing an existing issue (renamed, not created), "
          f"{len(assigned)} assigned to the account (they have an Owner)")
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
        # The two reads --apply makes before writing, so a dry run after a
        # killed run counts what --apply will do (133's review).
        miss = [lb for lb in need_labels if lb not in labels_fn(repo)]
        if miss:
            print(f"migrate-create: labels missing in {repo}: {', '.join(miss)}")
        try:
            found = [k for k in markers_fn(repo) if k not in done and k in set(keys)]
        except RuntimeError as e:
            print(f"migrate-create: --apply would STOP: {e}", file=sys.stderr)
            return 1
        if found:
            print(f"migrate-create: {len(found)} would be reconciled from their markers, "
                  f"not created: {', '.join(found[:5])}{' …' if len(found) > 5 else ''}")
        for r in todo[:3]:
            print(f"\n--- {key(r)}: {r['title']}  [{', '.join(r.get('labels', []))}]")
            print("\n".join(r["body"].splitlines()[:8]))
        print("\nmigrate-create: DRY RUN, nothing written. --apply creates.")
        return 0
    missing = [lb for lb in need_labels if lb not in labels_fn(repo)]
    if missing and make_labels:
        missing = label_maker(repo, missing)
    if missing:
        hint = (" (--create-labels makes " + ", ".join(sorted(CREATABLE)) + ")"
                if any(m in CREATABLE for m in missing) else "")
        print(f"migrate-create: STOP, labels missing in {repo}: {', '.join(missing)}{hint}",
              file=sys.stderr)
        return 1
    # Reconcile first: an issue created by a killed run carries its marker.
    # The line is the PLAN record's (out_line), so a work item that is an
    # issue file keeps its `old` and migrate-docs still archives that file.
    by_key = {key(r): r for r in plan}
    try:
        markers = markers_fn(repo)
    except RuntimeError as e:
        print(f"migrate-create: STOP, {e}", file=sys.stderr)
        return 1
    for k, (num, title) in markers.items():
        if k not in done and k in by_key:
            # settle first: a run killed after create() never closed it
            try:
                settle_fn(repo, by_key[k], num)
            except RuntimeError as e:
                print(f"migrate-create: STOP settling reconciled {k} (#{num}): {e}\n"
                      "  Re-run the same command to resume.", file=sys.stderr)
                return 1
            line = out_line(by_key[k], num)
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
    done = read_done(out)
    left = len([r for r in plan if key(r) not in done])
    print(f"migrate-create: created {made}; {left} left.")
    if left:
        return 0
    # Every record has its issue: attach the work items, then the board.
    if link_stage(plan, done, repo, attach_fn, pause) != 0:
        return 1
    if os.environ.get("NROS_BOARD_NUMBER") and os.environ.get("BOARD_GH_TOKEN"):
        return board_fn(plan, done, repo)
    print("migrate-create: board stage SKIPPED: NROS_BOARD_NUMBER and BOARD_GH_TOKEN are not "
          "both set (the board does not exist yet, or the App token is missing). Re-run the "
          "same command once they are; everything before it is already done.")
    return 0


# The board stage's switch is the environment, so a self-test run in a shell
# that holds NROS_BOARD_NUMBER and BOARD_GH_TOKEN reached the REAL board stage
# with the fake plan (2026-12-10: it failed on the fake issue numbers, so
# nothing was written, and the real run never started). The self-test owns
# its environment: both are unset for its duration and restored after.
BOARD_ENV = ("NROS_BOARD_NUMBER", "BOARD_GH_TOKEN")


def self_test() -> int:
    saved = {k: os.environ.pop(k) for k in BOARD_ENV if k in os.environ}
    try:
        return _self_test()
    finally:
        os.environ.update(saved)


def _self_test() -> int:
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
    bad += _self_test_work_items()
    if bad:
        print("migrate-create self-test: FAILED: " + "; ".join(bad), file=sys.stderr)
        return 1
    print("migrate-create self-test: OK (33 checks)")
    return 0


def _self_test_work_items() -> list[str]:
    """phase-596 W11e over W11i's records (agreed with the docs session,
    migrate-plan.py 64d1952a18): reuse, parents, the link and board stages."""
    bad = []
    wi = lambda item, parent, **kw: {"kind": "work-item", "phase": 596, "item": item,  # noqa: E731
                                     "parent": parent, "reuse": None, "status": "Todo",
                                     "owner": None, "title": f"phase-596 {item} — t",
                                     "labels": ["C-work-item"], "body": "b", **kw}
    plan = [
        {"kind": "tracking", "phase": 596, "reuse": 5211, "title": "Tracking: t",
         "labels": ["C-tracking"], "body": "y"},
        wi("W11", {"phase": 596}, status="In progress", owner="nros 241"),
        wi("W11c", {"phase": 596, "item": "W11"}, reuse=5204, status="Done"),
        wi("W12", {"phase": 596}, status="Held", labels=["C-work-item", "S-held"]),
        # a work item that IS an issue file already on GitHub (`github: 4015`)
        wi("W13", {"phase": 596}, reuse=4015, old_id=2632, body="the 2632 body"),
        # an issue file an item names, already on GitHub (`github: 4012`)
        {"kind": "issue", "old_id": 2633, "reuse": 4012, "parent": {"phase": 596, "item": "W11"},
         "title": "f", "labels": [], "body": "the file's body"},
    ]
    nostray = lambda: []  # noqa: E731
    none = lambda repo: {}  # noqa: E731
    labels = lambda repo: {"C-tracking", "C-work-item", "S-held"}  # noqa: E731
    saved = {k: os.environ.pop(k, None) for k in ("NROS_BOARD_NUMBER", "BOARD_GH_TOKEN")}
    quiet = open(os.devnull, "w")
    old_out, old_err = sys.stdout, sys.stderr
    sys.stdout = sys.stderr = quiet
    try:
        with tempfile.TemporaryDirectory() as d:
            out = Path(d) / "M.jsonl"
            calls, attached, boards = [], [], []

            def fake(repo, rec):
                calls.append((key(rec), rec.get("reuse")))
                return rec["reuse"] if rec.get("reuse") is not None else 6000 + len(calls)
            fail_once = [True]

            def fake_attach(repo, child, parent):
                if child == 5204 and fail_once[0]:
                    fail_once[0] = False
                    raise RuntimeError("HTTP 502")
                if (child, parent) in attached:
                    return "already"
                attached.append((child, parent))
                return "attached"
            kw = dict(out=out, creator=fake, labels_fn=labels, markers_fn=none, pause=0,
                      strays_fn=nostray, attach_fn=fake_attach,
                      board_fn=lambda pl, dn, repo: boards.append(len(pl)) or 0)
            rc1 = run(plan, True, None, **kw)
            rc2 = run(plan, True, None, **kw)
            os.environ["NROS_BOARD_NUMBER"], os.environ["BOARD_GH_TOKEN"] = "7", "t"
            rc3 = run(plan, True, None, **kw)
            n_calls = len(calls)
            lines = [json.loads(x) for x in out.read_text().splitlines()]
            rc_order = run([plan[1], plan[0]], False, None, out=Path(d) / "o.jsonl", creator=fake,
                           labels_fn=labels, markers_fn=none, pause=0, strays_fn=nostray)
            rc_status = run([plan[0], dict(plan[1], status="Doing")], False, None,
                            out=Path(d) / "s.jsonl", creator=fake, labels_fn=labels,
                            markers_fn=none, pause=0, strays_fn=nostray)
            rc_dup = run([plan[0], dict(plan[1], reuse=5211)], False, None,
                         out=Path(d) / "d.jsonl", creator=fake, labels_fn=labels,
                         markers_fn=none, pause=0, strays_fn=nostray)
            rc_early = run([plan[0], plan[5], plan[1]], False, None, out=Path(d) / "e.jsonl",
                           creator=fake, labels_fn=labels, markers_fn=none, pause=0,
                           strays_fn=nostray)
            # reuse() of an issue file appends the file's body above the marker
            sent, gh_calls, state = [], [], ["OPEN"]
            global _gh
            real_gh = _gh

            def fake_gh(args, stdin=None):
                gh_calls.append(args[:3])
                sent.append(stdin)
                return json.dumps({"body": "old text", "state": state[0]})
            _gh = fake_gh
            try:
                reuse("o/r", plan[5])
                reuse("o/r", plan[4])
                reuse("o/r", plan[0])
                n_before = len(gh_calls)
                reuse("o/r", plan[2])          # W11c, Done, reusing an OPEN issue
                closed_open = ["issue", "close", "5204"] in gh_calls[n_before:]
                state[0] = "CLOSED"
                n_before = len(gh_calls)
                reuse("o/r", plan[2])          # already closed: left alone
                closed_twice = ["issue", "close", "5204"] in gh_calls[n_before:]
                n_before = len(gh_calls)
                settle("o/r", plan[1], 6002)   # a Todo item is never closed
                closed_todo = len(gh_calls) > n_before
                n_before = len(gh_calls)
                settle_if_open("o/r", plan[2], 5204)   # state CLOSED: left alone
                sio_closed = ["issue", "close", "5204"] in gh_calls[n_before:]
                state[0] = "OPEN"
                n_before = len(gh_calls)
                settle_if_open("o/r", plan[2], 5204)   # state OPEN: closed
                sio_open = ["issue", "close", "5204"] in gh_calls[n_before:]
            finally:
                _gh = real_gh
            # a killed run's issues are found by marker, whatever the item letter,
            # and the line written is the plan's (a file's `old` kept)
            recI = Path(d) / "ri.jsonl"
            itemI = wi("I46", {"phase": 596}, old_id=2632)
            rc_recI = run([plan[0], itemI], True, None, out=recI, creator=lambda r, x: 1 / 0,
                          labels_fn=labels, pause=0, strays_fn=nostray,
                          markers_fn=lambda r: markers_of([
                              {"number": 5211, "title": "T", "body": "<!-- nros-migrated: phase 596 -->"},
                              {"number": 7046, "title": "I", "body": "x\n<!-- nros-migrated: phase 596 I46 -->"}]),
                          attach_fn=lambda *a: "already", board_fn=lambda *a: 0)
            recI_done = read_done(recI)
            settled = []
            recD = Path(d) / "rd.jsonl"
            rc_recD = run([plan[0], plan[1], plan[2]], True, None, out=recD,
                          creator=lambda r, x: 1 / 0, labels_fn=labels, pause=0,
                          strays_fn=nostray, attach_fn=lambda *a: "already",
                          board_fn=lambda *a: 0,
                          settle_fn=lambda repo, rec, n: settled.append((key(rec), n)),
                          markers_fn=lambda r: {"phase 596": (5211, "T"),
                                                "phase 596 W11": (6100, "W"),
                                                "phase 596 W11c": (5204, "C")})
            recD_done = read_done(recD)
            # two issues on one marker: STOP before anything is written
            dup_nodes = [{"number": 7001, "title": "a", "body": "<!-- nros-migrated: issue 0012 -->"},
                         {"number": 7002, "title": "b", "body": "<!-- nros-migrated: issue 0012 -->"}]

            def dup_fn(repo):
                return markers_of(dup_nodes)
            rc_dupm = run(plan[:2], True, None, out=Path(d) / "dm.jsonl", creator=fake,
                          labels_fn=labels, pause=0, strays_fn=nostray, markers_fn=dup_fn)
            dupm_written = (Path(d) / "dm.jsonl").exists()
            rc_decide = run([dict(plan[0], decide=True)], False, None, out=Path(d) / "x.jsonl",
                            creator=fake, labels_fn=labels, markers_fn=none, pause=0,
                            strays_fn=nostray)
            made_lab = []
            nolab = lambda repo: {"C-tracking", "S-held"}  # noqa: E731
            rc_nolab = run(plan, True, None, out=Path(d) / "l.jsonl", creator=fake,
                           labels_fn=nolab, markers_fn=none, pause=0, strays_fn=nostray)
            rc_mklab = run(plan, True, None, out=Path(d) / "m.jsonl", creator=fake,
                           labels_fn=nolab, markers_fn=none, pause=0, strays_fn=nostray,
                           attach_fn=lambda *a: "already", board_fn=lambda *a: 0,
                           label_maker=lambda repo, miss: made_lab.extend(miss) or [],
                           make_labels=True)
            rec = Path(d) / "r.jsonl"
            rc_rec = run(plan[:2], True, None, out=rec, creator=lambda r, x: 1 / 0,
                         labels_fn=labels, pause=0, strays_fn=nostray,
                         markers_fn=lambda r: {"phase 596": (5211, "T"), "phase 596 W11": (6100, "W")},
                         attach_fn=lambda *a: "already", board_fn=lambda *a: 0)
            rec_done = read_done(rec)
            order_written = (Path(d) / "o.jsonl").exists()
    finally:
        sys.stdout, sys.stderr = old_out, old_err
        quiet.close()
        for k, v in saved.items():
            os.environ.pop(k, None)
            if v is not None:
                os.environ[k] = v
    checks = [
        ("a reused issue is renamed, never created: the tracking issue and W11c keep theirs",
         ("phase 596", 5211) in calls and ("phase 596 W11c", 5204) in calls
         and [ln["number"] for ln in lines[:1]] == [5211]),
        ("a work item's MIGRATED line names its phase and item",
         {"phase": 596, "item": "W11c", "number": 5204, "title": "phase-596 W11c — t"} in lines),
        ("a failed attach stops; the rerun attaches, each pair once, in plan order",
         rc1 == 1 and rc2 == 0
         and attached == [(6002, 5211), (5204, 6002), (6004, 5211), (4015, 5211),
                          (4012, 6002)]),
        ("nothing is created twice across the three runs", n_calls == 6),
        ("a work item that IS a file reuses its number, and its line maps the old id",
         ("phase 596 W13", 4015) in calls
         and {"phase": 596, "item": "W13", "number": 4015, "title": "phase-596 W13 — t",
              "old": "2632"} in lines),
        ("an issue file on GitHub is reused under its work item, never created",
         ("issue 2633", 4012) in calls
         and {"old": "2633", "number": 4012, "title": "f"} in lines),
        ("a reused issue file's body is appended above its marker, the old text kept",
         [x for x in sent if x][:3] == ["old text\n\nthe file's body\n\n"
                                    "<!-- nros-migrated: issue 2633 -->\n",
                                    "old text\n\nthe 2632 body\n\n"
                                    "<!-- nros-migrated: phase 596 W13 -->\n",
                                    "old text\n\n<!-- nros-migrated: phase 596 -->\n"]),
        ("two records reusing one number are refused", rc_dup == 1),
        ("an issue file before the item it sits under is refused", rc_early == 1),

        ("the board stage runs only with the board and the token",
         rc3 == 0 and boards == [6]),
        ("a child before its parent is refused before anything is written",
         rc_order == 1 and not order_written),
        ("an unknown starting status is refused", rc_status == 1),
        ("a record carrying an unresolved decision is refused", rc_decide == 1),
        ("a missing C-work-item stops without --create-labels, which makes it alone",
         rc_nolab == 1 and rc_mklab == 0 and made_lab == ["C-work-item"]),
        ("a work item found by its marker is recorded, not created again",
         rc_rec == 0 and rec_done.get("phase 596 W11", {}).get("number") == 6100
         and MARK.search("<!-- nros-migrated: phase 596 W11c -->").group(1) == "phase 596 W11c"),
        ("a marker on a non-W item (I46, H2, L1) is read, and reconciles",
         all(MARK.search(f"<!-- nros-migrated: phase 9 {i} -->").group(4) == i
             for i in ("I46", "H2", "L1", "W11c"))
         and rc_recI == 0 and recI_done.get("phase 596 I46", {}).get("number") == 7046),
        ("a reconciled item that is an issue file keeps its old id in MIGRATED.jsonl",
         recI_done.get("phase 596 I46", {}).get("old") == "2632"),
        ("a reconciled item is settled before its line is written (a killed run's Done item)",
         rc_recD == 0 and ("phase 596 W11c", 5204) in settled
         and recD_done.get("phase 596 W11c", {}).get("number") == 5204),
        ("two issues on one marker stop the run, naming both, before anything is written",
         rc_dupm == 1 and not dupm_written),
        ("a Done item reusing an open issue is closed, once; a Todo item never",
         closed_open and not closed_twice and not closed_todo),
        ("a reconciled Done item is closed only if still open",
         sio_open and not sio_closed),
        ("an Owner assigns the account, a Done item does not",
         assign_account(plan[1]) and not assign_account(plan[2]) and not assign_account(plan[3])),
    ]
    # A folded issue file is done as its work item AND as itself, so a later
    # plan that sees the file alone neither files it again nor renames the item.
    with tempfile.TemporaryDirectory() as d2:
        fold = Path(d2) / "m.jsonl"
        fold.write_text('{"item": "W9", "number": 4012, "old": "2633", "phase": 560, "title": "w"}\n')
        fdone = read_done(fold)
        checks.append(("a folded issue file is done under its work item and under its own id",
                       fdone.get("phase 560 W9", {}).get("number") == 4012
                       and fdone.get("issue 2633", {}).get("number") == 4012))
    for n, ok in checks:
        if not ok:
            bad.append(n)
    return bad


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
    unknown = sorted({str(r.get("kind")) for r in plan} - {"issue", "tracking", "work-item"})
    if unknown:
        print(f"migrate-create: the plan holds record kinds this script does not know: "
              f"{', '.join(unknown)}", file=sys.stderr)
        return 1
    return run(plan, apply, limit, make_labels="--create-labels" in argv)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
