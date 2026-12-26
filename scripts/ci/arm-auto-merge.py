#!/usr/bin/env python3
"""Arm auto-merge on, and enqueue, pull requests that are ready (`automation.yml` `arm`).

Runs on three events, and asks the same questions on each:

  workflow_run   `gate` finished green for a pull request: look at the open
                 pull request(s) whose head is the commit `gate` judged.
  schedule       every 10 minutes: look at every open pull request. This is
                 what arms a pull request readied from a draft, since readying
                 starts no `gate` run.
  dispatch       job=enqueue: the same sweep, by hand.

None of them is `pull_request_target`. GitHub restricts that trigger on public
repositories by default (2026-12-02), every run of the old `arm` job failed at
startup, and the maintainer ruled to move off it rather than change the policy.
A `workflow_run` or `schedule` run checks out the DEFAULT branch, so this
script is main's copy and no pull request code runs here.

For each pull request, in this order:

  1. A draft, or one already in the merge queue: nothing to do.
  2. Pinned to a commit (workflow_run) and the head has moved past it:
     nothing to do; that commit's own `gate` run decides.
  3. Not armed:
       - labelled `no-auto-merge`: not armed (the per-PR opt-out);
       - removed from the merge queue for any reason but `merged` since its
         last push or ready-for-review: not armed, so an ejected pull request
         is not re-queued at the same head every 10 minutes. A push, or
         marking it ready again, re-arms it;
       - the TRUST RULE (unchanged from the `pull_request_target` job):
         `author_association` is OWNER, MEMBER or COLLABORATOR, and when the
         repository variable AUTO_MERGE_AUTHORS is set, the author is in it.
         CONTRIBUTOR is refused: GitHub gives it to anyone who has had a
         commit merged, so it is a history, not a permission. An unknown
         association fails closed.
     Otherwise it is armed, with the queue App's token.
  4. GitHub #7496 (tracking #7493, user ruling 2026-12-22): a pull request
     that needs a full-gate record (`full_gate_record.needs_record`: every diff
     that is not docs-only) and has no counted green one for its head is not
     armed. A counted record is a FULL gate from a host other than the
     author's (user ruling 2026-12-23): a targeted verdict does not arm, and
     neither does a record from a host an `Assisted-by` trailer of the pull
     request names. Docs-only is `gate-tier.py`'s answer, the classifier
     `gate.yml`'s `changes` job asks. One already armed is DISARMED, because GitHub enqueues an armed
     pull request by itself once it is CLEAN, so not enqueueing it would not
     hold it. A gate host's record arms it at the next sweep. If the records
     cannot be read, it is held: the rule fails closed.
  5. Armed (now or before), not queued, and `mergeStateStatus` CLEAN:
     enqueued, pinned to the head it read (`expectedHeadOid`).

Every decision prints why, so "why was my pull request not armed?" has an
answer in the run log.

Disarming with `gh pr merge --disable-auto` does NOT stick: the next sweep
re-arms a trusted, ready pull request. Opt out with the `no-auto-merge` label
or by making it a draft.

`plan()` is a pure function of one pull request's state, so every case is
tested offline. `--run` is the only mode that touches the network.

  arm-auto-merge.py --run --repo OWNER/NAME [--head-sha SHA] [--dry-run]
                    (reads AUTO_MERGE_AUTHORS and GH_TOKEN from the environment)
  arm-auto-merge.py --plan STATE.json   print the plan for a state (offline)
  arm-auto-merge.py --gate              (rule `arm-auto-merge` of `just check workflow-lint`)
  arm-auto-merge.py --self-test         the cases alone; every mode runs them first
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import time
from datetime import datetime, timedelta, timezone
from typing import Any

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import full_gate_record

# What a pull request that needs no record carries (and the self-test's default).
NO_RECORD_NEEDED = {"needed": False, "verdict": "none", "why": "", "lines": []}

# The three values that mean access to THIS repository. Anything else,
# including an absent value, is not armed: the rule fails closed.
TRUSTED_ASSOCIATIONS = ("OWNER", "MEMBER", "COLLABORATOR")
OPT_OUT_LABEL = "no-auto-merge"
# Timeline events after which an earlier merge-queue removal no longer holds.
RESET_EVENTS = ("PullRequestCommit", "HeadRefForcePushedEvent", "ReadyForReviewEvent")

QUERY = """
query($o:String!,$r:String!,$n:Int!){repository(owner:$o,name:$r){pullRequest(number:$n){
  id number isDraft headRefOid isInMergeQueue mergeStateStatus
  authorAssociation isCrossRepository author{login}
  labels(first:50){nodes{name}}
  autoMergeRequest{enabledAt}
  timelineItems(last:50,itemTypes:[PULL_REQUEST_COMMIT,HEAD_REF_FORCE_PUSHED_EVENT,
                                   READY_FOR_REVIEW_EVENT,REMOVED_FROM_MERGE_QUEUE_EVENT]){
    nodes{__typename ... on RemovedFromMergeQueueEvent{reason}}}
}}}
"""

ENQUEUE = (
    "mutation($id:ID!,$sha:GitObjectID!){enqueuePullRequest(input:"
    "{pullRequestId:$id,expectedHeadOid:$sha}){mergeQueueEntry{position}}}"
)

NOT_A_REJECTION = (
    "This is not a rejection. CI still runs and the pull request is "
    "still mergeable; a maintainer arms it by hand after reading it."
)


def ejected_since_reset(timeline: list[dict[str, Any]]) -> str | None:
    """The reason of a merge-queue removal (other than `merged`) after the last
    push or ready-for-review, or None. The timeline is oldest first."""
    reason = None
    for item in timeline:
        kind = item.get("__typename")
        if kind in RESET_EVENTS:
            reason = None
        elif kind == "RemovedFromMergeQueueEvent":
            r = (item.get("reason") or "unknown").lower()
            if r != "merged":
                reason = r
    return reason


def trust(pr: dict[str, Any], allowlist: str) -> tuple[bool, list[str]]:
    """The trust rule. Returns (arm, the lines that explain it)."""
    assoc = pr.get("association") or ""
    author = pr.get("author") or ""
    ok = True
    lines = []
    if assoc not in TRUSTED_ASSOCIATIONS:
        lines.append(
            f"not arming — author_association is '{assoc}', not "
            f"{'/'.join(TRUSTED_ASSOCIATIONS)}"
        )
        ok = False
    names = [a.strip() for a in allowlist.split(",") if a.strip()]
    if names and author not in names:
        lines.append(f"not arming — '{author}' is not in AUTO_MERGE_AUTHORS")
        ok = False
    return ok, lines


def plan(pr: dict[str, Any], allowlist: str = "", head_sha: str = "") -> dict[str, Any]:
    """What to do for one pull request:
    {"arm": bool, "enqueue": bool, "disarm": bool, "lines": [...]}."""
    out: dict[str, Any] = {"arm": False, "enqueue": False, "disarm": False, "lines": []}
    say = out["lines"].append
    if pr["draft"]:
        say("nothing to do — a draft")
        return out
    if pr["queued"]:
        say("nothing to do — already in the merge queue")
        return out
    if head_sha and pr["head"] != head_sha:
        say(
            "nothing to do — its head moved past the commit gate judged; "
            "that commit's own run decides"
        )
        return out
    armed = pr["armed"]
    # GitHub #7496 -- before arming, and before an armed one can be enqueued.
    gate = pr.get("gate") or NO_RECORD_NEEDED
    for line in gate.get("lines", []):
        say(line)
    if gate["needed"] and gate["verdict"] != "green":
        if armed:
            say(f"disarming — {gate['why']}; a gate host's full-gate record re-arms it")
            out["disarm"] = True
        else:
            say(f"not arming — {gate['why']}; a gate host's full-gate record arms it")
        return out
    if gate["needed"]:
        say(f"full gate recorded — {gate['why']}")
    if not armed:
        if OPT_OUT_LABEL in pr["labels"]:
            say(f"not arming — labelled `{OPT_OUT_LABEL}`")
            return out
        if pr.get("ejected"):
            say(
                f"not arming — removed from the merge queue ({pr['ejected']}) since its last "
                "push or ready-for-review; a push or marking it ready re-arms it, "
                "or a maintainer arms it by hand"
            )
            return out
        ok, why = trust(pr, allowlist)
        for line in why:
            say(line)
        if not ok:
            say(NOT_A_REJECTION)
            return out
        say("arming — the author already has write access to this repository")
        out["arm"] = True
    if pr["state"] == "CLEAN":
        out["enqueue"] = True
    else:
        say(
            f"not enqueued — mergeStateStatus is {pr['state']}, not CLEAN; "
            "GitHub enqueues an armed pull request itself once it is"
        )
    return out


# ---------------------------------------------------------------------------
# network


def gh(args: list[str], check: bool = True) -> subprocess.CompletedProcess[str]:
    r = subprocess.run(["gh", *args], capture_output=True, text=True, check=False)
    if check and r.returncode != 0:
        raise RuntimeError(f"gh {' '.join(args[:3])}: {r.stderr.strip()}")
    return r


def parse_state(node: dict[str, Any]) -> dict[str, Any]:
    return {
        "id": node["id"],
        "number": node["number"],
        "draft": node["isDraft"],
        "head": node["headRefOid"],
        "queued": node["isInMergeQueue"],
        "state": node["mergeStateStatus"],
        "association": node.get("authorAssociation") or "",
        "author": (node.get("author") or {}).get("login", ""),
        "fork": node["isCrossRepository"],
        "labels": [x["name"] for x in node["labels"]["nodes"]],
        "armed": node["autoMergeRequest"] is not None,
        "ejected": ejected_since_reset(node["timelineItems"]["nodes"]),
    }


def fetch_state(repo: str, n: int) -> dict[str, Any]:
    owner, name = repo.split("/", 1)
    out = gh(
        [
            "api",
            "graphql",
            "-f",
            f"query={QUERY}",
            "-f",
            f"o={owner}",
            "-f",
            f"r={name}",
            "-F",
            f"n={n}",
        ]
    ).stdout
    return parse_state(json.loads(out)["data"]["repository"]["pullRequest"])


def fetch_settled(repo: str, n: int) -> dict[str, Any]:
    # `mergeStateStatus` is computed lazily and reads UNKNOWN for a while
    # after a check completes or auto-merge changes, so ask again a few times.
    pr = fetch_state(repo, n)
    for _ in range(5):
        if pr["state"] != "UNKNOWN" or pr["draft"] or pr["queued"]:
            break
        time.sleep(10)
        pr = fetch_state(repo, n)
    return pr


# One review or comment, as `full_gate_record.counted` reads it.
POST_FIELDS = (
    '.[] | {body: (.body // ""), assoc: .author_association, '
    "login: .user.login, at: (.submitted_at // .created_at)}"
)


def disarm_comment(why: str) -> str:
    """The one comment posted when a pull request is disarmed: why, and the
    record that clears it (GitHub #7496)."""
    return (
        "Auto-merge was turned off on this pull request: it changes more than "
        "documentation, so it needs a gate host's full-gate record before it is "
        f"queued. What the queue automation found: {why}.\n\n"
        "A gate host clears it by posting its verdict with this block (the format "
        "is on #7494), for the current head or a clean rebase of it. The next "
        "sweep arms it again within 10 minutes:\n\n"
        "```\n<!-- nros-full-gate v1\nverdict: green\nhead: <sha>\nbase: <main sha>\n"
        "tree: <merge tree sha>\npatch-id: <git patch-id --stable>\nscope: full\n"
        "host: <gate host>\nsession: <gate session URL>\nran: <UTC, ...Z>\n-->\n```\n\n"
        "A record from the session that wrote this pull request does not count. "
        "Tracking: #7493."
    )


def json_lines(text: str) -> list[dict[str, Any]]:
    """`gh api --paginate --jq '.[] | {...}'` output: one JSON object a line."""
    return [json.loads(line) for line in text.splitlines() if line.strip()]


class GateFacts:
    """What `full_gate_record` needs from GitHub, per run: the current main,
    and each record base's distance from it, read once."""

    def __init__(self, repo: str, allowlist: str):
        self.repo = repo
        self.allowlist = allowlist
        self._main: str | None = None
        self._window: dict[str, bool] = {}
        self._tier = full_gate_record._gate_tier()
        self._included = self._tier.included_markdown()

    def main(self) -> str:
        if self._main is None:
            self._main = gh(
                ["api", f"repos/{self.repo}/commits/main", "--jq", ".sha"]
            ).stdout.strip()
        return self._main

    def base_in_window(self, base: str) -> bool:
        if base not in self._window:
            ok = False
            r = gh(
                [
                    "api",
                    f"repos/{self.repo}/compare/{base}...{self.main()}",
                    "--jq",
                    "[.status, .ahead_by, .base_commit.commit.committer.date] | @tsv",
                ],
                check=False,
            )
            if r.returncode == 0:
                status, ahead, date = r.stdout.strip().split("\t")
                when = datetime.fromisoformat(date.replace("Z", "+00:00"))
                age = datetime.now(timezone.utc) - when
                ok = (
                    status in ("ahead", "identical")
                    and int(ahead) <= full_gate_record.WINDOW_COMMITS
                    and age <= timedelta(hours=full_gate_record.WINDOW_HOURS)
                )
            self._window[base] = ok
        return self._window[base]

    def _url(self, kind: str, n: int) -> str:
        return (
            f"repos/{self.repo}/"
            + ("pulls" if kind == "reviews" else "issues")
            + f"/{n}/{kind}"
        )

    def of(self, pr: dict[str, Any]) -> dict[str, Any]:
        """The pull request's gate: whether it needs a record, and what the
        counted records say for its head. Any read that fails holds it."""
        n = pr["number"]
        try:
            paths = self._tier.pull_request_paths(self.repo, str(n))
            needed, why = full_gate_record.needs_record(paths, self._included)
            if not needed:
                return {"needed": False, "verdict": "none", "why": why, "lines": [why]}
            posts = [
                {
                    "body": x["body"],
                    "association": x["assoc"],
                    "author": x["login"],
                    "at": x["at"],
                }
                for kind in ("reviews", "comments")
                for x in json_lines(
                    gh(
                        ["api", "--paginate", self._url(kind, n), "--jq", POST_FIELDS]
                    ).stdout
                )
            ]
            posts.sort(key=lambda x: x["at"] or "")
            messages = [
                x["m"]
                for x in json_lines(
                    gh(
                        [
                            "api",
                            "--paginate",
                            f"repos/{self.repo}/pulls/{n}/commits",
                            "--jq",
                            ".[] | {m: .commit.message}",
                        ]
                    ).stdout
                )
            ]
            diff = gh(
                [
                    "api",
                    f"repos/{self.repo}/pulls/{n}",
                    "-H",
                    "Accept: application/vnd.github.diff",
                ]
            ).stdout
            pid = subprocess.run(
                ["git", "patch-id", "--stable"],
                input=diff,
                capture_output=True,
                text=True,
                check=True,
            ).stdout.split()
        except (RuntimeError, subprocess.CalledProcessError, KeyError, ValueError) as e:
            return {
                "needed": True,
                "verdict": "none",
                "why": f"its full-gate records could not be read ({e})",
                "lines": [],
            }
        records, lines = full_gate_record.counted(
            posts,
            lambda post: trust(post, self.allowlist)[0],
            full_gate_record.trailers(messages),
            full_gate_record.author_hosts(messages),
        )
        verdict, why = full_gate_record.decide(
            records, pr["head"], pid[0] if pid else "", self.base_in_window
        )
        return {"needed": True, "verdict": verdict, "why": why, "lines": lines}


def permission_refused(text: str) -> bool:
    return "Resource not accessible by integration" in text


def indent(text: str) -> None:
    for line in text.strip().splitlines():
        print(f"  {line}")


def run(repo: str, allowlist: str, head_sha: str, dry_run: bool = False) -> int:
    if head_sha:
        out = gh(
            [
                "api",
                f"repos/{repo}/commits/{head_sha}/pulls",
                "--jq",
                '.[] | select(.state == "open") | .number',
            ],
            check=False,
        )
        if out.returncode != 0:
            print(f"::warning::could not list the pull requests for {head_sha}")
            return 0
    else:
        out = gh(
            [
                "pr",
                "list",
                "--repo",
                repo,
                "--state",
                "open",
                "--limit",
                "200",
                "--json",
                "number",
                "--jq",
                ".[].number",
            ]
        )
    numbers = [int(x) for x in out.stdout.split()]
    if not numbers:
        print("no open pull request to look at")
        return 0
    facts = GateFacts(repo, allowlist)
    for n in numbers:
        try:
            pr = fetch_settled(repo, n)
        except RuntimeError as e:
            print(f"::warning::#{n}: could not read its state: {e}")
            continue
        print(
            f"#{n}: author={pr['author']} association={pr['association']} "
            f"fork={str(pr['fork']).lower()} state={pr['state']} "
            f"armed={str(pr['armed']).lower()} queued={str(pr['queued']).lower()} "
            f"draft={str(pr['draft']).lower()} head={pr['head']}"
        )
        p = plan(pr, allowlist, head_sha)
        # GitHub #7496 -- the gate facts cost about six API calls, so they are
        # read only for a pull request this run would arm or enqueue, or one
        # already armed (GitHub enqueues it by itself once it is CLEAN).
        if (
            p["arm"]
            or p["enqueue"]
            or (pr["armed"] and not pr["draft"] and not pr["queued"])
        ):
            pr["gate"] = facts.of(pr)
            p = plan(pr, allowlist, head_sha)
        for line in p["lines"]:
            print(f"  {line}")
        if dry_run:
            if p["arm"] or p["enqueue"] or p["disarm"]:
                acts = ("disarm", "arm", "enqueue")
                print(f"  dry run: would {' and '.join(k for k in acts if p[k])}")
            continue
        if p["disarm"]:
            r = gh(
                ["pr", "merge", str(n), "--repo", repo, "--disable-auto"], check=False
            )
            indent(r.stdout + r.stderr)
            if r.returncode == 0:
                print(f"  disarmed #{n}")
                c = gh(
                    [
                        "pr",
                        "comment",
                        str(n),
                        "--repo",
                        repo,
                        "--body",
                        disarm_comment(pr["gate"]["why"]),
                    ],
                    check=False,
                )
                if c.returncode != 0:
                    print(f"::warning::disarmed #{n} but could not say why on it")
            elif permission_refused(r.stdout + r.stderr):
                print(
                    f"::error::the queue App lacks the permission to disarm #{n} "
                    "(it needs Contents and Pull requests: write; issue 1338)"
                )
                return 1
            else:
                print(
                    f"::warning::could not disarm #{n}; GitHub may enqueue it ungated"
                )
            continue
        if p["arm"]:
            # `--rebase` names the method for a repository without a queue;
            # with one, GitHub owns the method and `gh` says so on stderr while
            # arming correctly. Already-armed is not an error either.
            r = gh(
                ["pr", "merge", str(n), "--repo", repo, "--auto", "--rebase"],
                check=False,
            )
            indent(r.stdout + r.stderr)
            if r.returncode == 0:
                print(f"  armed #{n}")
            elif permission_refused(r.stdout + r.stderr):
                # Issue 1338: a permission refusal is this job unable to do its
                # work for every pull request, not a state of this one.
                print(
                    f"::error::the queue App lacks the permission to arm #{n} "
                    "(it needs Contents and Pull requests: write; issue 1338)"
                )
                return 1
            else:
                # A state to report (closed, conflicting, a race), never a red
                # mark beside the pull request's real `CI` check.
                print(f"::warning::could not arm auto-merge on #{n}")
                continue
            # Arming a pull request whose checks are green may enqueue it at
            # once; read it again rather than enqueue it twice.
            try:
                pr = fetch_settled(repo, n)
            except RuntimeError as e:
                print(f"::warning::#{n}: could not re-read its state: {e}")
                continue
            if pr["queued"]:
                print("  GitHub queued it on arming")
                continue
            if head_sha and pr["head"] != head_sha:
                print("  its head moved while arming; that commit's own run decides")
                continue
            if pr["state"] != "CLEAN":
                print(
                    f"  not enqueued — mergeStateStatus is {pr['state']} after arming"
                )
                continue
        if not p["enqueue"]:
            continue
        r = gh(
            [
                "api",
                "graphql",
                "-f",
                f"query={ENQUEUE}",
                "-f",
                f"id={pr['id']}",
                "-f",
                f"sha={pr['head']}",
            ],
            check=False,
        )
        indent(r.stdout + r.stderr)
        if r.returncode == 0:
            print(f"  enqueued #{n}")
        elif permission_refused(r.stdout + r.stderr):
            print(
                f"::error::the queue App lacks the permission to enqueue #{n} "
                "(it needs Merge queues: write)"
            )
            return 1
        else:
            # A race with a push, a conflict, or a human who enqueued it a
            # moment earlier.
            print(f"::warning::could not enqueue #{n}")
    return 0


# ---------------------------------------------------------------------------
# self-test: every refusal, every action, the parsing


def self_test(quiet: bool = False) -> int:
    fails: list[str] = []

    def chk(name: str, ok: bool) -> None:
        if not ok:
            fails.append(name)

    def pr(**kw: Any) -> dict[str, Any]:
        base = {
            "id": "PR_x",
            "number": 1,
            "draft": False,
            "head": "a" * 40,
            "queued": False,
            "state": "CLEAN",
            "association": "MEMBER",
            "author": "alice",
            "fork": False,
            "labels": [],
            "armed": False,
            "ejected": None,
        }
        base.update(kw)
        return base

    def acts(p: dict[str, Any]) -> tuple[bool, bool]:
        return p["arm"], p["enqueue"]

    chk(
        "a trusted, clean, unarmed pull request is armed and enqueued",
        acts(plan(pr())) == (True, True),
    )
    for assoc in TRUSTED_ASSOCIATIONS:
        chk(f"{assoc} is trusted", plan(pr(association=assoc))["arm"])
    for assoc in (
        "CONTRIBUTOR",
        "FIRST_TIME_CONTRIBUTOR",
        "FIRST_TIMER",
        "NONE",
        "",
        "MANNEQUIN",
    ):
        p = plan(pr(association=assoc))
        chk(
            f"{assoc or 'no association'} is not armed and not enqueued",
            acts(p) == (False, False)
            and any("author_association" in x for x in p["lines"])
            and NOT_A_REJECTION in p["lines"],
        )
    chk("a draft is left alone", acts(plan(pr(draft=True))) == (False, False))
    chk(
        "a draft is left alone even when armed",
        acts(plan(pr(draft=True, armed=True))) == (False, False),
    )
    chk(
        "a queued pull request is left alone",
        acts(plan(pr(queued=True, armed=True))) == (False, False),
    )
    p = plan(pr(labels=["bug", OPT_OUT_LABEL]))
    chk(
        "the opt-out label is not armed",
        acts(p) == (False, False) and any(OPT_OUT_LABEL in x for x in p["lines"]),
    )
    chk(
        "an armed pull request with the opt-out label is still enqueued (a human armed it)",
        acts(plan(pr(labels=[OPT_OUT_LABEL], armed=True))) == (False, True),
    )
    p = plan(pr(), allowlist="bot-a, bot-b")
    chk(
        "AUTO_MERGE_AUTHORS set and the author absent: not armed",
        acts(p) == (False, False)
        and any("AUTO_MERGE_AUTHORS" in x for x in p["lines"]),
    )
    chk(
        "AUTO_MERGE_AUTHORS set and the author listed: armed",
        plan(pr(author="bot-b"), allowlist="bot-a, bot-b")["arm"],
    )
    p = plan(pr(association="NONE", author="x"), allowlist="bot-a")
    chk(
        "both trust failures are named", sum("not arming" in x for x in p["lines"]) == 2
    )
    chk(
        "a fork from a member is armed (the fork is reported, not tested)",
        plan(pr(fork=True))["arm"],
    )
    chk(
        "an armed, clean pull request is enqueued without re-arming",
        acts(plan(pr(armed=True))) == (False, True),
    )
    for state in ("BLOCKED", "BEHIND", "DIRTY", "UNSTABLE", "UNKNOWN", "HAS_HOOKS"):
        chk(
            f"{state}: armed but not enqueued",
            acts(plan(pr(state=state))) == (True, False),
        )
    chk(
        "pinned to a commit the head moved past: nothing",
        acts(plan(pr(), head_sha="b" * 40)) == (False, False),
    )
    chk(
        "pinned to the head: armed and enqueued",
        acts(plan(pr(), head_sha="a" * 40)) == (True, True),
    )
    p = plan(pr(ejected="failed_checks"))
    chk(
        "ejected since the last push: not re-armed",
        acts(p) == (False, False) and any("failed_checks" in x for x in p["lines"]),
    )
    chk(
        "ejected but armed by a human since: enqueued",
        acts(plan(pr(ejected="failed_checks", armed=True))) == (False, True),
    )

    rm = lambda r: {"__typename": "RemovedFromMergeQueueEvent", "reason": r}
    commit = {"__typename": "PullRequestCommit"}
    chk("no timeline: not ejected", ejected_since_reset([]) is None)
    chk(
        "ejection after the last commit holds",
        ejected_since_reset([commit, rm("FAILED_CHECKS")]) == "failed_checks",
    )
    chk(
        "a commit after the ejection clears it",
        ejected_since_reset([rm("failed_checks"), commit]) is None,
    )
    chk(
        "ready-for-review after the ejection clears it",
        ejected_since_reset([rm("manual"), {"__typename": "ReadyForReviewEvent"}])
        is None,
    )
    chk(
        "a force-push after the ejection clears it",
        ejected_since_reset([rm("manual"), {"__typename": "HeadRefForcePushedEvent"}])
        is None,
    )
    chk(
        "a merged removal is not an ejection",
        ejected_since_reset([commit, rm("merged")]) is None,
    )
    chk(
        "a later merged removal does not hide an ejection",
        ejected_since_reset([commit, rm("failed_checks"), rm("merged")])
        == "failed_checks",
    )

    node = {
        "id": "PR_1",
        "number": 7,
        "isDraft": False,
        "headRefOid": "c" * 40,
        "isInMergeQueue": False,
        "mergeStateStatus": "CLEAN",
        "authorAssociation": "OWNER",
        "isCrossRepository": True,
        "author": {"login": "o"},
        "labels": {"nodes": [{"name": OPT_OUT_LABEL}]},
        "autoMergeRequest": {"enabledAt": "t"},
        "timelineItems": {"nodes": [commit, rm("manual")]},
    }
    s = parse_state(node)
    chk(
        "parse_state reads every field plan() uses",
        s["number"] == 7
        and s["armed"]
        and s["fork"]
        and s["labels"] == [OPT_OUT_LABEL]
        and s["association"] == "OWNER"
        and s["author"] == "o"
        and s["ejected"] == "manual",
    )
    s = parse_state(
        {**node, "author": None, "authorAssociation": None, "autoMergeRequest": None}
    )
    chk(
        "a deleted author and no association parse and fail closed",
        s["author"] == "" and not s["armed"] and not plan({**s, "labels": []})["arm"],
    )
    chk(
        "the query asks for every field parse_state reads",
        all(
            f in QUERY
            for f in (
                "isDraft",
                "headRefOid",
                "isInMergeQueue",
                "mergeStateStatus",
                "authorAssociation",
                "isCrossRepository",
                "labels",
                "autoMergeRequest",
                "REMOVED_FROM_MERGE_QUEUE_EVENT",
                "PULL_REQUEST_COMMIT",
                "HEAD_REF_FORCE_PUSHED_EVENT",
                "READY_FOR_REVIEW_EVENT",
            )
        ),
    )
    chk("the enqueue pins the head it read", "expectedHeadOid" in ENQUEUE)

    # GitHub #7496 -- a pull request that needs a full-gate record.
    def gated(verdict: str, needed: bool = True, why: str = "why") -> dict[str, Any]:
        return {"needed": needed, "verdict": verdict, "why": why, "lines": []}

    for v in ("none", "red"):
        p = plan(pr(gate=gated(v)))
        chk(
            f"{v}: an unarmed pull request is neither armed nor enqueued",
            acts(p) == (False, False),
        )
        chk(f"{v}: it says why, and what arms it", "not arming — why" in p["lines"][-1])
        p = plan(pr(gate=gated(v), armed=True))
        chk(
            f"{v}: an armed pull request is disarmed, not enqueued",
            p["disarm"] and not p["enqueue"],
        )
    p = plan(pr(gate=gated("green", why="green full gate by 175")))
    chk("a green record arms and enqueues", acts(p) == (True, True) and not p["disarm"])
    chk("it says the gate it found", any("full gate recorded" in x for x in p["lines"]))
    p = plan(pr(gate=gated("green"), armed=True))
    chk(
        "an armed pull request with a green record is enqueued",
        p["enqueue"] and not p["disarm"],
    )
    chk(
        "no record needed: as before",
        acts(plan(pr(gate=gated("none", needed=False)))) == (True, True),
    )
    chk("no gate key: as before", acts(plan(pr())) == (True, True))
    p = plan(pr(gate=gated("green"), association="CONTRIBUTOR"))
    chk("a green record does not override the trust rule", not p["arm"])
    p = plan(pr(gate=gated("none"), draft=True))
    chk("a draft is still nothing to do", acts(p) == (False, False) and not p["disarm"])
    p = plan(pr(gate=gated("none"), armed=True, queued=True))
    chk(
        "an entry already in the merge queue is never touched",
        acts(p) == (False, False) and not p["disarm"],
    )
    p = plan(pr(gate=gated("green", why="green full gate by 243"), armed=True))
    chk(
        "a pull request armed by hand on a recorded verdict is kept and enqueued",
        p["enqueue"] and not p["disarm"] and not p["arm"],
    )
    c = disarm_comment("no full-gate record")
    chk(
        "the disarm comment says why and shows the clearing record",
        "no full-gate record" in c and "<!-- nros-full-gate v1" in c and "#7494" in c,
    )
    p = plan(
        pr(
            gate={
                "needed": True,
                "verdict": "none",
                "why": "could not be read",
                "lines": ["x"],
            }
        )
    )
    chk(
        "unreadable records hold it, and their lines are printed",
        not p["arm"] and p["lines"][0] == "x",
    )

    if fails:
        for f in fails:
            print(f"arm-auto-merge self-test FAIL: {f}", file=sys.stderr)
        return 1
    if not quiet:
        print("arm-auto-merge self-test OK")
    return 0


def main(argv: list[str]) -> int:
    import argparse

    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    g = p.add_mutually_exclusive_group(required=True)
    g.add_argument("--self-test", action="store_true")
    g.add_argument("--gate", action="store_true")
    g.add_argument("--plan", metavar="STATE.json")
    g.add_argument("--run", action="store_true")
    p.add_argument("--repo")
    p.add_argument("--head-sha", default="")
    p.add_argument(
        "--dry-run",
        action="store_true",
        help="with --run: read and plan, change nothing",
    )
    a = p.parse_args(argv)

    if a.self_test:
        return self_test()
    # Always, not only behind the flag: a bot whose rules are wrong must not arm.
    if self_test(quiet=True):
        return 1
    if a.gate:
        print(
            f"arm-auto-merge OK: trusted {', '.join(TRUSTED_ASSOCIATIONS)}; "
            f"opt-out label `{OPT_OUT_LABEL}`"
        )
        return 0
    if a.plan:
        with open(a.plan, encoding="utf-8") as f:
            doc = json.load(f)
        print(
            json.dumps(
                plan(doc["pr"], doc.get("allowlist", ""), doc.get("head_sha", "")),
                indent=2,
            )
        )
        return 0
    if not a.repo:
        p.error("--run needs --repo")
    return run(a.repo, os.environ.get("AUTO_MERGE_AUTHORS", ""), a.head_sha, a.dry_run)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
