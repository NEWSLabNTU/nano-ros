#!/usr/bin/env python3
"""Read the full-gate records on a pull request (GitHub #7494, tracking #7493).

A gate host that runs the full gate on a pull request writes one block in the
review or comment it posts with its verdict (the format agreed on #7494):

    <!-- nros-full-gate v1
    verdict: green            green | red | void
    head: <sha>               the head gated
    base: <sha>               the main commit it was merged onto
    tree: <sha>               the tree of that merge
    patch-id: <hex>           the head's own diff, `git patch-id --stable`
    scope: full               full | targeted (with `covers: <head>`)
    host: 175
    session: https://claude.ai/code/session_...
    ran: 2026-12-22T07:40:00Z
    -->

plus the optional keys `merge`, `covers`, `extras`, `excepted`, `attributed`,
`batch` and `count`. A batch gate posts one record per pull request.

The queue automation (`arm-auto-merge.py`) arms a core change only when a
counted record says green for it. This module says which records count, and
what they decide for one head: `decide`.

WHERE TRUST COMES FROM, AND ITS LIMITS

Every agent, and the user, posts as the same GitHub account, so the account
cannot tell a gate host from any other session. What is checked:

  1. author association: the review or comment comes from an author the arm
     job's trust rule accepts. This keeps out an outside contributor and
     nothing more;
  2. not self-gated: a record whose `session` is a `Claude-Session:` trailer
     of any commit in the pull request was written by the session that wrote
     the change, and does not count. A record with no `session` does not
     count either. Nor does one from the author's HOST (user ruling
     2026-12-23): a record whose `host` names a host an `Assisted-by: Claude
     Code (nros <host> session)` trailer of the pull request names;
  3. full, never targeted (user ruling 2026-12-23): a `targeted` green does
     not arm, whatever it covers. A targeted `red` still blocks;
  4. the commit: a record counts for the current head, or for an older head
     with the same patch-id whose base is within WINDOW_COMMITS commits or
     WINDOW_HOURS hours of current main (a clean rebase keeps its gate; past
     the window, re-gate).

It is an attestation, not a proof: any session can type the block, and
nothing on GitHub shows a gate ran. It stops an accident, a pull request
readied before its gate ran, which is what put an ungated core change in the
queue twice. It does not stop a session that misreports.

  full_gate_record.py --emit --merge SHA --head SHA --verdict green --host 175 \\
                      --session URL [--scope targeted --covers SHA] [--extras ...]
                      [--excepted ...] [--attributed ...] [--batch ...] [--count ...]
                                    print the block for a gate a host ran (#7497);
                                    --merge may be a batch's chain of merges
  Run it from a checkout's scripts/ci, or extract scripts/ whole first
  (`git archive origin/main scripts | tar -x`): it loads gate-tier.py and scripts/lib.
  full_gate_record.py --census --repo OWNER/NAME --since 2026-12-22T10:29:00Z
                                    how many records the gate hosts posted since a
                                    time, per host, and how many blocks did not
                                    parse: whether the hosts are ready for #7496
  full_gate_record.py --self-test   the cases alone
  full_gate_record.py --gate        rule `full-gate-record` of `just check workflow-lint`
"""

from __future__ import annotations

import re
import sys
from dataclasses import dataclass
from typing import Any

# The marker that opens a block, and the version this reader knows.
MARKER = "nros-full-gate"
VERSION = "v1"
REQUIRED = (
    "verdict",
    "head",
    "base",
    "tree",
    "patch-id",
    "scope",
    "host",
    "session",
    "ran",
)
OPTIONAL = ("merge", "covers", "extras", "excepted", "attributed", "batch", "count")
VERDICTS = ("green", "red", "void")
SCOPES = ("full", "targeted")
EXTRAS = ("green", "red", "none")
# How far behind current main a record's base may be for a rebased head with
# the same patch-id to keep its gate (243's window, 175's base-age limit).
WINDOW_COMMITS = 50
WINDOW_HOURS = 72

