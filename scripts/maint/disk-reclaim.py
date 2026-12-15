#!/usr/bin/env python3
"""Reclaim the build output of YOUR merged worktrees, keeping the worktrees
(phase-596 W4, #5201).

A worktree whose PR has merged keeps its build output, tens to hundreds of
GiB, until somebody removes the whole worktree (`just worktree-prune`, which
also needs it clean and pushed). On 2026-12-10 241's gate died at 9 GiB free
when the shared disk filled, and 241, 133 and 175 each trimmed their merged
worktrees by hand. This verb is that trim, made safe enough to run before a
gate. The worktree itself stays: its branch, its untracked notes, its
submodules.

What it may delete, and nothing else. Each rule has a negative control in
--self-test:

  OWNER    only worktrees whose `nros-owner` marker names the caller
           ($NROS_WORKTREE_OWNER, else $CLAUDE_CODE_SESSION_ID): the marker
           and the rule of scripts/worktree-prune.py, imported. Every session
           on a host is the same unix user, so ownership is the SESSION's
           marker, never the uid. No marker, or another owner's: listed,
           never touched.
  KEPT     a worktree carrying an `nros-keep-warm` marker (in its private git
           dir, beside `nros-owner`; `--keep <path>` writes it) is never
           deleted from: a gate host's long-lived warm tree sits at a merged
           commit and is what the next gate wants warm. Its cargo target dirs
           get `cargo sweep --time <days>` instead (default 7, `--days N`),
           which removes only what no build used in that time, by cargo's own
           fingerprints: on 241, g-warm's build/metadata-probe reached 117G
           and `cargo sweep -t 7` freed it with the tree still warm. Since
           #6728, trim-caches also prunes that dir's units of deleted
           workspaces and budgets it; the sweep stays as the age-based
           second line for a tree that runs no gate.
  MERGED   judged at the worktree's CURRENT HEAD: every commit on it is in
           origin/main by patch-id (`git cherry`), or its branch's PR is
           merged. A worktree that switched to an unmerged branch is
           not merged, whatever it held before.
  IDLE     no process whose working directory is inside the worktree (a
           build or gate running there).
  IGNORED  only a directory git reports as ignored (`git ls-files -o -i
           --directory --exclude-standard`), re-checked per path with
           `git check-ignore` just before it is deleted.
  BUILT    and only one a build tool marked as its own OUTPUT, by content
           (scripts/lib/build_output.py, shared with disk-sweep): cargo's
           `.rustc_info.json` or `CACHEDIR.TAG` at a target dir's root, or
           cmake's `CMakeCache.txt` in a build dir. So an ignored tmp/, a .env
           or a provisioned SDK source is never a candidate, whatever its
           name.
  PROOF    an --apply run takes each worktree's `git ls-files -co
           --exclude-standard` view before, and checks every path is still
           there after. A missing one fails the run and records a
           `sweep-loss` incident.

Modes:
  disk-reclaim.py                      dry run: every worktree, its verdict, what would go
  disk-reclaim.py --apply              delete what the dry run lists
  disk-reclaim.py --apply --to-gib N   delete biggest first, only until N GiB are free
  disk-reclaim.py --report             what is using the disk (the floor's refusal prints this)
  disk-reclaim.py --measure-mount      refresh the cached sizes of the mount's top-level dirs
                                       and of each worktree's build output (the weekly timer)
  --budget-s N                         seconds of `du` one run may spend (default 60): trees are
                                       visited biggest first by the cached sizes, and with
                                       --to-gib the listing stops once enough is found
  disk-reclaim.py --keep <path>        mark <path> kept warm; --unkeep <path> removes the mark
  disk-reclaim.py --self-test

Every invocation runs the self-test first and refuses to act if it fails.
"""
from __future__ import annotations

import importlib.util
import json
import os
import pwd
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "scripts" / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402
import disk_incidents  # noqa: E402
from build_output import (CACHEDIR_SIGNATURE, candidates, is_build_output,  # noqa: E402
                          is_cargo_target)


def _load(name: str, rel: str):
    spec = importlib.util.spec_from_file_location(name, REPO / rel)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


