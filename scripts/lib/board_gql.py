"""phase-596 W11 -- ONE GraphQL call for every tool that reads or writes the
"nano-ros work" Projects v2 board with the merge-queue App's token
(board-create, board-status, mirror-export --board), and the ONE spelling of
which account owns that board (`board_owner`, `owner_project`).

    from board_gql import board_gql, permission_problem, PERMISSION_HINT
    data = board_gql("board-status", QUERY, token, owner="nano-ros-project", number=3)

Why one spelling: an App whose permissions were raised keeps the OLD ones
on each installation until an organization owner accepts the request. So
"the App has organization_projects:write" (what `gh api apps/<slug>` shows)
and "this token can write the board" are different facts, and the second
one fails as a bare GitHub error ("Resource not accessible by integration")
that names neither the installation nor the fix. Every board tool now
says what to do, in the same words.

    python3 scripts/lib/board_gql.py --self-test
"""
from __future__ import annotations

import json
import os
import subprocess
import sys

# What GitHub answers when a token lacks a permission.
DENIED = ("resource not accessible by integration", "insufficient_scopes",
          "forbidden", "must have admin rights", "not have permission")
PERMISSION_HINT = (
    "the token cannot reach the organization's Projects. If the merge-queue App's "
    "permissions were just raised, the INSTALLATION still has the old ones until an "
    "organization owner accepts the request (organization Settings > GitHub Apps > "
    "nano-ros-merge-queue > Configure > review the permission request); a token "
    "minted before that carries the old set, so mint a new one after accepting. "
    "Needed: organization Projects read and write, Issues read and write. "
    "A board owned by a USER account is out of any App's reach: its token is a "
    "classic personal token with the `project` scope.")

# #6210 -- the board's owner is its own setting. It defaults to the
# repository's owner (nano-ros's case), and may be another account: a
# repository in an organization whose Projects it cannot use keeps its board
# under a user or another organization. `repositoryOwner` resolves either kind,
# and both implement ProjectV2Owner.
OWNER_ENV = "NROS_BOARD_OWNER"


def board_owner(repo: str, env: dict | None = None) -> str:
    """The board owner's login: `$NROS_BOARD_OWNER`, else the owner of `repo`."""
    env = os.environ if env is None else env
    return env.get(OWNER_ENV) or repo.split("/", 1)[0]


def owner_project(body: str) -> str:
    """`body` (the selection inside projectV2) wrapped for either owner kind.
    The query takes `$owner: String!` and `$number: Int!`; read the result
    with `project_of`."""
    return ("repositoryOwner(login: $owner) { id ... on ProjectV2Owner { "
            "projectV2(number: $number) { %s } } }" % body)


def project_of(prog: str, data: dict, owner: str, number: int) -> dict:
    """The projectV2 an `owner_project` query returned; SystemExit when there is none."""
    ro = data.get("repositoryOwner")
    if ro is None:
        raise SystemExit(f"{prog}: no account `{owner}` (NROS_BOARD_OWNER, or the "
                         f"repository's owner)")
    proj = ro.get("projectV2")
    if proj is None:
        raise SystemExit(f"{prog}: `{owner}` has no board number {number}, or the token "
                         f"cannot see it. If it exists, {PERMISSION_HINT}")
    return proj


def permission_problem(errors: list, raw: str = "") -> str | None:
    """PERMISSION_HINT plus GitHub's words when an answer is a permission denial."""
    texts = [f"{e.get('type', '')} {e.get('message', '')}" for e in errors
             if isinstance(e, dict)]
    if not texts and raw:
        texts = [raw]
    for t in texts:
        # A secondary rate limit is a 403 too ("forbidden"); it is a wait,
        # not a missing permission, so it must never send the operator to the
        # App's settings.
        if "rate limit" in t.lower():
            continue
        if any(d in t.lower() for d in DENIED):
            return f"{PERMISSION_HINT} (GitHub said: {t.strip()[:200]})"
    return None


def board_gql(prog: str, query: str, token: str, **variables) -> dict:
    """The data of one GraphQL call made with `token`; SystemExit naming `prog`."""
    if not token:
        raise SystemExit(f"{prog}: no board token (BOARD_GH_TOKEN: an App token with "
                         f"organization Projects read and write; the gh login has no "
                         f"`project` scope)")
    body = json.dumps({"query": query, "variables": variables})
    r = subprocess.run(["gh", "api", "graphql", "--input", "-"], input=body,
                       capture_output=True, text=True, env={**os.environ, "GH_TOKEN": token})
    try:
        out = json.loads(r.stdout) if r.stdout.strip() else {}
    except ValueError:
        out = {}
    why = permission_problem(out.get("errors") or [], r.stderr + r.stdout)
    if why:
        raise SystemExit(f"{prog}: {why}")
    if r.returncode != 0:
        raise SystemExit(f"{prog}: GraphQL failed: {r.stderr.strip() or r.stdout.strip()}")
    if out.get("errors"):
        raise SystemExit(f"{prog}: GraphQL errors: {out['errors']}")
    return out["data"]


def self_test() -> int:
    checks = [
        ("an integration denial names the installation's permission request",
         "accepts the request" in (permission_problem(
             [{"type": "FORBIDDEN", "message": "Resource not accessible by integration"}]) or "")),
        ("a denial seen only in gh's stderr is recognised too",
         permission_problem([], "gh: Resource not accessible by integration (HTTP 403)")
         is not None),
        ("a secondary rate limit (a 403 too) is not called a permission problem",
         permission_problem([], "gh: You have exceeded a secondary rate limit (HTTP 403 "
                                "Forbidden)") is None),
        ("an ordinary GraphQL error is not called a permission problem",
         permission_problem([{"type": "NOT_FOUND", "message": "Could not resolve to a node"}])
         is None),
    ]
    try:
        board_gql("t", "{ viewer { login } }", "")
        no_token = False
    except SystemExit as e:
        no_token = "no board token" in str(e)
    checks.append(("no token is refused before any call", no_token))
    checks += [
        ("the board owner defaults to the repository's owner",
         board_owner("nano-ros-project/nano-ros", {}) == "nano-ros-project"),
        ("NROS_BOARD_OWNER names another account",
         board_owner("autowarefoundation/x", {OWNER_ENV: "someone"}) == "someone"),
        ("the owner query serves a user and an organization alike",
         "repositoryOwner(login: $owner)" in owner_project("id")
         and "... on ProjectV2Owner" in owner_project("id")),
    ]
    for data, want in (({"repositoryOwner": None}, "no account"),
                       ({"repositoryOwner": {"id": "x", "projectV2": None}}, "no board number")):
        try:
            project_of("t", data, "o", 3)
            said = ""
        except SystemExit as e:
            said = str(e)
        checks.append((f"a missing board says `{want}`", want in said))
    bad = [n for n, ok in checks if not ok]
    for n, ok in checks:
        print(f"  {'ok  ' if ok else 'FAIL'} {n}")
    print(f"board_gql self-test: {'FAILED (%d)' % len(bad) if bad else 'OK (%d checks)' % len(checks)}")
    return 1 if bad else 0


if __name__ == "__main__":
    # A library: running it as a program is its self-test, with or without
    # the flag (check-gate-selftests: the normal path runs the control).
    sys.exit(self_test())
