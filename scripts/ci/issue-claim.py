#!/usr/bin/env python3
"""`/claim` and `/release` on a GitHub issue (`automation.yml` `claim`).

A comment on an ISSUE (never a pull request) whose body starts with one of
two commands:

  /claim    assigns the commenter, but only when ALL of these hold:
              1. the commenter is an OWNER, MEMBER or COLLABORATOR of the
                 repository (the comment's `author_association`);
              2. the issue is open;
              3. it has no assignee;
              4. it carries none of the `no_claim` labels (scripts/lib/issue_roles.py);
              5. no OPEN pull request is linked to it.
            Otherwise it replies naming every reason that failed: which
            assignee, which label, which pull request.
  /release  unassigns the commenter when they are assigned; otherwise it
            replies with why not (no assignee, or someone else's).

`/claim <session name>` (RFC-0149 D3, 2026-12-05 amendment): every agent
session acts through one GitHub account, so the assignee says only that the
team has the item. The rest of the command's line, e.g. `nros 118`, is the
OWNER, written to the board's Owner field by scripts/ci/board-status.py
(phase-596 W11k), which also sets Status. `/release` clears it. This script
reports what it did on $GITHUB_OUTPUT (`outcome=assign|unassign|none`,
`owner=<name>`) so the board step acts only on a claim that took.

Success is a +1 reaction on the command comment, not a reply: the
assignee list already says what happened, and a reply per claim would bury
the issue's discussion.

LINKED PULL REQUEST means one in the issue's `closedByPullRequestsReferences`
(GraphQL): the pull requests GitHub will close the issue with, from a closing
keyword in the PR or a manual link in its Development sidebar. That field is
the CURRENT state, so an unlinked or edited-away link drops out with no event
replay. The timeline (`CROSS_REFERENCED_EVENT` / `CONNECTED_EVENT`) was not
used: a cross-reference is any mention, so a PR that cites the issue in
passing would block a claim for as long as it stayed open, and
`CONNECTED_EVENT` needs its `DISCONNECTED_EVENT` replayed to mean anything.
Closed and merged linked pull requests do not block; they are fetched anyway
(`includeClosedPrs`) so the self-test can hold that rule.

The decision is `decide()`, a pure function of the comment and the issue's
state, so every case is tested offline. `--run` is the only mode that touches
the network: it fetches the state with `gh`, decides, and applies.

  issue-claim.py --run --repo OWNER/NAME --issue N --comment-id ID
                 (reads COMMENT_BODY, COMMENT_AUTHOR and COMMENT_ASSOCIATION
                  from the environment)
  issue-claim.py --decide STATE.json   print the action for a state (offline)
  issue-claim.py --gate                (`just check issue-claim`)
  issue-claim.py --self-test           the cases alone; every mode runs them first
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "lib"))
from issue_roles import ROLES, defaults_in  # noqa: E402

# The comment's `author_association` values that may claim. Anything else,
# including an absent value, refuses: the rule fails closed.
CLAIM_ASSOCIATIONS = ("OWNER", "MEMBER", "COLLABORATOR")
COMMANDS = ("/claim", "/release")


def command_of(body: str) -> str | None:
    """The command a comment body starts with, or None.

    The first whitespace-separated word must be exactly the command, so
    `/claimed` or `/claim-it` is not one, and a command quoted later in a
    comment is not either.
    """
    words = (body or "").split(maxsplit=1)
    if words and words[0] in COMMANDS:
        return words[0]
    return None


def claim_name(body: str) -> str:
    """The session name after `/claim` on the command's line, or "".

    `/claim nros 118` names `nros 118`; a bare `/claim` names nobody, and
    the board's Owner is then left as it is.
    """
    first = (body or "").strip().splitlines()[0] if (body or "").strip() else ""
    words = first.split(maxsplit=1)
    return words[1].strip()[:64] if len(words) == 2 and words[0] == "/claim" else ""


def report_outcome(outcome: str, owner: str = "") -> None:
    """`outcome` and `owner` for the workflow's next step, when it has one."""
    path = os.environ.get("GITHUB_OUTPUT")
    if not path:
        return
    with open(path, "a", encoding="utf-8") as fh:
        # One line each; the owner is already one trimmed line.
        fh.write(f"outcome={outcome}\nowner={owner.replace(chr(10), ' ')}\n")