wp = _load("worktree_prune", "scripts/worktree-prune.py")
ds = _load("disk_sweep", "scripts/maint/disk-sweep.py")

KEEP = "nros-keep-warm"
MOUNT_CACHE = "disk-usage-mount.json"
# A kept-warm tree's cargo target dirs lose what no build used in this many
# days (`--days N`): what 241 ran by hand on g-warm.
SWEEP_DAYS = 7
# Seconds of `du` one run may spend sizing (`--budget-s N`). A bare walk of
# every worktree's build dirs did not finish in 600 s on a 48-worktree gate
# host, and the disk floor's pre-gate reclaim runs on exactly those hosts.
BUDGET_S = 60


class Sizer:
    """`du` under one deadline: each call gets what time is left, and once it
    is spent a dir is reported unsized (None) without running `du` at all."""

    def __init__(self, budget_s: float, du=None):
        self.deadline = time.monotonic() + budget_s
        self.du = du or _du
        self.spent = False

    def __call__(self, d) -> int | None:
        left = self.deadline - time.monotonic()
        if left <= 0:
            self.spent = True
            return None
        n, timed_out = self.du(d, min(left, 300))
        if timed_out:
            self.spent = True
        return n


def cached_worktree_bytes() -> dict[str, int]:
    """Each worktree's build-output bytes as the last `--measure-mount` found
    them (the weekly timer), so a run can visit the biggest first."""
    cache = _state_dir() / MOUNT_CACHE
    try:
        data = json.loads(cache.read_text())
    except (OSError, ValueError):
        return {}
    return {k: v for k, v in (data.get("worktrees") or {}).items() if isinstance(v, int)}


# ----------------------------------------------------------------- the rules

def kept_warm(path: Path) -> bool:
    try:
        return (wp.private_git_dir(str(path)) / KEEP).is_file()
    except RuntimeError:
        return False


def merged_at_head(path: Path, branch: str, prs: dict) -> str | None:
    """Why the CURRENT HEAD counts as merged, or None. Unpushed commits do not
    matter here, unlike worktree-prune: reclaim deletes no commit."""
    plus = [ln for ln in wp.git(["cherry", "origin/main", "HEAD"], str(path)).stdout.splitlines()
            if ln.startswith("+")]
    if not plus:
        return "fully in origin/main"
    if branch and branch in prs:
        return f"PR #{prs[branch]} merged"
    return None


def busy(path: Path, procs: list[str] | None = None) -> bool:
    """A process (readable to us) has its working directory inside `path`."""
    root = os.path.realpath(path)
    if procs is None:
        procs = []
        for pid in os.listdir("/proc"):
            if pid.isdigit():
                try:
                    procs.append(os.readlink(f"/proc/{pid}/cwd"))
                except OSError:
                    pass
    return any(c == root or c.startswith(root + os.sep) for c in procs)


def still_ignored(path: Path, d: Path) -> bool:
    rel = os.path.relpath(d, path)
    return subprocess.run(["git", "check-ignore", "-q", rel], cwd=path).returncode == 0


def assess(repo: str, me: str, prs: dict, procs=None):
    """[(path, verdict, [dirs], action)]: action `delete` (a merged tree's
    build output), `sweep` (a kept-warm tree's cargo target dirs, by age) or
    None (skipped, with the reason as the verdict)."""
    rows = []
    for item in wp.worktrees(repo):
        path = Path(item["worktree"])
        if not path.is_dir():
            continue
        if not me:
            rows.append((path, "skip: no caller id (NROS_WORKTREE_OWNER)", [], None))
            continue
        owner, problem = wp.ownership(str(path))
        if owner != me:
            rows.append((path, "skip: " + ("not yours" if owner else problem), [],
                         None))
            continue
        if busy(path, procs):
            rows.append((path, "skip: a process is running inside it", [], None))
            continue
        if kept_warm(path):
            # A warm tree loses only what no build has used in `days` days,
            # judged by cargo's own fingerprints (`cargo sweep --time`): on
            # 241, g-warm's build/metadata-probe had reached 117G and
            # `cargo sweep -t 7` freed it with the tree still warm. trim-caches
            # (#6728) now prunes and budgets that dir during a gate; this is
            # the age-based second line.
            rows.append((path, "kept warm: cargo sweep of what is unused for the sweep age",
                         [d for d in candidates(path) if is_cargo_target(d)], "sweep"))
            continue
        branch = str(item.get("branch", "")).removeprefix("refs/heads/")
        why = merged_at_head(path, branch, prs)
        if why is None:
            rows.append((path, "skip: not merged at its current HEAD", [], None))
            continue
        rows.append((path, f"reclaim ({why})", candidates(path), "delete"))
    return rows


