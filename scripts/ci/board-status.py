#!/usr/bin/env python3
"""phase-596 W11k -- keep the "nano-ros work" board's Status, Release and Owner true.

RFC-0149 D3's 2026-12-05 amendment ties Status to checkpoints the agents
already pass:

  | Event                                              | Status                   |
  | the item is added to the board                     | Todo                     |
  | `/claim` assigns it                                | In progress              |
  | a PR that closes it is opened, draft or not        | In review                |
  | `S-held`, `S-parked` or `S-blocked` is added       | Held                     |
  | that label is removed                              | In progress if assigned, |
  |                                                    | otherwise Todo           |
  | the issue closes                                   | Done                     |

Every row is a function of the issue's CURRENT state, so this is a
reconciler, not an event handler: `want()` computes the Status (and the
Release, from an `R-nrosN` label) from the state, and a run writes only the
fields that differ. Precedence, highest first: closed -> Done; a hold label
-> Held; an open linked pull request -> In review; an assignee -> In
progress; otherwise Todo. Replaying an event, missing one, or running twice
cannot leave a wrong value behind, which an event handler can.

Why a sweep at all: a pull request's `opened` reaches no privileged job here.
`pull_request_target` is restricted on public repositories since 2026-12-02
(automation.yml "WHY NOT pull_request_target"), and a `pull_request` run gets
a read-only token without the App's secrets. So `issues` events reconcile
their one issue at once, and the 10-minute sweep catches a newly linked pull
request, bounding In review's lag to the sweep period.

Owner is not derived: it is the session name `/claim <name>` wrote
(issue-claim.py passes it to `--owner`). `/release` clears it.

An issue not on the board is left alone: the board holds tracking issues
and work items (the built-in auto-add workflow puts them there), and a
claim on an ordinary bug must not add it.

    board-status.py --issue N             reconcile one issue
    board-status.py --sweep               reconcile every item on the board
    board-status.py --issue N --owner "nros 118"   set Owner, then reconcile
    board-status.py --issue N --owner ""            clear Owner, then reconcile
    board-status.py --self-test
    (--repo OWNER/NAME, default $GITHUB_REPOSITORY; the board is
     $NROS_BOARD_NUMBER under the repository's owner; the token is
     $BOARD_GH_TOKEN, minted from the merge-queue App)

With NROS_BOARD_NUMBER unset it prints that the board is not configured and
exits 0: until the user grants the App Projects access there is no board,
and a red job would say nothing new. With it set, a missing token or a
failed write is an error.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys

HOLD = ("S-held", "S-parked", "S-blocked")
RELEASE = re.compile(r"^R-(nros\d+)$")
OWNER_MAX = 64


def want(issue: dict) -> dict:
    """{"Status", "Release"} for an issue {state, labels, assignees, open_prs}.

    Release is the `R-nrosN` label's `nrosN`, the highest when there are
    several, and None when there is none (the field is then cleared).
    """
    labels = {x.casefold() for x in issue.get("labels", [])}
    if issue.get("state") == "CLOSED":
        status = "Done"
    elif any(h.casefold() in labels for h in HOLD):
        status = "Held"
    elif issue.get("open_prs"):
        status = "In review"
    elif issue.get("assignees"):
        status = "In progress"
    else:
        status = "Todo"
    rel = sorted((m.group(1) for x in issue.get("labels", []) if (m := RELEASE.match(x))),
                 key=lambda r: int(r[4:]))
    return {"Status": status, "Release": rel[-1] if rel else None}


def owner_value(text: str | None) -> str | None:
    """The Owner a `/claim` argument names: one line, trimmed, at most 64 chars."""
    if text is None:
        return None
    line = text.strip().splitlines()[0].strip() if text.strip() else ""
    return line[:OWNER_MAX]


def changes(item: dict, issue: dict, owner: str | None = None) -> dict:
    """{field: new value} for one board item; a value None clears the field.

    `item` is the board's current {"Status", "Release", "Owner"}; `owner`
    is None to leave Owner alone, "" to clear it, or the name to write.
    """
    out = {}
    for k, v in want(issue).items():
        if item.get(k) != v:
            out[k] = v
    if owner is not None:
        new = owner or None
        if item.get("Owner") != new:
            out["Owner"] = new
    return out


# --------------------------------------------------------------- GitHub

ISSUE_FIELDS = """
  state
  labels(first: 50) { nodes { name } }
  assignees(first: 10) { nodes { login } }
  closedByPullRequestsReferences(first: 10) { nodes { state } }
