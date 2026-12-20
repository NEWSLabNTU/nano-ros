#!/usr/bin/env python3
"""Every root `target-<suffix>/` directory is ignored, by ONE rule.

`nros_scoped_target_dir <suffix>` (scripts/build/cargo.sh) and the fixture
builds put cargo scratch at `<checkout>/target-<suffix>/`, a SIBLING of
`target/`, so the root `.gitignore`'s `/target/` line does not cover it.

Those entries used to be listed one per suffix, and this gate derived the
required list from the call sites in the tree (issues 1491, 1503, #5565). That
answered "does THIS tree ignore the dirs THIS tree makes", which is narrower
than the hazard: a gate slot shared across pull requests keeps one branch's
scoped dir on disk when the next branch's tree is checked out, and that tree
has neither the recipe nor its ignore line. The directory was then untracked
and not ignored, so pristine-checkout's overlay (which copies the files git
would ADD) carried it into its clean clone, where two doc gates read it and the
gate run was voided.

So the root `.gitignore` holds one rule, `/target-*/`, and this gate asks two
things BEHAVIOURALLY, through git rather than by reading the file:

  * git ignores a root `target-<anything>/` path (`git check-ignore`), so a
    scoped dir from any branch, past or future, is covered;
  * no tracked path starts with `target-` at the root, so the rule hides no
    file somebody meant to commit.

Self-tests run on the normal path (CLAUDE.md: a gate that works is not a gate
that runs).
"""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
from pathlib import Path

# Issue 0986 — the self-test builds a throwaway repository with `git init`, and
# an inherited `GIT_DIR` makes that rewrite the CALLER's repository instead.
# `check-hook-repo-side-effects` holds every repo-planting gate to this.
sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

NAME = "check-scoped-target-dirs-ignored"
RULE = "/target-*/"
# Root paths the rule must ignore: a plain suffix, a composed one, and one no
# recipe has ever named (another branch's dir in a shared slot).
PROBES = ("target-check-c/x", "target-board-transport-variants-a/x", "target-zz-other-branch/x")


def _git(root: Path, *args: str, env: dict | None = None) -> subprocess.CompletedProcess:
    return subprocess.run(["git", *args], cwd=root, capture_output=True, text=True, env=env)


def check(root: Path, env: dict | None = None) -> list[str]:
    findings = []
    for probe in PROBES:
        r = _git(root, "check-ignore", "-q", "--no-index", probe, env=env)
        if r.returncode == 1:
            findings.append(
                f"`{probe.split('/')[0]}/` at the root is NOT ignored: the root `.gitignore`"
                f" must carry `{RULE}`"
            )
        elif r.returncode != 0:
            findings.append(f"`git check-ignore {probe}` failed (rc={r.returncode}): {r.stderr.strip()}")
    r = _git(root, "ls-files", "-z", "--", ":(top,glob)target-*", ":(top,glob)target-*/**", env=env)
    if r.returncode != 0:
        findings.append(f"`git ls-files` failed (rc={r.returncode}): {r.stderr.strip()}")
    else:
        tracked = sorted({p for p in r.stdout.split("\0") if p})
        for p in tracked:
            findings.append(f"`{p}` is tracked under a root `target-*` name, which `{RULE}` hides")
    return findings


# --------------------------------------------------------------------------- #
# self-test
# --------------------------------------------------------------------------- #

def _plant(root: Path, gitignore: str, files: dict[str, str]) -> dict:
    env = nros_clear_inherited_git_env(dict(os.environ))
    (root / ".gitignore").write_text(gitignore, encoding="utf-8")
    for rel, body in files.items():
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(body, encoding="utf-8")
    subprocess.run(["git", "init", "-q"], cwd=root, check=True, env=env)
    subprocess.run(["git", "add", "-A"], cwd=root, check=True, env=env)
    return env


def self_test() -> int:
    bad = []

    def case(name: str, gitignore: str, files: dict[str, str], force_add: str | None, want_red: bool):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            env = _plant(root, gitignore, files)
            if force_add:
                subprocess.run(["git", "add", "-f", force_add], cwd=root, check=True, env=env)
            red = bool(check(root, env))
            if red != want_red:
                bad.append(f"{name}: {'red' if red else 'green'}, want {'red' if want_red else 'green'}")

    case("the root rule, nothing tracked", f"/target/\n{RULE}\n", {"a.txt": "x"}, None, False)
    case("per-suffix lines only (the old shape)", "/target/\n/target-check-c/\n", {"a.txt": "x"}, None, True)
    case("no rule at all", "/target/\n", {"a.txt": "x"}, None, True)
    case("a nested rule, not a root one", "/target/\nsub/target-*/\n", {"a.txt": "x"}, None, True)
    case("the rule, but a tracked root target- file", f"/target/\n{RULE}\n",
         {"target-keep/README": "x"}, "target-keep/README", True)
    case("the rule, a target- name deeper down is fine", f"/target/\n{RULE}\n",
         {"docs/target-notes.md": "x"}, None, False)
    if bad:
        print(f"{NAME}: SELF-TEST FAILED", file=sys.stderr)
        for b in bad:
            print(f"    {b}", file=sys.stderr)
        return 1
    return 0


def main() -> int:
    if "--selftest" in sys.argv or "--self-test" in sys.argv:
        rc = self_test()
        if rc == 0:
            print(f"{NAME}: self-test OK")
        return rc
    if self_test() != 0:
        print(f"{NAME}: FAILED — its own self-test does not pass", file=sys.stderr)
        return 1
    root = Path(_git(Path.cwd(), "rev-parse", "--show-toplevel").stdout.strip())
    findings = check(root)
    if findings:
        print(f"{NAME}: FAILED", file=sys.stderr)
        for f in findings:
            print(f"    {f}", file=sys.stderr)
        return 1
    print(f"{NAME}: OK (every root `target-*/` dir is ignored by `{RULE}`; none is tracked)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
