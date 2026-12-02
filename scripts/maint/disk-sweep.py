#!/usr/bin/env python3
"""Weekly cleanup of YOUR worktrees' stale cargo artifacts (#5201).

A worktree that ran a gate holds tens to hundreds of GiB of build output, and
most of it is artifacts no build has read for weeks: old fingerprints, old
dependency versions, old profiles. `cargo sweep --time <days>` removes exactly
those and keeps everything a recent build used, so the next build stays warm.

What it may touch, and nothing else:

  OWNER    only worktrees whose `nros-owner` marker names the caller
           (`$NROS_WORKTREE_OWNER`, else `$CLAUDE_CODE_SESSION_ID`). This is
           the same marker and the same rule as `scripts/worktree-prune.py`.
           The main checkout and unmarked worktrees are listed and skipped.
  IGNORED  only a top-level `target` or `target-*` directory that git says is
           ignored (`git check-ignore`). A tracked or unignored path is never
           swept, whatever its name.
  STALE    only what `cargo sweep --time <days>` selects inside it: files of
           a target dir not used in `<days>` days (default 14).

Dry run by default (`cargo sweep --dry-run`); `--apply` deletes. Scratch
directories are not this script's job: `just setup-disk-sweep` installs a
`systemd-tmpfiles` rule for the caller's own scratch, and a weekly user timer
that runs this with `--apply`.

Usage:
  disk-sweep.py [--apply] [--days N]
  disk-sweep.py --self-test
"""
from __future__ import annotations

import importlib.util
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "scripts" / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

_spec = importlib.util.spec_from_file_location("worktree_prune",
                                               REPO / "scripts" / "worktree-prune.py")
wp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(wp)


def candidates(path: Path) -> list[Path]:
    """The ignored top-level cargo target dirs of one worktree."""
    out = []
    for d in sorted(path.glob("target*")):
        if not d.is_dir() or not (d.name == "target" or d.name.startswith("target-")):
            continue
        r = subprocess.run(["git", "check-ignore", "-q", d.name], cwd=path)
        if r.returncode == 0:
            out.append(d)
    return out


def plan(repo: str, me: str):
    """`[(worktree, verdict, dirs)]`: verdict is `sweep` or why it is skipped."""
    rows = []
    for item in wp.worktrees(repo):
        path = Path(item["worktree"])
        if not path.is_dir():
            continue
        if not me:
            rows.append((path, "skip: no caller id (NROS_WORKTREE_OWNER)", []))
            continue
        owner = wp.owner_of(str(path))
        if owner != me:
            rows.append((path, "skip: " + ("not yours" if owner else "no nros-owner marker"), []))
            continue
        rows.append((path, "sweep", candidates(path)))
    return rows


def main(argv: list[str]) -> int:
    # Nothing here is meant to touch the repository a git hook's environment
    # names: every git call reads the worktrees it lists, by path.
    nros_clear_inherited_git_env()
    if argv[:1] == ["--self-test"]:
        return self_test()
    # The negative control on the normal path: a sweep whose ownership or
    # ignore check has drifted must not get to delete anything.
    if self_test(quiet=True) != 0:
        print("disk-sweep: NOT RUN — its self-test failed (above).", file=sys.stderr)
        return 1
    apply = "--apply" in argv
    days = "14"
    if "--days" in argv:
        days = argv[argv.index("--days") + 1]
    sweep = shutil.which("cargo-sweep")
    if not sweep:
        print("disk-sweep: cargo-sweep is not installed. Install it with "
              "`nros setup --tool cargo-sweep`.", file=sys.stderr)
        return 1
    repo = wp.common_root(os.getcwd())
    rc = 0
    for path, verdict, dirs in plan(repo, wp.caller_id()):
        print(f"{path}: {verdict}")
        for d in dirs:
            cmd, env = sweep_cmd(path, d, days, apply)
            print(f"  CARGO_TARGET_DIR={d} {' '.join(cmd)}")
            r = subprocess.run(cmd, capture_output=True, text=True, env={**os.environ, **env})
            # cargo-sweep logs to stderr; its last line is the verdict, or
            # the error when it failed.
            out = (r.stdout + r.stderr).strip().splitlines()
            tail = next((ln for ln in reversed(out) if ln.strip()), "")
            print(f"    {tail}" if tail else "    (no output)")
            if r.returncode != 0:
                print(f"    FAILED (rc {r.returncode})")
                rc = 1
    if not apply:
        print("disk-sweep: dry run. `--apply` deletes what is listed.")
    return 1 if rc else 0