"""

BOARD = """
query($owner: String!, $number: Int!, $cursor: String) {
  organization(login: $owner) {
    projectV2(number: $number) {
      id
      fields(first: 50) {
        nodes {
          ... on ProjectV2FieldCommon { id name dataType }
          ... on ProjectV2SingleSelectField { options { id name } }
        }
      }
      items(first: 100, after: $cursor) {
        pageInfo { hasNextPage endCursor }
        nodes {
          id isArchived
          content { ... on Issue { number repository { nameWithOwner } %s } }
          fieldValues(first: 30) {
            nodes {
              ... on ProjectV2ItemFieldSingleSelectValue { name field { ... on ProjectV2FieldCommon { name } } }
              ... on ProjectV2ItemFieldTextValue { text field { ... on ProjectV2FieldCommon { name } } }
            }
          }
        }
      }
    }
  }
}
""" % ISSUE_FIELDS

ONE = """
query($owner: String!, $name: String!, $n: Int!) {
  repository(owner: $owner, name: $name) {
    issue(number: $n) {
      %s
      projectItems(first: 20) {
        nodes {
          id isArchived project { id number owner { ... on Organization { login } } }
          fieldValues(first: 30) {
            nodes {
              ... on ProjectV2ItemFieldSingleSelectValue { name field { ... on ProjectV2FieldCommon { name } } }
              ... on ProjectV2ItemFieldTextValue { text field { ... on ProjectV2FieldCommon { name } } }
            }
          }
        }
      }
    }
  }
}
""" % ISSUE_FIELDS


def gql(query: str, **variables) -> dict:
    body = json.dumps({"query": query, "variables": variables})
    env = {**os.environ, "GH_TOKEN": os.environ["BOARD_GH_TOKEN"]}
    r = subprocess.run(["gh", "api", "graphql", "--input", "-"], input=body,
                       capture_output=True, text=True, env=env)
    if r.returncode != 0:
        raise SystemExit(f"board-status: GraphQL failed: {r.stderr.strip() or r.stdout.strip()}")
    out = json.loads(r.stdout)
    if out.get("errors"):
        raise SystemExit(f"board-status: GraphQL errors: {out['errors']}")
    return out["data"]


def issue_state(node: dict) -> dict:
    return {
        "state": node["state"],
        "labels": [x["name"] for x in node["labels"]["nodes"]],
        "assignees": [x["login"] for x in node["assignees"]["nodes"]],
        "open_prs": sum(1 for p in node["closedByPullRequestsReferences"]["nodes"]
                        if p["state"] == "OPEN"),
    }


def item_values(item: dict) -> dict:
    out = {"Status": None, "Release": None, "Owner": None}
    for v in item["fieldValues"]["nodes"]:
        name = ((v or {}).get("field") or {}).get("name")
        if name in out:
            out[name] = v.get("name", v.get("text"))
    return out


def board_fields(fields: list[dict]) -> dict:
    return {f["name"]: {"id": f["id"], "type": f["dataType"],
                        "options": {o["name"]: o["id"] for o in f.get("options") or []}}
            for f in fields if f.get("name")}


def write(project: str, item: str, fields: dict, change: dict) -> None:
    for name, value in change.items():
        f = fields.get(name)
        if f is None:
            raise SystemExit(f"board-status: the board has no field {name!r} "
                             f"(board-create.py --verify)")
        if value is None:
            gql("""mutation($p: ID!, $i: ID!, $f: ID!) { clearProjectV2ItemFieldValue(
                  input: {projectId: $p, itemId: $i, fieldId: $f}) { clientMutationId } }""",
                p=project, i=item, f=f["id"])
            continue
        if f["type"] == "SINGLE_SELECT":
            opt = f["options"].get(value)
            if opt is None:
                raise SystemExit(f"board-status: field {name!r} has no option {value!r}; add it "
                                 f"on the board (a new release needs its option)")
            val = {"singleSelectOptionId": opt}
        else:
            val = {"text": value}
        gql("""mutation($p: ID!, $i: ID!, $f: ID!, $v: ProjectV2FieldValue!) {
              updateProjectV2ItemFieldValue(input: {projectId: $p, itemId: $i, fieldId: $f,
                value: $v}) { clientMutationId } }""",
            p=project, i=item, f=f["id"], v=val)


def reconcile_one(repo: str, owner_login: str, number: int, n: int,
                  owner: str | None) -> int:
    o, name = repo.split("/", 1)
    node = gql(ONE, owner=o, name=name, n=n)["repository"]["issue"]
    items = [it for it in node["projectItems"]["nodes"]
             if not it["isArchived"] and it["project"]["number"] == number
             and (it["project"].get("owner") or {}).get("login") == owner_login]
    if not items:
        print(f"board-status: #{n} is not on the board; nothing to do")
        return 0
    it = items[0]
    board = gql(BOARD, owner=owner_login, number=number, cursor=None)["organization"]["projectV2"]
    change = changes(item_values(it), issue_state(node), owner)
    print(f"board-status: #{n}: {change or 'already right'}")
    write(it["project"]["id"], it["id"], board_fields(board["fields"]["nodes"]), change)
    return 0


def sweep(repo: str, owner_login: str, number: int) -> int:
    cursor, n_items, n_changed = None, 0, 0
    while True:
        board = gql(BOARD, owner=owner_login, number=number, cursor=cursor)["organization"]["projectV2"]
        fields = board_fields(board["fields"]["nodes"])
        for it in board["items"]["nodes"]:
            c = it.get("content") or {}
            if it["isArchived"] or "state" not in c or c["repository"]["nameWithOwner"] != repo:
                continue
            n_items += 1
            change = changes(item_values(it), issue_state(c))
            if change:
                n_changed += 1
                print(f"board-status: #{c['number']}: {change}")
                write(board["id"], it["id"], fields, change)
        if not board["items"]["pageInfo"]["hasNextPage"]:
            break
        cursor = board["items"]["pageInfo"]["endCursor"]
    print(f"board-status: swept {n_items} item(s), changed {n_changed}")
    return 0


# --------------------------------------------------------------- self-test

def self_test() -> int:
    def st(**kw):
        base = {"state": "OPEN", "labels": [], "assignees": [], "open_prs": 0}
        base.update(kw)
        return base

    todo = {"Status": "Todo", "Release": None, "Owner": None}
    checks = [
        ("added to the board: Todo", want(st())["Status"] == "Todo"),
        ("/claim assigns it: In progress", want(st(assignees=["a"]))["Status"] == "In progress"),
        ("a PR that closes it is open: In review",
         want(st(assignees=["a"], open_prs=1))["Status"] == "In review"),
        ("an unassigned item with an open PR is In review too",
         want(st(open_prs=1))["Status"] == "In review"),
        ("S-held, S-parked or S-blocked: Held, whatever else holds",
         all(want(st(labels=[h], assignees=["a"], open_prs=1))["Status"] == "Held"
             for h in HOLD)),
        ("a hold label matches case-insensitively", want(st(labels=["s-HELD"]))["Status"] == "Held"),
        ("the label removed: In progress if assigned, else Todo",
         want(st(assignees=["a"]))["Status"] == "In progress" and want(st())["Status"] == "Todo"),
        ("closed: Done, over a hold label and an open PR",
         want(st(state="CLOSED", labels=["S-held"], open_prs=1))["Status"] == "Done"),
        ("S-needs-ruling is not a hold for the board", want(st(labels=["S-needs-ruling"]))["Status"] == "Todo"),
        ("Release follows R-nrosN, the highest of several",
         want(st(labels=["R-nros13", "R-blocker", "R-nros14"]))["Release"] == "nros14"),
        ("no R-nrosN: Release cleared", want(st(labels=["R-blocker"]))["Release"] is None),
        ("an item already right changes nothing", changes(todo, st()) == {}),
        ("only the differing field is written",
         changes(todo, st(assignees=["a"])) == {"Status": "In progress"}),
        ("/claim nros 118 sets Owner and Status together",
         changes(todo, st(assignees=["a"]), owner_value("nros 118"))
         == {"Status": "In progress", "Owner": "nros 118"}),
        ("/release clears Owner and restores Todo",
         changes({"Status": "In progress", "Release": None, "Owner": "nros 118"}, st(), "")
         == {"Status": "Todo", "Owner": None}),
        ("Owner is left alone when not given",
         "Owner" not in changes({"Status": "Todo", "Release": None, "Owner": "x"}, st())),
        ("the Owner text is one trimmed line, at most 64 chars",
         owner_value("  nros 118 \nmore") == "nros 118" and len(owner_value("x" * 99)) == 64
         and owner_value("") == "" and owner_value(None) is None),
    ]
    bad = [n for n, ok in checks if not ok]
    for n, ok in checks:
        print(f"  {'ok  ' if ok else 'FAIL'} {n}")
    if bad:
        print(f"board-status self-test: FAILED ({len(bad)})")
        return 1
    print(f"board-status self-test: OK ({len(checks)} checks)")
    return 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    if self_test() != 0:
        return 1
    opts, flags, it = {}, set(), iter(argv)
    for a in it:
        if a in ("--repo", "--issue", "--owner"):
            opts[a] = next(it, None)
            if opts[a] is None:
                print(__doc__, file=sys.stderr)
                return 2
        elif a == "--sweep":
            flags.add(a)
        else:
            print(__doc__, file=sys.stderr)
            return 2
    if ("--sweep" in flags) == ("--issue" in opts):
        print("board-status: give exactly one of --sweep and --issue N", file=sys.stderr)
        return 2
    repo = opts.get("--repo") or os.environ.get("GITHUB_REPOSITORY", "")
    number = os.environ.get("NROS_BOARD_NUMBER", "")
    if not number:
        print("board-status: NROS_BOARD_NUMBER is not set: no board is configured yet "
              "(phase-596 W11j); nothing to do")
        return 0
    if not os.environ.get("BOARD_GH_TOKEN"):
        print("board-status: NROS_BOARD_NUMBER is set but BOARD_GH_TOKEN is not", file=sys.stderr)
        return 1
    if "/" not in repo:
        print("board-status: --repo OWNER/NAME (or GITHUB_REPOSITORY) is required", file=sys.stderr)
        return 2
    owner_login = repo.split("/", 1)[0]
    if "--sweep" in flags:
        return sweep(repo, owner_login, int(number))
    return reconcile_one(repo, owner_login, int(number), int(opts["--issue"]),
                         owner_value(opts.get("--owner")))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