_BLOCK = re.compile(
    r"<!--\s*" + re.escape(MARKER) + r"\s+(\S+)\s*\n(.*?)-->", re.DOTALL
)
_COMMENT = re.compile(r"\s+#\s.*$")
_HEX40 = re.compile(r"[0-9a-f]{40}")
_PATCH_ID = re.compile(r"[0-9a-f]{40}")
_SESSION = re.compile(r"https://claude\.ai/code/session_[A-Za-z0-9]+")
_RAN = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z")
_TRAILER = re.compile(r"^Claude-Session:\s*(\S+)\s*$", re.MULTILINE)
# GitHub #7496 (user ruling 2026-12-23): the host a commit was written on.
_HOST_TRAILER = re.compile(
    r"^Assisted-by:\s*Claude Code \((?:nros\s+)?(\S+?)(?:\s+session)?\)\s*$",
    re.MULTILINE,
)


@dataclass(frozen=True)
class Record:
    """One well-formed block. Optional keys are "" when absent."""

    verdict: str
    head: str
    base: str
    tree: str
    patch_id: str
    scope: str
    host: str
    session: str
    ran: str
    merge: str = ""
    covers: str = ""
    extras: str = "none"
    excepted: str = ""
    attributed: str = ""
    batch: str = ""
    count: str = ""


def parse(text: str) -> tuple[list[Record], list[str]]:
    """Every block in `text`: the well-formed records, and one line per block
    that is not (missing or malformed key, unknown version). Unknown keys are
    ignored, so a later version can add keys; ` # ...` ends a value."""
    records: list[Record] = []
    problems: list[str] = []
    for m in _BLOCK.finditer(text):
        version, body = m.group(1), m.group(2)
        if version != VERSION:
            problems.append(
                f"ignored — a `{MARKER} {version}` block; this reader knows {VERSION}"
            )
            continue
        kv: dict[str, str] = {}
        for line in body.splitlines():
            key, sep, value = line.partition(":")
            if sep:
                kv.setdefault(key.strip(), _COMMENT.sub("", value).strip())
        missing = [k for k in REQUIRED if not kv.get(k)]
        if missing:
            problems.append(f"ignored — a block missing {', '.join(missing)}")
            continue
        bad = []
        for k, allowed in (("verdict", VERDICTS), ("scope", SCOPES)):
            if kv[k] not in allowed:
                bad.append(f"{k} `{kv[k]}`")
        if kv.get("extras") and kv["extras"] not in EXTRAS:
            bad.append(f"extras `{kv['extras']}`")
        for k in ("head", "base", "tree", "merge", "covers"):
            if kv.get(k) and not _HEX40.fullmatch(kv[k]):
                bad.append(f"{k} `{kv[k]}`")
        if not _PATCH_ID.fullmatch(kv["patch-id"]):
            bad.append(f"patch-id `{kv['patch-id']}`")
        if kv["scope"] == "targeted" and not kv.get("covers"):
            bad.append("scope `targeted` with no `covers`")
        if not _SESSION.fullmatch(kv["session"]):
            bad.append(f"session `{kv['session']}`")
        if not _RAN.fullmatch(kv["ran"]):
            bad.append(f"ran `{kv['ran']}`")
        if bad:
            problems.append(f"ignored — a block with a malformed {', '.join(bad)}")
            continue
        fields = {k.replace("-", "_"): kv[k] for k in REQUIRED}
        fields.update({k: kv[k] for k in OPTIONAL if kv.get(k)})
        records.append(Record(**fields))
    return records, problems


def trailers(messages: list[str]) -> set[str]:
    """The `Claude-Session:` trailers of the pull request's commits."""
    out: set[str] = set()
    for msg in messages:
        out.update(_TRAILER.findall(msg))
    return out


def author_hosts(messages: list[str]) -> set[str]:
    """The hosts the pull request's commits were written on, from their
    `Assisted-by: Claude Code (nros <host> session)` trailers."""
    out: set[str] = set()
    for msg in messages:
        out.update(_HOST_TRAILER.findall(msg))
    return out


def _host(h: str) -> str:
    """A host as a record or a trailer names it, compared without `nros`."""
    return h.removeprefix("nros").strip()


