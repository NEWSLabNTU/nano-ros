#!/usr/bin/env python3
"""List, and with --apply remove, YOUR worktrees whose work is already on main.

Issue 2611 (phase-489). Agent sessions here each make linked worktrees, one
per task, and a worktree that has run `just ci gate` holds 50-300 GB of build
output. When its PR merges nothing removes it, so finished worktrees fill the
host: /home reached 100 % on 2026-11-15, with 11 GB free, and gates went red
on their disk floor. This verb removes them. It is careful in six ways, and
each one has a negative control in --self-test:

  OWNERSHIP   only the caller's own worktrees. Git records no creator, so
              ownership is a MARKER: `nros-owner` in the worktree's private git
              dir (`.git/worktrees/<name>/`, never in the tree, never
              committed), written when the worktree is CREATED (the
              `post-checkout` hook `git worktree add` runs, `--mark-new`), or
              by an explicit `--mark <path>`. The caller is
              `$NROS_WORKTREE_OWNER`, else `$CLAUDE_CODE_SESSION_ID`; the
              marker also records the caller's claude.ai session
              (`$NROS_WORKTREE_SESSION`, else `$CLAUDE_CODE_BRIDGE_SESSION_ID`),
              the id commit `Claude-Session:` trailers carry. No marker, a
              marker from before markers were written at creation (GitHub
              #6736: `just setup-worktree` used to write one for whichever
              session first set a tree up), a CLAIMED marker (an explicit
              `--mark`) whose session none of the `Claude-Session:` trailers
              on HEAD's own commits names (when any do), or
              another owner's: LISTED AND SKIPPED, never removed. A CREATED
              marker with that mismatch is only reported: one local process
              takes a new claude.ai id at each re-login, so its own older
              commits name an id its marker never recorded. An
              ownership that cannot be proven is not assumed.
  MERGED      every commit on the worktree's HEAD is already in `origin/main`
              by patch-id (`git cherry`, so a queue rebase-merge counts), or
              the branch's PR is merged and every commit it has is on a remote.
  CLEAN       no tracked change and no untracked file. A nested repository
              (a submodule, or a provisioned source checkout such as
              `third-party/nuttx/libc`) counts as clean only if it is clean
              itself and its HEAD is on one of ITS remotes.
  PUSHED      no commit on HEAD that is not on a remote, unless it is already
              in main by patch-id.
  FORCE       `git worktree remove` without --force first. --force only when
              git refused because of nested repositories, and only after the
              three checks above passed: it is how git removes a worktree that
              holds submodules, not a way past unsaved work.
  NEVER       `git submodule deinit` (issue 2505), the main checkout, the
              worktree you are standing in, or a locked worktree.

Dry run by default.

  worktree-prune.py                    list every linked worktree and what would happen
  worktree-prune.py --apply            remove the ones that qualify
  worktree-prune.py --mark <path>      record the caller as the owner of <path>
  worktree-prune.py --mark-new <path>  the same, only for a tree with no marker; never fails
                                       (the `post-checkout` hook runs it when `git worktree add`
                                       creates a tree, the one moment its creator is known)
  worktree-prune.py --mark-if-absent <path>
                                       marks NOTHING: says when <path> has no owner, so no tool
                                       will remove or reclaim it (`just setup-worktree` runs it)
  worktree-prune.py --reminder         one line, only if a removable worktree is over 10 GB (the gate's)
  worktree-prune.py --self-test        the negative controls, on scratch repositories
  worktree-prune.py --gate             self-test, then the wiring above is still in place

Every invocation runs the self-test first and refuses to act if it fails.
"""
import json
import re
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

MARKER = "nros-owner"
REMINDER_BYTES = 10 * 1024**3
DU_TIMEOUT_S = 30


def git(args, cwd, check=True):
    p = subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True)
    if check and p.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)} in {cwd}: {p.stderr.strip()}")
    return p


def caller_id():
    return os.environ.get("NROS_WORKTREE_OWNER") or os.environ.get("CLAUDE_CODE_SESSION_ID") or ""


def worktrees(repo):
    """Linked worktrees of `repo`'s common dir, main checkout excluded."""
    out = git(["worktree", "list", "--porcelain"], repo).stdout
    items, cur = [], {}
    for line in out.splitlines() + [""]:
        if not line:
            if cur:
                items.append(cur)
            cur = {}
            continue
        key, _, val = line.partition(" ")
        cur[key] = val or True
    return items[1:]


def private_git_dir(path):
    return Path(git(["rev-parse", "--absolute-git-dir"], path).stdout.strip())


def caller_session():
    """The caller's claude.ai session id, the one `Claude-Session:` trailers
    carry; empty for a caller that has none (a person)."""
    return (os.environ.get("NROS_WORKTREE_SESSION")
            or os.environ.get("CLAUDE_CODE_BRIDGE_SESSION_ID") or "")


# A marker is the owner on its first line, then `key=value` lines. `origin` is
# how it was written: `created` (by `--mark-new`, when `git worktree add` made
# the tree) or `claimed` (an explicit `--mark`). A marker with no `origin` was
# written by `just setup-worktree` for whichever session first set the tree up
# (GitHub #6736), and proves nothing about who made it.
ORIGINS = ("created", "claimed")
SESSION_RE = re.compile(r"session_[A-Za-z0-9]+")


def new_marker(me, origin):
    """The fields a marker written now by `me` would have."""
    fields = {"owner": me, "origin": origin}
    if caller_session():
        fields["claude-session"] = caller_session()
    return fields


def write_marker(path, me, origin):
    fields = new_marker(me, origin)
    lines = [fields.pop("owner")] + [f"{k}={v}" for k, v in fields.items()]
    (private_git_dir(path) / MARKER).write_text("\n".join(lines) + "\n")


def read_marker(path):
    """The marker's fields (`owner`, then its `key=value` lines), or None."""
    try:
        text = (private_git_dir(path) / MARKER).read_text()
    except (OSError, RuntimeError):
        return None
    lines = [ln.strip() for ln in text.splitlines() if ln.strip()]
    if not lines:
        return None
    fields = {"owner": lines[0]}
    for ln in lines[1:]:
        key, sep, val = ln.partition("=")
        if sep:
            fields[key] = val
    return fields