def _pr_ref(pr: dict[str, Any], repo: str) -> str:
    other = pr.get("repo")
    if other and other != repo:
        return f"{other}#{pr['number']}"
    return f"#{pr['number']}"


def _who(logins: list[str]) -> str:
    return ", ".join(f"@{x}" for x in logins)


def decide(body: str, actor: str, state: dict[str, Any],
           association: str = "") -> dict[str, Any]:
    """The action for one comment. `state` is the issue as fetched:

        {"repo": "o/n", "state": "OPEN|CLOSED", "assignees": [login],
         "labels": [name],
         "linked_prs": [{"number": n, "state": "OPEN|CLOSED|MERGED", "repo": "o/n"}]}

    `association` is the comment's `author_association`; only `/claim`
    reads it.

    Returns {"action": "none"|"assign"|"unassign"|"refuse", ...}; a refusal
    carries `reasons` (one line each) and the `comment` to post.
    """
    cmd = command_of(body)
    if cmd is None:
        return {"action": "none"}
    repo = state.get("repo", "")
    assignees = list(state.get("assignees", []))
    labels = list(state.get("labels", []))
    reasons: list[str] = []

    if cmd == "/claim":
        if association not in CLAIM_ASSOCIATIONS:
            reasons.append("only a repository owner, member or collaborator may claim "
                           f"(your association is {association or 'unknown'})")
        if state.get("state") != "OPEN":
            reasons.append(f"the issue is {str(state.get('state') or 'not open').lower()}")
        if assignees:
            if actor in assignees:
                reasons.append(f"it is already assigned to you ({_who(assignees)})")
            else:
                reasons.append(f"it is already assigned to {_who(assignees)}")
        # GitHub label names are unique case-insensitively.
        have = {x.casefold(): x for x in labels}
        for lab in ROLES.no_claim:
            if lab.casefold() in have:
                reasons.append(f"it carries the label `{have[lab.casefold()]}`")
        for pr in state.get("linked_prs", []):
            if pr.get("state") == "OPEN":
                reasons.append(f"it has an open linked pull request, {_pr_ref(pr, repo)}")
        if not reasons:
            return {"action": "assign", "login": actor}
        tail = ("A claim needs a repository owner, member or collaborator, an open "
                "issue, no assignee, none of the labels "
                + ", ".join(f"`{x}`" for x in ROLES.no_claim)
                + ", and no open linked pull request.")
    else:
        if actor in assignees:
            return {"action": "unassign", "login": actor}
        if not assignees:
            reasons.append("it has no assignee")
        else:
            reasons.append(f"it is assigned to {_who(assignees)}, not to you")
        tail = "`/release` unassigns only the commenter."

    comment = (f"@{actor} `{cmd}` refused:\n\n"
               + "".join(f"- {r}\n" for r in reasons)
               + f"\n{tail}\n")
    return {"action": "refuse", "command": cmd, "reasons": reasons, "comment": comment}


def assign_outcome(actor: str, assignees_after: list[str]) -> str | None:
    """None when the assignment took; otherwise the comment to post.

    GitHub's add-assignees call answers 201 and silently drops a login it
    will not assign (no access to the repository), so the result is read
    back rather than trusted.
    """
    if actor in assignees_after:
        return None
    return (f"@{actor} `/claim` could not be applied: GitHub did not accept you as "
            "an assignee of this issue (an assignee needs access to the repository).\n")


# ---------------------------------------------------------------------------
# network: --run only

QUERY = """
query($o:String!,$r:String!,$n:Int!){
  repository(owner:$o,name:$r){
    issue(number:$n){
      state
      assignees(first:50){nodes{login}}
      labels(first:100){nodes{name}}
      closedByPullRequestsReferences(first:50, includeClosedPrs:true){
        nodes{number state repository{nameWithOwner}}
      }
    }
  }
}
"""


def gh(args: list[str]) -> str:
    r = subprocess.run(["gh", *args], capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"gh {' '.join(args[:3])}: {r.stderr.strip()}")
    return r.stdout


def fetch_state(repo: str, issue: int) -> dict[str, Any]:
    owner, name = repo.split("/", 1)
    out = gh(["api", "graphql", "-f", f"query={QUERY}", "-f", f"o={owner}",
              "-f", f"r={name}", "-F", f"n={issue}"])
    node = json.loads(out)["data"]["repository"]["issue"]
    return parse_state(repo, node)


