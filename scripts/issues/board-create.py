#!/usr/bin/env python3
"""phase-596 W11j -- create the "nano-ros work" Projects (v2) board, idempotently.

RFC-0149 D3's 2026-12-05 amendment and its Appendix A define one
organisation board holding every tracking issue and work item:

  fields  Status   single select  Todo, In progress, In review, Held, Done
          Phase    number
          Release  single select  nros13, nros14, ...
          Owner    text
  views   In review                status:"In review"         grouped by Parent issue
          Remaining in phase 596   phase:596 -status:Done     grouped by Parent issue
          Release blockers         label:R-blocker            grouped by Release
          Held                     status:Held                grouped by Parent issue
          By owner                 is:open                    sorted by Owner

What the API can and cannot do (checked against the GraphQL schema,
2026-12-05):
  - it creates the board, links it to the repository, creates the fields and
    the views, and sets each view's filter;
  - it cannot set a view's group-by or sort (CreateProjectV2ViewInput and
    UpdateProjectV2ViewInput carry no such input), and it cannot enable a
    built-in project workflow (there is deleteProjectV2Workflow and nothing
    that creates or enables one).
Those are clicks in the board's UI. This script prints them as a CHECKLIST
for the user, and `--verify` reads them back, so "done" is measured rather
than remembered.

Every run is a dry run unless `--apply` is given, and `--apply` is
IDEMPOTENT: it reads the board first and does only what is missing. It
never deletes a field, a view or an option, and never rewrites an option
list on a board that already has items (that would clear their values);
it reports the difference instead.

The token: BOARD_GH_TOKEN, a token minted from the merge-queue App with
organization Projects: read and write (or, the fallback D3 names, a personal
token with `project` scope). The repository's `gh` login has no `project`
scope, so without the variable `--apply` refuses.

    board-create.py                       # dry run: the plan and the checklist
    board-create.py --apply --create      # first run: create the board, then the rest
    board-create.py --apply               # create what is missing on an existing board
    board-create.py --verify              # read the board back, probe a no-op write; exit 1 if anything is off
    board-create.py --self-test
    (--owner and --repo default to this repository's, --title to "nano-ros work";
     --owner is the BOARD's owner, a user or an organization, and --repo-owner,
     default --owner, the repository's: when they differ the board is created
     unlinked, #6210)

Creating the board itself takes `--create` too, so a lagging title search
can never make a second one. The moment it is created it prints the board's NUMBER: set it as the
repository variable NROS_BOARD_NUMBER, which the issues mirror and the
Status automation read (W11l, W11k).
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "lib"))
import repo_identity  # noqa: E402
from board_gql import PERMISSION_HINT, board_gql  # noqa: E402

OWNER, REPO = repo_identity.home_slug().split("/")
TITLE = "nano-ros work"

STATUS = ("Todo", "In progress", "In review", "Held", "Done")
RELEASES = ("nros13", "nros14")
COLORS = {"Todo": "GRAY", "In progress": "YELLOW", "In review": "BLUE", "Held": "ORANGE",
          "Done": "GREEN"}

# name -> (data type, options or None)
FIELDS = {
    "Status": ("SINGLE_SELECT", STATUS),
    "Phase": ("NUMBER", None),
    "Release": ("SINGLE_SELECT", RELEASES),
    "Owner": ("TEXT", None),
}

# name -> (filter, group by, sort by): the API sets the filter only.
VIEWS = {
    "In review": ('status:"In review"', "Parent issue", None),
    "Remaining in phase 596": ("phase:596 -status:Done", "Parent issue", None),
    "Release blockers": ("label:R-blocker", "Release", None),
    "Held": ("status:Held", "Parent issue", None),
    "By owner": ("is:open", None, "Owner"),
    # phase-596 W12: the triage queue, newest first is the UI's default sort.
    "Untriaged": ("label:needs-triage is:open", None, None),
}

# GitHub's built-in project workflows D3 relies on: name -> what to set in it.
WORKFLOWS = {
    "Auto-add to project": f"repository {REPO}, filter `is:issue label:C-tracking,C-work-item,needs-triage`",
    "Item added to project": "set Status to Todo",
    "Item closed": "set Status to Done",
}


# --------------------------------------------------------------- the plan

def plan(state: dict | None) -> tuple[list[tuple], list[str], list[str]]:
    """(actions, checklist, problems) for the board as `state` describes it.

    `state` is None for no board, else {"fields": {name: {"type", "options":
    [names]}}, "items": N, "views": {name: {"filter", "group", "sort"}},
    "workflows": {name: enabled}}. Actions are tuples the apply step runs in
    order; the checklist is what only the UI can do; problems are differences
    `--apply` will not fix by itself.
    """
    acts: list[tuple] = []
    problems: list[str] = []
    if state is None:
        acts += [("create-board",), ("link-repo",)]
        state = {"fields": {"Status": {"type": "SINGLE_SELECT",
                                       "options": ["Todo", "In Progress", "Done"]}},
                 "items": 0, "views": {}, "workflows": {}}
    fields = state["fields"]
    for name, (typ, opts) in FIELDS.items():
        have = fields.get(name)
        if have is None:
            acts.append(("create-field", name, typ, opts))
            continue
        if have["type"] != typ:
            problems.append(f"field {name!r} is {have['type']}, D3 wants {typ}; "
                            f"fix it by hand (a type cannot be changed in place)")
            continue
        if opts and list(have.get("options") or []) != list(opts):
            missing = [o for o in opts if o not in (have.get("options") or [])]
            if state.get("items", 0) and not missing:
                continue  # extra or reordered options on a live board: leave them
            if state.get("items", 0):
                problems.append(f"field {name!r} lacks options {missing} on a board with "
                                f"{state['items']} items; add them in the UI (rewriting the "
                                f"option list would clear every item's value)")
            else:
                acts.append(("set-options", name, opts))
    for name, (flt, _, _) in VIEWS.items():
        have = state["views"].get(name)
        if have is None:
            acts.append(("create-view", name))
            acts.append(("set-filter", name, flt))
        elif (have.get("filter") or "") != flt:
            acts.append(("set-filter", name, flt))
    checklist = []
    for name, (_, group, sort) in VIEWS.items():
        have = state["views"].get(name) or {}
        if group and group not in (have.get("group") or []):
            checklist.append(f"view {name!r}: View options > Group by > {group}")
        if sort and sort not in (have.get("sort") or []):
            checklist.append(f"view {name!r}: View options > Sort by > {sort}")
    for name, what in WORKFLOWS.items():
        if not state["workflows"].get(name):
            checklist.append(f"workflow {name!r}: enable it, and {what}")
    return acts, checklist, problems


# --------------------------------------------------------------- GitHub

def gql(query: str, **variables) -> dict:
    return board_gql("board-create", query, os.environ.get("BOARD_GH_TOKEN", ""), **variables)


PROJECT = """
        id number title
        items { totalCount }
        fields(first: 50) {
          nodes {
            ... on ProjectV2FieldCommon { id name dataType }
            ... on ProjectV2SingleSelectField { options { id name } }
          }
        }
        views(first: 50) {
          nodes {
            id name filter
            groupByFields(first: 5) { nodes { ... on ProjectV2FieldCommon { name } } }
            sortByFields(first: 5) { nodes { field { ... on ProjectV2FieldCommon { name } } } }
          }
        }
        workflows(first: 50) { nodes { name enabled } }