def counted(
    posts: list[dict[str, Any]],
    authors_trusted,
    sessions: set[str],
    hosts: set[str] = frozenset(),
) -> tuple[list[Record], list[str]]:
    """The records that count, from `posts` (each `{"body", "association",
    "author"}`, oldest first), and why each other one does not.
    `authors_trusted(post)` is the arm job's trust rule; `sessions` the pull
    request's `Claude-Session:` trailers; `hosts` the hosts its commits were
    written on ([`author_hosts`])."""
    hosts = {_host(h) for h in hosts}
    out: list[Record] = []
    lines: list[str] = []
    for post in posts:
        records, problems = parse(post.get("body") or "")
        lines.extend(problems)
        if not records:
            continue
        if not authors_trusted(post):
            lines.extend(
                f"not counted — the {r.host} record at {r.head[:10]} is from an untrusted author"
                for r in records
            )
            continue
        for r in records:
            if r.session in sessions:
                lines.append(
                    f"not counted — the {r.host} record at {r.head[:10]} is self-gated: its "
                    f"session wrote a commit of this pull request"
                )
            elif _host(r.host) in hosts:
                lines.append(
                    f"not counted — the {r.host} record at {r.head[:10]} is from the author's "
                    f"host: a full gate has to come from another host"
                )
            else:
                out.append(r)
    return out, lines


def decide(
    records: list[Record], head: str, patch_id: str, base_in_window
) -> tuple[str, str]:
    """What the counted `records` (oldest first) say for the pull request's
    `head`, whose patch-id is `patch_id`: `("green" | "red" | "none", why)`.

    A record matches by head, or by patch-id when `base_in_window(base)` says
    its base is behind current main by at most the window. Newest first: a
    `void` is skipped, and so is a `red` attributed to main; any other `red`
    blocks, targeted or full; a `targeted` green is skipped (user ruling
    2026-12-23: only a full gate arms); a full `green` arms. So a red is
    cleared only by a newer full green."""

    def matches(r: Record) -> bool:
        return r.head == head or (r.patch_id == patch_id and base_in_window(r.base))

    matching = [r for r in records if matches(r)]
    for r in reversed(matching):
        how = "at this head" if r.head == head else f"at {r.head[:10]}, same patch"
        if r.verdict == "void":
            continue
        if r.verdict == "red":
            if r.attributed.startswith("main"):
                continue
            return "red", f"red full gate by {r.host} {how} ({r.ran})"
        if r.scope == "targeted":
            continue
        note = f"; excepted {r.excepted}" if r.excepted else ""
        return "green", f"green {r.scope} gate by {r.host} {how} ({r.ran}){note}"
    others = sorted({r.head[:10] for r in records if r not in matching})
    if others:
        return "none", (
            f"no full-gate record matches head {head[:10]} or its patch within the window; "
            f"records name {', '.join(others)}"
        )
    return "none", "no full-gate record"


# GitHub #7497 -- the block a gate host writes.


def format_block(fields: dict[str, str]) -> str:
    """The block for `fields` (the keys of REQUIRED and any of OPTIONAL, with
    `patch-id` spelled so). Refuses a block `parse` would not read back, so a
    host never posts a record that does not count."""
    keys = [k for k in REQUIRED] + [k for k in OPTIONAL if fields.get(k)]
    text = (
        f"<!-- {MARKER} {VERSION}\n"
        + "".join(f"{k}: {fields[k]}\n" for k in keys)
        + "-->"
    )
    records, problems = parse(text)
    if problems or len(records) != 1:
        raise ValueError("; ".join(problems) or "the block does not read back")
    return text


def _git(*args: str, stdin: str | None = None) -> str:
    import subprocess

    return subprocess.run(
        ["git", *args], input=stdin, capture_output=True, text=True, check=True
    ).stdout.strip()


def merged_chain(merge: str) -> tuple[str, list[str], list[str]]:
    """The main commit a gate's `merge` was built on, the heads merged on the
    way, and the commits passed on the first-parent path. A host builds a
    batch as a chain: main, then a merge of each pull request in turn,
    sometimes with a resolution commit between (142, on #7494). So `merge`'s
    first parents are walked down to the first commit on origin/main; every
    second parent passed is a head the gate ran.

    The first member of a batch may not be merged at all: when it is already
    based on main, the host fast-forwards to it, and its head is then ON the
    first-parent path rather than a second parent of anything (175, on #7701).
    The path is returned so the caller can accept such a head."""
    heads: list[str] = []
    path: list[str] = []
    at = merge
    while not _git_ok("merge-base", "--is-ancestor", at, "origin/main"):
        path.append(at)
        parents = _git("rev-list", "--parents", "-n", "1", at).split()[1:]
        if not parents:
            raise ValueError(f"{merge[:10]} reaches no commit of origin/main")
        heads.extend(parents[1:])
        at = parents[0]
    return at, heads, path