# ------------------------------------------------------------------ actions

def free_gib(path) -> int | None:
    try:
        return shutil.disk_usage(path).free // 1024**3
    except OSError:
        return None


def reclaim(rows, apply: bool, to_gib: int | None, repo: str, days: int = SWEEP_DAYS,
            sweeper=None, sizer=None, cached=None) -> int:
    sizer = sizer or Sizer(BUDGET_S)
    cached = cached_worktree_bytes() if cached is None else cached
    # Biggest first by the cached measurement, so a run that stops early has
    # seen the trees that matter; trees never measured go last, in order.
    rows = sorted(rows, key=lambda r: -cached.get(str(r[0]), -1))
    free0 = free_gib(repo)
    need = None
    if to_gib is not None and free0 is not None:
        need = max(0, to_gib - free0) * 1024**3
    sized, sweeps = [], []
    found = 0
    unlisted = 0
    for path, verdict, dirs, action in rows:
        if need is not None and found >= need and action:
            unlisted += 1
            continue
        print(f"{path}: {verdict}")
        for d in dirs:
            n = sizer(d)
            print(f"  {wp.human(n)}\t{d}")
            (sized if action == "delete" else sweeps).append((n or 0, path, d))
            if action == "delete":
                found += n or 0
    if unlisted:
        print(f"disk-reclaim: {wp.human(found)} found, enough for the {to_gib} GiB target; "
              f"{unlisted} more worktree(s) not sized")
    if sizer.spent:
        print(f"disk-reclaim: the sizing budget ran out (`--budget-s`); dirs shown `?` "
              "were not sized, and `--apply` still reclaims them")
    if not apply:
        total = sum(n for n, _, _ in sized)
        print(f"disk-reclaim: dry run, at least {wp.human(total)} would be deleted, and "
              f"{len(sweeps)} kept-warm target dir(s) swept of what is unused for {days} "
              "days. `--apply` does it.")
        return 0
    sized.sort(key=lambda r: -r[0])
    before = {}
    rc = freed = 0
    for n, path, d in sized:
        if to_gib is not None:
            now = free_gib(repo)
            if now is not None and now >= to_gib:
                print(f"disk-reclaim: {now} GiB free, at the {to_gib} GiB target; stopping")
                break
        if not still_ignored(path, d) or not is_build_output(d):
            print(f"  kept {d}: no longer ignored build output")
            continue
        if path not in before:
            before[path] = ds.visible_files(path)
        shutil.rmtree(d, ignore_errors=True)
        freed += n
        print(f"  deleted {wp.human(n)}\t{d}")
    # Then the kept-warm trees, by age, only while still short of the target.
    for n, path, d in sorted(sweeps, key=lambda r: -r[0]):
        if to_gib is not None:
            now = free_gib(repo)
            if now is not None and now >= to_gib:
                break
        if not still_ignored(path, d) or not is_cargo_target(d):
            continue
        if path not in before:
            before[path] = ds.visible_files(path)
        rc |= (sweeper or _cargo_sweep)(path, d, days)
    losses = 0
    for path, seen in before.items():
        gone = ds.lost(seen, path)
        if gone:
            losses += 1
            rc = 1
            print(f"  LOSS in {path}: {len(gone)} tracked or unignored file(s) gone, "
                  f"e.g. {', '.join(gone[:5])}")
            disk_incidents.record("sweep-loss", worktree=str(path), n=len(gone),
                                  sample=gone[:5], owner=wp.caller_id())
    disk_incidents.record("disk-reclaim", owner=wp.caller_id(), worktrees=len(before),
                          freed_gib=freed // 1024**3, losses=losses, rc=rc,
                          free_gib_before=free0, free_gib_after=free_gib(repo))
    print(f"disk-reclaim: freed {wp.human(freed)} from {len(before)} worktree(s)"
          + ("" if rc else "; proof: no tracked or unignored file was removed"))
    return rc


