#!/usr/bin/env python3
"""#5208 W11c/W11l -- write every GitHub issue of this repository to issues.jsonl.

Run by .github/workflows/issues-mirror.yml on a hosted runner. The output is
the whole mirror: a header line, then one object per issue sorted by number.
The schema is fixed, because scripts/lib/issues_mirror.py and the ported
gates read it:

  header  {"mirror": 2, "generatedAt": ISO-8601, "repo": "owner/name", "count": N,
           "board": {"owner", "number", "title"} | null}
  issue   {"number", "title", "state" ("OPEN"|"CLOSED"), "stateReason",
           "labels" [names], "assignees" [logins], "updatedAt", "closedAt",
           "linkedPRs" [{"number", "state"}], "body",
           "parent" N | null, "subIssues" {"total", "completed"},
           "fields" {"Status", "Phase", "Release", "Owner"} | null}

`linkedPRs` is closedByPullRequestsReferences, the relation #5229's /claim
reads. Pull requests are not issues and are not listed.

`parent` and `subIssues` are GitHub's sub-issue relation (RFC-0149 D3's
2026-12-05 amendment), read with the same token as the issues.

`fields` are the board's (phase-596 W11l): the "nano-ros work" Projects (v2)
board's Status, Phase, Release and Owner for this issue. A workflow's
GITHUB_TOKEN cannot read an organisation board, so they are read in a second
pass with the merge-queue App's token (BOARD_GH_TOKEN), and only when the
board is named (--board OWNER/NUMBER). The header's `board` says whether that
pass ran:
  - header `board` null: no board was read; every `fields` is null, and a
    reader must not present "no Status" as an answer;
  - header `board` set, issue `fields` null: the issue is not on the board;
  - a field the item has no value for is null.
A board read that FAILS still publishes the ISSUES, with header `board` null
(so no reader takes "no Status" for an answer), and exits 3 so the workflow
run goes red. Failing the whole export instead left every reader on an old
copy of every issue because of one unreadable board (133's review, 2026-12-07).

    mirror-export.py --repo owner/name --out issues.jsonl [--board OWNER/NUMBER]
    mirror-export.py --self-test
"""
from __future__ import annotations

import datetime as dt
import json
import os
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "lib"))
from board_gql import PERMISSION_HINT, board_gql  # noqa: E402

SCHEMA = 2
FIELDS = ("Status", "Phase", "Release", "Owner")

QUERY = """
query($owner: String!, $name: String!, $cursor: String) {
  repository(owner: $owner, name: $name) {
    issues(first: 100, after: $cursor, orderBy: {field: CREATED_AT, direction: ASC}) {
      pageInfo { hasNextPage endCursor }
      nodes {
        number title state stateReason updatedAt closedAt body
        labels(first: 50) { nodes { name } }
        assignees(first: 20) { nodes { login } }
        closedByPullRequestsReferences(first: 20, includeClosedPrs: true) {
          nodes { number state }
        }
        parent { number }
        subIssuesSummary { total completed }
      }
    }
  }
}
"""

# The board's items, with the four fields D3 names. A field value is matched
# by its FIELD NAME, so a renamed field reads as absent rather than as another.
BOARD_QUERY = """
query($owner: String!, $number: Int!, $cursor: String) {
  organization(login: $owner) {
    projectV2(number: $number) {
      title
      items(first: 100, after: $cursor) {
        pageInfo { hasNextPage endCursor }
        nodes {
          isArchived
          content { ... on Issue { number repository { nameWithOwner } } }
          fieldValues(first: 30) {
            nodes {
              ... on ProjectV2ItemFieldSingleSelectValue { name field { ... on ProjectV2FieldCommon { name } } }
              ... on ProjectV2ItemFieldNumberValue { number field { ... on ProjectV2FieldCommon { name } } }
              ... on ProjectV2ItemFieldTextValue { text field { ... on ProjectV2FieldCommon { name } } }
            }
          }
        }
      }
    }
  }
}
"""


