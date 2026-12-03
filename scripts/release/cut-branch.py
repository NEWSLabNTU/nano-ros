#!/usr/bin/env python3
"""cut-branch — cut `release/<name>` from a main commit and record the cut (RFC-0148 D2).

phase-595 W4. A monthly release is branched from `main` on its announced day
and is never re-cut. A re-cut is invisible after the fact: a branch made
again from a newer main is just a branch whose merge base moved. So the cut
is RECORDED: this pushes, in one atomic push,

  * `refs/heads/release/<name>` at <sha>, and
  * the annotated tag `cut/<version>` at <sha>,

and `release-branch-frozen.py` measures the branch against that tag from then
on. It refuses a re-cut, anything on top of the cut that is not a
`git cherry-pick -x` of a main commit, and a `cut/` tag that is not on main.

The tag lives outside `nros-*` on purpose: `nros-*` is the published
releases' namespace, which `changelog-audit.py` and the release workflow
describe against.

Refuses, before pushing anything:
  * <sha> is not a commit on <remote>/main;
  * the branch, `cut/<version>` or `nros-<version>` already exists on <remote>.

Without `--push` it prints what it would push and changes nothing.

  cut-branch.py --version 0.6.0-nros13 --branch release/nros13 --sha <main-sha> [--remote origin] [--push]
  cut-branch.py --self-test
"""
import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402
from git_history import ancestry  # noqa: E402

CUT_TAG = "cut/{version}"


def git(args, cwd):
    return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True)


def plan(cwd, remote, version, branch, sha):
    """(ok, [lines], [push refspecs]). Reads the remote; changes nothing."""
    if not branch.startswith("release/"):
        return False, [f"{branch} is not a release/<name> branch"], []
    f = git(["fetch", "-q", remote, "main"], cwd)
    if f.returncode != 0:
        return False, [f"could not fetch {remote}/main: {f.stderr.strip()}"], []
    full = git(["rev-parse", "-q", "--verify", f"{sha}^{{commit}}"], cwd).stdout.strip()
    if not full:
        return False, [f"{sha} is not a commit here (fetch it, or check the sha)"], []
    main = git(["rev-parse", "FETCH_HEAD"], cwd).stdout.strip()
    on = ancestry(cwd, full, main)
    if on is not True:
        why = "cannot tell (truncated history)" if on is not False else "it is not"
        return False, [f"{full[:10]} must be a commit on {remote}/main ({main[:10]}): {why}"], []
    ctag = CUT_TAG.format(version=version)
    refs = [f"refs/heads/{branch}", f"refs/tags/{ctag}", f"refs/tags/nros-{version}"]
    ls = git(["ls-remote", remote, *refs], cwd)
    if ls.returncode != 0:
        return False, [f"could not list {remote}: {ls.stderr.strip()}"], []
    taken = [ln.split()[1] for ln in ls.stdout.splitlines() if ln.strip()]
    if taken:
        return False, [f"already on {remote}: {', '.join(taken)}. A release branch is cut once "
                       "and never re-cut (RFC-0148 D2); a fix reaches it as `git cherry-pick -x`"], []
    return True, [f"cut {branch} at {full[:10]} (on {remote}/main), recorded as {ctag}"], \
        [f"{full}:refs/heads/{branch}", f"refs/tags/{ctag}"]


def cut(cwd, remote, version, branch, sha, push):
    ok, out, specs = plan(cwd, remote, version, branch, sha)
    if not ok:
        return False, out
    full = specs[0].split(":")[0]
    ctag = CUT_TAG.format(version=version)
    if not push:
        return True, out + [f"(dry run) git tag -a {ctag} {full[:10]} && "
                            f"git push --atomic {remote} {' '.join(specs)}"]
    t = git(["tag", "-a", ctag, full, "-m", f"{branch} cut from main at {full} (RFC-0148 D2)"], cwd)
    if t.returncode != 0:
        return False, [f"could not tag {ctag}: {t.stderr.strip()}"]
    p = git(["push", "--atomic", remote, *specs], cwd)
    if p.returncode != 0:
        git(["tag", "-d", ctag], cwd)
        return False, [f"the push was refused, so neither ref moved: {p.stderr.strip()}"]
    return True, out + [f"pushed {branch} and {ctag}"]