def _cargo_sweep(path: Path, d: Path, days: int) -> int:
    if not shutil.which("cargo-sweep"):
        print(f"  not swept {d}: cargo-sweep is not installed (nros setup --tool cargo-sweep)")
        return 0
    cmd, env = ds.sweep_cmd(path, d, days, True)
    r = subprocess.run(cmd, capture_output=True, text=True, env={**os.environ, **env})
    tail = next((ln for ln in reversed((r.stdout + r.stderr).splitlines()) if ln.strip()), "")
    print(f"  swept {d}: {tail}")
    return 0 if r.returncode == 0 else 1


def mark(path: str, on: bool) -> int:
    f = wp.private_git_dir(path) / KEEP
    if on:
        f.write_text(f"{wp.caller_id() or 'unknown'} {time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())}\n")
        print(f"disk-reclaim: {path} is kept warm (its build output is never reclaimed)")
    else:
        f.unlink(missing_ok=True)
        print(f"disk-reclaim: {path} is no longer kept warm")
    return 0


# ------------------------------------------------------------------- report

def _state_dir() -> Path:
    return disk_incidents.state_file().parent


def mount_of(path: str) -> str:
    p = os.path.realpath(path)
    while not os.path.ismount(p):
        p = os.path.dirname(p)
    return p


def measure_mount(repo: str, timeout_s: int = 600) -> int:
    """du -s of every top-level dir of the mount `repo` is on, cached for
    --report. A dir we cannot read is recorded with its owner and no size."""
    mnt = mount_of(repo)
    rows = []
    for e in sorted(os.scandir(mnt), key=lambda e: e.name):
        if not e.is_dir(follow_symlinks=False):
            continue
        try:
            owner = pwd.getpwuid(e.stat(follow_symlinks=False).st_uid).pw_name
        except (KeyError, OSError):
            owner = "?"
        n = None
        if os.access(e.path, os.R_OK | os.X_OK):
            n, _ = _du(e.path, timeout_s)
        rows.append({"dir": e.path, "owner": owner, "bytes": n})
    # Each worktree's build output too, which `reclaim` and `--report` read
    # instead of walking every tree live.
    trees = {}
    for item in wp.worktrees(repo):
        path = item["worktree"]
        if os.path.isdir(path) and mount_of(path) == mnt:
            sizes = [_du(d, timeout_s)[0] for d in candidates(Path(path))]
            trees[path] = sum(n or 0 for n in sizes)
    out = {"mount": mnt, "measured": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
           "dirs": rows, "worktrees": trees}
    _state_dir().mkdir(parents=True, exist_ok=True)
    (_state_dir() / MOUNT_CACHE).write_text(json.dumps(out, indent=1) + "\n")
    print(f"disk-reclaim: measured {len(rows)} top-level dir(s) of {mnt}")
    return 0


def _du(path, timeout_s):
    try:
        p = subprocess.run(["du", "-sx", "--block-size=1", path], capture_output=True,
                           text=True, timeout=timeout_s)
        return int(p.stdout.split()[0]), False
    except subprocess.TimeoutExpired:
        return None, True
    except (ValueError, IndexError):
        return None, False