def _git_ok(*args: str) -> bool:
    import subprocess

    return (
        subprocess.run(["git", *args], capture_output=True, check=False).returncode == 0
    )


def gated_facts(merge: str, head: str) -> dict[str, str]:
    """What git says about a gate run on `merge` for the pull request's
    `head`: the base (the main commit the merge, or the chain of merges of a
    batch, was built on; for a host that ran the head itself, `merge == head`,
    the head's merge-base with origin/main), the tree it ran, and the head's
    patch-id against the base."""
    merge = _git("rev-parse", f"{merge}^{{commit}}")
    head = _git("rev-parse", f"{head}^{{commit}}")
    if merge == head:
        base = _git("merge-base", head, "origin/main")
    else:
        base, heads, path = merged_chain(merge)
        if head not in heads and head not in path:
            raise ValueError(
                f"{head[:10]} is not merged in {merge[:10]}: the chain onto main "
                f"{base[:10]} merges {', '.join(h[:10] for h in heads) or 'nothing'}"
            )
    # The one bounded spelling for a read of old trees (issue 2442): a gate
    # host's clone is a full one, and a partial clone says so instead of
    # fetching object by object.
    from pathlib import Path

    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from lib.git_history import history_git, history_objects_unreadable, tree_present

    cwd = Path.cwd()
    mb = _git("merge-base", base, head)
    if history_objects_unreadable(cwd) and not (
        tree_present(cwd, mb) and tree_present(cwd, head)
    ):
        raise ValueError(
            f"the trees of {mb[:10]} and {head[:10]} are not in this clone"
        )
    diff = history_git(cwd, "diff", mb, head).stdout
    patch = _git("patch-id", "--stable", stdin=diff + "\n").split()
    if not patch:
        raise ValueError(f"{head[:10]} changes nothing against {base[:10]}")
    return {
        "head": head,
        "base": base,
        "tree": _git("rev-parse", f"{merge}^{{tree}}"),
        "patch-id": patch[0],
        **({"merge": merge} if merge != head else {}),
    }


def pr_messages(base: str, head: str) -> list[str]:
    """The commit messages of the pull request: merge-base(base, head)..head."""
    out = _git("log", "--format=%B%x00", f"{_git('merge-base', base, head)}..{head}")
    return [m for m in out.split("\0") if m.strip()]


def refuse_self_gated(verdict: str, session: str, messages: list[str]) -> str | None:
    """Why a host must not print this record, or None: a green from the
    session that wrote a commit of the pull request would not count anyway,
    so the helper refuses it at the source."""
    if verdict == "green" and session in trailers(messages):
        return (
            f"refusing: {session} wrote a commit of this pull request "
            "(its Claude-Session trailer), so its green would be self-gated; "
            "another gate host has to gate it"
        )
    return None


def refuse_author_host(verdict: str, host: str, messages: list[str]) -> str | None:
    """Why a host must not print this record, or None: a green from the host
    a commit of the pull request was written on would not count."""
    if verdict == "green" and _host(host) in {_host(h) for h in author_hosts(messages)}:
        return (
            f"refusing: a commit of this pull request was written on host {host} "
            "(its Assisted-by trailer), so its green would not count; "
            "another gate host has to gate it"
        )
    return None


# GitHub #7496 -- are the hosts writing records?


def census(posts: list[dict[str, Any]]) -> dict[str, Any]:
    """Over `posts` (`{"body", "pr"}`): the records that parse, per host and
    verdict, the pull requests they name, and the blocks that do not parse.
    A verdict posted with no block at all cannot be told from any other
    comment, so it is not counted; the hosts' own logs answer that."""
    hosts: dict[str, dict[str, int]] = {}
    prs: set[int] = set()
    bad: list[str] = []
    for post in posts:
        records, problems = parse(post.get("body") or "")
        for r in records:
            per = hosts.setdefault(r.host, {})
            per[r.verdict] = per.get(r.verdict, 0) + 1
            prs.add(post["pr"])
        bad.extend(f"#{post['pr']}: {p}" for p in problems)
    return {"hosts": hosts, "prs": sorted(prs), "malformed": bad}