def row(n: dict) -> dict:
    sub = n.get("subIssuesSummary") or {}
    return {
        "number": n["number"],
        "title": n["title"],
        "state": n["state"],
        "stateReason": n.get("stateReason"),
        "labels": sorted(x["name"] for x in (n.get("labels") or {}).get("nodes", [])),
        "assignees": sorted(x["login"] for x in (n.get("assignees") or {}).get("nodes", [])),
        "updatedAt": n.get("updatedAt"),
        "closedAt": n.get("closedAt"),
        "linkedPRs": sorted(
            ({"number": p["number"], "state": p["state"]}
             for p in (n.get("closedByPullRequestsReferences") or {}).get("nodes", [])),
            key=lambda p: p["number"]),
        "body": n.get("body") or "",
        "parent": (n.get("parent") or {}).get("number"),
        "subIssues": {"total": sub.get("total", 0), "completed": sub.get("completed", 0)},
        "fields": None,
    }


def item_fields(item: dict) -> dict:
    """The four D3 fields of one board item; a value the item lacks is null."""
    out = dict.fromkeys(FIELDS)
    for v in (item.get("fieldValues") or {}).get("nodes", []):
        name = ((v or {}).get("field") or {}).get("name")
        if name not in out:
            continue
        if "name" in v:
            out[name] = v["name"]
        elif "number" in v:
            num = v["number"]
            out[name] = int(num) if isinstance(num, float) and num.is_integer() else num
        elif "text" in v:
            out[name] = v["text"]
    return out


def board_fields(repo: str, items: list[dict]) -> dict[int, dict]:
    """{issue number: fields} for this repository's unarchived board items."""
    out = {}
    for it in items:
        c = it.get("content") or {}
        if it.get("isArchived") or "number" not in c:
            continue  # a draft item, a pull request, or archived
        if (c.get("repository") or {}).get("nameWithOwner", repo) != repo:
            continue  # another repository's issue on the same board
        out[c["number"]] = item_fields(it)
    return out


def render(repo: str, nodes: list[dict], now: str, board: dict | None = None,
           items: list[dict] | None = None) -> str:
    rows = sorted((row(n) for n in nodes), key=lambda r: r["number"])
    if board is not None:
        fields = board_fields(repo, items or [])
        for r in rows:
            r["fields"] = fields.get(r["number"])
    head = {"mirror": SCHEMA, "generatedAt": now, "repo": repo, "count": len(rows),
            "board": board}
    return "".join(json.dumps(x, ensure_ascii=False, sort_keys=True) + "\n"
                   for x in [head, *rows])


def _graphql(query: str, variables: dict) -> dict:
    """The repository's issues, with the job's own token (the board goes through board_gql)."""
    args = ["gh", "api", "graphql", "-f", f"query={query}"]
    for k, v in variables.items():
        args += ["-F", f"{k}={v}"]
    out = subprocess.run(args, capture_output=True, text=True, check=True).stdout
    return json.loads(out)["data"]


def fetch(repo: str) -> list[dict]:
    owner, name = repo.split("/", 1)
    nodes, cursor = [], None
    while True:
        v = {"owner": owner, "name": name}
        if cursor:
            v["cursor"] = cursor
        page = _graphql(QUERY, v)["repository"]["issues"]
        nodes += page["nodes"]
        if not page["pageInfo"]["hasNextPage"]:
            return nodes
        cursor = page["pageInfo"]["endCursor"]


def fetch_board(owner: str, number: int, token: str) -> tuple[str, list[dict]]:
    items, cursor, title = [], None, ""
    while True:
        v = {"owner": owner, "number": number}
        if cursor:
            v["cursor"] = cursor
        proj = board_gql("mirror-export", BOARD_QUERY, token, **v)["organization"]["projectV2"]
        if proj is None:
            raise SystemExit(f"mirror-export: board {owner}/{number} not found. If it "
                             f"exists, {PERMISSION_HINT}")
        title = proj["title"]
        items += proj["items"]["nodes"]
        if not proj["items"]["pageInfo"]["hasNextPage"]:
            return title, items
        cursor = proj["items"]["pageInfo"]["endCursor"]


