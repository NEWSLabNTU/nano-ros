#!/usr/bin/env python3
"""Issue 2957 -- a branch that edits what the island-shaped Zephyr image's
configure reads either regenerates the snapshot the merge queue checks, or
states that a live check found it current.

The merge queue checks knob delivery for that image over a committed snapshot
of its configured build dir (tests/fixtures/knob-delivery/island-shaped-zephyr,
phase-567 W4). Only the daily Zephyr lane configures the image live, so a
change to what the configure resolves (issues 2886 and 2780) merged green and
turned the nightly red a day later, inside a release cut.

The snapshot's `inputs.txt` lists the tracked files on the configure's
RERUN_CMAKE edge -- every CMake and Kconfig file whose edit re-runs it. It is
written by the regen from the live build, so it follows the resolver without
anyone keeping a list. This gate reads the branch (merge base with
origin/main to HEAD) and REFUSES it when:

  - the branch changes a listed file, and
  - the branch leaves the snapshot untouched, and
  - no commit on the branch carries `Island-Snapshot: checked <digest>` with
    the digest of the branch's own change to the listed files (a stable patch
    id of `git diff <base> HEAD -- <inputs>`, #5382) or, as before, of the
    listed files' whole content at HEAD.

`just check island-shaped-zephyr` prints that trailer after it configured the
image live and found the snapshot equal. An author with no west workspace
dispatches .github/workflows/island-snapshot-check.yml on the branch, which
runs the same check on a self-hosted runner and puts the trailer in its job
summary (user ruling 2026-11-25: on demand only, never on every PR). The digest covers the inputs it
configured. Keyed on the branch's own change (maintainer ruling on #5382,
option b), it survives a rebase over main's edits to the inputs, which used to
void every open trailer each time an island-input pull request merged; it stops
counting when the branch's own change moves. Two branches each checked against
an older base can still break the configure together, and the daily Zephyr lane
is what catches that.

In `pre-push` (NROS_PRE_PUSH=1, set by .githooks/pre-push) a refusal is a
WARNING and exits 0 (#5382 ruling 2): pull-request CI and the merge queue run
the same judge and refuse, and refusing the push left an author with no west
workspace no way to reach the dispatch route, which needs the branch pushed.
The gate harness captures a passing gate's output, so the WARNING is shown
only because the harness's nextest config prints this gate's output after the
run (GitHub #7620); the self-test refuses that override's removal.

The census half of the snapshot (the NROS_DERIVED_* counts, issue 2886's
class) needs no listing: `island-shaped-workspace` diffs it against the
census on every pull request.

This gate reads inputs.txt, so it cannot see a change that ADDS an input:
such a change touches no listed file (GitHub #7112: #7059 made planning read
every platform's `nros-platform.toml` and merged green). The CLI's half of
the input set is the configure stamp's own list, and
`island-shaped-workspace` step I holds it to inputs.txt on every pull
request (`knob-delivery-fixture.py diff-stamp-inputs`), with no west
workspace.

A trailer counts only on a commit that changes files. The merge queue
rebases a pull request and drops its empty commits, so a trailer on one
never reaches the queue's run (#5378 and #5397 ejected for that on
2026-12-03); this check refuses the pull request instead, naming the fix. The rule is
scripts/lib/commit_trailers.py's, shared with every machine-read trailer.

A merge-queue run judges the queue entry (issue 3039): the event payload
names the queue's base (`merge_group.base_sha`) and the entry's head
(`merge_group.head_sha`), and the entry's own commits are judged as a
branch's are. A pull request whose last pull-request run came before this
rule, or before its inputs moved, would otherwise merge a stale snapshot.
A merge-group run with no payload to read (the pristine checkout's clone,
which clears the CI identity) passes: the job's own run judges the entry.
A host batch gate (a chain of merges of several pull requests onto main,
GitHub #7687) judges each member over its own range, the range its
pull-request run and queue entry judge, and each commit between the merges
alone: judged as one branch, two members' trailers matched neither's digest.
A push, schedule or dispatch run judges no branch (the events and the base
are changelog-audit.py's, one spelling) and passes.

  check-island-snapshot-inputs.py [--base <ref>]
  check-island-snapshot-inputs.py --dispatch-window   (island-snapshot-check.yml's first job)
  check-island-snapshot-inputs.py --self-test
"""
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402
import check_skip  # noqa: E402  the NOT VERIFIED ledger
from selftest_capture import planted  # noqa: E402
import git_history  # noqa: E402
import commit_trailers  # noqa: E402  the machine-read trailers, files-only