def parse_state(repo: str, node: dict[str, Any]) -> dict[str, Any]:
    return {
        "repo": repo,
        "state": node["state"],
        "assignees": [a["login"] for a in node["assignees"]["nodes"]],
        "labels": [x["name"] for x in node["labels"]["nodes"]],
        "linked_prs": [
            {"number": p["number"], "state": p["state"],
             "repo": p["repository"]["nameWithOwner"]}
            for p in node["closedByPullRequestsReferences"]["nodes"]
        ],
    }


def post_comment(repo: str, issue: int, text: str) -> None:
    gh(["api", "-X", "POST", f"repos/{repo}/issues/{issue}/comments", "-f", f"body={text}"])


def run(repo: str, issue: int, comment_id: int, body: str, actor: str,
        association: str) -> int:
    state = fetch_state(repo, issue)
    act = decide(body, actor, state, association)
    print(f"#{issue} ({state['state']}) by @{actor} ({association or 'no association'}): "
          f"assignees={state['assignees']} labels={state['labels']} "
          f"linked={[(p['number'], p['state']) for p in state['linked_prs']]}")
    print(f"action: {act['action']}")
    kind = act["action"]
    if kind == "none":
        report_outcome("none")
        return 0
    if kind == "refuse":
        for r in act["reasons"]:
            print(f"  {r}")
        post_comment(repo, issue, act["comment"])
        report_outcome("none")
        return 0
    path = f"repos/{repo}/issues/{issue}/assignees"
    if kind == "assign":
        out = gh(["api", "-X", "POST", path, "-f", f"assignees[]={actor}"])
        after = [a["login"] for a in json.loads(out).get("assignees", [])]
        msg = assign_outcome(actor, after)
        if msg:
            print("  GitHub did not accept the assignee")
            post_comment(repo, issue, msg)
            report_outcome("none")
            return 0
    else:
        gh(["api", "-X", "DELETE", path, "-f", f"assignees[]={actor}"])
    gh(["api", "-X", "POST", f"repos/{repo}/issues/comments/{comment_id}/reactions",
        "-f", "content=+1"])
    print(f"  {kind}ed @{actor}")
    report_outcome(kind, claim_name(body) if kind == "assign" else "")
    return 0


# ---------------------------------------------------------------------------
# self-test: every refusal, every success, the parsing


def self_test(quiet: bool = False) -> int:
    with defaults_in(globals()):
        return _self_test(quiet)