def self_test() -> int:
    nodes = [
        {"number": 7, "title": "b", "state": "CLOSED", "stateReason": "COMPLETED",
         "updatedAt": "u", "closedAt": "c", "body": None,
         "labels": {"nodes": [{"name": "C-bug"}, {"name": "A-ci"}]},
         "assignees": {"nodes": []},
         "closedByPullRequestsReferences": {"nodes": [{"number": 9, "state": "MERGED"}]},
         "parent": {"number": 3}, "subIssuesSummary": {"total": 0, "completed": 0}},
        {"number": 3, "title": "a", "state": "OPEN", "stateReason": None,
         "updatedAt": "u", "closedAt": None, "body": "x",
         "labels": None, "assignees": {"nodes": [{"login": "z"}]},
         "closedByPullRequestsReferences": None,
         "parent": None, "subIssuesSummary": {"total": 1, "completed": 1}},
        {"number": 4, "title": "c", "state": "OPEN", "stateReason": None,
         "updatedAt": "u", "closedAt": None, "body": "",
         "labels": None, "assignees": None, "closedByPullRequestsReferences": None},
    ]

    def fv(field, **v):
        return {**v, "field": {"name": field}}

    items = [
        {"isArchived": False, "content": {"number": 7, "repository": {"nameWithOwner": "o/r"}},
         "fieldValues": {"nodes": [fv("Status", name="In review"), fv("Phase", number=596.0),
                                   fv("Owner", text="nros 118"), fv("Title", text="b"), {}]}},
        {"isArchived": False, "content": {"number": 3, "repository": {"nameWithOwner": "o/r"}},
         "fieldValues": {"nodes": [fv("Status", name="Done")]}},
        {"isArchived": False, "content": {"number": 4, "repository": {"nameWithOwner": "x/y"}},
         "fieldValues": {"nodes": [fv("Status", name="Todo")]}},
        {"isArchived": True, "content": {"number": 4, "repository": {"nameWithOwner": "o/r"}},
         "fieldValues": {"nodes": [fv("Status", name="Held")]}},
        {"isArchived": False, "content": {}, "fieldValues": {"nodes": []}},
    ]
    board = {"owner": "o", "number": 1, "title": "nano-ros work"}
    got = [json.loads(x) for x in render("o/r", nodes, "T").splitlines()]
    gb = {g["number"]: g for g in
          (json.loads(x) for x in render("o/r", nodes, "T", board, items).splitlines()[1:])}
    bad = []
    if got[0] != {"mirror": 2, "generatedAt": "T", "repo": "o/r", "count": 3, "board": None}:
        bad.append("header")
    if [g["number"] for g in got[1:]] != [3, 4, 7]:
        bad.append("sorted by number")
    by = {g["number"]: g for g in got[1:]}
    if by[7]["labels"] != ["A-ci", "C-bug"] or by[7]["linkedPRs"] != [{"number": 9, "state": "MERGED"}]:
        bad.append("labels / linkedPRs")
    if by[3]["labels"] != [] or by[3]["linkedPRs"] != [] or by[7]["body"] != "":
        bad.append("absent connections read as empty")
    if by[7]["parent"] != 3 or by[3]["parent"] is not None or by[3]["subIssues"] != {"total": 1, "completed": 1}:
        bad.append("parent / subIssues")
    if by[4]["subIssues"] != {"total": 0, "completed": 0} or by[4]["assignees"] != []:
        bad.append("an absent sub-issue summary reads as none")
    keys = {"number", "title", "state", "stateReason", "labels", "assignees",
            "updatedAt", "closedAt", "linkedPRs", "body", "parent", "subIssues", "fields"}
    if any(set(g) != keys for g in got[1:]):
        bad.append("exact key set")
    if any(g["fields"] is not None for g in got[1:]):
        bad.append("no board read: every fields is null")
    if gb[7]["fields"] != {"Status": "In review", "Phase": 596, "Release": None, "Owner": "nros 118"}:
        bad.append(f"board fields by field name, a whole number as int (got {gb[7]['fields']})")
    if gb[3]["fields"] != {"Status": "Done", "Phase": None, "Release": None, "Owner": None}:
        bad.append("a field without a value is null")
    if gb[4]["fields"] is not None:
        bad.append("another repository's item and an archived item are not this issue's")
    # a board read that fails still publishes the issues, board null, exit 3
    import tempfile

    def no_board(owner, number, token):
        raise SystemExit("board o/1 not found, or the token cannot read it")
    with tempfile.TemporaryDirectory() as d:
        out = os.path.join(d, "m.jsonl")
        saved, sys.stdout, sys.stderr = (sys.stdout, sys.stderr), open(os.devnull, "w"), open(os.devnull, "w")
        try:
            rc = export("o/r", out, "o/1", "t", fetch_fn=lambda repo: nodes, board_fn=no_board)
            rc_ok = export("o/r", out + "2", "o/1", "t", fetch_fn=lambda repo: nodes,
                           board_fn=lambda o, n, t: ("nano-ros work", items))
        finally:
            sys.stdout.close(), sys.stderr.close()
            sys.stdout, sys.stderr = saved
        rows = [json.loads(x) for x in open(out, encoding="utf-8")]
    if not (rc == 3 and rows[0]["board"] is None and len(rows) == 4
            and all(r["fields"] is None for r in rows[1:]) and rc_ok == 0):
        bad.append("a failed board read publishes the issues with board null and exits 3")
    # the other ways it fails: gh's HTTP error, an answer that is not JSON,
    # one missing the data asked for
    def raising(exc):
        def fn(owner, number, token):
            raise exc
        return fn
    others = [subprocess.CalledProcessError(1, ["gh", "api", "graphql"], "", "HTTP 403"),
              ValueError("Expecting value"), KeyError("data")]
    with tempfile.TemporaryDirectory() as d:
        saved, sys.stdout, sys.stderr = (sys.stdout, sys.stderr), open(os.devnull, "w"), open(os.devnull, "w")
        try:
            rcs = [export("o/r", os.path.join(d, f"x{i}"), "o/1", "t",
                          fetch_fn=lambda repo: nodes, board_fn=raising(e))
                   for i, e in enumerate(others)]
        finally:
            sys.stdout.close(), sys.stderr.close()
            sys.stdout, sys.stderr = saved
    if rcs != [3, 3, 3]:
        bad.append(f"an HTTP error or a bad answer from the board read is exit 3 too (got {rcs})")
    if bad:
        print("mirror-export self-test: FAILED: " + ", ".join(bad), file=sys.stderr)
        return 1
    print("mirror-export self-test: OK (13 checks)")
    return 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    if self_test() != 0:
        return 1
    opts, it = {}, iter(argv)
    for a in it:
        if a in ("--repo", "--out", "--board"):
            opts[a] = next(it, "")
        else:
            print(__doc__, file=sys.stderr)
            return 2
    if not opts.get("--repo") or not opts.get("--out"):
        print(__doc__, file=sys.stderr)
        return 2
    if opts.get("--board"):
        owner, _, num = opts["--board"].partition("/")
        if not owner or not num.isdigit() or not os.environ.get("BOARD_GH_TOKEN"):
            print("mirror-export: --board needs OWNER/NUMBER and BOARD_GH_TOKEN", file=sys.stderr)
            return 2
    return export(opts["--repo"], opts["--out"], opts.get("--board"),
                  os.environ.get("BOARD_GH_TOKEN", ""))