def fetch_posts_since(repo: str, since: str) -> list[dict[str, Any]]:
    """Every review and issue comment on a pull request since `since`."""
    import json
    import subprocess

    def gh(args: list[str]) -> str:
        return subprocess.run(
            ["gh", *args], capture_output=True, text=True, check=True
        ).stdout

    out: list[dict[str, Any]] = []
    for line in gh(
        [
            "api",
            "--paginate",
            f"repos/{repo}/issues/comments?since={since}&per_page=100",
            "--jq",
            '.[] | select(.html_url | test("/pull/")) | {pr: (.issue_url | split("/") | last | tonumber), body}',
        ]
    ).splitlines():
        out.append(json.loads(line))
    numbers = gh(
        [
            "pr",
            "list",
            "--repo",
            repo,
            "--state",
            "all",
            "--limit",
            "300",
            "--search",
            f"updated:>={since[:10]}",
            "--json",
            "number",
            "--jq",
            ".[].number",
        ]
    ).split()
    for n in numbers:
        for line in gh(
            [
                "api",
                "--paginate",
                f"repos/{repo}/pulls/{n}/reviews",
                "--jq",
                f'.[] | select(.submitted_at >= "{since}") | {{pr: {n}, body}}',
            ]
        ).splitlines():
            out.append(json.loads(line))
    return out


# GitHub #7495 -- which pull requests need a record at all.


NEEDS_SCRIPTS = (
    "full_gate_record.py runs from a checkout's scripts/ci: it loads gate-tier.py "
    "beside it and scripts/lib. Without a current checkout, extract scripts/ whole: "
    "git archive origin/main scripts | tar -x -C <dir>"
)