def _self_test(quiet: bool = False) -> int:
    fails: list[str] = []

    def chk(name: str, ok: bool) -> None:
        if not ok:
            fails.append(name)

    R = "o/n"

    def st(assignees=(), labels=(), prs=(), state="OPEN"):
        return {"repo": R, "state": state, "assignees": list(assignees),
                "labels": list(labels), "linked_prs": [dict(p) for p in prs]}

    # Every claim below is by a collaborator unless the case is about that.
    _decide = globals()["decide"]  # the module function; the wrapper below shadows it

    def decide(body, actor, state, association="COLLABORATOR"):  # noqa: F811
        return _decide(body, actor, state, association)

    # Which comments are commands.
    chk("/claim is a command", command_of("/claim") == "/claim")
    chk("leading whitespace and trailing text are fine",
        command_of("  \n/claim I'll take it") == "/claim")
    chk("/release is a command", command_of("/release\nthanks") == "/release")
    chk("/claimed is not", command_of("/claimed") is None)
    chk("a quoted command later is not", command_of("please /claim") is None)
    chk("an empty body is not", command_of("") is None)
    chk("a non-command does nothing", decide("lgtm", "a", st()) == {"action": "none"})

    # Claim succeeds on a free issue, with unrelated labels and a CLOSED or
    # MERGED linked pull request (those never block).
    free = st(labels=["bug", "S-ready"],
              prs=[{"number": 7, "state": "CLOSED", "repo": R},
                   {"number": 8, "state": "MERGED", "repo": R}])
    chk("a free issue is claimed", decide("/claim", "a", free) == {"action": "assign", "login": "a"})

    # Refusal: who may claim. Each allowed association, each refused one,
    # and an absent one (fails closed). Spelled out, not read from
    # CLAIM_ASSOCIATIONS, so dropping or adding one fails a case.
    for assoc in ("OWNER", "MEMBER", "COLLABORATOR"):
        chk(f"{assoc} may claim", decide("/claim", "a", st(), assoc)["action"] == "assign")
    for assoc in ("CONTRIBUTOR", "FIRST_TIME_CONTRIBUTOR", "FIRST_TIMER", "NONE", "MANNEQUIN"):
        d = decide("/claim", "a", st(), assoc)
        chk(f"{assoc} is refused, naming the association",
            d["action"] == "refuse" and d.get("reasons") == [
                "only a repository owner, member or collaborator may claim "
                f"(your association is {assoc})"]
            and d["comment"].startswith("@a `/claim` refused"))
    d = decide("/claim", "a", st(), "")
    chk("an absent association refuses",
        d["action"] == "refuse" and "(your association is unknown)" in d["reasons"][0])
    chk("release does not read the association",
        decide("/release", "a", st(assignees=["a"]), "NONE")["action"] == "unassign")

    # Refusal: a closed issue.
    d = decide("/claim", "a", st(state="CLOSED"))
    chk("a closed issue refuses",
        d["action"] == "refuse" and d.get("reasons") == ["the issue is closed"])
    d = decide("/claim", "a", {k: v for k, v in st().items() if k != "state"})
    chk("an issue with no state refuses (fails closed)",
        d["action"] == "refuse" and d.get("reasons") == ["the issue is not open"])
    chk("release works on a closed issue",
        decide("/release", "a", st(assignees=["a"], state="CLOSED"))["action"] == "unassign")

    # Refusal: an assignee.
    d = decide("/claim", "a", st(assignees=["b"]))
    chk("assigned to someone else refuses, naming them",
        d["action"] == "refuse" and d.get("reasons") == ["it is already assigned to @b"]
        and "@b" in d["comment"] and d["comment"].startswith("@a `/claim` refused"))
    d = decide("/claim", "a", st(assignees=["a"]))
    chk("assigned to the commenter refuses as already yours",
        d["action"] == "refuse" and "already assigned to you" in d.get("reasons", [""])[0])

    # Refusal: each hold label, alone. The list is spelled out here rather
    # than read from ROLES, so dropping one from the rule fails a case.
    for lab in ("S-held", "S-parked", "S-deferred", "S-needs-ruling"):
        d = decide("/claim", "a", st(labels=["bug", lab]))
        chk(f"label {lab} refuses, naming it",
            d["action"] == "refuse" and d.get("reasons") == [f"it carries the label `{lab}`"]
            and f"`{lab}`" in d["comment"])
    chk("a label matches ignoring case, as GitHub's names do",
        decide("/claim", "a", st(labels=["s-held"]))["reasons"] == ["it carries the label `s-held`"])
    chk("a longer label does not match", decide("/claim", "a", st(labels=["S-held-x"]))["action"]
        == "assign")

    # Refusal: an open linked pull request, named by number.
    d = decide("/claim", "a", st(prs=[{"number": 7, "state": "CLOSED", "repo": R},
                                      {"number": 42, "state": "OPEN", "repo": R}]))
    chk("an open linked PR refuses, naming it",
        d["action"] == "refuse" and d.get("reasons") == ["it has an open linked pull request, #42"])
    d = decide("/claim", "a", st(prs=[{"number": 3, "state": "OPEN", "repo": "x/y"}]))
    chk("a PR in another repository is named with its repository",
        d.get("reasons") == ["it has an open linked pull request, x/y#3"])

    # Every failed condition is named, not only the first.
    d = decide("/claim", "a", st(assignees=["b", "c"], labels=["S-parked", "S-deferred"],
                                 prs=[{"number": 9, "state": "OPEN", "repo": R}],
                                 state="CLOSED"), "NONE")
    chk("all reasons are listed",
        d.get("reasons") == ["only a repository owner, member or collaborator may claim "
                             "(your association is NONE)", "the issue is closed",
                             "it is already assigned to @b, @c", "it carries the label `S-parked`",
                         "it carries the label `S-deferred`",
                         "it has an open linked pull request, #9"])

    # Release.
    chk("release by the assignee unassigns",
        decide("/release", "a", st(assignees=["a", "b"])) == {"action": "unassign", "login": "a"})
    chk("release ignores labels and PRs",
        decide("/release", "a", st(assignees=["a"], labels=["S-held"],
                                   prs=[{"number": 1, "state": "OPEN", "repo": R}]))["action"]
        == "unassign")
    d = decide("/release", "a", st(assignees=["b"]))
    chk("release by a non-assignee refuses, naming the assignee",
        d["action"] == "refuse" and d.get("reasons") == ["it is assigned to @b, not to you"]
        and d["comment"].startswith("@a `/release` refused"))
    d = decide("/release", "a", st())
    chk("release with no assignee refuses", d.get("reasons") == ["it has no assignee"])

    # The assignment is read back.
    chk("an accepted assignee posts nothing", assign_outcome("a", ["a"]) is None)
    chk("a dropped assignee is reported", "@a" in (assign_outcome("a", []) or ""))

    # The GraphQL node shape parse_state reads.
    node = {"state": "CLOSED", "assignees": {"nodes": [{"login": "b"}]},
            "labels": {"nodes": [{"name": "S-held"}]},
            "closedByPullRequestsReferences": {"nodes": [
                {"number": 5, "state": "OPEN", "repository": {"nameWithOwner": R}}]}}
    chk("parse_state reads the query's shape",
        parse_state(R, node) == {"repo": R, "state": "CLOSED", "assignees": ["b"],
                                 "labels": ["S-held"],
                                 "linked_prs": [{"number": 5, "state": "OPEN", "repo": R}]})
    chk("the query asks for closed PRs and the fields parse_state reads",
        all(s in QUERY for s in ("includeClosedPrs:true", "closedByPullRequestsReferences",
                                 "nameWithOwner", "assignees", "labels", "state")))
    # RFC-0149 D3 amendment: `/claim <session name>` names the board's Owner.
    chk("`/claim nros 118` names `nros 118`", claim_name("/claim nros 118") == "nros 118")
    chk("a bare `/claim` names nobody", claim_name("/claim") == "" and claim_name("") == "")
    chk("only the command's line is the name",
        claim_name("/claim  nros 118 \nand a note") == "nros 118")
    chk("`/release` and other text name nobody",
        claim_name("/release nros 118") == "" and claim_name("hi /claim x") == "")
    chk("`/claim nros 118` still decides on the command alone",
        decide("/claim nros 118", "a", st(), "MEMBER") == {"action": "assign", "login": "a"})
    import tempfile as _tf
    with _tf.NamedTemporaryFile("r+", suffix=".out") as fh:
        old = os.environ.get("GITHUB_OUTPUT")
        os.environ["GITHUB_OUTPUT"] = fh.name
        try:
            report_outcome("assign", "nros 118")
        finally:
            if old is None:
                del os.environ["GITHUB_OUTPUT"]
            else:
                os.environ["GITHUB_OUTPUT"] = old
        chk("the outcome reaches $GITHUB_OUTPUT", fh.read() == "outcome=assign\nowner=nros 118\n")

    if fails:
        for f in fails:
            print(f"issue-claim self-test FAIL: {f}", file=sys.stderr)
        return 1
    if not quiet:
        print("issue-claim self-test OK")
    return 0