NAME = "island-snapshot-inputs"
# Set by .githooks/pre-push around its `just check fast` (#5382).
PRE_PUSH_ENV = "NROS_PRE_PUSH"


def _load(name, rel):
    spec = importlib.util.spec_from_file_location(name, str(ROOT / rel))
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


FIX = _load("knob_delivery_fixture", "scripts/knob-delivery-fixture.py")
AUDIT = _load("changelog_audit", "scripts/changelog-audit.py")


def _git(cwd, *args):
    p = subprocess.run(["git", "-C", str(cwd)] + list(args), capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError("git %s: %s" % (" ".join(args), p.stderr.strip()))
    return p.stdout


def judge(cwd, base, head="HEAD"):
    """(ok, message) for the branch base..head in the repository at cwd."""
    fixture = FIX.FIXTURE
    # One path at the tip, and one two-tree diff: a handful of objects, so a
    # treeless CI clone may fetch them lazily, bounded (git_history's
    # `fetch=True` case, changelog-audit.py's read). A timeout raises
    # HistoryUnknown, which the caller reports NOT VERIFIED.
    lazy = not all(git_history.tree_present(str(cwd), rev) for rev in (base, head))
    shown = git_history.history_git(str(cwd), "show", "%s:%s/%s" % (head, fixture, FIX.INPUTS),
                                    check=False, fetch=True)
    text = shown.stdout if shown.returncode == 0 else None
    if text is None:
        return False, ("%s: %s/%s is missing at %s, so this gate cannot tell which files the "
                       "island-shaped Zephyr configure reads. Regenerate the snapshot:\n    %s"
                       % (NAME, fixture, FIX.INPUTS, head, FIX.REGEN))
    # Issue 2957: the listed files, and each path the branch adds or
    # deletes where a listed search looks (a board descriptor that could
    # claim the image's board key); an edit to a descriptor the search only
    # scanned is not an input.
    status = git_history.history_git(
        str(cwd), "diff", "--name-status", "--no-renames", base, head, fetch=lazy).stdout
    inputs = FIX.branch_inputs(text, status)
    changed = [line.split("\t", 1)[1] for line in status.splitlines() if "\t" in line]
    rows = commit_trailers.scan(cwd, base, head, fetch=lazy)
    empty = commit_trailers.empty_carriers(rows, FIX.TRAILER)
    if empty:
        return False, commit_trailers.refusal(NAME, FIX.TRAILER, empty)
    hit = sorted(set(changed) & set(inputs))
    if not hit:
        return True, "%s: OK (the branch edits none of the %d configure inputs)" % (
            NAME, len(FIX.fixture_inputs(text)))
    if any(p.startswith(fixture + "/") for p in changed):
        return True, "%s: OK (the branch regenerates the snapshot)" % NAME
    want = FIX.digest(str(cwd), inputs, head)
    # #5382: the branch's own change, which a rebase over main's input edits
    # leaves alone. The whole-content digest is still accepted (a trailer
    # from a run with no merge base, or one written before this rule).
    mine = FIX.branch_digest(str(cwd), inputs, base, head)
    found, _ = commit_trailers.values(rows, FIX.TRAILER)
    stated = [v.split()[1] for v in found if len(v.split()) == 2 and v.split()[0] == "checked"]
    if mine is not None and mine in stated:
        return True, "%s: OK (checked live for this branch's change, digest %s)" % (NAME, mine)
    if want in stated:
        return True, "%s: OK (checked live at input digest %s)" % (NAME, want)
    lines = ["%s: this branch edits what the island-shaped Zephyr image's configure reads," % NAME,
             "and leaves the snapshot the merge queue checks (%s) as it was:" % fixture]
    lines += ["    %s" % p for p in hit]
    if stated:
        lines.append("A `%s: checked` trailer is present for digest %s, but this branch's "
                     "change to the inputs hashes to %s (and their content at %s to %s): "
                     "the branch's change moved after that check." % (
                         FIX.TRAILER, ", ".join(stated), mine, head, want))
    lines += [
        "",
        "Check the snapshot live. Either:",
        "  - dispatch the on-demand check on this branch (no west workspace needed; it",
        "    runs on a self-hosted runner, ~132 s, and refuses inside a runner quiet window):",
        "        gh workflow run island-snapshot-check.yml --ref <this branch>",
        "    then open the run (gh run list --workflow island-snapshot-check.yml) and copy",
        "    the `%s: checked <digest>` line from its job summary; or" % FIX.TRAILER,
        "  - on a host with a Zephyr 3.7 west workspace (just setup zephyr), run",
        "        just check island-shaped-zephyr",
        "    which prints the same line on a pass.",
        "Paste that line into a commit message on this branch, e.g.",
        "    git commit --fixup=reword:<sha>   (then autosquash)",
        "If the check reports the snapshot stale instead, run",
        "    just check island-shaped-zephyr-regen",
        "on a host with a west workspace and commit the snapshot.",
        "",
        "Why (issue 2957): the merge queue has no west workspace, so a stale snapshot",
        "merges green and the next nightly turns red.",
    ]
    return False, "\n".join(lines)


def batch_members(cwd, base, head):
    """GitHub #7687: the pull requests a host batch gate merged, or None when
    base..head is no batch.

    A host builds a batch as a chain: main, then a merge of each pull request
    in turn, sometimes with a resolution commit between
    (`full_gate_record.merged_chain`). Judged as one branch, two members that
    each carry their own trailer hash together to a digest neither states, so
    the batch is refused though each member passes alone. Returns
    `(heads, others)`: each merge's second parent, oldest first, and the
    non-merge commits on the chain. Fewer than two merges is no batch: a
    branch never merges (GL-0060), and a pull-request run's single merge
    already judges as its own range."""
    heads, others = [], []
    at = _git(cwd, "rev-parse", head).strip()
    while True:
        on_base = git_history.ancestry(str(cwd), at, base)
        if on_base is git_history.UNKNOWN:
            raise git_history.HistoryUnknown(
                "is %s in %s's history? this clone cannot tell" % (at[:10], base[:10]))
        if on_base:
            break
        parents = _git(cwd, "rev-list", "--parents", "-n", "1", at).split()[1:]
        if not parents:
            raise RuntimeError("%s reaches no commit of %s" % (at[:10], base[:10]))
        if len(parents) > 1:
            heads.extend(parents[1:])
        else:
            others.append(at)
        at = parents[0]
    if len(heads) < 2:
        return None
    return heads[::-1], others[::-1]


def judge_batch(cwd, base, head="HEAD"):
    """(ok, message): `judge` on base..head, or, for a host batch
    (`batch_members`), on each member over its own range (its merge base with
    `base` to its head) -- the range its pull-request run and its queue entry
    judge -- and on each commit between the merges over that commit alone."""
    batch = batch_members(cwd, base, head)
    if batch is None:
        return judge(cwd, base, head)
    heads, others = batch
    ok, lines = True, ["%s: a batch of %d merged pull request(s) onto %s, each judged over "
                       "its own range (#7687):" % (NAME, len(heads), base[:10])]
    ranges = [(_git(cwd, "merge-base", h, base).strip(), h, "member") for h in heads]
    ranges += [(c + "^", c, "commit between the merges") for c in others]
    for lo, hi, what in ranges:
        one_ok, msg = judge(cwd, lo, hi)
        ok = ok and one_ok
        lines.append("  %s %s: %s" % (what, hi[:10], msg.replace("\n", "\n    ")))
    return ok, "\n".join(lines)


def queue_entry():
    """(base, head) of the merge-queue entry this run tests, from the event
    payload, or None when this is no merge-group run or the payload is not
    readable here."""
    if os.environ.get("GITHUB_EVENT_NAME") != "merge_group":
        return None
    path = os.environ.get("GITHUB_EVENT_PATH", "")
    try:
        with open(path) as f:
            group = json.load(f)["merge_group"]
        base, head = group["base_sha"], group["head_sha"]
    except (OSError, ValueError, KeyError, TypeError):
        return None
    if not (isinstance(base, str) and base and isinstance(head, str) and head):
        return None
    return base, head


def require(argv, cwd=ROOT):
    event = AUDIT.run_event()
    head = "HEAD"
    entry = queue_entry() if event == "merge_group" else None
    if entry is not None:
        base, head = entry
    elif event in AUDIT.NO_PR_EVENTS:
        why = AUDIT.NO_PR_EVENTS[event]
        if event == "merge_group":
            why = "no event payload here; the job's own run judges the queue entry"
        print("%s: OK (%s: %s)" % (NAME, event, why))
        return 0
    elif "--base" in argv:
        base = argv[argv.index("--base") + 1]
    else:
        base, why = AUDIT.branch_base(str(cwd))
        if base is None:
            return check_skip.unverified(NAME, why)
    try:
        judged = judge if entry is not None else judge_batch
        ok, msg = judged(cwd, base, head)
    except (git_history.HistoryUnknown, RuntimeError, OSError) as e:
        return check_skip.unverified(NAME, "cannot read the branch here: %s" % e)
    if entry is not None and not ok:
        msg = ("%s: judging the merge-queue entry %s..%s from the event payload.\n"
               "Its pull-request run passed, so it was last checked before this rule or before\n"
               "its inputs moved. Check it live as below, push the trailer, and queue it again.\n\n"
               % (NAME, base[:10], head[:10])) + msg
    if not ok and os.environ.get(PRE_PUSH_ENV) == "1":
        # #5382 ruling 2: advisory in pre-push. Pull-request CI and the merge
        # queue run this same judge and refuse; refusing the PUSH as well left
        # an author with no west workspace no way to reach the dispatch route,
        # which needs the branch on the remote.
        print("%s: WARNING (pre-push is advisory; pull-request CI and the merge queue "
              "refuse this):\n%s" % (NAME, msg), file=sys.stderr)
        return 0
    print(msg, file=sys.stdout if ok else sys.stderr)
    return 0 if ok else 1


GATE_NEXTEST = ROOT / "packages" / "testing" / "nros-gates" / ".config" / "nextest.toml"
GATE_ID = "fast::check::%s" % NAME
SHOWN_ON_PASS = {"final", "immediate", "immediate-final"}


def warning_shown_on_pass(path=GATE_NEXTEST):
    """True when the gate harness prints this gate's output on a pass, else
    why not. The pre-push WARNING is a PASSING run's output, which nextest
    captures and drops unless an override shows it (GitHub #7620)."""
    try:
        with open(path, "rb") as f:
            cfg = tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError) as e:
        return "cannot read %s: %s" % (path, e)
    want = "test(=%s)" % GATE_ID
    for o in cfg.get("profile", {}).get("default", {}).get("overrides", []):
        if o.get("filter") == want and o.get("success-output") in SHOWN_ON_PASS:
            return True
    return ("%s has no override with filter %r and success-output in %s, so the pre-push "
            "WARNING would be captured and never shown (GitHub #7620)"
            % (path, want, sorted(SHOWN_ON_PASS)))