def report(repo: str, me: str, prs: dict, sizer=None) -> int:
    sizer = sizer or Sizer(BUDGET_S / 2)
    cached = cached_worktree_bytes()
    u = shutil.disk_usage(repo)
    print(f"  {mount_of(repo)}: {u.free // 1024**3} GiB free of {u.total // 1024**3} GiB")
    print("  Worktrees of this repository, biggest build output first "
          "(sizes from the weekly measurement where it has one):")
    rows = []
    for item in wp.worktrees(repo):
        path = Path(item["worktree"])
        if not path.is_dir():
            continue
        if str(path) in cached:
            n = cached[str(path)]
        else:
            n = sum((sizer(d) or 0) for d in candidates(path))
        owner = wp.owner_of(str(path)) or "(no marker)"
        branch = str(item.get("branch", "")).removeprefix("refs/heads/")
        if kept_warm(path):
            state = "kept warm"
        else:
            try:
                state = "merged" if merged_at_head(path, branch, prs) else "not merged"
            except RuntimeError:
                state = "?"
        rows.append((n, path, "yours" if owner == me else owner[:12], state))
    rows.sort(key=lambda r: -r[0])
    mine = 0
    for n, path, owner, state in rows:
        if n < 1024**3:
            continue
        print(f"    {wp.human(n):>9}  {state:<10}  {owner:<12}  {path}")
        if owner == "yours" and state == "merged":
            mine += n
    print(f"  `just disk-reclaim --apply` would free {wp.human(mine)} of YOUR merged build output.")
    cache = _state_dir() / MOUNT_CACHE
    if cache.is_file():
        data = json.loads(cache.read_text())
        print(f"  The mount's top-level dirs (measured {data['measured']}, by the weekly timer):")
        for r in sorted(data["dirs"], key=lambda r: -(r["bytes"] or 0))[:8]:
            size = wp.human(r["bytes"]) if r["bytes"] is not None else "not readable"
            print(f"    {size:>12}  {r['owner']:<10}  {r['dir']}")
    else:
        print("  (no measurement of the mount's top-level dirs yet: "
              "`python3 scripts/maint/disk-reclaim.py --measure-mount`)")
    return 0


# ---------------------------------------------------------------- self-test

def self_test(quiet: bool = False) -> int:
    # Its records go to a scratch file, never the host's incident file nor
    # the one a caller named (NROS_DISK_INCIDENTS_FILE outranks the state dir).
    keys = ("XDG_STATE_HOME", "NROS_DISK_INCIDENTS_FILE")
    saved = {k: os.environ.get(k) for k in keys}
    with tempfile.TemporaryDirectory() as st:
        os.environ["XDG_STATE_HOME"] = st
        os.environ["NROS_DISK_INCIDENTS_FILE"] = os.path.join(st, "incidents.jsonl")
        try:
            return _self_test(quiet)
        finally:
            for k, v in saved.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v


