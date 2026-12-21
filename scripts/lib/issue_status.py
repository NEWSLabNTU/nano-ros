"""Resolve an issue reference to its status: the ONE lookup every gate asks.

Issue 1092: two RMW gates accepted "names an issue" as a deferral, and checked
the NAME only — a regex for four digits, or truthiness of an `issue =` field.
an id with no file (9999), `issue 0776` (resolved and archived) and
`issue = "banana"` were all accepted, so the exception mechanism that lets a
real gap sit on the fast line could hold a gap nobody was tracking. A
deferral is only a deferral while the issue it names is OPEN; this is the one
place that question is answered.

TWO SPELLINGS, ONE ANSWER (phase-596 W11f)

Issues are moving from `docs/issues/NNNN-*.md` to GitHub issues. During and
after the move a reference is one of:

  `issue 0776`            an OLD id. If `docs/issues/MIGRATED.jsonl` maps it
                          ({"old": "0776", "number": N, "title": ...}), it IS
                          GitHub issue N and is answered as one. Otherwise its
                          file's `status:` answers, as before the move.
  `issue #N`, or the      a GitHub issue of this repository. Answered from the
  full issues URL         issues mirror: `issues.jsonl` on the `issues-mirror`
                          branch, read through git (no API call, no token).

A bare `#N` is NOT an issue reference: GitHub numbers issues and pull requests
from one sequence, so `#5229` may be either. Where a deferral must name an
issue, `deferral()` refuses it and says how to write it.

THREE OUTCOMES, NOT TWO (issue 1043)

A GitHub reference needs the mirror. When it cannot be read (offline, no
branch yet), the answer is `UNVERIFIED`, never a guess: `why_not_open()`
records it in the `nros_check_skip` ledger and lets the gate go on, the same
NOT VERIFIED every other gate reports for a missing precondition.

Seven gates once answered this privately, each with its own regex and its own
idea of an archived file; they all call this module now. Do not add an eighth:
`self_test()` runs on every `just check issue-resolver`.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import repo_identity  # noqa: E402

# An OLD-id deferral in prose: `issue NNNN` / `issue-NNNN`, case-insensitive.
# Deliberately the same narrow shape `check-prose-issue-refs` uses: a bare
# four-digit number is a port, a size or a year far more often than an issue.
# A `#` before a LEADING ZERO is the old spelling too (`issue #0288`): GitHub
# never writes a number with one.
OLD_REF = re.compile(r"\bissues?[ -]?#?(0\d{3}|\d{4})\b", re.I)
# A GitHub issue in prose: `issue #N`. The word is what tells it from a PR.
NEW_REF = re.compile(r"\bissues?\s+#([1-9]\d*)\b", re.I)
# The issues URL. The repository is captured so another repository's issue
# is refused rather than read as ours.
URL_REF = re.compile(r"https?://github\.com/([\w.-]+/[\w.-]+)/issues/(\d+)\b")
# A `#N` that is none of the above: ambiguous between an issue and a PR.
BARE_HASH = re.compile(r"(?<![\w/&#])#(\d+)\b")
# Every spelling, in one pass, in text order.
ISSUE_REF = re.compile(
    r"\bissues?\s+#(?P<new>[1-9]\d*)\b"
    r"|\bissues?[ -]?#?(?P<old>0\d{3}|\d{4})\b"
    r"|https?://github\.com/(?P<repo>[\w.-]+/[\w.-]+)/issues/(?P<url>\d+)\b",
    re.I,
)

MIGRATED = os.path.join("docs", "issues", "MIGRATED.jsonl")
MIRROR_BRANCH = "issues-mirror"
MIRROR_FILE = "issues.jsonl"
MIRROR_REF = f"refs/remotes/origin/{MIRROR_BRANCH}"
# The mirror's keys (#5234 W11c). Line 1 is a header object carrying
# `"mirror": <schema>`; every other line is one issue, `state` "OPEN"/"CLOSED".
KEY_HEADER = "mirror"
KEY_NUMBER = "number"
KEY_STATE = "state"

UNVERIFIED = "unverified"

_DIRS = (
    os.path.join("docs", "issues"),
    os.path.join("docs", "issues", "archived"),
)
_FM = re.compile(r"^---\n(.*?)\n---", re.S)
_STATUS = re.compile(r"^status:\s*[\"']?([A-Za-z_-]+)", re.M)


# ---------------------------------------------------------------------------
# references


def canonical(ref) -> str | None:
    """`"0776"` for an old id, `"#5300"` for a GitHub issue, None otherwise.

    Accepts what callers hold: an int or digit string (an OLD id, the only
    thing a bare number has ever meant here), `"#N"` (a structured field may
    hold one: the field says it is an issue), `"issue #N"`, `"issue 0776"`
    and the issues URL of THIS repository.
    """
    if isinstance(ref, bool):
        return None
    if isinstance(ref, int):
        return f"{ref:04d}" if ref >= 0 else None
    s = str(ref).strip()
    if s.isdigit():
        return f"{int(s):04d}"
    if s.startswith("#") and s[1:].isdigit():
        return f"#{int(s[1:])}"
    m = ISSUE_REF.fullmatch(s)
    if not m:
        return None
    if m.group("new"):
        return f"#{int(m.group('new'))}"
    if m.group("old"):
        return m.group("old")
    slug = repo_slug()
    if slug and not same_repo(m.group("repo") or "", slug):
        return None
    return f"#{int(m.group('url'))}"


# A repository that MOVED keeps its issue numbers, and GitHub redirects the old
# URL, so a link written before the move still names one of OUR issues. Each entry
# is an old `owner/name`, lowercased; `repo_identity` says where it lives now.
# A move adds the name it leaves behind.
MOVED_FROM = {"newslabntu/nano-ros"}


def _current(slug: str) -> str:
    s = slug.lower()
    return repo_identity.home_slug().lower() if s in MOVED_FROM else s


def same_repo(a: str, b: str) -> bool:
    """True when `owner/name` `a` and `b` are one repository, a move included."""
    return _current(a) == _current(b)


def find_refs(text: str) -> list[str]:
    """Every issue reference in `text`, canonical, in order. A URL to another
    repository's issue is skipped: it is not an issue of ours."""
    out = []
    for m in ISSUE_REF.finditer(text):
        c = canonical(m.group(0))
        if c:
            out.append(c)
    return out