def self_test():
    env = nros_clear_inherited_git_env(dict(os.environ))
    env.update(GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t",
               GIT_COMMITTER_EMAIL="t@t", GIT_CONFIG_NOSYSTEM="1")
    saved = dict(os.environ)
    os.environ.clear()
    os.environ.update(env)
    fails = []
    try:
        with tempfile.TemporaryDirectory() as t:
            bare, work = str(Path(t, "remote.git")), str(Path(t, "work"))

            def g(cwd, *a):
                p = git(list(a), cwd)
                if p.returncode != 0:
                    raise RuntimeError(f"git {a}: {p.stderr}")
                return p.stdout.strip()

            g(t, "init", "-q", "--bare", "-b", "main", bare)
            g(t, "init", "-q", "-b", "main", work)
            Path(work, "a").write_text("1")
            g(work, "add", "a")
            g(work, "commit", "-q", "-m", "m1")
            m1 = g(work, "rev-parse", "HEAD")
            g(work, "remote", "add", "origin", bare)
            g(work, "push", "-q", "origin", "main")
            g(work, "checkout", "-q", "-b", "side")
            Path(work, "b").write_text("2")
            g(work, "add", "b")
            g(work, "commit", "-q", "-m", "side")
            side = g(work, "rev-parse", "HEAD")
            g(work, "checkout", "-q", "main")

            def remote_has(ref):
                return bool(git(["ls-remote", bare, ref], work).stdout.strip())

            ok, out = cut(work, "origin", "9.0", "release/x9", m1, push=False)
            if not ok or remote_has("refs/heads/release/x9"):
                fails.append(f"a dry run must plan and push nothing: {ok} {out}")
            ok, out = cut(work, "origin", "9.0", "release/x9", side, push=True)
            if ok or "must be a commit on origin/main" not in out[0]:
                fails.append(f"a sha off main must be refused: {out}")
            ok, out = cut(work, "origin", "9.0", "x9", m1, push=True)
            if ok:
                fails.append("a branch outside release/ must be refused")
            ok, out = cut(work, "origin", "9.0", "release/x9", m1, push=True)
            if not ok or not (remote_has("refs/heads/release/x9") and remote_has("refs/tags/cut/9.0")):
                fails.append(f"a cut must push the branch AND its cut tag: {out}")
            kind = git(["cat-file", "-t", "cut/9.0"], work).stdout.strip()
            if kind != "tag":
                fails.append(f"the cut tag must be annotated, got {kind!r}")
            ok, out = cut(work, "origin", "9.0", "release/x9", m1, push=True)
            if ok or "already on origin" not in out[0]:
                fails.append(f"a second cut (a re-cut) must be refused: {out}")
            g(work, "push", "-q", "origin", f"{m1}:refs/tags/nros-8.0")
            ok, out = cut(work, "origin", "8.0", "release/x8", m1, push=True)
            if ok or "nros-8.0" not in out[0]:
                fails.append(f"a published version must be refused: {out}")
    finally:
        os.environ.clear()
        os.environ.update(saved)
    for f in fails:
        print(f"cut-branch self-test FAIL: {f}", file=sys.stderr)
    if fails:
        return 1
    print("cut-branch self-test: OK (dry run pushes nothing, off-main sha, non-release branch, "
          "branch + annotated cut tag pushed, re-cut refused, published version refused)")
    return 0


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--version")
    ap.add_argument("--branch")
    ap.add_argument("--sha")
    ap.add_argument("--remote", default="origin")
    ap.add_argument("--push", action="store_true", help="push; without it, print the plan only")
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args(argv)
    rc = self_test()
    if a.self_test or rc != 0:
        if rc != 0 and not a.self_test:
            print("::error::cut-branch: its self-test fails; nothing is cut")
        return rc
    if not (a.version and a.branch and a.sha):
        ap.error("--version, --branch and --sha are required")
    nros_clear_inherited_git_env()
    ok, out = cut(os.getcwd(), a.remote, a.version, a.branch, a.sha, a.push)
    print(("" if ok else "error: ") + out[0])
    for line in out[1:]:
        print(line)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