def main(argv: list[str]) -> int:
    import argparse

    p = argparse.ArgumentParser(description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    g = p.add_mutually_exclusive_group(required=True)
    g.add_argument("--self-test", action="store_true")
    g.add_argument("--gate", action="store_true")
    g.add_argument("--decide", metavar="STATE.json")
    g.add_argument("--run", action="store_true")
    p.add_argument("--repo")
    p.add_argument("--issue", type=int)
    p.add_argument("--comment-id", type=int)
    a = p.parse_args(argv)

    if a.self_test:
        return self_test()
    # Always, not only behind the flag: a negative control nobody runs decays
    # into a comment, and a claim bot whose rules are wrong must not assign.
    if self_test(quiet=True):
        return 1
    if a.gate:
        print(f"issue-claim OK: {len(ROLES.no_claim)} hold labels, commands {', '.join(COMMANDS)}")
        return 0
    if a.decide:
        with open(a.decide, encoding="utf-8") as f:
            doc = json.load(f)
        print(json.dumps(decide(doc["body"], doc["actor"], doc["state"],
                                doc.get("association", "")), indent=2))
        return 0
    if not (a.repo and a.issue and a.comment_id):
        p.error("--run needs --repo, --issue and --comment-id")
    body = os.environ.get("COMMENT_BODY", "")
    actor = os.environ.get("COMMENT_AUTHOR", "")
    if not actor:
        p.error("COMMENT_AUTHOR is not set")
    return run(a.repo, a.issue, a.comment_id, body, actor,
               os.environ.get("COMMENT_ASSOCIATION", ""))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