def sweep_cmd(worktree, target, days, apply):
    """(argv, env) for one target dir.

    cargo-sweep's PATH is a cargo PROJECT, never a target dir: it runs
    `cargo metadata` there to find the target dir, which a target dir has no
    manifest for ("manifest path .../target/Cargo.toml does not exist", found
    by the first dry run on a real host). A `target-*` sibling is reached the
    way cargo reaches it, through CARGO_TARGET_DIR.
    """
    cmd = ["cargo", "sweep"] + ([] if apply else ["--dry-run"]) + ["--time", str(days), str(worktree)]
    return cmd, {"CARGO_TARGET_DIR": str(target)}


def self_test(quiet: bool = False) -> int:
    # The scratch repository must never write into the caller's: a git hook
    # or a linked worktree exports GIT_DIR & co (issues 0986/0988).
    nros_clear_inherited_git_env()
    env = dict(os.environ)
    fails = []
    with tempfile.TemporaryDirectory() as t:
        root = Path(t) / "main"
        root.mkdir()

        def sh(*a, cwd=root):
            subprocess.run(a, cwd=cwd, check=True, capture_output=True, env=env)

        sh("git", "init", "-q")
        (root / ".gitignore").write_text("/target*/\n")
        (root / "keep").write_text("x")
        sh("git", "add", ".gitignore", "keep")
        sh("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init")
        mine, theirs, bare = (Path(t) / n for n in ("mine", "theirs", "bare"))
        for w in (mine, theirs, bare):
            sh("git", "worktree", "add", "-q", "--detach", str(w))
        for w in (mine, theirs, bare):
            (w / "target").mkdir()
            (w / "target-x").mkdir()
            (w / "targetish").mkdir()
        (mine / "target-tracked").mkdir()
        (mine / "target-tracked" / "f").write_text("tracked")
        # A tracked target-* dir: un-ignore it, then track it.
        (mine / ".gitignore").write_text("/target*/\n!/target-tracked/\n")
        for w, who in ((mine, "me"), (theirs, "other")):
            git_dir = subprocess.run(["git", "rev-parse", "--absolute-git-dir"], cwd=w,
                                     check=True, capture_output=True, text=True,
                                     env=env).stdout.strip()
            Path(git_dir, wp.MARKER).write_text(who)
        planned = plan(str(root), "me")
        rows = {p.name: (v, sorted(d.name for d in ds)) for p, v, ds in planned}
        scope = Path(t).resolve()
        reached = [p for p, _, ds in planned for p in [p, *ds]]
        checks = [
            ("it lists no path outside the repository it was given (#5226 regression)",
             all(Path(p).resolve().is_relative_to(scope) for p in reached) and len(rows) == 3),
            ("my worktree's ignored target dirs are swept",
             rows.get("mine") == ("sweep", ["target", "target-x"])),
            ("an unignored target-* dir is never swept",
             "target-tracked" not in rows.get("mine", ("", []))[1]),
            ("another owner's worktree is skipped", rows.get("theirs", ("",))[0] == "skip: not yours"),
            ("an unmarked worktree is skipped",
             rows.get("bare", ("",))[0] == "skip: no nros-owner marker"),
            ("the main checkout is never listed", "main" not in rows),
            ("no caller id sweeps nothing",
             all(v.startswith("skip") for _, v, _ in plan(str(root), ""))),
            ("cargo-sweep gets the PROJECT, and the target dir through CARGO_TARGET_DIR",
             sweep_cmd("/w", "/w/target-x", 14, False)
             == (["cargo", "sweep", "--dry-run", "--time", "14", "/w"], {"CARGO_TARGET_DIR": "/w/target-x"})),
            ("--apply drops --dry-run",
             "--dry-run" not in sweep_cmd("/w", "/w/target", 14, True)[0]),
        ]
        for name, ok in checks:
            if not quiet or not ok:
                print(f"  {'ok  ' if ok else 'FAIL'} {name}", file=sys.stderr if quiet else sys.stdout)
            if not ok:
                fails.append(name)
    if fails:
        print(f"disk-sweep self-test: FAILED ({len(fails)})", file=sys.stderr)
        return 1
    if not quiet:
        print(f"disk-sweep self-test: OK ({len(checks)} checks)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
