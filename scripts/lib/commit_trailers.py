"""The machine-read commit trailers, read only from commits that change files.

The merge queue rebases a pull request and DROPS its empty commits, so a
trailer on a commit that changes no files reaches the pull-request run and
never the queue or `main`. On 2026-12-03 that ejected #5378 and #5397: each
carried its `Island-Snapshot:` line on an empty commit, the pull-request run
passed, and the queue entry held no current trailer. A `Fixes-Lane:` line on
an empty commit would dispatch nothing after the merge, and a
`Changelog: none` line on one would leave the merged change uncredited, both
silently.

So every reader of these trailers goes through this module:

  * `Commit` rows carry the message AND whether the commit changes files;
  * `values(rows, key)` returns the trailer's values from commits that change
    files, and separately those stated only on empty commits;
  * `empty_carriers(rows, key)` and `refusal(...)` give the one message each
    reader prints when it refuses a trailer on an empty commit.

A reader refuses such a trailer on a pull-request run, before the queue can
drop it. Gate-side self-tests: `python3 scripts/lib/commit_trailers.py
--self-test`, and each reader's own self-test has a negative control.
"""
from __future__ import annotations

import re
import sys
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import git_history  # noqa: E402

# Every trailer a gate or a workflow reads from commit messages. A new one
# joins this table, and its reader reads it through `values`.
MACHINE_READ = {
    "Island-Snapshot": "scripts/check/check-island-snapshot-inputs.py",
    "Fixes-Lane": "scripts/ci/lane-fix-dispatch.py",
    "Changelog": "scripts/changelog-audit.py",
}

_REC, _SEP = "\x01", "\x02"


@dataclass
class Commit:
    sha: str
    message: str
    changes_files: bool
    paths: list[str] = field(default_factory=list)


def scan(cwd, base, head, fetch=False) -> list[Commit]:
    """The non-merge commits of base..head, oldest first, each with its full
    message. Messages are commits only (no trees), so a treeless CI clone
    reads them as it is; a commit's FILES are read only when its message
    carries a machine-read trailer, the few objects a treeless clone may
    fetch lazily and bounded (git_history's `fetch=True` case). Every other
    row reads as changing files, which is all a reader asks of it."""
    out = git_history.history_git(
        str(cwd), "log", "--reverse", "--no-merges",
        "--format=" + "%x01%H%x02%B", "%s..%s" % (base, head), fetch=fetch).stdout
    rows = []
    for chunk in out.split(_REC)[1:]:
        sha, _, message = chunk.partition(_SEP)
        sha = sha.strip()
        if any(lines(message, k) for k in MACHINE_READ):
            paths = [p for p in git_history.history_git(
                str(cwd), "diff-tree", "--no-commit-id", "--name-only", "-r", "--root", sha,
                fetch=fetch).stdout.splitlines() if p.strip()]
            rows.append(Commit(sha, message, bool(paths), paths))
        else:
            rows.append(Commit(sha, message, True))
    return rows


def _line_re(key):
    return re.compile(r"^%s:[ \t]*(.*?)[ \t]*$" % re.escape(key), re.M)


def lines(message: str, key: str) -> list[str]:
    """The values of every `<key>: <value>` line in one message."""
    return _line_re(key).findall(message)


def values(rows, key):
    """([values on commits that change files], {value: sha} stated ONLY on
    commits that change none)."""
    on_files, on_empty = [], {}
    for c in rows:
        vals = lines(c.message, key)
        if c.changes_files:
            on_files += vals
        else:
            for v in vals:
                on_empty.setdefault(v, c.sha)
    return on_files, {v: s for v, s in on_empty.items() if v not in on_files}


def empty_carriers(rows, key):
    """[(sha, value)] for every `<key>:` line on a commit that changes no files."""
    return [(c.sha, v) for c in rows if not c.changes_files for v in lines(c.message, key)]


def refusal(name, key, carriers) -> str:
    shown = "\n".join("    %s  %s: %s" % (s[:10], key, v) for s, v in carriers)
    return (
        "%s: a `%s:` trailer is on a commit that changes no files:\n%s\n\n"
        "The merge queue rebases a pull request and DROPS its empty commits, so this\n"
        "line would reach neither the queue's run nor main (#5378 and #5397 were\n"
        "ejected for this on 2026-12-03). Put it in a commit that changes files:\n"
        "    git commit --fixup=reword:<sha of a commit with changes>\n"
        "    GIT_SEQUENCE_EDITOR=: git rebase -i --autosquash <base>\n"
        "then drop the empty commit (`git rebase -i`, delete its line) and push."
        % (name, key, shown))


def self_test() -> int:
    bad = 0

    def chk(what, cond):
        nonlocal bad
        if not cond:
            print("commit_trailers self-test: FAIL %s" % what)
            bad += 1

    rows = [
        Commit("a" * 40, "x\n\nIsland-Snapshot: checked 1111\n", True, ["f"]),
        Commit("b" * 40, "y\n\nIsland-Snapshot: checked 2222\nFixes-Lane: nightly\n", False),
        Commit("c" * 40, "z\n\nChangelog: none\n", False),
    ]
    on, empty = values(rows, "Island-Snapshot")
    chk("a value on a commit with files counts", on == ["checked 1111"])
    chk("a value on an empty commit does not", empty == {"checked 2222": "b" * 40})
    chk("every key's empty carrier is found",
        [k for k in MACHINE_READ if empty_carriers(rows, k)] == list(MACHINE_READ))
    chk("the refusal names the commit and the line",
        "bbbbbbbbbb  Fixes-Lane: nightly" in refusal("t", "Fixes-Lane",
                                                     empty_carriers(rows, "Fixes-Lane")))
    # Each reader named in MACHINE_READ reads through this module.
    root = Path(__file__).resolve().parents[2]
    for k, reader in MACHINE_READ.items():
        chk("%s's reader %s goes through commit_trailers" % (k, reader),
            "import commit_trailers" in (root / reader).read_text())
    print("commit_trailers self-test: %s" % ("ok" if not bad else "FAILED (%d)" % bad))
    return 1 if bad else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test())
    print("usage: commit_trailers.py --self-test", file=sys.stderr)
    sys.exit(2)