_SLUG: list[str | None] = []


def repo_slug(root: str = ROOT) -> str | None:
    """`owner/name` of `origin`, or `$NROS_ISSUES_REPO`; None when unknown."""
    if os.environ.get("NROS_ISSUES_REPO"):
        return os.environ["NROS_ISSUES_REPO"]
    if not _SLUG:
        url = _git(root, ["remote", "get-url", "origin"])
        m = re.search(r"github\.com[:/]([\w.-]+/[\w.-]+?)(?:\.git)?/?$", url or "")
        _SLUG.append(m.group(1) if m else None)
    return _SLUG[0]


# ---------------------------------------------------------------------------
# sources: the old files, the migration map, the mirror


def _git(root: str, args: list[str], timeout: float = 30) -> str | None:
    from git_hook_env import nros_clear_inherited_git_env

    try:
        p = subprocess.run(["git", "-C", root, *args], capture_output=True, text=True,
                           timeout=timeout, env=nros_clear_inherited_git_env(dict(os.environ)))
    except (OSError, subprocess.TimeoutExpired):
        return None
    return p.stdout if p.returncode == 0 else None


def file_status(old: str, root: str = ROOT) -> str | None:
    """The `status:` of `docs/issues[/archived]/<old>-*.md`, None if no file."""
    prefix = f"{old}-"
    for rel in _DIRS:
        d = os.path.join(root, rel)
        try:
            names = os.listdir(d)
        except FileNotFoundError:
            continue
        for fn in sorted(names):
            if fn.startswith(prefix) and fn.endswith(".md"):
                with open(os.path.join(d, fn), encoding="utf-8") as fh:
                    m = _FM.match(fh.read())
                st = _STATUS.search(m.group(1)) if m else None
                return st.group(1) if st else "unknown"
    return None


_MIGRATED: dict[str, dict[str, int]] = {}


def migrated(root: str = ROOT) -> dict[str, int]:
    """Old id -> GitHub number, from MIGRATED.jsonl; empty before the move."""
    if root not in _MIGRATED:
        out: dict[str, int] = {}
        try:
            with open(os.path.join(root, MIGRATED), encoding="utf-8") as fh:
                for n, line in enumerate(fh, 1):
                    if not line.strip():
                        continue
                    row = json.loads(line)
                    # A tracking issue's line, `{"phase": N, ...}`, and a
                    # work item's, `{"phase": N, "item": "Wn", ...}`, map
                    # no old id: W11e writes them to the same file.
                    if "old" not in row and "phase" in row:
                        continue
                    # `number` is what W11e writes (#5234); `new` was the
                    # draft spelling and is read only as a fallback.
                    old = row.get("old")
                    new = row.get("number", row.get("new"))
                    if not (isinstance(old, str) and re.fullmatch(r"\d{4}", old)
                            and isinstance(new, int) and not isinstance(new, bool)):
                        raise ValueError(f"{MIGRATED}:{n}: want {{\"old\": \"NNNN\", \"number\": N}}, "
                                         f"got {line.strip()}")
                    out[old] = new
        except FileNotFoundError:
            pass
        _MIGRATED[root] = out
    return _MIGRATED[root]