def _self_test(quiet: bool) -> int:
    nros_clear_inherited_git_env()
    fails = []
    with tempfile.TemporaryDirectory() as t:
        root = Path(t) / "main"
        root.mkdir()
        env = dict(os.environ)

        def sh(*a, cwd=root):
            subprocess.run(a, cwd=cwd, check=True, capture_output=True, env=env)

        sh("git", "init", "-q", "-b", "main")
        (root / ".gitignore").write_text("/target/\n/build/\n/tmp/\n/sdk/\n")
        (root / "keep").write_text("x")
        sh("git", "add", ".gitignore", "keep")
        (root / "tracked-target").mkdir()
        (root / "tracked-target" / "CACHEDIR.TAG").write_text(CACHEDIR_SIGNATURE + "\n")
        sh("git", "add", "tracked-target")
        sh("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init")
        sh("git", "update-ref", "refs/remotes/origin/main", "HEAD")
        names = ("mine", "theirs", "bare", "warm", "unmerged", "busy")
        wt = {n: Path(t) / n for n in names}
        for n, w in wt.items():
            sh("git", "worktree", "add", "-q", "-b", f"b-{n}", str(w))
            if n != "bare":
                (wp.private_git_dir(str(w)) / wp.MARKER).write_text(
                    ("me" if n != "theirs" else "other") + "\norigin=created\n")
            # In each: a cargo target dir, a cmake build dir two levels down,
            # an ignored scratch dir and an ignored nested repo.
            (w / "target" / "debug").mkdir(parents=True)
            (w / "target" / "CACHEDIR.TAG").write_text(CACHEDIR_SIGNATURE + "\n")
            (w / "target" / "debug" / "big").write_text("x" * 1000)
            (w / "build" / "leaf" / "img").mkdir(parents=True)
            (w / "build" / "leaf" / "img" / "CMakeCache.txt").write_text("x")
            # The metadata probe's shared cargo dir (117G on 241's g-warm
            # before trim-caches pruned it, #6728), marked by cargo's
            # .rustc_info.json at its root.
            (w / "build" / "metadata-probe" / ".shared-target" / "debug").mkdir(parents=True)
            (w / "build" / "metadata-probe" / ".shared-target" / ".rustc_info.json").write_text("{}")
            (w / "tmp").mkdir()
            (w / "tmp" / "notes.md").write_text("mine")
            (w / "sdk" / "src").mkdir(parents=True)
            sh("git", "init", "-q", cwd=w / "sdk" / "src")
            (w / "sdk" / "src" / "CMakeCache.txt").write_text("x")
        _quiet(mark, str(wt["warm"]), True)
        (wt["unmerged"] / "new").write_text("y")
        sh("git", "add", "new", cwd=wt["unmerged"])
        sh("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "wip",
           cwd=wt["unmerged"])
        os.environ["NROS_WORKTREE_OWNER"] = "me"
        try:
            rows = {p.name: (v, sorted(str(d.relative_to(p)) for d in ds_), a)
                    for p, v, ds_, a in assess(str(root), "me", {},
                                               procs=[str(wt["busy"] / "target")])}
            checks = [
                ("a merged worktree of yours: its cargo and cmake build dirs, nothing else",
                 rows["mine"][0].startswith("reclaim") and rows["mine"][2] == "delete"
                 and rows["mine"][1] == ["build/leaf/img", "build/metadata-probe/.shared-target",
                                         "target"]),
                ("another owner's worktree is never touched",
                 rows["theirs"] == ("skip: not yours", [], None)),
                ("an unmarked worktree is never touched",
                 rows["bare"] == ("skip: no nros-owner marker", [], None)),
                ("a kept-warm worktree is swept by age, never deleted: its cargo target dirs "
                 "only, the metadata probe's included",
                 rows["warm"][2] == "sweep"
                 and rows["warm"][1] == ["build/metadata-probe/.shared-target", "target"]),
                ("a worktree unmerged at its current HEAD is never touched",
                 rows["unmerged"][0] == "skip: not merged at its current HEAD"),
                ("a worktree a process runs in is never touched",
                 rows["busy"][0] == "skip: a process is running inside it"),
                ("an ignored dir with no build marker (tmp/) is not a candidate",
                 not any(d.startswith("tmp") for d in rows["mine"][1])),
                ("a nested repository under an ignored dir is not entered",
                 not any(d.startswith("sdk") for d in rows["mine"][1])),
                ("a tracked dir with a build marker is not a candidate",
                 not any(d.startswith("tracked-target") for d in rows["mine"][1])),
            ]
            sel = [r for r in assess(str(root), "me", {}, procs=[str(wt["busy"] / "target")])
                   if r[0].name in ("mine", "warm")]
            swept = []
            rc = _quiet(reclaim, sel, True, None, str(root), 7,
                        lambda p, d, days: swept.append((p.name, str(d.relative_to(p)), days)) or 0,
                        cached={})
            checks += [
                ("--apply deletes the build dirs and keeps the scratch, the nested repo and "
                 "every tracked file",
                 rc == 0 and not (wt["mine"] / "target").exists()
                 and not (wt["mine"] / "build" / "leaf" / "img").exists()
                 and (wt["mine"] / "tmp" / "notes.md").is_file()
                 and (wt["mine"] / "sdk" / "src" / "CMakeCache.txt").is_file()
                 and (wt["mine"] / "keep").is_file()
                 and (wt["mine"] / "tracked-target" / "CACHEDIR.TAG").is_file()),
                ("--apply leaves every other worktree's output in place",
                 all((wt[n] / "target" / "debug" / "big").is_file()
                     for n in ("theirs", "bare", "warm", "unmerged", "busy"))),
                ("--apply sweeps the kept-warm tree's cargo dirs by age and deletes none of it",
                 sorted(swept) == [("warm", "build/metadata-probe/.shared-target", 7),
                                   ("warm", "target", 7)]
                 and (wt["warm"] / "build" / "leaf" / "img" / "CMakeCache.txt").is_file()),
            ]
            _quiet(mark, str(wt["warm"]), False)
            checks.append(("--unkeep removes the mark", not kept_warm(wt["warm"])))
            checks += _bounded_checks(str(root))
        finally:
            os.environ.pop("NROS_WORKTREE_OWNER", None)
    for name, ok in checks:
        if not ok:
            fails.append(name)
        if not quiet:
            print(f"  {'ok  ' if ok else 'FAIL'} {name}")
    if fails:
        print(f"disk-reclaim self-test: FAILED: {', '.join(fails)}", file=sys.stderr)
        return 1
    if not quiet:
        print(f"disk-reclaim self-test: OK ({len(checks)} checks)")
    return 0


