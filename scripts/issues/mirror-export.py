#!/usr/bin/env python3
"""#5208 W11c -- write every GitHub issue of this repository to issues.jsonl.

Run by .github/workflows/issues-mirror.yml on a hosted runner. The output is
the whole mirror: a header line, then one object per issue sorted by number.
The schema is fixed, because scripts/lib/issues_mirror.py and the ported
gates read it:

  header  {"mirror": 1, "generatedAt": ISO-8601, "repo": "owner/name", "count": N}
  issue   {"number", "title", "state" ("OPEN"|"CLOSED"), "stateReason",
           "labels" [names], "assignees" [logins], "updatedAt", "closedAt",
           "linkedPRs" [{"number", "state"}], "body"}

`linkedPRs` is closedByPullRequestsReferences, the relation #5229's /claim
reads. Pull requests are not issues and are not listed.

    mirror-export.py --repo owner/name --out issues.jsonl
    mirror-export.py --self-test
"""
from __future__ import annotations

import datetime as dt
import json
import subprocess
import sys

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
      }
    }
  }
}
"""


def row(n: dict) -> dict:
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
    }


def render(repo: str, nodes: list[dict], now: str) -> str:
    rows = sorted((row(n) for n in nodes), key=lambda r: r["number"])
    head = {"mirror": 1, "generatedAt": now, "repo": repo, "count": len(rows)}
    return "".join(json.dumps(x, ensure_ascii=False, sort_keys=True) + "\n"
                   for x in [head, *rows])


def fetch(repo: str) -> list[dict]:
    owner, name = repo.split("/", 1)
    nodes, cursor = [], None
    while True:
        args = ["gh", "api", "graphql", "-f", f"query={QUERY}",
                "-F", f"owner={owner}", "-F", f"name={name}"]
        if cursor:
            args += ["-F", f"cursor={cursor}"]
        out = subprocess.run(args, capture_output=True, text=True, check=True).stdout
        page = json.loads(out)["data"]["repository"]["issues"]
        nodes += page["nodes"]
        if not page["pageInfo"]["hasNextPage"]:
            return nodes
        cursor = page["pageInfo"]["endCursor"]


def self_test() -> int:
    nodes = [
        {"number": 7, "title": "b", "state": "CLOSED", "stateReason": "COMPLETED",
         "updatedAt": "u", "closedAt": "c", "body": None,
         "labels": {"nodes": [{"name": "C-bug"}, {"name": "A-ci"}]},
         "assignees": {"nodes": []},
         "closedByPullRequestsReferences": {"nodes": [{"number": 9, "state": "MERGED"}]}},
        {"number": 3, "title": "a", "state": "OPEN", "stateReason": None,
         "updatedAt": "u", "closedAt": None, "body": "x",
         "labels": None, "assignees": {"nodes": [{"login": "z"}]},
         "closedByPullRequestsReferences": None},
    ]
    lines = render("o/r", nodes, "T").splitlines()
    got = [json.loads(x) for x in lines]
    bad = []
    if got[0] != {"mirror": 1, "generatedAt": "T", "repo": "o/r", "count": 2}:
        bad.append("header")
    if [g["number"] for g in got[1:]] != [3, 7]:
        bad.append("sorted by number")
    if got[2]["labels"] != ["A-ci", "C-bug"] or got[2]["linkedPRs"] != [{"number": 9, "state": "MERGED"}]:
        bad.append("labels / linkedPRs")
    if got[1]["labels"] != [] or got[1]["linkedPRs"] != [] or got[2]["body"] != "":
        bad.append("absent connections read as empty")
    keys = {"number", "title", "state", "stateReason", "labels", "assignees",
            "updatedAt", "closedAt", "linkedPRs", "body"}
    if any(set(g) != keys for g in got[1:]):
        bad.append("exact key set")
    if bad:
        print("mirror-export self-test: FAILED: " + ", ".join(bad), file=sys.stderr)
        return 1
    print("mirror-export self-test: OK (5 checks)")
    return 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    if self_test() != 0:
        return 1
    if len(argv) != 4 or argv[0] != "--repo" or argv[2] != "--out":
        print(__doc__, file=sys.stderr)
        return 2
    repo, out = argv[1], argv[3]
    now = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    text = render(repo, fetch(repo), now)
    with open(out, "w", encoding="utf-8") as fh:
        fh.write(text)
    print(f"mirror-export: {text.count(chr(10)) - 1} issue(s) of {repo} at {now}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