def export(repo: str, out: str, board_arg: str | None, token: str,
           fetch_fn=None, board_fn=None) -> int:
    """Write the mirror; 0, or 3 when the board could not be read (the
    issues are written all the same, with `board` null)."""
    fetch_fn = fetch_fn or fetch
    board_fn = board_fn or fetch_board
    board, items, failed = None, None, ""
    if board_arg:
        owner, _, num = board_arg.partition("/")
        try:
            title, items = board_fn(owner, int(num), token)
            board = {"owner": owner, "number": int(num), "title": title}
        # Every way a board read fails: no board or no access (SystemExit), an
        # HTTP 401/403/5xx from `gh api` (CalledProcessError, check=True), an
        # answer that is not the JSON asked for (ValueError, KeyError, TypeError).
        except (SystemExit, RuntimeError, subprocess.CalledProcessError, ValueError,
                KeyError, TypeError) as e:
            failed = f"{type(e).__name__}: {e}"
            items = None
    now = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    text = render(repo, fetch_fn(repo), now, board, items)
    with open(out, "w", encoding="utf-8") as fh:
        fh.write(text)
    where = f", board {board['title']!r}" if board else ", no board"
    print(f"mirror-export: {text.count(chr(10)) - 1} issue(s) of {repo} at {now}{where}")
    if failed:
        print(f"mirror-export: the BOARD could not be read, so the issues were published "
              f"with board null: {failed}", file=sys.stderr)
        return 3
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