"""
# Found by title: a SEARCH, whose index can lag a board just created.
READ = ("""
query($owner: String!, $repoOwner: String!, $repo: String!, $title: String!) {
  repositoryOwner(login: $owner) { id ... on ProjectV2Owner {
    projectsV2(first: 20, query: $title) { nodes {"""
        + PROJECT + """} } } }
  repository(owner: $repoOwner, name: $repo) { id }
}
""")
# Found by number: exact, so a board once created is never searched for again.
READ_NUMBER = ("""
query($owner: String!, $repoOwner: String!, $repo: String!, $number: Int!) {
  repositoryOwner(login: $owner) { id ... on ProjectV2Owner { projectV2(number: $number) {"""
               + PROJECT + """} } }
  repository(owner: $repoOwner, name: $repo) { id }
}
""")
SEARCH_TRIES, SEARCH_WAIT_S = 3, 5.0


WRITE_PROBE = """
mutation($project: ID!, $title: String!) {
  updateProjectV2(input: {projectId: $project, title: $title}) { projectV2 { id } }
}
"""


def read(owner: str, repo: str, title: str, number: int | None = None,
         sleep=time.sleep, repo_owner: str | None = None) -> tuple[dict, dict | None, dict]:
    """(ids, state, raw project) where state is plan()'s input, None for no board.

    With a number (NROS_BOARD_NUMBER, or the one createProjectV2 returned) the
    board is read exactly. Without one it is searched by title, and an empty
    answer is asked again SEARCH_TRIES times before it counts: the search index
    lags a board just created, and "no board" is what plans a second one."""
    repo_owner = repo_owner or owner
    if number is not None:
        d = gql(READ_NUMBER, owner=owner, repoOwner=repo_owner, repo=repo, number=number)
        ids = _ids(d, owner, repo_owner)
        p = d["repositoryOwner"].get("projectV2")
        if not p:
            raise SystemExit(f"board-create: board {number} is not visible to this token; "
                             f"{PERMISSION_HINT}")
        if p["title"] != title:
            raise SystemExit(f"board-create: board {number} is titled {p['title']!r}, "
                             f"not {title!r}; check NROS_BOARD_NUMBER")
        return (ids, *_state(ids, p))
    for attempt in range(SEARCH_TRIES):
        d = gql(READ, owner=owner, repoOwner=repo_owner, repo=repo, title=title)
        ids = _ids(d, owner, repo_owner)
        projects = [p for p in d["repositoryOwner"]["projectsV2"]["nodes"] if p["title"] == title]
        if projects or attempt == SEARCH_TRIES - 1:
            break
        sleep(SEARCH_WAIT_S)
    if len(projects) > 1:
        raise SystemExit(f"board-create: {len(projects)} boards are titled {title!r} "
                         f"(numbers {[p['number'] for p in projects]}); keep one by hand")
    if not projects:
        return ids, None, {}
    return (ids, *_state(ids, projects[0]))


def _ids(d: dict, owner: str, repo_owner: str) -> dict:
    """The node ids `apply` needs. `cross` is a board owned by another account
    than the repository (#6210): GitHub links a board only to its own owner's
    repositories, so such a board is created unlinked, and its items come from
    board-status's `board_add` labels instead of Auto-add."""
    if d.get("repositoryOwner") is None:
        raise SystemExit(f"board-create: no account `{owner}`")
    return {"owner": d["repositoryOwner"]["id"], "repo": d["repository"]["id"],
            "cross": owner.casefold() != repo_owner.casefold(), "repo_owner": repo_owner}


def _state(ids: dict, p: dict) -> tuple[dict, dict]:
    ids["project"], ids["number"] = p["id"], p["number"]
    fields = {f["name"]: {"id": f["id"], "type": f["dataType"],
                          "options": [o["name"] for o in f.get("options") or []],
                          "option_ids": {o["name"]: o["id"] for o in f.get("options") or []}}
              for f in p["fields"]["nodes"] if f.get("name")}
    views = {v["name"]: {"id": v["id"], "filter": v.get("filter"),
                         "group": [g.get("name") for g in v["groupByFields"]["nodes"]],
                         "sort": [(s.get("field") or {}).get("name")
                                  for s in v["sortByFields"]["nodes"]]}
             for v in p["views"]["nodes"]}
    workflows = {w["name"]: w["enabled"] for w in p["workflows"]["nodes"]}
    state = {"fields": fields, "items": p["items"]["totalCount"], "views": views,
             "workflows": workflows}
    return state, p


def create_refusal(acts, flags) -> str | None:
    """Creating a board takes `--create` as well as `--apply`. Without a
    stored number, "no board" rests on a title SEARCH, whose index can lag a
    board a killed run just made; one more word from the operator is the
    price of never making a second board (133's re-check, 2026-12-07)."""
    if "--apply" in flags and any(a[0] == "create-board" for a in acts) \
            and "--create" not in flags:
        return ("board-create: no board titled as asked is visible to a search, so --apply "
                "would CREATE one. If a run already created it, set NROS_BOARD_NUMBER to its "
                "number (the run printed it); otherwise re-run with --apply --create.")
    return None


def options_input(names, have_ids=None):
    have_ids = have_ids or {}
    out = []
    for n in names:
        o = {"name": n, "color": COLORS.get(n, "GRAY"), "description": ""}
        if n in have_ids:
            o["id"] = have_ids[n]
        out.append(o)
    return out


def apply(acts, ids, state, owner, repo, title, pause: float = 1.0):
    created = False
    for a in acts:
        kind = a[0]
        if kind == "link-repo" and ids.get("cross"):
            print("board-create: link-repo: skipped, the board's owner is not the "
                  "repository's (add items with board-status's `board_add` labels)")
            continue
        if kind == "link-repo" and created:
            # createProjectV2(repositoryId:) linked it; asking again could stop
            # the first --apply halfway on an "already linked" answer
            print("board-create: link-repo: done by create-board")
            continue
        print(f"board-create: {' '.join(str(x) for x in a if not isinstance(x, tuple))}")
        if kind == "create-board" and ids.get("cross"):
            d = gql("""mutation($o: ID!, $t: String!) {
                createProjectV2(input: {ownerId: $o, title: $t}) {
                  projectV2 { id number } } }""", o=ids["owner"], t=title)
        elif kind == "create-board":
            d = gql("""mutation($o: ID!, $t: String!, $r: ID!) {
                createProjectV2(input: {ownerId: $o, title: $t, repositoryId: $r}) {
                  projectV2 { id number } } }""", o=ids["owner"], t=title, r=ids["repo"])
        if kind == "create-board":
            ids["project"] = d["createProjectV2"]["projectV2"]["id"]
            ids["number"] = d["createProjectV2"]["projectV2"]["number"]
            created = True
            # Said at once, before anything else can fail: a run killed after
            # this line resumes by number instead of searching for the board.
            print(f"board-create: created board {ids['number']}. Set the repository variable "
                  f"NROS_BOARD_NUMBER={ids['number']}; every later run reads the board by it.",
                  flush=True)
            # by the number it was given, never by a search that may not see it yet
            _, state, _ = read(owner, repo, title, number=ids["number"],
                               repo_owner=ids.get("repo_owner"))
        elif kind == "link-repo":
            gql("""mutation($p: ID!, $r: ID!) { linkProjectV2ToRepository(
                input: {projectId: $p, repositoryId: $r}) { repository { id } } }""",
                p=ids["project"], r=ids["repo"])
        elif kind == "create-field":
            _, name, typ, opts = a
            v = {"p": ids["project"], "n": name, "t": typ}
            if opts:
                gql("""mutation($p: ID!, $n: String!, $t: ProjectV2CustomFieldType!,
                      $o: [ProjectV2SingleSelectFieldOptionInput!]) {
                      createProjectV2Field(input: {projectId: $p, name: $n, dataType: $t,
                        singleSelectOptions: $o}) { clientMutationId } }""",
                    **v, o=options_input(opts))
            else:
                gql("""mutation($p: ID!, $n: String!, $t: ProjectV2CustomFieldType!) {
                      createProjectV2Field(input: {projectId: $p, name: $n, dataType: $t}) {
                        clientMutationId } }""", **v)
        elif kind == "set-options":
            _, name, opts = a
            f = state["fields"][name]
            gql("""mutation($f: ID!, $o: [ProjectV2SingleSelectFieldOptionInput!]) {
                  updateProjectV2Field(input: {fieldId: $f, singleSelectOptions: $o}) {
                    clientMutationId } }""", f=f["id"], o=options_input(opts, f["option_ids"]))
        elif kind == "create-view":
            d = gql("""mutation($p: ID!, $n: String!) { createProjectV2View(input:
                  {projectId: $p, name: $n, layout: TABLE_LAYOUT}) { projectV2View { id } } }""",
                    p=ids["project"], n=a[1])
            state["views"][a[1]] = {"id": d["createProjectV2View"]["projectV2View"]["id"],
                                    "filter": "", "group": [], "sort": []}
        elif kind == "set-filter":
            gql("""mutation($v: ID!, $f: String!) { updateProjectV2View(input:
                  {viewId: $v, filter: $f}) { projectV2View { id } } }""",
                v=state["views"][a[1]]["id"], f=a[2])
        time.sleep(pause)


def report(acts, checklist, problems, number=None) -> None:
    if acts:
        print(f"{len(acts)} action(s) the API does:")
        for a in acts:
            print("  - " + " ".join(str(x) for x in a if not isinstance(x, tuple)))
    else:
        print("The API has nothing left to do.")
    if checklist:
        print(f"\nCHECKLIST for the user, in the board's UI ({len(checklist)}):")
        for c in checklist:
            print(f"  [ ] {c}")
    if problems:
        print(f"\n{len(problems)} problem(s) to decide by hand:")
        for p in problems:
            print(f"  ! {p}")
    if number is not None:
        print(f"\nBoard number {number}: set the repository variable NROS_BOARD_NUMBER={number}"
              f" (the issues mirror and the Status automation read it).")


# --------------------------------------------------------------- self-test

def _self_test_reads() -> list[tuple[str, bool]]:
    """133's review: a lagging search must never plan a second board."""
    global gql
    real = gql
    board = {"id": "P", "number": 9, "title": TITLE, "items": {"totalCount": 0},
             "fields": {"nodes": []}, "views": {"nodes": []}, "workflows": {"nodes": []}}
    calls: list[str] = []
    seen = {"search": 0}

    def fake(query, **v):
        org = {"id": "O"}
        if "createProjectV2(" in query:
            calls.append("create" + ("+repo" if "repositoryId" in query else ""))
            return {"createProjectV2": {"projectV2": {"id": "P", "number": 9}}}
        if "linkProjectV2ToRepository" in query:
            calls.append("link")
            return {}
        if "projectV2(number:" in query:
            calls.append(f"by-number {v['number']}")
            org["projectV2"] = board
        else:
            calls.append("search")
            seen["search"] += 1
            # the index sees the board only from the third ask
            org["projectsV2"] = {"nodes": [board] if seen["search"] >= 3 else []}
        return {"repositoryOwner": org, "repository": {"id": "R"}}
    gql = fake
    try:
        _, st_lag, _ = read("o", "r", TITLE, sleep=lambda s: None)
        lag_calls = list(calls)
        calls.clear()
        _, st_num, _ = read("o", "r", TITLE, number=9)
        num_calls = list(calls)
        calls.clear()
        ids = {"owner": "O", "repo": "R"}
        apply([("create-board",), ("link-repo",)], ids, None, "o", "r", TITLE, pause=0)
        apply_calls = list(calls)
        calls.clear()
        _, _, _ = read("o", "r", TITLE, number=9, repo_owner="other")
        cross_ids = _ids({"repositoryOwner": {"id": "O"}, "repository": {"id": "R"}},
                         "o", "other")
        calls.clear()
        apply([("create-board",), ("link-repo",)], cross_ids, None, "o", "r", TITLE, pause=0)
        cross_calls = list(calls)
    finally:
        gql = real
    import io
    import contextlib
    buf = io.StringIO()
    gql = fake
    calls.clear()
    try:
        with contextlib.redirect_stdout(buf):
            apply([("create-board",), ("link-repo",)], {"owner": "O", "repo": "R"}, None,
                  "o", "r", TITLE, pause=0)
    finally:
        gql = real
    return [
        ("the new board's number is printed the moment it is created",
         "NROS_BOARD_NUMBER=9" in buf.getvalue().splitlines()[1]),
        ("creating a board needs --create as well as --apply; other work does not",
         create_refusal([("create-board",)], {"--apply"}) is not None
         and create_refusal([("create-board",)], {"--apply", "--create"}) is None
         and create_refusal([("create-field", "Phase", "NUMBER", ())], {"--apply"}) is None
         and create_refusal([("create-board",)], set()) is None),
        ("a board the search index has not caught up with is asked for again, not created",
         st_lag is not None and lag_calls == ["search"] * 3),
        ("with a stored number the board is read exactly, never searched",
         st_num is not None and num_calls == ["by-number 9"]),
        ("after create-board the board is read back by its number, and not linked twice",
         apply_calls == ["create+repo", "by-number 9"]),
        ("a board owned by another account than the repository is created unlinked",
         cross_ids["cross"] and cross_calls == ["create", "by-number 9"]),
        ("the same owner spelled in another case is not another account",
         not _ids({"repositoryOwner": {"id": "O"}, "repository": {"id": "R"}},
                  "some-org", "Some-Org")["cross"]),
    ]


def self_test() -> int:
    fresh_acts, fresh_list, fresh_probs = plan(None)
    kinds = [a[0] for a in fresh_acts]
    done = {
        "fields": {"Status": {"type": "SINGLE_SELECT", "options": list(STATUS)},
                   "Phase": {"type": "NUMBER", "options": []},
                   "Release": {"type": "SINGLE_SELECT", "options": list(RELEASES)},
                   "Owner": {"type": "TEXT", "options": []}},
        "items": 12,
        "views": {n: {"filter": f, "group": [g] if g else [], "sort": [s] if s else []}
                  for n, (f, g, s) in VIEWS.items()},
        "workflows": dict.fromkeys(WORKFLOWS, True),
    }
    done_acts, done_list, done_probs = plan(done)
    live = json.loads(json.dumps(done))
    live["fields"]["Status"]["options"] = ["Todo", "In Progress", "Done"]
    live["views"]["Held"]["filter"] = "status:held"
    live["views"]["By owner"]["sort"] = []
    live["workflows"]["Item closed"] = False
    live_acts, live_list, live_probs = plan(live)
    empty = json.loads(json.dumps(live))
    empty["items"] = 0
    empty_acts, _, _ = plan(empty)
    wrong = json.loads(json.dumps(done))
    wrong["fields"]["Phase"]["type"] = "TEXT"
    _, _, wrong_probs = plan(wrong)
    checks = [
        ("no board: create, link, then 3 fields, 6 views with their filters",
         kinds[:2] == ["create-board", "link-repo"]
         and kinds.count("create-field") == 3 and kinds.count("create-view") == len(VIEWS) == 6
         and kinds.count("set-filter") == 6),
        ("no board: the built-in Status gets D3's five options",
         ("set-options", "Status", STATUS) in fresh_acts),
        ("no board: the checklist holds 4 group-bys, 1 sort and 3 workflows",
         len(fresh_list) == 8 and not fresh_probs),
        ("a finished board: nothing to do, nothing to click, no problem",
         not done_acts and not done_list and not done_probs),
        ("a drifted filter is reset by the API", ("set-filter", "Held", "status:Held") in live_acts),
        ("a lost sort and a disabled workflow go on the checklist",
         any("'By owner'" in c and "Sort by" in c for c in live_list)
         and any("'Item closed'" in c for c in live_list)),
        ("options on a board WITH items are never rewritten, only reported",
         not any(a[0] == "set-options" for a in live_acts)
         and any("Status" in p and "In review" in p for p in live_probs)),
        ("options on an EMPTY board are set",
         ("set-options", "Status", STATUS) in empty_acts),
        ("a field of the wrong type is a problem, never recreated",
         any("'Phase'" in p for p in wrong_probs)),
    ]
    checks += _self_test_reads()
    bad = [n for n, ok in checks if not ok]
    for n, ok in checks:
        print(f"  {'ok  ' if ok else 'FAIL'} {n}")
    if bad:
        print(f"board-create self-test: FAILED ({len(bad)})")
        return 1
    print(f"board-create self-test: OK ({len(checks)} checks)")
    return 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    if self_test() != 0:
        return 1
    opts = {"--owner": OWNER, "--repo": REPO, "--title": TITLE, "--repo-owner": ""}
    flags, it = set(), iter(argv)
    for a in it:
        if a in opts:
            opts[a] = next(it, "")
        elif a in ("--apply", "--verify", "--create"):
            flags.add(a)
        else:
            print(__doc__, file=sys.stderr)
            return 2
    owner, repo, title = opts["--owner"], opts["--repo"], opts["--title"]
    repo_owner = opts["--repo-owner"] or owner
    if not os.environ.get("BOARD_GH_TOKEN"):
        print("board-create: BOARD_GH_TOKEN is not set, so this is the plan for a board "
              "that does not exist yet.\n")
        report(*plan(None))
        return 0 if not flags else 2
    stored = os.environ.get("NROS_BOARD_NUMBER")
    ids, state, _ = read(owner, repo, title, number=int(stored) if stored else None,
                         repo_owner=repo_owner)
    acts, checklist, problems = plan(state)
    refusal = create_refusal(acts, flags)
    if refusal:
        print(refusal, file=sys.stderr)
        return 1
    if "--apply" in flags:
        apply(acts, ids, state, owner, repo, title)
        ids, state, _ = read(owner, repo, title, number=ids.get("number"),
                             repo_owner=repo_owner)
        acts, checklist, problems = plan(state)
    report(acts, checklist, problems, ids.get("number"))
    if "--verify" in flags:
        if state is None:
            print(f"\nboard-create --verify: no board titled {title!r} is visible to this "
                  f"token. If it exists, {PERMISSION_HINT}")
            return 1
        # A write that changes nothing: the board's title set to itself. A read
        # can succeed on an installation that has not accepted write access.
        gql(WRITE_PROBE, project=ids["project"], title=title)
        print("board-create --verify: the token can write the board (title set to itself)")
        ok = not acts and not checklist and not problems
        print(f"\nboard-create --verify: {'OK' if ok else 'NOT DONE'}")
        return 0 if ok else 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