# An old issue FILE named by path: `docs/issues/NNNN-slug.md`, its archived
# twin, or a relative spelling of either (`../issues/NNNN-slug.md`).
_ISSUE_PATH = re.compile(r"(?:^|/)issues/(?:archived/)?(\d{4})-[^/]*\.md$")


def migrated_path(path: str, root: str = ROOT) -> int | None:
    """The GitHub issue an old issue file's PATH now resolves to, or None.

    phase-596 W11f: the doc-link gates (`check-doc-refs`,
    `check-markdown-links`) accept a path into `docs/issues/` whose id
    MIGRATED.jsonl maps, whether or not the file is still in the tree. A
    MIGRATED row is enough: the mirror is not asked, because a link names
    the record the migration wrote, not the issue's current state.
    """
    m = _ISSUE_PATH.search(path.replace(os.sep, "/"))
    return migrated(root).get(m.group(1)) if m else None


_MIRROR: dict[str, dict[int, str] | None] = {}


def mirror_text(root: str = ROOT) -> str | None:
    """`issues.jsonl`: `$NROS_ISSUES_MIRROR` (a file) if set, else the mirror
    branch, fetched once per process; a fetch that fails falls back to the
    last fetched copy. None when neither exists."""
    path = os.environ.get("NROS_ISSUES_MIRROR")
    if path:
        try:
            with open(path, encoding="utf-8") as fh:
                return fh.read()
        except OSError:
            return None
    _git(root, ["fetch", "--quiet", "--no-tags", "origin",
                f"+refs/heads/{MIRROR_BRANCH}:{MIRROR_REF}"])
    return _git(root, ["show", f"{MIRROR_REF}:{MIRROR_FILE}"])


def parse_mirror(text: str) -> dict[int, str]:
    """GitHub number -> `open` / `closed`."""
    out: dict[int, str] = {}
    for n, line in enumerate(text.splitlines(), 1):
        if not line.strip():
            continue
        row = json.loads(line)
        if KEY_HEADER in row:
            continue
        num, state = row.get(KEY_NUMBER), row.get(KEY_STATE)
        if not isinstance(num, int) or not isinstance(state, str):
            raise ValueError(f"{MIRROR_FILE}:{n}: no integer `{KEY_NUMBER}` and string "
                             f"`{KEY_STATE}`")
        out[num] = state.lower()
    return out


def mirror(root: str = ROOT) -> dict[int, str] | None:
    if root not in _MIRROR:
        text = mirror_text(root)
        _MIRROR[root] = parse_mirror(text) if text is not None else None
    return _MIRROR[root]


# ---------------------------------------------------------------------------
# the question


def issue_status(num, root: str = ROOT) -> str | None:
    """The status of the issue `num` names.

    `"open"`, `"resolved"`, `"closed"`, … ; `UNVERIFIED` when it is a GitHub
    issue and the mirror cannot be read; None when `num` names no issue (no
    file, not in the mirror, or not an issue reference at all — the callers
    hold AUTHORED values, and "banana" must read as "no such issue").
    """
    c = canonical(num)
    if c is None:
        return None
    if not c.startswith("#"):
        new = migrated(root).get(c)
        if new is None:
            return file_status(c, root)
        c = f"#{new}"
    states = mirror(root)
    if states is None:
        return UNVERIFIED
    return states.get(int(c[1:]))


def closed_at(num, root: str = ROOT) -> str | None:
    """When the GitHub issue `num` names was closed, as the mirror's ISO-8601
    `closedAt` (`2026-12-17T12:20:14Z`), or None: open, not in the mirror, not
    a GitHub issue, no `closedAt` recorded, or the mirror unreadable.

    A gate holding a FIXED tree against this LIVE mirror can ask whether a
    closure is newer than the tree, which is the question a closed issue in an
    in-flight run's tree really poses (`quarantine.py --check`).
    """
    c = canonical(num)
    if c is None:
        return None
    if not c.startswith("#"):
        new = migrated(root).get(c)
        if new is None:
            return None
        c = f"#{new}"
    if root not in _CLOSED_AT:
        text = mirror_text(root)
        rows: dict[int, str] = {}
        for line in (text or "").splitlines():
            if not line.strip():
                continue
            row = json.loads(line)
            at = row.get("closedAt")
            if isinstance(row.get(KEY_NUMBER), int) and isinstance(at, str):
                rows[row[KEY_NUMBER]] = at
        _CLOSED_AT[root] = rows
    return _CLOSED_AT[root].get(int(c[1:]))


