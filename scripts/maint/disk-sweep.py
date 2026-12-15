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
  IGNORED  only a cargo target dir (found by cargo's own marker, anywhere
           inside a git-IGNORED dir: scripts/lib/build_output.py). A tracked
           or unignored path is never swept, whatever its name.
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
import disk_incidents  # noqa: E402
import build_output  # noqa: E402

_spec = importlib.util.spec_from_file_location("worktree_prune",
                                               REPO / "scripts" / "worktree-prune.py")
wp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(wp)


def candidates(path: Path) -> list[Path]:
    """The worktree's ignored cargo target dirs, found by cargo's own marker
    wherever they are (scripts/lib/build_output.py). A `target*` name glob
    missed `build/metadata-probe/.shared-target`, 117G on 241's warm tree
    (phase-596 W4)."""
    return [d for d in build_output.candidates(path) if build_output.is_cargo_target(d)]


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
        owner, problem = wp.ownership(str(path))
        if owner != me:
            rows.append((path, "skip: " + ("not yours" if owner else problem), []))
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
    swept = losses = 0
    free_before = _free_gib(repo)
    for path, verdict, dirs in plan(repo, wp.caller_id()):
        print(f"{path}: {verdict}")
        # The proof that a real run deleted no tracked or unignored file: the
        # worktree's own `git ls-files` view, taken before and checked after.
        before = visible_files(path) if apply and dirs else None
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
        if before is not None:
            swept += 1
            gone = lost(before, path)
            if gone:
                losses += 1
                rc = 1
                print(f"  LOSS: {len(gone)} tracked or unignored file(s) are gone after the "
                      f"sweep, e.g. {', '.join(gone[:5])}")
                disk_incidents.record("sweep-loss", worktree=str(path), n=len(gone),
                                      sample=gone[:5], owner=wp.caller_id())
            else:
                print("  proof: no tracked or unignored file was removed")
    if apply:
        # One line per real run: `just disk-incidents --hosts` lists the hosts
        # the timer runs on from these, so nobody keeps that list by hand.
        disk_incidents.record("sweep-run", owner=wp.caller_id(), worktrees=swept,
                              losses=losses, rc=1 if rc else 0,
                              free_gib_before=free_before, free_gib_after=_free_gib(repo))
    if not apply:
        print("disk-sweep: dry run. `--apply` deletes what is listed.")
    return 1 if rc else 0


def _free_gib(path) -> int | None:
    try:
        return shutil.disk_usage(path).free // (1024 ** 3)
    except OSError:
        return None


def visible_files(worktree: Path) -> set[str]:
    """What git shows in a worktree: tracked files plus untracked ones that are
    NOT ignored. A sweep may delete only ignored output, so every path here
    must still exist afterwards."""
    r = subprocess.run(["git", "ls-files", "-co", "--exclude-standard", "-z"],
                       cwd=worktree, capture_output=True, check=True)
    return {p for p in r.stdout.decode(errors="surrogateescape").split("\0") if p}


def lost(before: set[str], worktree: Path) -> list[str]:
    """The paths of `before` that no longer exist, sorted."""
    root = Path(worktree)
    return sorted(p for p in before if not os.path.lexists(root / p))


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
        (root / ".gitignore").write_text("/target*/\n/build/\n")
        (root / "keep").write_text("x")
        sh("git", "add", ".gitignore", "keep")
        sh("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init")
        mine, theirs, bare = (Path(t) / n for n in ("mine", "theirs", "bare"))
        for w in (mine, theirs, bare):
            sh("git", "worktree", "add", "-q", "--detach", str(w))
        for w in (mine, theirs, bare):
            # Cargo target dirs are found by cargo's marker, not by name: a
            # `target*` dir with none is not one, and one nested under an
            # ignored build dir is (the metadata probe's, phase-596 W4).
            for d in ("target", "target-x", "build/probe/.shared-target"):
                (w / d).mkdir(parents=True)
                (w / d / ".rustc_info.json").write_text("{}")
            (w / "targetish").mkdir()
        (mine / "target-tracked").mkdir()
        (mine / "target-tracked" / "f").write_text("tracked")
        (mine / "target-tracked" / ".rustc_info.json").write_text("{}")
        # A tracked target-* dir: un-ignore it, then track it.
        (mine / ".gitignore").write_text("/target*/\n/build/\n!/target-tracked/\n")
        for w, who in ((mine, "me"), (theirs, "other")):
            git_dir = subprocess.run(["git", "rev-parse", "--absolute-git-dir"], cwd=w,
                                     check=True, capture_output=True, text=True,
                                     env=env).stdout.strip()
            Path(git_dir, wp.MARKER).write_text(who + "\norigin=created\n")
        # The per-run proof: an ignored file may go, a visible one may not.
        (mine / "target" / "artifact").write_text("built")
        (mine / "notes.txt").write_text("untracked, unignored")
        seen = visible_files(mine)
        (mine / "target" / "artifact").unlink()
        quiet_loss = lost(seen, mine)
        (mine / "keep").unlink()
        (mine / "notes.txt").unlink()
        loud_loss = lost(seen, mine)
        sh("git", "checkout", "--", "keep", cwd=mine)
        planned = plan(str(root), "me")
        rows = {p.name: (v, sorted(d.name for d in ds)) for p, v, ds in planned}
        scope = Path(t).resolve()
        reached = [p for p, _, ds in planned for p in [p, *ds]]
        checks = [
            ("it lists no path outside the repository it was given (#5226 regression)",
             all(Path(p).resolve().is_relative_to(scope) for p in reached) and len(rows) == 3),
            ("my worktree's ignored cargo target dirs are swept, a nested one included, "
             "and an ignored dir with no cargo marker is not",
             rows.get("mine") == ("sweep", [".shared-target", "target", "target-x"])),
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
            ("the proof sees tracked and unignored files, not ignored output",
             {"keep", "notes.txt"} <= seen and not any(p.startswith("target/") for p in seen)),
            ("deleting ignored output is no loss", quiet_loss == []),
            ("a tracked or an unignored file gone is a loss, by name",
             loud_loss == ["keep", "notes.txt"]),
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