def trailer_sessions(path, base="origin/main"):
    """The claude.ai sessions named by `Claude-Session:` trailers on the
    commits HEAD has that `base` does not (by commit, so a branch that was
    rebase-merged still shows its own)."""
    out = git(["log", f"{base}..HEAD", "--format=%(trailers:key=Claude-Session,valueonly)"],
              path, check=False).stdout
    return set(SESSION_RE.findall(out))


def ownership(path, base="origin/main"):
    """(owner, problem): the owner a tool may act for, or "" and why not. With
    an owner, a non-empty problem is a mismatch reported, not refused."""
    return judge(read_marker(path), path, base)


def judge(m, path, base="origin/main"):
    """`ownership` for the marker fields `m` (None: no marker)."""
    if m is None:
        return "", "no nros-owner marker"
    owner = m["owner"]
    if m.get("origin") not in ORIGINS:
        return "", (f"marker names {owner} but was not written when the tree was created "
                    "(re-mark with `just worktree-prune --mark <path>` if you made it)")
    mine = m.get("claude-session", "")
    named = trailer_sessions(path, base)
    # A tree stacked on a peer's branch carries the peer's trailers too, so
    # the marker is contradicted only when HEAD's commits name sessions and
    # none of them is the marker's own.
    if mine and named and mine not in named:
        why = (f"marker names {owner} ({mine}) but HEAD's commits name only "
               f"{', '.join(sorted(named))}")
        # One local process takes a new claude.ai id at each re-login, so its
        # own older commits name an id its marker never recorded. A marker
        # the creation hook wrote names the process that made the tree (its
        # local id is the identity), so the mismatch is only reported; a
        # CLAIM must be backed by the commits, because a claim is how a tree
        # someone else made could be taken.
        if m.get("origin") == "created":
            return owner, why
        return "", why
    return owner, ""


def owner_of(path):
    """The owner a tool may act for, or "" (see `ownership`)."""
    return ownership(path)[0]


# Each remote gets LS_REMOTE_TIMEOUT_S, and one invocation spends at most
# LS_REMOTE_BUDGET_S on remotes in total, so an offline or slow host cannot
# hang `ci gate`'s reminder line. A remote not asked proves nothing, so it can
# only leave a worktree kept.
LS_REMOTE_TIMEOUT_S = 10
LS_REMOTE_BUDGET_S = 45
_ls_remote_spent = [0.0]


def remote_ref_tips(path, urls=()):
    """Every object a remote of `path` names, ASKED of the remote (`git
    ls-remote`). Local remote-tracking
    refs are not evidence of what exists: a single-branch clone tracks one
    branch, and a submodule pinned at a release TAG is on no branch at all
    (FreeRTOS-Kernel at V11.2.0 read as "on none of its remotes" in every
    gated worktree)."""
    tips = set()
    # A remote that cannot be asked (offline, a relative `.gitmodules` URL)
    # contributes nothing, so it can only leave commits counted as unpublished.
    for r in [*git(["remote"], path, check=False).stdout.split(),
              *(u for u in urls if not u.startswith(("./", "../")))]:
        left_s = LS_REMOTE_BUDGET_S - _ls_remote_spent[0]
        if left_s <= 0:
            break
        t0 = time.monotonic()
        try:
            p = subprocess.run(["git", "ls-remote", r], cwd=path, capture_output=True,
                               text=True, timeout=min(LS_REMOTE_TIMEOUT_S, left_s))
        except subprocess.TimeoutExpired:
            continue
        finally:
            _ls_remote_spent[0] += time.monotonic() - t0
        if p.returncode == 0:
            tips.update(l.split("\t", 1)[0] for l in p.stdout.splitlines() if "\t" in l)
    return tips


def unpushed(path, urls=()):
    """Commits on HEAD that no ref of any remote reaches, tags included.

    Fast path: the local remote-tracking refs. When they leave commits over,
    ask each remote what it holds and subtract every tip that is a commit
    here, so a HEAD at a remote TAG, or on a branch this clone never fetched,
    counts as published. A remote that cannot be asked leaves the commits
    counted: unproven is unpublished."""
    p = git(["rev-list", "HEAD", "--not", "--remotes"], path, check=False)
    if p.returncode != 0:
        return ["<HEAD unreadable>"]
    left = p.stdout.split()
    if not left:
        return left
    tips = remote_ref_tips(path, urls)
    if not tips:
        return left
    # One batch lookup: which advertised tips are commits this repo holds.
    q = subprocess.run(["git", "cat-file", "--batch-check=%(objectname) %(objecttype)"],
                       cwd=path, input="".join(t + "^{commit}\n" for t in tips),
                       capture_output=True, text=True)
    have = [l.split()[0] for l in q.stdout.splitlines() if l.endswith(" commit")]
    if not have:
        return left
    local = git(["for-each-ref", "--format=%(objectname)", "refs/remotes"], path,
                check=False).stdout.split()
    p = subprocess.run(["git", "rev-list", "--stdin", "HEAD"], cwd=path,
                       input="".join("^" + h + "\n" for h in [*have, *local]),
                       capture_output=True, text=True)
    return p.stdout.split() if p.returncode == 0 else left


PIN_HISTORY_LIMIT = 500


def pins_on_base(super_path, rel, base):
    """Every commit `base` (origin/main) has recorded as the gitlink at `rel`:
    its current pin and each earlier one, newest first, up to
    PIN_HISTORY_LIMIT. Main's pins are published by construction, because CI's
    `check-submodule-commits-reachable` refuses a pin on no remote. So a
    nested HEAD equal to one of them is published, whatever the clone's own
    `origin` says. A shared module store can keep upstream as `origin` while
    the pin lives on our fork (threadx/kernel at 9a29f1bd3f). This needs no
    network."""
    if not rel:
        return set()
    p = git(["log", f"--max-count={PIN_HISTORY_LIMIT}", "--format=%H", base, "--", rel],
            super_path, check=False)
    pins = set()
    for c in p.stdout.split():
        q = git(["rev-parse", "--verify", "-q", f"{c}:{rel}"], super_path, check=False)
        if q.returncode == 0:
            pins.add(q.stdout.strip())
    return pins