def self_test():
    """The cases on a scratch repository: untouched, edited, regenerated,
    checked, checked-then-moved, an unlisted file, and merge-queue entries
    judged from the event payload."""
    env = nros_clear_inherited_git_env(dict(os.environ))
    # #5441: the cases judge a scratch repository as a LOCAL run. `require`
    # answers OK without judging on a run that serves no pull request
    # (`AUDIT.NO_PR_EVENTS`), so an inherited event made the stale-trailer
    # cases pass: the scheduled host-tests run's pristine checkout passes
    # NROS_CHANGELOG_EVENT=schedule, and the self-test failed there and on
    # push, merge_group and workflow_dispatch alike. Each case that wants an
    # event (the merge-queue entries below) sets it itself. Pre-push is
    # cleared for the same reason: its case sets it.
    for k in (AUDIT.EVENT_ENV, "GITHUB_EVENT_NAME", "GITHUB_EVENT_PATH", PRE_PUSH_ENV):
        env.pop(k, None)
    failures = 0
    with tempfile.TemporaryDirectory() as tmp:
        repo = Path(tmp) / "repo"
        repo.mkdir()

        def git(*args):
            subprocess.run(["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t"]
                           + list(args), check=True, capture_output=True, env=env)

        def write(rel, text):
            p = repo / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(text)
            git("add", rel)

        def commit(msg):
            git("commit", "-qm", msg)
            return subprocess.run(["git", "-C", str(repo), "rev-parse", "HEAD"], check=True,
                                  capture_output=True, text=True, env=env).stdout.strip()

        git("init", "-q", "-b", "main")
        write("zephyr/Kconfig", "k1\n")
        write("README", "r\n")
        write(FIX.FIXTURE + "/" + FIX.INPUTS, "# header\nzephyr/Kconfig\n")
        write(FIX.FIXTURE + "/CMakeCache.txt", "NROS_RESOLVED_X:STRING=1\n")
        base = commit("base")

        saved = dict(os.environ)
        os.environ.clear()
        os.environ.update(env)
        try:
            def case(name, want_ok, head="HEAD"):
                nonlocal failures
                ok, msg = judge(repo, base, head)
                if ok != want_ok:
                    print("self-test: %s: judged %s, want %s\n%s" % (
                        name, "OK" if ok else "REFUSED", "OK" if want_ok else "REFUSED", msg))
                    failures += 1

            write("README", "r2\n")
            commit("unlisted")
            case("an unlisted file", True)

            write("zephyr/Kconfig", "k2\n")
            edited = commit("edit an input")
            case("an edited input, no snapshot, no trailer", False)

            want = FIX.digest(str(repo), ["zephyr/Kconfig"], "HEAD")
            # A trailer on a commit that changes no files counts for nothing:
            # the merge queue drops empty commits (#5378, #5397).
            git("commit", "-q", "--allow-empty", "-m", "x\n\n%s: checked %s" % (FIX.TRAILER, want))
            case("a matching trailer on an EMPTY commit", False)
            ok, msg = judge(repo, base, "HEAD")
            if "changes no files" not in msg:
                print("self-test: an empty-commit trailer is refused without naming why:\n" + msg)
                failures += 1
            git("reset", "-q", "--hard", "HEAD~1")  # drop it, as the refusal says
            write("README", "r-x\n")
            git("commit", "-q", "-m", "x\n\n%s: checked %s" % (FIX.TRAILER, want))
            case("an edited input with a matching trailer", True)

            write("zephyr/Kconfig", "k3\n")
            commit("edit it again")
            case("a trailer whose digest an later edit moved", False)

            # #5382: a trailer keyed on the branch's own change survives a
            # rebase over main's edit to ANOTHER input, and an edit to the
            # branch's own change voids it. Two inputs, so main and the
            # branch touch different lines.
            git("checkout", "-q", "-b", "two", base)
            write(FIX.FIXTURE + "/" + FIX.INPUTS, "# header\nzephyr/Kconfig\nzephyr/other.cmake\n")
            write("zephyr/other.cmake", "o1\n")
            base2 = commit("two inputs")
            git("checkout", "-q", "-b", "mine", base2)
            write("zephyr/Kconfig", "k-mine\n")
            commit("this branch's change")
            mine = FIX.branch_digest(str(repo), ["zephyr/Kconfig", "zephyr/other.cmake"],
                                     base2, "HEAD")
            write("README", "r-y\n")
            git("commit", "-q", "-m",
                "y\n\n%s: checked %s" % (FIX.TRAILER, mine))
            mine_head = subprocess.run(["git", "-C", str(repo), "rev-parse", "HEAD"], check=True,
                                       capture_output=True, text=True, env=env).stdout.strip()
            ok, msg = judge(repo, base2, mine_head)
            if not ok:
                print("self-test: a branch-digest trailer before any rebase: REFUSED\n" + msg)
                failures += 1
            # main moves the OTHER input; the branch rebases onto it.
            git("checkout", "-q", "-b", "main2", base2)
            write("zephyr/other.cmake", "o2\n")
            moved = commit("main edits another input")
            git("checkout", "-q", "mine")
            git("rebase", "-q", moved)
            rebased = subprocess.run(["git", "-C", str(repo), "rev-parse", "HEAD"], check=True,
                                     capture_output=True, text=True, env=env).stdout.strip()
            ok, msg = judge(repo, moved, rebased)
            if not ok:
                print("self-test: a branch-digest trailer after main moved another input: "
                      "REFUSED, want OK\n" + msg)
                failures += 1
            # The branch then changes its own edit: the trailer no longer counts.
            write("zephyr/Kconfig", "k-mine-2\n")
            commit("change this branch's change")
            ok, msg = judge(repo, moved, "HEAD")
            if ok:
                print("self-test: a branch-digest trailer after the branch's own change moved: "
                      "OK, want REFUSED")
                failures += 1
            # Pre-push is advisory (#5382 ruling 2): the same refusal exits 0.
            import contextlib
            import io
            os.environ[PRE_PUSH_ENV] = "1"
            err = io.StringIO()
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(err):
                rc = require(["--base", moved], cwd=repo)
            os.environ.pop(PRE_PUSH_ENV, None)
            if rc != 0 or "WARNING" not in err.getvalue():
                print("self-test: pre-push with a stale trailer: exit %d, want 0 with a WARNING" % rc)
                failures += 1
            with contextlib.redirect_stdout(io.StringIO()), \
                    contextlib.redirect_stderr(io.StringIO()):
                rc = require(["--base", moved], cwd=repo)
            if rc != 1:
                print("self-test: the same branch outside pre-push: exit %d, want 1" % rc)
                failures += 1

            # Issue 2957: a search's listing. Editing a descriptor the
            # search only scanned is no input; adding one where it looks is.
            git("checkout", "-q", "-b", "listing", base)
            write(FIX.FIXTURE + "/" + FIX.INPUTS,
                  "# header\nzephyr/Kconfig\nboards/own/nros-board.toml\n"
                  "%sboards/**/nros-board.toml\n" % FIX.LISTING)
            write("boards/own/nros-board.toml", "own\n")
            write("boards/other/nros-board.toml", "other\n")
            base3 = commit("a listed search")
            write("boards/other/nros-board.toml", "other\n[knobs.entity]\nx = 1\n")
            commit("edit a scanned descriptor")
            ok, msg = judge(repo, base3, "HEAD")
            if not ok:
                print("self-test: an edit to a scanned descriptor: REFUSED, want OK\n" + msg)
                failures += 1
            git("checkout", "-q", "-b", "listing-own", base3)
            write("boards/own/nros-board.toml", "own\n[knobs.entity]\nx = 1\n")
            commit("edit the resolved descriptor")
            ok, msg = judge(repo, base3, "HEAD")
            if ok:
                print("self-test: an edit to the resolved descriptor: OK, want REFUSED")
                failures += 1
            git("checkout", "-q", "-b", "listing-add", base3)
            write("boards/new/deep/nros-board.toml", "new\n")
            commit("add a descriptor where the search looks")
            ok, msg = judge(repo, base3, "HEAD")
            if ok or "boards/new/deep/nros-board.toml" not in msg:
                print("self-test: a descriptor added where the search looks: %s, want "
                      "REFUSED naming it\n%s" % ("OK" if ok else "REFUSED", msg))
                failures += 1

            git("checkout", "-q", "-b", "regen", edited)
            write(FIX.FIXTURE + "/CMakeCache.txt", "NROS_RESOLVED_X:STRING=2\n")
            commit("regen")
            case("an edited input with the snapshot regenerated", True)

            # GitHub #7687: a host batch merges two members onto main, each
            # editing a different input with its own trailer. Judged as one
            # range the two changes hash to a digest neither states; judged
            # per member, each passes, and a member with no trailer is still
            # refused, by name.
            both = ["zephyr/Kconfig", "zephyr/other.cmake"]

            def member(name, path, text, trailer=True):
                git("checkout", "-q", "-b", name, base2)
                write(path, text)
                commit("%s edits %s" % (name, path))
                if trailer:
                    write("notes-%s" % name, "%s\n" % name)
                    git("commit", "-q", "-m", "%s\n\n%s: checked %s" % (
                        name, FIX.TRAILER, FIX.branch_digest(str(repo), both, base2, "HEAD")))
                return subprocess.run(["git", "-C", str(repo), "rev-parse", "HEAD"], check=True,
                                      capture_output=True, text=True, env=env).stdout.strip()

            def batch(name, heads):
                git("checkout", "-q", "-b", name, base2)
                for h in heads:
                    git("merge", "-q", "--no-ff", "--no-edit", h)

            m1 = member("m1", "zephyr/Kconfig", "k-m1\n")
            m2 = member("m2", "zephyr/other.cmake", "o-m2\n")
            m3 = member("m3", "zephyr/other.cmake", "o-m3\n", trailer=False)
            batch("batch-ok", [m1, m2])
            if judge(repo, base2, "HEAD")[0]:
                print("self-test: the two-member batch no longer reproduces #7687 as one range")
                failures += 1
            ok, msg = judge_batch(repo, base2, "HEAD")
            if not ok or msg.count("checked live for this branch's change") != 2:
                print("self-test: a batch of two trailered members, judged per member:\n" + msg)
                failures += 1
            batch("batch-bad", [m1, m3])
            ok, msg = judge_batch(repo, base2, "HEAD")
            if ok or ("member %s: %s: this branch edits" % (m3[:10], NAME)) not in msg:
                print("self-test: a batch member with no trailer is not refused by name:\n" + msg)
                failures += 1
            git("checkout", "-q", "batch-ok")
            write("zephyr/Kconfig", "k-resolved\n")
            commit("a resolution commit that edits an input")
            if judge_batch(repo, base2, "HEAD")[0]:
                print("self-test: a commit between the merges that edits an input passes")
                failures += 1

            git("checkout", "-q", "-b", "nolist", base)
            git("rm", "-q", FIX.FIXTURE + "/" + FIX.INPUTS)
            commit("drop the list")
            case("no inputs.txt", False)

            # Issue 3039: a queue entry whose pull-request run predates the
            # rule edits a listed input with no trailer and no snapshot edit.
            # The merge-group run must refuse it, judging the payload's range
            # rather than HEAD, and must still pass a clean entry.
            git("checkout", "-q", "-b", "queue", base)
            write("zephyr/Kconfig", "k4\n")
            stale = commit("edit an input before the rule existed")
            git("checkout", "-q", "-b", "queue-clean", base)
            write("README", "r3\n")
            clean = commit("an entry that edits no input")
            event = Path(tmp) / "event.json"
            for label, entry_head, want_rc in (
                    ("a queue entry whose pull-request run predates the rule", stale, 1),
                    ("a queue entry that edits no input", clean, 0)):
                event.write_text(json.dumps({"merge_group": {"base_sha": base,
                                                             "head_sha": entry_head}}))
                os.environ.update(GITHUB_EVENT_NAME="merge_group",
                                  GITHUB_EVENT_PATH=str(event))
                os.environ.pop(AUDIT.EVENT_ENV, None)
                with planted() as cap:
                    rc = require([], cwd=repo)
                if rc != want_rc:
                    print("self-test: %s: exit %d, want %d" % (label, rc, want_rc))
                    cap.replay()
                    failures += 1
            # No payload (the pristine clone): pass, naming why.
            os.environ.pop("GITHUB_EVENT_PATH", None)
            with planted() as cap:
                rc = require([], cwd=repo)
            if rc != 0:
                print("self-test: a merge-group run with no payload: exit %d, want 0" % rc)
                cap.replay()
                failures += 1
        finally:
            os.environ.clear()
            os.environ.update(saved)
    import datetime as dt
    lfd = _load("lane_fix_dispatch", "scripts/ci/lane-fix-dispatch.py")
    start, end = lfd.quiet_window()
    day = dt.datetime(2026, 11, 25, tzinfo=dt.timezone.utc)
    for hour, quiet, want in ((start, "", 1), (end, "", 0), (end, "true", 1), (end, "false", 0)):
        with planted() as cap:
            got = dispatch_window(day.replace(hour=hour % 24), quiet)
        if got != want:
            print("self-test: dispatch window at %02d:00Z, NROS_RUNNER_QUIET=%r: got %d, want %d"
                  % (hour % 24, quiet, got, want))
            cap.replay()
            failures += 1
    if FIX.main(["knob-delivery-fixture.py", "--self-test"]) != 0:
        failures += 1
    # The shared rule for every machine-read trailer, run on the fast line here.
    if commit_trailers.self_test() != 0:
        failures += 1
    shown = warning_shown_on_pass()
    if shown is not True:
        print("self-test: %s" % shown)
        failures += 1
    print("%s self-test: %s" % (NAME, "FAILED (%d)" % failures if failures else "ok"))
    return 1 if failures else 0