def _gate_tier():
    """`scripts/ci/gate-tier.py`, the classifier `just ci gate` picks its tier
    with (GL-0159), loaded by path: its name is not a module name."""
    import importlib.util
    from pathlib import Path

    path = Path(__file__).resolve().parent / "gate-tier.py"
    if not path.is_file():
        sys.exit(f"{path} is missing. {NEEDS_SCRIPTS}")
    spec = importlib.util.spec_from_file_location("gate_tier", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def needs_record(paths: list[str], included: set[str]) -> tuple[bool, str]:
    """Whether a pull request changing `paths` needs a full-gate record before
    the queue automation arms it, and why. Every diff that is not docs-only
    does: the same split `just ci gate` makes (`gate-tier.py`, the user's
    2026-11-14 ruling), so the two can never disagree. `included` is the
    Markdown that Rust source reads, which makes a page an input."""
    tier, why = _gate_tier().tier(paths, included)
    if tier == "docs":
        return False, f"docs-only ({why}): no full-gate record needed"
    return True, f"not docs-only ({why}): a full-gate record is needed"


# ---------------------------------------------------------------------------


def _self_test_chain(chk) -> None:
    """`gated_facts` over a real batch chain in a scratch repository: a first
    member the host fast-forwarded to (on the first-parent path), a second
    member merged on top, and a head the chain never reached."""
    import os
    import subprocess
    import tempfile

    sys.path.insert(
        0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib")
    )
    from git_hook_env import nros_clear_inherited_git_env

    nros_clear_inherited_git_env()
    here = os.getcwd()
    with tempfile.TemporaryDirectory(prefix="full-gate-record-") as d:

        def g(*a: str) -> str:
            return subprocess.run(
                [
                    "git",
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                    *a,
                ],
                cwd=d,
                capture_output=True,
                text=True,
                check=True,
            ).stdout.strip()

        def commit(name: str) -> str:
            with open(os.path.join(d, name), "w") as f:
                f.write(name + "\n")
            g("add", name)
            g("commit", "-q", "-m", name)
            return g("rev-parse", "HEAD")

        g("init", "-q", "-b", "main")
        main = commit("base")
        g("update-ref", "refs/remotes/origin/main", main)
        first = commit("first-member")
        g("checkout", "-q", "-b", "second", main)
        second = commit("second-member")
        g("checkout", "-q", "-b", "stray", main)
        stray = commit("stray")
        g("checkout", "-q", "main")
        g("merge", "-q", "--no-ff", "--no-edit", "second")
        merge = g("rev-parse", "HEAD")
        os.chdir(d)
        try:
            base, heads, path = merged_chain(merge)
            chk("a batch chain ends at main", base == main)
            chk("a merged member is a second parent", heads == [second])
            chk("a fast-forwarded member is on the path", first in path)
            for name, h in (("fast-forwarded", first), ("merged", second)):
                try:
                    chk(
                        f"the {name} member's record names the chain's base",
                        gated_facts(merge, h)["base"] == main,
                    )
                except ValueError as e:
                    chk(f"the {name} member is accepted ({e})", False)
            try:
                gated_facts(merge, stray)
                chk("a head the chain never reached is refused", False)
            except ValueError:
                pass
        finally:
            os.chdir(here)


def self_test(quiet: bool = False) -> int:
    fails: list[str] = []

    def chk(name: str, ok: bool) -> None:
        if not ok:
            fails.append(name)

    head, old, base, tree, pid = "a" * 40, "c" * 40, "e" * 40, "b" * 40, "f" * 40
    me = "https://claude.ai/code/session_01Author"
    gate = "https://claude.ai/code/session_01Gate"

    def block(**kw: str) -> str:
        fields = {
            "verdict": "green",
            "head": head,
            "base": base,
            "tree": tree,
            "patch-id": pid,
            "scope": "full",
            "host": "175",
            "session": gate,
            "ran": "2026-12-22T07:40:00Z",
        }
        fields.update(kw)
        body = "".join(f"{k}: {v}\n" for k, v in fields.items() if v is not None)
        return f"Gate verdict.\n<!-- {MARKER} {VERSION}\n{body}-->\n"

    def one(**kw: str) -> Record:
        recs, probs = parse(block(**kw))
        assert recs and not probs, probs
        return recs[0]

    recs, probs = parse(block())
    chk("a well-formed block parses", len(recs) == 1 and not probs)
    chk(
        "its fields are read",
        recs and recs[0].host == "175" and recs[0].patch_id == pid,
    )
    chk(
        "an absent optional key reads as its default", recs and recs[0].extras == "none"
    )
    recs, probs = parse(block(extra="later key"))
    chk("an unknown key is ignored", len(recs) == 1 and not probs)
    recs, _ = parse(block(verdict="green   # green | red | void"))
    chk("a trailing ` # ` comment ends a value", recs and recs[0].verdict == "green")
    r = one(excepted="#7483", attributed="main #7483", verdict="red")
    chk(
        "a `#` inside a value is kept",
        r.excepted == "#7483" and r.attributed == "main #7483",
    )
    for k in REQUIRED:
        recs, probs = parse(block(**{k: ""}))
        chk(f"a block missing `{k}` is ignored, named", not recs and k in probs[0])
    for k, v in (
        ("verdict", "Green"),
        ("scope", "partial"),
        ("extras", "maybe"),
        ("head", "abc"),
        ("base", "Z" * 40),
        ("merge", "123"),
        ("patch-id", "nope"),
        ("session", "session_01Gate"),
        ("ran", "2026-12-22 07:40"),
    ):
        recs, probs = parse(block(**{k: v}))
        chk(f"a malformed `{k}` is ignored, named", not recs and k in probs[0])
    recs, probs = parse(block(scope="targeted"))
    chk(
        "a targeted record with no `covers` is ignored",
        not recs and "covers" in probs[0],
    )
    recs, probs = parse(block().replace(f"{MARKER} {VERSION}", f"{MARKER} v9"))
    chk("an unknown version is ignored, named", not recs and "v9" in probs[0])
    chk("text with no block is nothing", parse("LGTM") == ([], []))
    recs, _ = parse(block() + block(verdict="red"))
    chk("two blocks in one post are two records", len(recs) == 2)

    chk(
        "trailers are read from commit messages",
        trailers([f"fix\n\nClaude-Session: {me}\n", "docs"]) == {me},
    )

    trusted = lambda p: p.get("association") in ("OWNER", "MEMBER", "COLLABORATOR")

    def post(text: str, assoc: str = "OWNER") -> dict[str, Any]:
        return {"body": text, "association": assoc, "author": "x"}

    recs, lines = counted([post(block())], trusted, {me})
    chk("a trusted record from another session counts", len(recs) == 1 and not lines)
    recs, lines = counted([post(block(session=me))], trusted, {me})
    chk("a self-gated record does not count", not recs and "self-gated" in lines[0])
    recs, lines = counted([post(block(), "CONTRIBUTOR")], trusted, {me})
    chk(
        "an untrusted author's record does not count",
        not recs and "untrusted" in lines[0],
    )
    chk(
        "an author's host is read from its Assisted-by trailer",
        author_hosts(["x\n\nAssisted-by: Claude Code (nros 118 session)\n"]) == {"118"},
    )
    recs, lines = counted([post(block(host="118"))], trusted, set(), {"118"})
    chk(
        "a record from the author's host does not count",
        not recs and "author's host" in lines[0],
    )
    recs, lines = counted([post(block(host="175"))], trusted, set(), {"118"})
    chk("a record from another host counts", len(recs) == 1)
    chk(
        "the helper refuses a green from the author's host",
        refuse_author_host("green", "118", ["Assisted-by: Claude Code (nros 118 session)"])
        is not None
        and refuse_author_host("green", "175", ["Assisted-by: Claude Code (nros 118 session)"])
        is None,
    )
    recs, lines = counted([post(block(head="xyz"))], trusted, set())
    chk("a malformed block is logged", not recs and "malformed" in lines[0])

    near = lambda b: True
    far = lambda b: False
    green, red = one(), one(verdict="red")
    rebased = one(head=old)
    other_patch = one(head=old, **{"patch-id": "9" * 40})
    void = one(verdict="void")
    mains = one(verdict="red", attributed="main #7483")
    targeted = one(scope="targeted", covers=head)
    orphan = one(scope="targeted", covers=old)

    def v(records: list[Record], window=near) -> str:
        return decide(records, head, pid, window)[0]

    chk("no record is none", v([]) == "none")
    chk("green at the head is green", v([green]) == "green")
    chk(
        "a rebased head with its patch, base in the window, is green",
        v([rebased]) == "green",
    )
    chk("the same past the window is none", v([rebased], far) == "none")
    verdict, why = decide([other_patch], head, pid, near)
    chk("another patch is none, naming its head", verdict == "none" and old[:10] in why)
    chk("red at the head is red", v([red]) == "red")
    chk("a red after a green blocks", v([green, red]) == "red")
    chk("a green after a red clears", v([red, green]) == "green")
    chk("a void is skipped", v([green, void]) == "green" and v([void]) == "none")
    chk("a red attributed to main is skipped", v([green, mains]) == "green")
    chk(
        "a targeted green after a full green leaves that full green deciding",
        v([green, targeted]) == "green",
    )
    chk("a targeted green alone is none", v([targeted]) == "none")
    chk("a targeted green covering the head alone is none", v([targeted]) == "none")
    chk("a targeted green over no full green is skipped", v([orphan]) == "none")
    chk("a targeted green does not clear a red", v([green, red, targeted]) == "red")
    chk(
        "a targeted red blocks",
        v([green, one(verdict="red", scope="targeted", covers=head)]) == "red",
    )
    _, why = decide([one(excepted="#7483")], head, pid, near)
    chk("an exception is named in the reason", "#7483" in why)

    need = lambda paths, inc=frozenset(): needs_record(paths, set(inc))[0]
    chk("a docs-only diff needs no record", not need(["book/src/a.md", "docs/x.md"]))
    chk("a Rust change needs one", need(["packages/core/nros-node/src/lib.rs"]))
    chk("a script change needs one", need(["scripts/ci/x.py"]))
    chk("docs plus code needs one", need(["book/src/a.md", "cmake/x.cmake"]))
    chk("a page Rust reads is an input", need(["book/src/a.md"], {"book/src/a.md"}))
    chk("an empty diff needs one", need([]))

    fields = {
        "verdict": "green",
        "head": head,
        "base": base,
        "tree": tree,
        "patch-id": pid,
        "scope": "full",
        "host": "243",
        "session": gate,
        "ran": "2026-12-22T07:40:00Z",
        "batch": f"7424@{head} 7430@{old}",
    }
    recs, probs = parse(format_block(fields))
    chk(
        "an emitted block reads back as the record",
        len(recs) == 1 and not probs and recs[0].batch,
    )
    c = census(
        [
            {"pr": 1, "body": block()},
            {"pr": 2, "body": block(host="142", verdict="red") + block(host="142")},
            {"pr": 3, "body": block(head="nope")},
            {"pr": 4, "body": "GREEN, no block"},
        ]
    )
    chk(
        "the census counts records per host and verdict",
        c["hosts"] == {"175": {"green": 1}, "142": {"red": 1, "green": 1}},
    )
    chk("it names the pull requests with a record", c["prs"] == [1, 2])
    chk(
        "it lists the blocks that do not parse",
        len(c["malformed"]) == 1 and c["malformed"][0].startswith("#3:"),
    )

    mine = [f"fix\n\nClaude-Session: {gate}\n"]
    chk(
        "a green from the change's own session is refused",
        refuse_self_gated("green", gate, mine),
    )
    chk("a red from it is not", refuse_self_gated("red", gate, mine) is None)
    chk(
        "a green from another session is not",
        refuse_self_gated("green", me, mine) is None,
    )
    _self_test_chain(chk)

    try:
        format_block({**fields, "verdict": "GREEN"})
        chk("an emitted block that would not count is refused", False)
    except ValueError:
        pass

    if fails:
        for f in fails:
            print(f"full-gate-record self-test FAIL: {f}", file=sys.stderr)
        return 1
    if not quiet:
        print("full-gate-record self-test: all cases pass")
    return 0


def main(argv: list[str]) -> int:
    import argparse

    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    g = p.add_mutually_exclusive_group(required=True)
    g.add_argument("--self-test", action="store_true")
    g.add_argument("--gate", action="store_true")
    g.add_argument("--emit", action="store_true")
    g.add_argument("--census", action="store_true")
    p.add_argument("--repo")
    p.add_argument("--since", help="with --census: UTC, ...Z")
    p.add_argument(
        "--merge", help="the commit the gate ran (the merge onto main, or the head)"
    )
    p.add_argument("--head", help="the pull request's head")
    p.add_argument("--verdict", choices=VERDICTS)
    p.add_argument("--scope", choices=SCOPES, default="full")
    p.add_argument("--host")
    p.add_argument("--session")
    p.add_argument("--ran", help="UTC, ...Z (default: now)")
    for k in ("covers", "extras", "excepted", "attributed", "batch", "count"):
        p.add_argument(f"--{k}", default="")
    a = p.parse_args(argv)
    if a.self_test:
        return self_test()
    if self_test(quiet=True):
        return 1
    if a.census:
        if not (a.repo and a.since):
            p.error("--census needs --repo and --since")
        c = census(fetch_posts_since(a.repo, a.since))
        total = sum(sum(v.values()) for v in c["hosts"].values())
        print(
            f"since {a.since}: {total} record(s) that parse, on {len(c['prs'])} pull request(s)"
        )
        for host, verdicts in sorted(c["hosts"].items()):
            print(
                f"  host {host}: "
                + ", ".join(f"{n} {v}" for v, n in sorted(verdicts.items()))
            )
        print(f"  {len(c['malformed'])} block(s) that do not parse")
        for line in c["malformed"]:
            print(f"    {line}")
        return 0
    if a.emit:
        from datetime import datetime, timezone

        need = [
            k
            for k in ("merge", "head", "verdict", "host", "session")
            if not getattr(a, k)
        ]
        if need:
            p.error(f"--emit needs --{', --'.join(need)}")
        try:
            fields = gated_facts(a.merge, a.head)
        except ValueError as e:
            print(f"full_gate_record --emit: {e}", file=sys.stderr)
            return 1
        messages = pr_messages(fields["base"], fields["head"])
        why = refuse_self_gated(a.verdict, a.session, messages) or refuse_author_host(
            a.verdict, a.host, messages
        )
        if why:
            print(why, file=sys.stderr)
            return 2
        fields.update(
            verdict=a.verdict,
            scope=a.scope,
            host=a.host,
            session=a.session,
            ran=a.ran or datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        )
        fields.update(
            {
                k: getattr(a, k)
                for k in (
                    "covers",
                    "extras",
                    "excepted",
                    "attributed",
                    "batch",
                    "count",
                )
                if getattr(a, k)
            }
        )
        print(format_block(fields))
        return 0
    print(
        f"full-gate-record OK: `{MARKER} {VERSION}` blocks, keys {', '.join(REQUIRED)}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