def nested_problem(path, urls=(), rel="", pins=lambda: ()):
    """Why the nested repository at `path` is not safe to delete, or None."""
    st = git(["status", "--porcelain=v1", "--ignore-submodules=none"], path, check=False)
    if st.returncode != 0:
        return "status unreadable"
    # Issue 2622 -- nano-ros's NuttX build no longer writes into the tree
    # (its state lives beside it, `scripts/lib/nuttx-state.sh`), so every
    # untracked path here is a refusal: nothing is excused by name.
    if st.stdout.strip():
        return "has uncommitted changes"
    # Cheapest proof first: local remote-tracking refs, then main's recorded
    # pins (offline), and only then the remotes themselves.
    local = git(["rev-list", "HEAD", "--not", "--remotes"], path, check=False)
    if local.returncode == 0 and not local.stdout.strip():
        return None
    head = git(["rev-parse", "HEAD"], path, check=False).stdout.strip()
    if head and head in pins():
        return None  # main recorded this exact commit; its ancestors come with it
    if unpushed(path, urls):
        return "HEAD is on none of its remotes"
    return None


def declared_urls(path):
    """{submodule path: (url,)} from the worktree's `.gitmodules`. A clone's own
    `origin` need not be the URL the superproject declares (threadx/kernel's
    clone points at upstream while its pin is on our fork's branch), so the
    declared URL is asked as well."""
    gm = Path(path) / ".gitmodules"
    if not gm.is_file():
        return {}
    p = git(["config", "-f", str(gm), "--get-regexp", r"^submodule\..*\.(path|url)$"],
            path, check=False)
    paths, urls = {}, {}
    for line in p.stdout.splitlines():
        key, _, val = line.partition(" ")
        name, _, field = key[len("submodule."):].rpartition(".")
        (paths if field == "path" else urls)[name] = val
    return {paths[n]: (urls[n],) for n in paths if n in urls}


def dirt(path, base="origin/main"):
    """(problems, nested) for a worktree: what makes it unsafe, and the
    nested repositories that are the only reason a plain remove would refuse."""
    st = git(["status", "--porcelain=v1", "--ignore-submodules=none"], path, check=False)
    if st.returncode != 0:
        return [f"status failed: {st.stderr.strip()}"], []
    gitlinks = set(
        l.split("\t", 1)[1]
        for l in git(["ls-files", "-s"], path).stdout.splitlines()
        if l.startswith("160000 ")
    )
    declared = declared_urls(path)
    problems, nested = [], []
    for line in st.stdout.splitlines():
        code, rel = line[:2], line[3:].rstrip("/")
        full = Path(path) / rel
        if rel in gitlinks or (code == "??" and (full / ".git").exists()):
            why = nested_problem(full, declared.get(rel, ()), rel,
                                 lambda r=rel: pins_on_base(path, r, base))
            if why:
                problems.append(f"nested repo {rel} {why}")
            else:
                nested.append(rel)
        else:
            problems.append(f"unsaved change: {line}")
    # A submodule at its pin and clean prints nothing, but still makes a plain
    # `git worktree remove` refuse.
    for rel in gitlinks:
        if (Path(path) / rel / ".git").exists() and rel not in nested and not any(rel in p for p in problems):
            why = nested_problem(Path(path) / rel, declared.get(rel, ()), rel,
                                 lambda r=rel: pins_on_base(path, r, base))
            if why:
                problems.append(f"nested repo {rel} {why}")
            else:
                nested.append(rel)
    return problems, nested


def merged_prs():
    """{branch: pr number} for merged PRs. Tests inject it; production asks gh."""
    inj = os.environ.get("NROS_WORKTREE_PRUNE_MERGED_PRS")
    if inj is not None:
        return json.loads(inj)
    if not shutil.which("gh"):
        return {}
    p = subprocess.run(
        ["gh", "pr", "list", "--state", "merged", "--author", "@me", "--limit", "200",
         "--json", "number,headRefName"],
        capture_output=True, text=True,
    )
    if p.returncode != 0:
        return {}
    return {r["headRefName"]: r["number"] for r in json.loads(p.stdout)}


def merged_reason(path, branch, base, prs):
    plus = [l for l in git(["cherry", base, "HEAD"], path).stdout.splitlines() if l.startswith("+")]
    if not plus:
        return f"fully in {base}", None
    if branch and branch in prs:
        left = unpushed(path)
        if left:
            return None, f"PR #{prs[branch]} merged, but {len(left)} commit(s) are on no remote"
        return f"PR #{prs[branch]} merged", None
    return None, f"{len(plus)} commit(s) not in {base}"


def size_of(path):
    try:
        p = subprocess.run(["du", "-sx", "--block-size=1", str(path)],
                           capture_output=True, text=True, timeout=DU_TIMEOUT_S)
        return int(p.stdout.split()[0]), False
    except subprocess.TimeoutExpired:
        return None, True
    except (ValueError, IndexError):
        return None, False


def human(n):
    return "?" if n is None else f"{n / 1024**3:.1f} GB"


def assess(repo, base, me, prs, here):
    """One row per linked worktree: (path, verdict, reason, nested)."""
    rows = []
    for wt in worktrees(repo):
        path = wt["worktree"]
        branch = wt.get("branch", "").removeprefix("refs/heads/") if wt.get("branch") else ""
        if "prunable" in wt or not Path(path).is_dir():
            rows.append((path, "skip", "directory is gone (`git worktree prune` forgets it)", []))
            continue
        if "locked" in wt:
            rows.append((path, "skip", "locked", []))
            continue
        if here and os.path.realpath(path) == os.path.realpath(here):
            rows.append((path, "skip", "this is the worktree you are in", []))
            continue
        owner, problem = ownership(path, base)
        if not me:
            rows.append((path, "skip", "no caller identity (set NROS_WORKTREE_OWNER)", []))
            continue
        if not owner:
            rows.append((path, "skip", f"ownership unproven ({problem})", []))
            continue
        if owner != me:
            rows.append((path, "skip", f"owned by {owner}", []))
            continue
        ok, why = merged_reason(path, branch, base, prs)
        if not ok:
            rows.append((path, "keep", why, []))
            continue
        problems, nested = dirt(path, base)
        if problems:
            rows.append((path, "skip", f"{ok}, but " + "; ".join(problems[:3]), []))
            continue
        rows.append((path, "remove", f"{ok} (note: {problem})" if problem else ok, nested))
    return rows


