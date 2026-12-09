"""Where a worktree's BUILD OUTPUT is, found by content (phase-596 W4).

One finder for scripts/maint/disk-reclaim.py and scripts/maint/disk-sweep.py.
A candidate is a directory git reports IGNORED in the worktree AND that a build
tool marked as its own output: cargo's `.rustc_info.json` or `CACHEDIR.TAG` at
a target dir's root, cmake's `CMakeCache.txt` in a build dir. Never a name
rule: disk-sweep's old `target*` glob missed `build/metadata-probe/
.shared-target`, which reached 117G on 241's warm tree, and an ignored tmp/,
.env or nested SDK checkout is never a candidate, whatever its name.
"""
from __future__ import annotations

import os
import subprocess
from pathlib import Path

CACHEDIR_SIGNATURE = "Signature: 8a477f597d28d172789f06886806bc55"
# How deep under an ignored directory to look for a marked build dir:
# `build/<leaf>/<image>/CMakeCache.txt` is three levels.
MARKER_DEPTH = 4


def is_cargo_target(d: Path) -> bool:
    """cargo's target-dir root: its `.rustc_info.json`, or the CACHEDIR.TAG it
    writes there. (A `--target` build also tags the triple dir below; the
    root's `.rustc_info.json` is met first on the walk down.)"""
    if (d / ".rustc_info.json").is_file():
        return True
    tag = d / "CACHEDIR.TAG"
    try:
        return tag.is_file() and tag.read_text(errors="replace").startswith(CACHEDIR_SIGNATURE)
    except OSError:
        return False


def is_build_output(d: Path) -> bool:
    return is_cargo_target(d) or (d / "CMakeCache.txt").is_file()


def ignored_dirs(path: Path) -> list[Path]:
    r = subprocess.run(["git", "ls-files", "-o", "-i", "--directory", "--exclude-standard", "-z"],
                       cwd=path, capture_output=True, check=True)
    out = []
    for p in r.stdout.decode(errors="surrogateescape").split("\0"):
        if p.endswith("/"):
            out.append(path / p.rstrip("/"))
    return out


def candidates(path: Path) -> list[Path]:
    """The build-output dirs inside the worktree's ignored dirs, outermost
    first, never one inside another."""
    found = []
    for top in ignored_dirs(path):
        base = len(top.parts)
        # walk-ok: only inside git-IGNORED dirs, depth-limited, for build markers
        for dirpath, dirnames, _files in os.walk(top):
            d = Path(dirpath)
            if is_build_output(d):
                found.append(d)
                dirnames[:] = []
                continue
            if len(d.parts) - base >= MARKER_DEPTH:
                dirnames[:] = []
            # Never follow a link out of the worktree, and never into a nested
            # repository (a provisioned SDK checkout under an ignored dir).
            dirnames[:] = [n for n in dirnames
                           if not (d / n).is_symlink() and not (d / n / ".git").exists()]
    return found