def _bounded_checks(repo: str) -> list:
    """The sizing is bounded: a spent budget runs no `du`, trees go biggest
    first by the cache, and a dry run with a target stops once enough is
    found (a 48-worktree host never finished the unbounded walk in 600 s)."""
    ran = []
    spent = Sizer(0, du=lambda d, t: ran.append(d) or (1, False))
    spent_ok = spent("x") is None and spent.spent and ran == []
    sizes = {"/a": 10 * 1024**3, "/b": 30 * 1024**3, "/c": 20 * 1024**3}
    seen = []

    def du(d, t):
        seen.append(str(d).split("/")[1])
        return sizes["/" + str(d).split("/")[1]], False

    rows = [(Path(p), "reclaim (merged)", [Path(p) / "target"], "delete") for p in ("/a", "/b", "/c")]
    import io
    import contextlib
    buf = io.StringIO()
    free = free_gib(repo) or 0
    with contextlib.redirect_stdout(buf):
        reclaim(rows, False, free + 25, repo, sizer=Sizer(60, du=du), cached=sizes)
    return [
        ("a spent sizing budget runs no du and reports the dir unsized", spent_ok),
        ("trees are sized biggest first by the cached measurement, and a target stops "
         "the listing once enough is found",
         seen == ["b"] and "1 more" not in buf.getvalue() and "2 more worktree(s) not sized"
         in buf.getvalue()),
    ]


def _quiet(fn, *a, **k):
    import contextlib
    import io
    with contextlib.redirect_stdout(io.StringIO()):
        return fn(*a, **k)


# --------------------------------------------------------------------- main

def main(argv: list[str]) -> int:
    nros_clear_inherited_git_env()
    if argv[:1] == ["--self-test"]:
        return self_test()
    if self_test(quiet=True):
        print("disk-reclaim: NOT RUN — its self-test failed (above).", file=sys.stderr)
        return 1
    repo = wp.common_root(os.getcwd())
    for flag in ("--keep", "--unkeep"):
        if flag in argv:
            return mark(argv[argv.index(flag) + 1], flag == "--keep")
    if "--measure-mount" in argv:
        return measure_mount(repo)
    me = wp.caller_id()
    prs = wp.merged_prs()
    if "--report" in argv:
        budget = float(argv[argv.index("--budget-s") + 1]) if "--budget-s" in argv else BUDGET_S / 2
        return report(repo, me, prs, sizer=Sizer(budget))
    to_gib = int(argv[argv.index("--to-gib") + 1]) if "--to-gib" in argv else None
    if to_gib is not None:
        now = free_gib(repo)
        if now is not None and now >= to_gib:
            print(f"disk-reclaim: {now} GiB free, at or above {to_gib} GiB; nothing to do")
            return 0
    days = int(argv[argv.index("--days") + 1]) if "--days" in argv else SWEEP_DAYS
    budget = float(argv[argv.index("--budget-s") + 1]) if "--budget-s" in argv else BUDGET_S
    return reclaim(assess(repo, me, prs), "--apply" in argv, to_gib, repo, days,
                   sizer=Sizer(budget))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