def remove(repo, path, nested):
    p = git(["worktree", "remove", path], repo, check=False)
    if p.returncode == 0:
        return True, "removed"
    if nested and ("submodule" in p.stderr or "untracked" in p.stderr or "modified" in p.stderr):
        # Only reached after assess() proved every nested repo clean and pushed
        # and the worktree itself clean: --force here deletes nothing unsaved.
        f = git(["worktree", "remove", "--force", path], repo, check=False)
        if f.returncode == 0:
            return True, f"removed (--force: nested repos {', '.join(nested)})"
        return False, f.stderr.strip()
    return False, p.stderr.strip()


def common_root(cwd):
    common = git(["rev-parse", "--path-format=absolute", "--git-common-dir"], cwd).stdout.strip()
    return str(Path(common).parent)


def run(argv, cwd=None):
    cwd = cwd or os.getcwd()
    base = "origin/main"
    if "--base" in argv:
        base = argv[argv.index("--base") + 1]
    me = caller_id()
    if "--mark-new" in argv:
        # GitHub #6736 -- from the post-checkout hook `git worktree add` runs:
        # the tree was just made, by this caller. Silent, never fails.
        target = argv[argv.index("--mark-new") + 1]
        try:
            top = git(["rev-parse", "--show-toplevel"], target).stdout.strip()
            if (me and os.path.realpath(top) != os.path.realpath(common_root(target))
                    and read_marker(target) is None):
                write_marker(target, me, "created")
        except (OSError, RuntimeError):
            pass
        return 0
    if "--mark-if-absent" in argv:
        # GitHub #6736 -- setting a tree up no longer makes it yours: a marker
        # is written only when the tree is created, or by an explicit --mark.
        target = argv[argv.index("--mark-if-absent") + 1]
        try:
            top = git(["rev-parse", "--show-toplevel"], target).stdout.strip()
            if os.path.realpath(top) == os.path.realpath(common_root(target)):
                return 0  # the main checkout is nobody's to prune
            owner, problem = ownership(target, base)
            if not owner:
                print(f"  [NOTE]    this worktree is nobody's ({problem}), so no tool will "
                      "remove or reclaim it; if you made it: just worktree-prune --mark .")
        except (OSError, RuntimeError) as e:
            print(f"  [NOTE]    worktree owner not read: {e}")
        return 0
    if "--mark" in argv:
        target = argv[argv.index("--mark") + 1]
        if not me:
            print("worktree-prune: no caller identity; set NROS_WORKTREE_OWNER", file=sys.stderr)
            return 2
        m = read_marker(target)
        have = m["owner"] if m else ""
        # Any marker naming someone else, a setup-written one included: what
        # it proves is not ours to overrule (GitHub #6736).
        if have and have != me:
            print(f"worktree-prune: {target} is already owned by {have}; not re-marked", file=sys.stderr)
            return 1
        if os.path.realpath(git(["rev-parse", "--show-toplevel"], target).stdout.strip()) \
                == os.path.realpath(common_root(target)):
            print("worktree-prune: that is the main checkout, which is nobody's to prune", file=sys.stderr)
            return 1
        # Judged before it is written: a refused claim leaves no marker.
        owner, problem = judge(new_marker(me, "claimed"), target, base)
        if not owner:
            print(f"worktree-prune: {target} not marked: {problem}", file=sys.stderr)
            return 1
        write_marker(target, me, "claimed")
        print(f"worktree-prune: {target} is owned by {me}")
        return 0
    repo = common_root(cwd)
    here = git(["rev-parse", "--show-toplevel"], cwd).stdout.strip()
    rows = assess(repo, base, me, merged_prs(), here)
    if "--reminder" in argv:
        big = []
        for path, verdict, _, _ in rows:
            if verdict != "remove":
                continue
            n, slow = size_of(path)
            if slow or (n or 0) >= REMINDER_BYTES:
                big.append(f"{Path(path).name} {'>' if slow else ''}{human(n) if n else '?'}")
        if big:
            print(f"ci gate: {len(big)} merged worktree(s) of yours over 10 GB ({', '.join(big)}): "
                  "`just worktree-prune` lists them, `--apply` removes them.")
        return 0
    apply = "--apply" in argv
    if not rows:
        print("worktree-prune: no linked worktrees")
    failed = 0
    for path, verdict, reason, nested in rows:
        if verdict == "remove":
            n, slow = size_of(path)
            sz = f">{DU_TIMEOUT_S}s to count" if slow else human(n)
            if apply:
                ok, msg = remove(repo, path, nested)
                failed += not ok
                print(f"  {'REMOVED' if ok else 'FAILED '} {path}  [{sz}]  {reason}: {msg}")
            else:
                extra = f" (needs --force: nested {', '.join(nested)})" if nested else ""
                print(f"  WOULD REMOVE {path}  [{sz}]  {reason}{extra}")
        else:
            print(f"  {verdict.upper():12} {path}  {reason}")
    if not apply and any(r[1] == "remove" for r in rows):
        print("worktree-prune: dry run; `just worktree-prune --apply` removes the WOULD REMOVE rows")
    return 1 if failed else 0


# ------------------------------------------------------------------ self-test