def dispatch_window(now=None, quiet=None):
    """0 when the on-demand live check (.github/workflows/island-snapshot-check.yml)
    may take a self-hosted runner now, else 1 with the reason. Refused inside
    the lanes' cron quiet window (lane-fix-dispatch.py derives it from the lane
    workflows) and while $NROS_RUNNER_QUIET is `true` (the repository variable
    the release owner sets for an announced quiet window)."""
    import datetime as dt
    lfd = _load("lane_fix_dispatch", "scripts/ci/lane-fix-dispatch.py")
    now = now or dt.datetime.now(dt.timezone.utc)
    quiet = os.environ.get("NROS_RUNNER_QUIET", "") if quiet is None else quiet
    start, end = lfd.quiet_window()
    if quiet.strip().lower() == "true":
        print("island-snapshot-check: REFUSED -- the release owner has declared a runner quiet "
              "window (repository variable NROS_RUNNER_QUIET=true). Dispatch again when it ends.",
              file=sys.stderr)
        return 1
    if lfd.in_window(now, (start, end)):
        print("island-snapshot-check: REFUSED -- %s is inside the lanes' quiet window "
              "%02d:00-%02d:00Z, when their crons own the self-hosted runners. Dispatch again "
              "after %02d:00Z." % (now.strftime("%H:%MZ"), start, end, end), file=sys.stderr)
        return 1
    print("island-snapshot-check: %s is outside the quiet window %02d:00-%02d:00Z and no release "
          "window is declared" % (now.strftime("%H:%MZ"), start, end))
    return 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    if argv == ["--dispatch-window"]:
        return dispatch_window()
    if argv and argv[0] != "--base":
        print(__doc__.strip().splitlines()[-2:], file=sys.stderr)
        return 2
    rc = self_test()
    if rc != 0:
        return rc
    return require(argv)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