_CLOSED_AT: dict[str, dict[int, str]] = {}

_REPORTED: set[str] = set()


def report_unverified(ref) -> None:
    """Record `ref` as NOT VERIFIED (its mirror could not be read): one line
    per reference per process, in the `nros_check_skip` ledger. A gate that
    asked `issue_status()` and got `UNVERIFIED` calls this and goes on."""
    key = str(ref)
    if key in _REPORTED:
        return
    _REPORTED.add(key)
    import check_skip

    gate = os.environ.get("NROS_GATE_NAME") or os.path.basename(sys.argv[0] or "issue-status")
    check_skip.unverified(gate, f"{ref} is a GitHub issue and the `{MIRROR_BRANCH}` "
                                "mirror could not be read (offline, or not published yet)")


def why_not_open(num, status_of=None):
    """`None` when `num` names an OPEN issue, else the phrase saying why not.

    THE one place a deferral is judged (phase-428 W11). Three RMW gates and
    several authored tables ask this question; before this they each answered
    it themselves, and the versions disagreed — one matched four digits and
    stopped, one tested truthiness. A rule with several implementations is a
    rule with several reaches, which is how issue 1092's `9999` / `0776` /
    `"banana"` all read as tracked.

    An UNVERIFIED answer is recorded as NOT VERIFIED and returns None: the
    gate cannot tell, so it says so in the ledger instead of failing a
    deferral it could not read or passing one silently.
    """
    status_of = issue_status if status_of is None else status_of
    st = status_of(num)
    if st == "open":
        return None
    if st == UNVERIFIED:
        report_unverified(num)
        return None
    return (
        f"is `{st}`" if st else "names no issue (no docs/issues file, and not in the mirror)"
    ) + " — a deferral to an issue nobody holds open is an exemption"


def deferral(why, status_of=None):
    """`(issue ref, None)` when `why` defers to an OPEN issue, else `(None, reason)`.

    For a PROSE deferral, where naming the issue is the whole mechanism — a
    `gap` reason in the parity map. The first reference in the text is the
    deferral. A bare `#N` is refused by name: it may be a pull request.
    """
    m = ISSUE_REF.search(why)
    c = canonical(m.group(0)) if m else None
    if c is None:
        h = BARE_HASH.search(why)
        if h:
            return None, (f"names `#{h.group(1)}`, which may be a pull request; write "
                          f"`issue #{h.group(1)}` or the issue's URL")
        return None, "names no issue"
    bad = why_not_open(c, status_of)
    return (None, f"names issue {c}, which {bad}") if bad else (c, None)


def refused_deferrals(value, status_of=None):
    """`[(id, why not)]` for every id in a STRUCTURED deferral field.

    `value` may be a single id or an iterable of them. Structured rather than
    prose because a REASON legitimately cites resolved issues — history is
    what a reason is made of — while a `defer =` field asserts the work is
    still tracked, and only the second claim is checkable. `None` defers to
    nothing and is always fine. In a structured field `"#N"` is accepted:
    the field itself says it names an issue.
    """
    if value is None:
        return []
    ids = value if isinstance(value, (list, tuple, set)) else [value]
    out = []
    for num in ids:
        bad = why_not_open(num, status_of)
        if bad:
            out.append((num, bad))
    return out


# ---------------------------------------------------------------------------
# self-test: hermetic, on a scratch tree and a scratch mirror