def _sh(args, cwd, env):
    p = subprocess.run(args, cwd=cwd, env=env, capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError(f"{' '.join(args)}: {p.stderr}")
    return p.stdout


def quiet(fn, *a, **k):
    import contextlib, io
    with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
        return fn(*a, **k)


def self_test():
    home = tempfile.TemporaryDirectory()  # removed when the self-test returns
    env = nros_clear_inherited_git_env(dict(os.environ))
    env.update(GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t",
               GIT_COMMITTER_EMAIL="t@t", GIT_CONFIG_NOSYSTEM="1", HOME=home.name)
    saved = dict(os.environ)
    os.environ.clear()
    os.environ.update(env)
    fails = []
    try:
        with tempfile.TemporaryDirectory() as t:
            t = Path(t)
            G = lambda *a, cwd: _sh(["git", "-c", "protocol.file.allow=always", *a], cwd, env)

            def commit(cwd, name, text="x"):
                (Path(cwd) / name).write_text(text)
                G("add", name, cwd=cwd)
                G("commit", "-q", "-m", name, cwd=cwd)

            # upstream + a submodule source
            G("init", "-q", "--bare", "-b", "main", str(t / "origin.git"), cwd=t)
            G("init", "-q", "--bare", "-b", "main", str(t / "sub.git"), cwd=t)
            G("clone", "-q", str(t / "sub.git"), str(t / "subw"), cwd=t)
            commit(t / "subw", "s")
            G("push", "-q", "origin", "HEAD:main", cwd=t / "subw")
            G("clone", "-q", str(t / "origin.git"), str(t / "main"), cwd=t)
            m = t / "main"
            commit(m, "base")
            G("push", "-q", "origin", "HEAD:main", cwd=m)

            def wt(name, base="origin/main"):
                p = t / name
                G("worktree", "add", "-q", "-b", name, str(p), base, cwd=m)
                return p

            def merge_to_main(src):
                # what the queue does: a rebase-merge, new SHAs, same patches
                G("fetch", "-q", "origin", cwd=m)
                G("checkout", "-q", "--detach", "origin/main", cwd=m)
                for c in reversed(G("rev-list", "origin/main.." + src, cwd=m).split()):
                    G("cherry-pick", "-x", c, cwd=m)  # -x: new SHA, same patch-id
                G("push", "-q", "origin", "HEAD:main", cwd=m)
                G("fetch", "-q", "origin", cwd=m)

            os.environ["NROS_WORKTREE_OWNER"] = "me"
            os.environ["NROS_WORKTREE_SESSION"] = "session_me"
            os.environ.pop("CLAUDE_CODE_BRIDGE_SESSION_ID", None)
            os.environ["NROS_WORKTREE_PRUNE_MERGED_PRS"] = json.dumps({"prmerged": 7, "prunpushed": 8})

            cases = {}
            # 1 owned, rebase-merged, clean -> remove
            p = wt("merged"); commit(p, "a"); G("push", "-q", "origin", "HEAD:merged", cwd=p)
            merge_to_main("merged"); cases["merged"] = "remove"
            # 2 merged, no marker -> skip
            p = wt("nomarker"); cases["nomarker"] = "skip:ownership unproven"
            # 3 merged, other owner -> skip
            p = wt("other"); (private_git_dir(p) / MARKER).write_text("someone\norigin=created\n"); cases["other"] = "skip:owned by someone"
            # 4 owned, merged, tracked edit -> skip
            p = wt("dirty"); (p / "base").write_text("edited"); cases["dirty"] = "skip:unsaved change"
            # 5 owned, merged, untracked plain file -> skip
            p = wt("untracked"); (p / "notes.txt").write_text("n"); cases["untracked"] = "skip:unsaved change"
            # 6 owned, unmerged unpushed commit -> keep
            p = wt("unmerged"); commit(p, "u"); cases["unmerged"] = "keep:not in origin/main"
            # 7 owned, merged then one more local commit -> keep
            p = wt("extra"); commit(p, "e1"); G("push", "-q", "origin", "HEAD:extra", cwd=p)
            merge_to_main("extra"); commit(p, "e2"); cases["extra"] = "keep:not in origin/main"
            # 8 owned, merged, clean nested provisioned repo -> remove (force)
            p = wt("nestok"); G("clone", "-q", str(t / "sub.git"), str(p / "vendor"), cwd=t); cases["nestok"] = "remove"
            # 9 nested repo with an unpushed commit -> skip
            p = wt("nestunpushed"); G("clone", "-q", str(t / "sub.git"), str(p / "vendor"), cwd=t)
            commit(p / "vendor", "local"); cases["nestunpushed"] = "skip:on none of its remotes"
            # 10 nested repo dirty -> skip
            p = wt("nestdirty"); G("clone", "-q", str(t / "sub.git"), str(p / "vendor"), cwd=t)
            (p / "vendor" / "s").write_text("edited"); cases["nestdirty"] = "skip:uncommitted changes"
            # 11 locked -> skip
            p = wt("locked"); G("worktree", "lock", str(p), cwd=m); cases["locked"] = "skip:locked"
            # 12 PR merged (squash-like: + commits) and pushed -> remove
            p = wt("prmerged"); commit(p, "pm"); G("push", "-q", "origin", "HEAD:prmerged", cwd=p); cases["prmerged"] = "remove"
            # 13 PR merged but a commit on no remote -> keep
            p = wt("prunpushed"); commit(p, "pu"); cases["prunpushed"] = "keep:on no remote"
            # 14 real submodule, at pin, clean -> remove (force)
            G("checkout", "-q", "--detach", "origin/main", cwd=m)
            G("submodule", "add", "-q", str(t / "sub.git"), "subm", cwd=m)
            G("commit", "-q", "-m", "submodule", cwd=m)
            G("push", "-q", "origin", "HEAD:main", cwd=m); G("fetch", "-q", "origin", cwd=m)
            p = wt("withsub"); G("submodule", "update", "-q", "--init", cwd=p); cases["withsub"] = "remove"
            # 15 submodule with a local edit -> skip
            p = wt("subdirty"); G("submodule", "update", "-q", "--init", cwd=p)
            (p / "subm" / "s").write_text("edited"); cases["subdirty"] = "skip:uncommitted changes"
            # 16 nested repo at a remote TAG that no branch reaches -> remove
            #    (FreeRTOS-Kernel pinned at V11.2.0: the false positive this
            #    case exists for). Its clone tracks one branch, so local
            #    remote-tracking refs cannot see the tag.
            G("clone", "-q", str(t / "sub.git"), str(t / "tagw"), cwd=t)
            G("checkout", "-q", "--detach", cwd=t / "tagw"); commit(t / "tagw", "rel")
            G("tag", "v1", cwd=t / "tagw"); G("push", "-q", "origin", "v1", cwd=t / "tagw")
            p = wt("nesttag"); G("clone", "-q", "--single-branch", "--no-tags", str(t / "sub.git"), str(p / "vendor"), cwd=t)
            G("fetch", "-q", "origin", "refs/tags/v1", cwd=p / "vendor")
            G("checkout", "-q", "--detach", "FETCH_HEAD", cwd=p / "vendor"); cases["nesttag"] = "remove"
            # 17 nested repo whose own origin is NOT the declared URL, at a branch
            #    tip of the declared one (threadx/kernel: upstream origin, pin on
            #    our fork's branch) -> remove
            G("init", "-q", "--bare", "-b", "main", str(t / "fork.git"), cwd=t)
            commit(t / "tagw", "forkpatch")  # on the fork only, never upstream
            G("push", "-q", str(t / "fork.git"), "HEAD:refs/heads/patches", cwd=t / "tagw")
            G("checkout", "-q", "--detach", "origin/main", cwd=m)
            G("submodule", "add", "-q", "-b", "patches", str(t / "fork.git"), "forked", cwd=m)
            G("commit", "-q", "-m", "fork submodule", cwd=m)
            G("push", "-q", "origin", "HEAD:main", cwd=m); G("fetch", "-q", "origin", cwd=m)
            p = wt("nestfork")
            G("clone", "-q", "--no-tags", str(t / "sub.git"), str(p / "forked"), cwd=t)
            G("fetch", "-q", str(t / "fork.git"), "patches", cwd=p / "forked")
            G("checkout", "-q", "--detach", "FETCH_HEAD", cwd=p / "forked"); cases["nestfork"] = "remove"
            # 18 the same tag pin with a local-only commit on top -> skip
            p = wt("nesttaglocal"); G("clone", "-q", "--no-tags", str(t / "sub.git"), str(p / "vendor"), cwd=t)
            G("fetch", "-q", "origin", "refs/tags/v1", cwd=p / "vendor")
            G("checkout", "-q", "--detach", "FETCH_HEAD", cwd=p / "vendor")
            commit(p / "vendor", "mine"); cases["nesttaglocal"] = "skip:on none of its remotes"
            # 19 a NuttX-shaped nested repo holding only its OWN ignored kernel
            #    outputs -> remove (nano-ros's state lives beside it, issue 2622)
            G("init", "-q", "--bare", "-b", "main", str(t / "nuttx.git"), cwd=t)
            G("clone", "-q", str(t / "nuttx.git"), str(t / "nuttxw"), cwd=t)
            (t / "nuttxw" / ".gitignore").write_text(".config\n*.o\n")
            G("add", ".gitignore", cwd=t / "nuttxw"); G("commit", "-q", "-m", "ignore", cwd=t / "nuttxw")
            G("push", "-q", "origin", "HEAD:main", cwd=t / "nuttxw")
            G("checkout", "-q", "--detach", "origin/main", cwd=m)
            G("submodule", "add", "-q", str(t / "nuttx.git"), "third-party/nuttx/nuttx", cwd=m)
            G("commit", "-q", "-m", "nuttx submodule", cwd=m)
            G("push", "-q", "origin", "HEAD:main", cwd=m); G("fetch", "-q", "origin", cwd=m)

            def nuttxlike(name, extra=None):
                p = wt(name); G("submodule", "update", "-q", "--init", "third-party/nuttx/nuttx", cwd=p)
                n = p / "third-party" / "nuttx" / "nuttx"
                (n / ".config").write_text("CONFIG_X=y\n"); (n / "k.o").write_text("o")
                if extra:
                    (n / extra).write_text("user source")
                return p
            nuttxlike("nuttxgen"); cases["nuttxgen"] = "remove"
            # 20 the same, plus one untracked file -> skip
            nuttxlike("nuttxuser", extra="my_driver.c"); cases["nuttxuser"] = "skip:uncommitted changes"
            # 21 an old build's in-tree state (before issue 2622) is no longer
            #    excused by name -> skip until the next NuttX build retires it
            p = nuttxlike("nuttxold", extra=".nros-nuttx-build.lock"); cases["nuttxold"] = "skip:uncommitted changes"  # nuttx-state-literal-ok: an old in-tree lock
            # 22 a submodule whose clone's origin is STALE, is a repo that never
            #    held the pin, and is not the declared URL, at exactly the
            #    gitlink main records -> remove, with no remote asked.
            #    (A shared module store: upstream threadx as origin, pin on our fork.)
            G("init", "-q", "--bare", "-b", "main", str(t / "pinfork.git"), cwd=t)
            G("clone", "-q", str(t / "sub.git"), str(t / "pinw"), cwd=t)
            commit(t / "pinw", "forkonly"); G("push", "-q", str(t / "pinfork.git"), "HEAD:refs/heads/lp64", cwd=t / "pinw")
            G("checkout", "-q", "--detach", "origin/main", cwd=m)
            G("submodule", "add", "-q", "-b", "lp64", str(t / "pinfork.git"), "pinned", cwd=m)
            G("commit", "-q", "-m", "pinned submodule", cwd=m)
            # the fork branch moves on, so the pin is no longer any remote tip
            commit(t / "pinw", "later"); G("push", "-q", str(t / "pinfork.git"), "HEAD:refs/heads/lp64", cwd=t / "pinw")
            G("push", "-q", "origin", "HEAD:main", cwd=m); G("fetch", "-q", "origin", cwd=m)
            pin = G("rev-parse", "origin/main:pinned", cwd=m).strip()
            p = wt("nestpin")
            G("clone", "-q", "--no-tags", str(t / "sub.git"), str(p / "pinned"), cwd=t)
            G("fetch", "-q", str(t / "pinfork.git"), pin, cwd=p / "pinned")
            G("checkout", "-q", "--detach", pin, cwd=p / "pinned")
            G("config", "-f", str(p / ".gitmodules"), "submodule.pinned.url", "../nowhere.git", cwd=p)
            G("update-index", "--assume-unchanged", ".gitmodules", cwd=p)
            cases["nestpin"] = "remove"
            # 23 the same clone one local commit past the pin -> skip
            p = wt("nestpinlocal")
            G("clone", "-q", "--no-tags", str(t / "sub.git"), str(p / "pinned"), cwd=t)
            G("fetch", "-q", str(t / "pinfork.git"), pin, cwd=p / "pinned")
            G("checkout", "-q", "--detach", pin, cwd=p / "pinned")
            G("config", "-f", str(p / ".gitmodules"), "submodule.pinned.url", "../nowhere.git", cwd=p)
            G("update-index", "--assume-unchanged", ".gitmodules", cwd=p)
            commit(p / "pinned", "past"); cases["nestpinlocal"] = "skip:on none of its remotes"
            # everything except nomarker/other is ours
            for name in cases:
                if name not in ("nomarker", "other"):
                    write_marker(t / name, "me", "created")
            # GitHub #6736 -- 24 merged and clean, but its marker was written by
            # setup, not when the tree was made -> skip
            p = wt("legacy"); commit(p, "lg"); G("push", "-q", "origin", "HEAD:legacy", cwd=p)
            merge_to_main("legacy"); (private_git_dir(p) / MARKER).write_text("me\n")
            cases["legacy"] = "skip:not written when the tree was created"
            # 25 merged and clean, marked at creation by this session, but HEAD's
            #    own commits are another session's -> skip, naming both
            p = wt("adopted")
            (p / "ad").write_text("x"); G("add", "ad", cwd=p)
            G("commit", "-q", "-m", "theirs\n\nClaude-Session: https://claude.ai/code/session_other",
              cwd=p)
            G("push", "-q", "origin", "HEAD:adopted", cwd=p)
            merge_to_main("adopted"); write_marker(p, "me", "created")
            # the process re-logged in since it made the tree: its marker's
            # local id is the identity, and the mismatch is reported
            cases["adopted"] = "remove:note: marker names me (session_me) but HEAD's commits name only session_other"
            # 25b the same commits under a CLAIMED marker -> skip, naming both
            p = wt("claimedother")
            (p / "co").write_text("x"); G("add", "co", cwd=p)
            G("commit", "-q", "-m", "co\n\nClaude-Session: https://claude.ai/code/session_other",
              cwd=p)
            G("push", "-q", "origin", "HEAD:claimedother", cwd=p)
            merge_to_main("claimedother"); write_marker(p, "me", "claimed")
            cases["claimedother"] = "skip:(session_me) but HEAD's commits name only session_other"
            # 26 merged and clean, stacked on a peer's commit: HEAD names the
            #    peer AND this session -> remove
            p = wt("stacked")
            for name, sess in (("st1", "session_other"), ("st2", "session_me")):
                (p / name).write_text("x"); G("add", name, cwd=p)
                G("commit", "-q", "-m", f"{name}\n\nClaude-Session: https://claude.ai/code/{sess}",
                  cwd=p)
            G("push", "-q", "origin", "HEAD:stacked", cwd=p)
            merge_to_main("stacked"); write_marker(p, "me", "created")
            cases["stacked"] = "remove"

            def verdicts(me_override=None):
                if me_override is not None:
                    os.environ["NROS_WORKTREE_OWNER"] = me_override
                rows = assess(str(m), "origin/main", caller_id(), merged_prs(), str(m))
                os.environ["NROS_WORKTREE_OWNER"] = "me"
                return {Path(r[0]).name: r for r in rows}

            got = verdicts()
            for name, want in cases.items():
                v, _, frag = want.partition(":")
                r = got.get(name)
                if r is None or r[1] != v or (frag and frag not in r[2]):
                    fails.append(f"{name}: want {want}, got {r[1:3] if r else None}")

            # negative control: without asking the remote, the tag pin reads
            # unsafe, so case 16 is what the ls-remote step earns
            real = remote_ref_tips
            globals()["remote_ref_tips"] = lambda path, urls=(): set()
            try:
                if not unpushed(t / "nesttag" / "vendor"):
                    fails.append("negative control: a tag pin read as published with no remote asked")
                if not unpushed(t / "nestfork" / "forked"):
                    fails.append("negative control: a fork pin read as published with no remote asked")
            finally:
                globals()["remote_ref_tips"] = real
            # a remote that never answers is bounded by the budget, and proves nothing
            hang = t / "hang.sh"
            hang.write_text("#!/bin/sh\nsleep 30\n"); hang.chmod(0o755)
            v = t / "nesttaglocal" / "vendor"
            G("remote", "add", "slow", "ext::" + str(hang), cwd=v)
            G("config", "protocol.ext.allow", "always", cwd=v)
            saved_budget = globals()["LS_REMOTE_BUDGET_S"]
            globals()["LS_REMOTE_BUDGET_S"] = 2
            _ls_remote_spent[0] = 0.0
            t0 = time.monotonic()
            still = unpushed(v)
            took = time.monotonic() - t0
            globals()["LS_REMOTE_BUDGET_S"] = saved_budget
            _ls_remote_spent[0] = 0.0
            G("remote", "remove", "slow", cwd=v)
            if took > 6:
                fails.append(f"a hanging remote was not bounded ({took:.1f}s)")
            if not still:
                fails.append("a hanging remote proved a local commit published")
            # dry run removes nothing
            before = set(os.listdir(t))
            quiet(run, [], cwd=str(m))
            if set(os.listdir(t)) != before:
                fails.append("dry run removed something")
            # no identity -> nothing is ours
            os.environ["NROS_WORKTREE_OWNER"] = ""
            saved_sid = os.environ.pop("CLAUDE_CODE_SESSION_ID", None)
            if any(r[1] == "remove" for r in verdicts("").values()):
                fails.append("no caller identity still found a worktree to remove")
            if saved_sid:
                os.environ["CLAUDE_CODE_SESSION_ID"] = saved_sid
            # --mark refuses another owner's worktree and the main checkout
            if quiet(run, ["--mark", str(t / "other")], cwd=str(m)) == 0:
                fails.append("--mark took over another owner's worktree")
            if quiet(run, ["--mark", str(m)], cwd=str(m)) == 0:
                fails.append("--mark marked the main checkout")
            # --mark-if-absent marks nothing (GitHub #6736)
            quiet(run, ["--mark-if-absent", str(t / "nomarker")], cwd=str(m))
            if read_marker(t / "nomarker") is not None:
                fails.append("--mark-if-absent marked a worktree it only set up")
            # --mark-new marks an unmarked tree as created, never re-attributes
            # one, never marks the main checkout, needs an identity
            quiet(run, ["--mark-new", str(t / "nomarker")], cwd=str(m))
            got_m = read_marker(t / "nomarker") or {}
            if (got_m.get("owner"), got_m.get("origin"), got_m.get("claude-session")) \
                    != ("me", "created", "session_me"):
                fails.append(f"--mark-new did not mark a new worktree as created: {got_m}")
            (private_git_dir(t / "nomarker") / MARKER).unlink()
            quiet(run, ["--mark-new", str(t / "other")], cwd=str(m))
            if owner_of(t / "other") != "someone":
                fails.append("--mark-new re-attributed another owner's worktree")
            quiet(run, ["--mark-new", str(m)], cwd=str(m))
            if (private_git_dir(m) / MARKER).exists():
                fails.append("--mark-new marked the main checkout")
            os.environ["NROS_WORKTREE_OWNER"] = ""
            sid = os.environ.pop("CLAUDE_CODE_SESSION_ID", None)
            quiet(run, ["--mark-new", str(t / "nomarker")], cwd=str(m))
            if (private_git_dir(t / "nomarker") / MARKER).exists():
                fails.append("--mark-new wrote a marker with no caller identity")
            os.environ["NROS_WORKTREE_OWNER"] = "me"
            if sid:
                os.environ["CLAUDE_CODE_SESSION_ID"] = sid
            # an explicit --mark of an unmarked tree whose commits are another
            # session's is refused, and leaves no marker
            p = wt("theirsonly")
            (p / "to").write_text("x"); G("add", "to", cwd=p)
            G("commit", "-q", "-m", "t\n\nClaude-Session: https://claude.ai/code/session_other", cwd=p)
            if quiet(run, ["--mark", str(p)], cwd=str(m)) == 0:
                fails.append("--mark claimed a tree whose commits are another session's")
            if read_marker(p) is not None:
                fails.append("a refused --mark left its marker written")
            # --mark never overrules a setup-written marker naming someone else,
            # even on a tree whose commits name nobody
            p = wt("legacyother"); (private_git_dir(p) / MARKER).write_text("someone\n")
            if quiet(run, ["--mark", str(p)], cwd=str(m)) == 0 or owner_of(p):
                fails.append("--mark took over another owner's setup-written marker")
            # GitHub #6736 -- the real hook: a repository that carries it, its
            # lib and this script, run by git itself on `git worktree add`.
            # A new tree is marked as created by the caller; a checkout of an
            # existing branch in it is not a creation and changes nothing.
            if (ROOT / ".githooks" / "post-checkout").is_file():
                h = t / "hooked"
                G("init", "-q", "-b", "main", str(h), cwd=t)
                for rel in (".githooks/post-checkout", "scripts/worktree-prune.py",
                            "scripts/lib/git-hook-env.sh", "scripts/lib/git_hook_env.py"):
                    (h / rel).parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(ROOT / rel, h / rel)
                G("add", "-A", cwd=h)
                G("commit", "-q", "-m", "hooked", cwd=h)
                G("config", "core.hooksPath", ".githooks", cwd=h)
                as_me = dict(env, NROS_WORKTREE_OWNER="me", NROS_WORKTREE_SESSION="session_me")
                _sh(["git", "worktree", "add", "-q", "-b", "fresh", str(t / "hookedwt")], h, as_me)
                hm = read_marker(t / "hookedwt") or {}
                if (hm.get("owner"), hm.get("origin")) != ("me", "created"):
                    fails.append(f"`git worktree add` did not mark the tree it created: {hm}")
                if (private_git_dir(h) / MARKER).exists():
                    fails.append("the hook marked the main checkout")
                (private_git_dir(t / "hookedwt") / MARKER).unlink()
                _sh(["git", "checkout", "-q", "-b", "other-branch"], t / "hookedwt", as_me)
                if read_marker(t / "hookedwt") is not None:
                    fails.append("an ordinary checkout marked the tree")
            # the worktree you are in is never removed
            here_rows = assess(str(m), "origin/main", "me", merged_prs(), str(t / "merged"))
            if any(Path(r[0]).name == "merged" and r[1] == "remove" for r in here_rows):
                fails.append("the caller's own current worktree was a removal candidate")
            # remove() itself never forces past a refusal that is not about
            # nested repos, even if a caller skipped assess()
            ok, _ = remove(str(m), str(t / "untracked"), [])
            if ok or not (t / "untracked").exists():
                fails.append("remove() forced away a worktree with an untracked file")
            # apply removes exactly the remove rows, and every skip survives
            quiet(run, ["--apply"], cwd=str(m))
            for name, want in cases.items():
                want = want.partition(":")[0]
                exists = (t / name).exists()
                if want == "remove" and exists:
                    fails.append(f"{name}: --apply left it")
                if want != "remove" and not exists:
                    fails.append(f"{name}: --apply REMOVED a worktree it had to keep")
            if (t / "subw").exists() is False or not (t / "sub.git").exists():
                fails.append("a submodule's source was touched")
            # no git argv in this file may carry deinit (issue 2505): look for
            # it as a quoted argument, which is the only way one could be passed
            quoted = chr(34) + "dein" + "it" + chr(34)
            if quoted in Path(__file__).read_text():
                fails.append("the script passes `deinit` to git (issue 2505)")
    finally:
        os.environ.clear()
        os.environ.update(saved)
    for f in fails:
        print(f"worktree-prune self-test FAIL: {f}", file=sys.stderr)
    if fails:
        return 1
    print("worktree-prune self-test: OK (27 worktree cases, the no-remote negative control, a hanging remote, dry run, identity, --mark, --mark-new, the creation hook, --mark-if-absent, current worktree, --apply)")
    return 0


WIRING = (
    ("justfile", "--mark-if-absent .", "`just setup-worktree` no longer says when a worktree is nobody's"),
    (".githooks/post-checkout", "worktree-prune.py --mark-new", "`git worktree add` no longer marks the tree it creates"),
    ("just/ci.just", "worktree-prune.py --reminder", "`just ci gate` no longer prints the merged-worktree reminder"),
)


def wiring_problems(root):
    out = []
    for rel, needle, why in WIRING:
        try:
            if needle not in (Path(root) / rel).read_text():
                out.append(f"{rel}: {why} (no `{needle}`)")
        except OSError as e:
            out.append(f"{rel}: unreadable ({e})")
    return out


def main(argv):
    # The negative controls run on EVERY path (check-gate-selftests): a
    # removal tool whose refusals have decayed must not remove anything. They
    # take ~0.5 s on scratch repositories and touch nothing else.
    if "--mark-new" in argv:
        # Writes one marker, removes nothing, and runs inside `git worktree
        # add` (the post-checkout hook): no self-test on this path.
        nros_clear_inherited_git_env()
        return run(argv)
    advisory = "--mark-if-absent" in argv or "--reminder" in argv
    rc = quiet(self_test) if (advisory or "--gate" not in argv) else self_test()
    if rc != 0:
        if advisory:
            print("  [NOTE]    worktree-prune's self-test failed; skipped (just check worktree-prune)")
            return 0
        print("worktree-prune: self-test FAILED; refusing to act (run --self-test for the cases)",
              file=sys.stderr)
        return 1
    if "--self-test" in argv:
        return 0
    if "--gate" in argv:
        probs = wiring_problems(Path(__file__).resolve().parent.parent)
        for p in probs:
            print(f"check-worktree-prune: {p}", file=sys.stderr)
        if probs:
            return 1
        print("check-worktree-prune: OK (self-test, creation marks, setup-worktree says, ci gate reminds)")
        return 0
    nros_clear_inherited_git_env()
    return run(argv)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