def self_test() -> list[str]:
    import tempfile

    fails: list[str] = []

    def chk(name: str, ok: bool) -> None:
        if not ok:
            fails.append(name)

    saved = {k: os.environ.get(k) for k in ("NROS_ISSUES_MIRROR", "NROS_ISSUES_REPO")}
    os.environ["NROS_ISSUES_REPO"] = "o/n"
    try:
        with tempfile.TemporaryDirectory() as root:
            iss = os.path.join(root, "docs", "issues")
            os.makedirs(os.path.join(iss, "archived"))

            def write(rel: str, text: str) -> None:
                with open(os.path.join(root, rel), "w", encoding="utf-8") as fh:
                    fh.write(text)

            # Paths are joined, never spelled whole: check-doc-refs reads a
            # literal issue path anywhere in the tree as a link.
            d, a = _DIRS
            write(os.path.join(d, "0100-open.md"), "---\nid: 0100\nstatus: open\n---\nbody\n")
            write(os.path.join(a, "0101-done.md"), "---\nstatus: resolved\n---\n")
            write(os.path.join(d, "0102-moved.md"), "---\nstatus: open\n---\n")
            write(os.path.join(d, "0103-moved.md"), "---\nstatus: open\n---\n")
            write(MIGRATED, '{"old": "0102", "number": 900, "title": "a"}\n'
                            '{"phase": 596, "number": 5211, "title": "t"}\n'
                            '{"item": "W11c", "phase": 596, "number": 5300, "title": "w"}\n'
                            '{"old": "0103", "new": 901, "title": "b"}\n')  # the fallback key
            mfile = os.path.join(root, "mirror.jsonl")
            with open(mfile, "w", encoding="utf-8") as fh:
                fh.write('{"mirror": 1, "generatedAt": "2026-12-02T00:00:00Z", '
                         '"repo": "o/n", "count": 3}\n'
                         '{"number": 900, "state": "OPEN", "title": "a"}\n'
                         '{"number": 901, "state": "CLOSED", "title": "b", '
                         '"closedAt": "2026-12-17T12:20:14Z"}\n'
                         '{"number": 902, "state": "OPEN", "title": "c"}\n')
            os.environ["NROS_ISSUES_MIRROR"] = mfile
            _MIGRATED.clear()
            _MIRROR.clear()
            _CLOSED_AT.clear()
            st = lambda n: issue_status(n, root)  # noqa: E731

            # When a closed issue closed, for a gate that holds a fixed tree
            # against this live mirror (`quarantine.py --check`).
            chk("a closed issue's closedAt is read",
                closed_at("#901", root) == "2026-12-17T12:20:14Z")
            chk("an old id migrated to a closed issue reads its closedAt",
                closed_at("issue 0103", root) == "2026-12-17T12:20:14Z")
            chk("an open issue has no closedAt", closed_at("#900", root) is None)
            chk("an issue not in the mirror has no closedAt", closed_at("#999", root) is None)

            # An old issue file's PATH, live, archived or relative (W11f).
            chk("a migrated issue path resolves to its GitHub issue",
                migrated_path(os.path.join(d, "0102-moved.md"), root) == 900
                and migrated_path("../" + os.path.join("issues", "archived", "0103-moved.md"),
                                  root) == 901)
            chk("an unmigrated issue path does not resolve",
                migrated_path(os.path.join(d, "0100-open.md"), root) is None
                and migrated_path(os.path.join("docs", "design", "0102-moved.md"), root) is None)

            # Spellings.
            chk("an int is an old id", canonical(776) == "0776")
            chk("digits are an old id", canonical("776") == "0776")
            chk("#N in a field is a GitHub issue", canonical("#902") == "#902")
            chk("issue #N is a GitHub issue", canonical("issue #902") == "#902")
            chk("issue NNNN is an old id", canonical("issue 0776") == "0776")
            chk("a leading-zero issue #0NNN is an old id", canonical("issue #0288") == "0288")
            chk("issue-NNNN is an old id", canonical("issue-0196") == "0196")
            chk("this repository's URL is a GitHub issue",
                canonical("https://github.com/o/n/issues/902") == "#902")
            chk("another repository's URL is not ours",
                canonical("https://github.com/x/y/issues/902") is None)
            home = repo_identity.home_slug()
            chk("a moved repository is one repository, old name or new",
                same_repo("NEWSLabNTU/nano-ros", home)
                and same_repo(home, "newslabntu/NANO-ROS")
                and not same_repo("NEWSLabNTU/nano-ros-sdk", home))
            for slug in (home, "NEWSLabNTU/nano-ros"):
                os.environ["NROS_ISSUES_REPO"] = slug
                chk(f"from {slug}, the old issues URL is ours",
                    canonical("https://github.com/NEWSLabNTU/nano-ros/issues/902") == "#902")
                chk(f"from {slug}, the new issues URL is ours",
                    canonical(f"https://github.com/{home}/issues/902")
                    == "#902")
                chk(f"from {slug}, another repository's URL is still not ours",
                    canonical("https://github.com/x/nano-ros/issues/902") is None)
            os.environ["NROS_ISSUES_REPO"] = "o/n"
            chk("banana is nothing", canonical("banana") is None)
            chk("True is nothing", canonical(True) is None)
            chk("find_refs reads every spelling in order",
                find_refs("see issue 0100, issue #902 and https://github.com/o/n/issues/7; "
                          "not https://github.com/x/y/issues/8 or port 8080")
                == ["0100", "#902", "#7"])

            # Old ids answered by files, before the move.
            chk("an open file is open", st("0100") == "open")
            chk("an archived file answers too", st(101) == "resolved")
            chk("no file is None", st("9999") is None)
            # Old ids that MOVED answer from the mirror, never from the file:
            # the file says open, the issue is closed.
            chk("a moved old id follows its issue", st("0102") == "open")
            chk("a moved old id whose issue closed is closed, whatever the file says",
                st("0103") == "closed")
            # GitHub issues.
            chk("issue #N open", st("issue #902") == "open")
            chk("#N absent from the mirror is None", st("#999") is None)

            # Deferrals.
            chk("an open old id defers", deferral("see issue 0100", st) == ("0100", None))
            chk("an open GitHub issue defers", deferral("tracked in issue #902", st) == ("#902", None))
            chk("a URL defers", deferral("https://github.com/o/n/issues/902", st)[0] == "#902")
            r = deferral("tracked in issue 0103", st)[1] or ""
            chk("a moved, closed issue refuses", "is `closed`" in r)
            r = deferral("see #902", st)[1] or ""
            chk("a bare #N refuses, naming the fix", "may be a pull request" in r
                and "`issue #902`" in r)
            chk("no reference refuses", deferral("no ref here", st)[1] == "names no issue")
            chk("structured fields: #N, digits and junk",
                [n for n, _ in refused_deferrals(["#902", "0100", "#901", "banana", 9999],
                                                 status_of=st)]
                == ["#901", "banana", 9999])

            # The mirror unreadable: UNVERIFIED, never a verdict either way.
            os.environ["NROS_ISSUES_MIRROR"] = os.path.join(root, "absent.jsonl")
            _MIRROR.clear()
            _CLOSED_AT.clear()
            chk("no mirror: a GitHub issue is UNVERIFIED", st("#902") == UNVERIFIED)
            chk("no mirror: a moved old id is UNVERIFIED", st("0102") == UNVERIFIED)
            chk("no mirror: an unmoved old id still reads its file", st("0100") == "open")
            seen: list[str] = []
            _REPORTED.add("#902")  # keep the ledger out of a hermetic test
            chk("UNVERIFIED does not refuse",
                why_not_open("#902", status_of=lambda n: (seen.append(n), UNVERIFIED)[1])
                is None and seen == ["#902"])
            # report_unverified writes one ledger line per reference.
            import check_skip
            calls: list[str] = []
            real = check_skip.unverified
            check_skip.unverified = lambda gate, why: calls.append(why)
            try:
                report_unverified("#903")
                report_unverified("#903")
                report_unverified("#904")
            finally:
                check_skip.unverified = real
                _REPORTED.discard("#903")
                _REPORTED.discard("#904")
            chk("report_unverified records each reference once",
                len(calls) == 2 and "#903" in calls[0] and "#904" in calls[1])

            # Malformed inputs are errors, not silence.
            write(MIGRATED, '{"old": 102, "number": 900}\n')
            _MIGRATED.clear()
            try:
                migrated(root)
                chk("a numeric old id in MIGRATED is refused", False)
            except ValueError:
                pass
            try:
                parse_mirror('{"number": "900", "state": "OPEN"}\n')
                chk("a string number in the mirror is refused", False)
            except ValueError:
                pass
    finally:
        for k, v in saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        _MIGRATED.clear()
        _MIRROR.clear()
        _CLOSED_AT.clear()
        _REPORTED.discard("#902")
        _SLUG.clear()
    return fails


def main(argv: list[str]) -> int:
    fails = self_test()
    for f in fails:
        print(f"issue-resolver self-test FAIL: {f}", file=sys.stderr)
    if fails:
        return 1
    if "--self-test" in argv:
        print("issue-resolver self-test OK")
        return 0
    if argv[:1] == ["--migrated-ids"]:
        # For a shell gate (check-doc-refs): every migrated old id, one a line.
        for old in sorted(migrated(argv[1] if len(argv) > 1 else ROOT)):
            print(old)
        return 0
    for ref in argv:
        print(f"{ref}: {issue_status(ref)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
