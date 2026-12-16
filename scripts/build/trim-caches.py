#!/usr/bin/env python3
"""Keep a worktree's multi-target build caches to a budget: least recently used first.

phase-543 W4. `build/corrosion-cargo` and `build/sizes-probe` each hold many
independent cargo target directories (one per image key or probe key), and
nothing pruned them in a developer's worktree. Over five `just ci gate` runs in
one worktree they grew 51 -> 160 G and 38 -> 93 G, and filled a 1.8 T disk
twice in one day. The self-hosted runner has its own evictor
(`scripts/ci/runner-sweep.sh`, `_evict`), and this does not run there: two
evictors with two budgets over the same directories would fight.

## What is evicted, and what is kept

The UNIT is one cargo target directory, found by the `CACHEDIR.TAG` cargo
writes at its root. Where cargo writes the tag inside a target-triple directory
(`sizes-probe/<rustc>/<key>/x86_64-unknown-linux-gnu/`), the unit is the parent:
the triple names come from `rustc --print target-list`, never from a pattern,
because a key directory such as `nros-c-image_9d89b` looks like a triple to
any regex. A whole unit goes or stays. Half a cargo target dir is a build that
cannot trust its own fingerprints.

"Recently used" is the newest access or modification time among the unit's
`.fingerprint` entries. On a `relatime` mount access times move at most once a
day, so this orders units by day.

## The budget wins (GitHub #6735)

An area over its budget is evicted, least recently used first, until it fits.
Age never exempts a unit: a 12-hour keep window used to protect everything
back-to-back gates touched, so on a busy gate host `sizes-probe` stayed at 50 G
(and then 74 G) against a 40 G budget while `--apply` freed 0.7 G. The only
exemption is a unit the CURRENT run is using (`in_use`): a cargo lock held on
one of its profile dirs, or a live process with a file open or its cwd inside
it. An area still over budget once everything else is gone is named in a
WARNING, never reported as met, and never a failure (GitHub #6847): what is
left is in use, possibly by the very run whose housekeeping this is, and a
check may not judge the run it is part of. The next trim takes it.

Units are not all cargo target dirs (`unit` in the budgets file):
`cargo` finds them by `CACHEDIR.TAG` as above, `depth` takes the directories
`depth` levels below the area (a Zephyr line's `build-*` dirs), `artifacts`
takes each compiled artifact of a target dir (its fingerprint with the `deps/`,
`build/` and `incremental/` entries of the same hash), so an over-budget warm
dir loses its oldest artifacts instead of everything (GitHub #6847), and `cli-target`
is the CLI's own target dir: every profile dir, `release/`'s caches last, never
the `nros` binary the gate runs.

Every eviction is logged (path, size, last use, reason) to
`<build root>/trim-caches/<timestamp>.tsv`; the last `LOG_KEEP` logs are kept,
and the summary names the log.

`--measure-run <cmd>` runs a command and prints how much each area grew, so the
free-space floor of a kind of run (`[floor.<run>]` in the budgets file, read
with `--floor <run>`; `--start-free <run>` adds the host's during-run guard)
is measured rather than guessed.

Not reachability (`gc-shared-cargo.py`): `template-copy-out` deletes its copies
after each run, so the stores those copies reuse read as unreachable between
runs, and pruning them would make every run start cold. Least recently used
keeps what runs actually read.

Budgets are `.config/cache-budgets.toml`. `NROS_KEEP_CACHES=1` makes this a
report only. Report is also the default without `--apply`.

## Units of a workspace that no longer exists (`prune_dead_roots`)

A cargo target dir shared by many workspaces (`metadata-probe`: every probe in
a checkout) keys a path dependency by its PATH. A test that probes a scratch
copy at a fresh path each run (`tmp/configure-*`, a `tempfile` directory) adds
a full set of units every run, and once the copy is deleted nothing can ever
reuse them: GitHub #6728 measured 133 of 142 G of one gate worktree's
`metadata-probe` as units of 5473 deleted roots. Least recently used cannot
see this, because the area is ONE target dir used on every run.

So an area with `prune_dead_roots = true` first drops every unit whose
dep-info (`*.d`) names a source file that no longer exists: such a unit can
never be fresh again, so removing it costs no reuse. A unit is its `-<hash>`
entries in `deps/`, `.fingerprint/` and `build/`, and an uplifted binary is
its file and its `.d` beside it. The decision reads only `.d` files, so it
holds while a build runs: a workspace in use still has its sources.
"""

from __future__ import annotations

import argparse
import importlib.util
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:
    import tomli as tomllib

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import build_root  # noqa: E402

# NROS_CACHE_BUDGETS_FILE: another budgets file (the start-floor tests).
BUDGETS = Path(os.environ.get("NROS_CACHE_BUDGETS_FILE") or ROOT / ".config" / "cache-budgets.toml")
# `--start-free` of a run with no measured floor: not an error, the caller's
# own fallback applies. Every other non-zero exit is a failure to answer.
UNMEASURED_RC = 4
GIB = 1 << 30


def target_triples() -> set[str]:
    try:
        out = subprocess.run(["rustc", "--print", "target-list"], capture_output=True,
                             text=True, check=True, cwd=ROOT).stdout
    except (OSError, subprocess.CalledProcessError):
        return set()
    return {t.strip() for t in out.splitlines() if t.strip()}


def units_in(area: Path, triples: set[str]) -> list[Path]:
    """The cargo target dirs under `area`, outermost only."""
    found: set[Path] = set()
    for dirpath, dirnames, filenames in os.walk(area):  # walk-ok: build output under build/, never git-tracked
        if "CACHEDIR.TAG" in filenames:
            d = Path(dirpath)
            found.add(d.parent if d.name in triples else d)
        # Never descend into a cargo profile dir (one holding `.fingerprint`):
        # nothing below is a unit, and listing those directories would refresh
        # their access times, which is the evidence `last_used` reads.
        if ".fingerprint" in dirnames:
            dirnames[:] = []
    # Outermost: drop a unit nested inside another.
    return sorted(u for u in found if not any(o != u and o in u.parents for o in found))


def units_at_depth(area: Path, depth: int) -> list[Path]:
    """The directories exactly `depth` levels below `area` (a Zephyr line's
    `<line>/build-*`)."""
    level = [area]
    for _ in range(depth):
        nxt = []
        for d in level:
            try:
                nxt.extend(Path(e.path) for e in os.scandir(d)
                           if e.is_dir(follow_symlinks=False))
            except OSError:
                pass
        level = nxt
    return sorted(level)


# The CLI's release binary and its stamps: what the gate runs.
CLI_KEEP = {"nros", "nros.d"}


def cli_target_units(area: Path) -> list[Path]:
    """`packages/cli/target`: every profile dir but `release/` as a unit, then
    `release/`'s caches (`deps`, `build`, `.fingerprint`, `incremental`) each as
    one, so least recently used reaches them last. Never `release/nros`: a
    hardlinked binary survives its `deps/` twin."""
    out = []
    try:
        for e in os.scandir(area):
            if e.is_dir(follow_symlinks=False) and e.name != "release":
                out.append(Path(e.path))
    except OSError:
        return []
    rel = area / "release"
    for sub in ("deps", "build", ".fingerprint", "incremental"):
        if (rel / sub).is_dir():
            out.append(rel / sub)
    return sorted(out)


# What a build dir's recency is read from: files only a build that RAN
# something writes. `.ninja_log` gains a line per edge that ran, `.ninja_deps`
# per edge that recorded deps. Not a stamp a script writes on every visit
# (`nros-ament-prefix.txt`, written by `zephyr-fixture-run-one.sh` whether or
# not anything rebuilt), and no access time (a no-op `ninja` reads
# `build.ninja`): 243 measured 27 Zephyr dirs sharing one last-used second.
BUILD_DIR_WITNESSES = (".ninja_log", ".ninja_deps")


def build_dir_last_used(unit: Path) -> float:
    """When a build last RAN in `unit`: the newest modification time of its
    ninja witnesses. A dir with neither (never built) falls back to its newest
    file modification one level down, never an access time."""
    best = 0.0
    for w in BUILD_DIR_WITNESSES:
        try:
            best = max(best, (unit / w).stat().st_mtime)
        except OSError:
            pass
    if best:
        return best
    for d in (unit, *[Path(e.path) for e in _scandir(unit) if e.is_dir(follow_symlinks=False)]):
        for e in _scandir(d):
            if e.is_file(follow_symlinks=False) and e.name != "nros-ament-prefix.txt":
                best = max(best, e.stat(follow_symlinks=False).st_mtime)
    return best or unit.stat().st_mtime


def shallow_last_used(unit: Path) -> float:
    """Newest atime/mtime of a unit's own files and of one level below (a
    CLI-target unit with no `.fingerprint`). Directories are not read for
    times (a scan refreshes them)."""
    best = 0.0
    for d in (unit, *[Path(e.path) for e in _scandir(unit) if e.is_dir(follow_symlinks=False)]):
        for e in _scandir(d):
            if e.is_file(follow_symlinks=False):
                st = e.stat(follow_symlinks=False)
                best = max(best, st.st_atime, st.st_mtime)
    if best == 0.0:
        st = unit.stat()
        best = max(st.st_atime, st.st_mtime)
    return best


def _scandir(d: Path) -> list:
    try:
        return list(os.scandir(d))
    except OSError:
        return []


def open_paths() -> list[str]:
    """Every path a visible live process has open or as its cwd: what a run in
    progress holds. Processes of other users are not visible, which is why a
    cargo lock is asked too."""
    out = []
    for pid in _scandir(Path("/proc")):
        if not pid.name.isdigit():
            continue
        base = Path(pid.path)
        try:
            out.append(os.readlink(base / "cwd"))
        except OSError:
            pass
        for fd in _scandir(base / "fd"):
            try:
                t = os.readlink(fd.path)
            except OSError:
                continue
            if t.startswith("/"):
                out.append(t)
    return out


def cargo_locked(unit: Path) -> bool:
    """A cargo build holds an exclusive lock on its profile dir's
    `.cargo-lock` while it runs, whoever runs it."""
    import fcntl

    for lock in list(unit.glob(".cargo-lock")) + list(unit.glob("*/.cargo-lock")) + \
            list(unit.glob("*/*/.cargo-lock")):
        try:
            with open(lock, "rb") as fh:
                try:
                    fcntl.flock(fh, fcntl.LOCK_SH | fcntl.LOCK_NB)
                except BlockingIOError:
                    return True
                fcntl.flock(fh, fcntl.LOCK_UN)
        except OSError:
            continue
    return False


def in_use(unit: Path, held: list[str]) -> bool:
    """Whether the current run is using `unit`: the one exemption from the
    budget."""
    prefix = str(unit).rstrip("/") + "/"
    if any(p == str(unit) or p.startswith(prefix) for p in held):
        return True
    return cargo_locked(unit)


def last_used(unit: Path) -> float:
    """The newest access/modification time of a FILE in the unit's fingerprints.

    cargo reads those files on every build, fresh or not, so a FILE's atime is
    the use record. A directory's is not: listing one (this scan included)
    refreshes it. Files are only stat'ed here, which changes nothing."""
    best = 0.0
    for dirpath, dirnames, _ in os.walk(unit):  # walk-ok: build output under build/, never git-tracked
        if ".fingerprint" not in dirnames:
            continue
        fp = Path(dirpath) / ".fingerprint"
        try:
            for entry in os.scandir(fp):
                if not entry.is_dir(follow_symlinks=False):
                    continue
                for f in os.scandir(entry.path):
                    st = f.stat(follow_symlinks=False)
                    best = max(best, st.st_atime, st.st_mtime)
        except OSError:
            pass
        dirnames[:] = [d for d in dirnames if d != ".fingerprint"]
    if best == 0.0:
        st = unit.stat()
        best = max(st.st_atime, st.st_mtime)
    return best


def size_of(path: Path, seen: set[tuple[int, int]] | None = None) -> int:
    """Bytes on disk, each inode ONCE. cargo hardlinks a build's outputs
    (`deps/` into the profile dir), so summing every link counted 135.5 G
    for an area `du` measures at 93 G. `seen` is shared across an area's
    units, so a link between two units is not counted twice either."""
    seen = set() if seen is None else seen
    total = 0
    for dirpath, _, filenames in os.walk(path):  # walk-ok: build output under build/, never git-tracked
        for f in filenames:
            try:
                st = os.lstat(os.path.join(dirpath, f))
            except OSError:
                continue
            key = (st.st_dev, st.st_ino)
            if key in seen:
                continue
            seen.add(key)
            total += st.st_blocks * 512
    return total


def dep_info_sources(d: Path) -> list[str]:
    """The absolute source paths a cargo/rustc dep-info file lists (its first
    rule, `out: src src ...`, with `\\ ` for a space inside a path)."""
    try:
        first = d.read_text(errors="replace").split("\n", 1)[0]
    except OSError:
        return []
    _, sep, rest = first.partition(": ")
    if not sep:
        return []
    out, cur, i = [], [], 0
    while i < len(rest):
        c = rest[i]
        if c == "\\" and i + 1 < len(rest) and rest[i + 1] == " ":
            cur.append(" ")
            i += 2
            continue
        if c == " ":
            if cur:
                out.append("".join(cur))
                cur = []
        else:
            cur.append(c)
        i += 1
    if cur:
        out.append("".join(cur))
    return [p for p in out if os.path.isabs(p)]


def is_dead(d: Path) -> bool:
    """A dep-info file one of whose sources no longer exists."""
    return any(not os.path.exists(p) for p in dep_info_sources(d))


def profiles_in(area: Path) -> list[Path]:
    """Every cargo profile dir (one holding `.fingerprint`) under `area`."""
    found = []
    for dirpath, dirnames, _ in os.walk(area):  # walk-ok: build output under build/, never git-tracked
        if ".fingerprint" in dirnames:
            found.append(Path(dirpath))
            dirnames[:] = []
    return found


def _hash_of(name: str) -> str:
    return name.split(".", 1)[0].rsplit("-", 1)[-1]


def dead_entries(profile: Path) -> list[Path]:
    """The files and dirs of `profile`'s units whose sources are gone."""
    hashes: set[str] = set()
    out: list[Path] = []
    deps, build = profile / "deps", profile / "build"
    for d in (deps.glob("*.d") if deps.is_dir() else ()):
        if is_dead(d):
            hashes.add(_hash_of(d.name))
    for d in (build.glob("*/*.d") if build.is_dir() else ()):
        if is_dead(d):
            hashes.add(_hash_of(d.parent.name))
    # Uplifted binaries: `<profile>/<name>` beside `<profile>/<name>.d`.
    for d in profile.glob("*.d"):
        if is_dead(d):
            out.append(d)
            out.append(d.with_suffix(""))
    for sub in (deps, profile / ".fingerprint", build):
        if not sub.is_dir():
            continue
        for e in os.scandir(sub):
            if "-" in e.name and _hash_of(e.name) in hashes:
                out.append(Path(e.path))
    return out


def artifact_groups(area: Path) -> list[tuple[Path, list[Path], float]]:
    """GitHub #6847: one unit per compiled artifact of every profile dir under
    `area`, for a target dir that must never go whole. A unit is
    `.fingerprint/<name>-<hash>` with every entry of `deps/`, `build/` and
    `incremental/` carrying the same hash. Its last use is its fingerprint
    files' newest atime/mtime: cargo reads them on every build, fresh or not.
    Evicting one costs a rebuild of that artifact alone, and cargo, finding
    the fingerprint gone, rebuilds it (never links a half-evicted unit)."""
    out = []
    for profile in profiles_in(area):
        members: dict[str, list[Path]] = {}
        used: dict[str, float] = {}
        fp = profile / ".fingerprint"
        for e in _scandir(fp):
            if not e.is_dir(follow_symlinks=False) or "-" not in e.name:
                continue
            h = _hash_of(e.name)
            members.setdefault(h, []).append(Path(e.path))
            best = 0.0
            for f in _scandir(Path(e.path)):
                try:
                    st = f.stat(follow_symlinks=False)
                except OSError:
                    continue
                best = max(best, st.st_atime, st.st_mtime)
            used[h] = max(used.get(h, 0.0), best)
        for sub in ("deps", "build", "incremental"):
            for e in _scandir(profile / sub):
                if "-" in e.name and _hash_of(e.name) in members:
                    members[_hash_of(e.name)].append(Path(e.path))
        for h, paths in members.items():
            out.append((paths[0], paths, used[h]))
    return out


def remove(paths: list[Path]) -> None:
    for p in paths:
        if p.is_dir() and not p.is_symlink():
            shutil.rmtree(p, ignore_errors=True)
        else:
            try:
                p.unlink()
            except OSError:
                pass


def freed_by(paths: list[Path]) -> int:
    """Bytes that removing `paths` frees: an inode counts only when every one
    of its links is among them. cargo hardlinks a unit's outputs, and a link a
    live unit keeps frees nothing (counting it reported 7.9 G for a prune
    that freed 4.5 G)."""
    links: dict[tuple[int, int], list[int]] = {}

    def note(f: str) -> None:
        try:
            st = os.lstat(f)
        except OSError:
            return
        row = links.setdefault((st.st_dev, st.st_ino), [st.st_nlink, 0, st.st_blocks * 512])
        row[1] += 1

    for p in paths:
        if p.is_dir() and not p.is_symlink():
            for dirpath, _, filenames in os.walk(p):  # walk-ok: build output under build/, never git-tracked
                for f in filenames:
                    note(os.path.join(dirpath, f))
        else:
            note(str(p))
    return sum(size for nlink, seen, size in links.values() if seen >= nlink)


def plan(units: list[tuple[Path, int, float]], budget: int,
         busy: set[Path] | frozenset = frozenset(), total: int | None = None) -> list[Path]:
    """Least recently used first, until the area fits. Only a unit in `busy`
    (used by the current run) is skipped: age never exempts one. `total` is
    the area's measured size when the units' sizes do not add up to it (an
    artifact unit's size is what removing it frees)."""
    total = sum(s for _, s, _ in units) if total is None else total
    out = []
    # Lower tier first (a unit's stated priority: `release/`'s caches go
    # last), then least recently used, then the larger of two units used in
    # the same second, so a tie evicts fewer units.
    for path, size, _used in sorted(units, key=lambda u: (tier_of(u[0]), u[2], -u[1])):
        if total <= budget:
            break
        if path in busy:
            continue
        out.append(path)
        total -= size
    return out


# A unit whose path has one of these as a component is evicted only after
# every other unit of its area: the CLI's `release/` caches, whose loss costs a
# cold release build of the binary every gate runs (243 measured cli-target
# evicting `release/` first, by recency alone, when `debug/` was enough).
LAST_TIER_PARTS = {"release"}


def tier_of(unit: Path) -> int:
    # `<profile>/<cache>` (cli-target) or `<profile>/.fingerprint/<artifact>`.
    return 1 if LAST_TIER_PARTS & set(unit.parts[-3:-1]) else 0


LOG_KEEP = 20


def write_log(rows: list[tuple[Path, int, float, str]]) -> Path | None:
    """The deletion log: one TSV per applying run, the last `LOG_KEEP` kept."""
    if not rows:
        return None
    d = build_root.build_dir(ROOT, "trim-caches")
    d.mkdir(parents=True, exist_ok=True)
    path = d / (time.strftime("%Y%m%dT%H%M%SZ", time.gmtime()) + f"-{os.getpid()}.tsv")
    with open(path, "w") as fh:
        fh.write("path\tbytes\tlast_used\treason\n")
        for p, size, used, why in rows:
            when = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(used)) if used else "-"
            fh.write(f"{p}\t{size}\t{when}\t{why}\n")
    for old in sorted(d.glob("*.tsv"))[:-LOG_KEEP]:
        try:
            old.unlink()
        except OSError:
            pass
    return path


def area_path(kind: str, spec: dict) -> Path | None:
    """Where an area lives: under the build root (default), at a repo path
    (`base = "repo"`, `path`), or the Zephyr build root's parent, which holds
    one dir per Zephyr line (`base = "zephyr"`)."""
    base = spec.get("base", "build")
    if base == "repo":
        return ROOT / spec["path"]
    if base == "zephyr":
        try:
            out = subprocess.run(
                ["bash", str(ROOT / "scripts" / "lib" / "zephyr-workspace.sh"), "build-root"],
                capture_output=True, text=True, check=True, cwd=ROOT).stdout.strip()
        except (OSError, subprocess.CalledProcessError):
            return None
        return Path(out).parent if out else None
    return build_root.build_dir(ROOT, kind)


def area_units(area: Path, spec: dict, triples: set[str]) -> list[tuple[Path, float]]:
    unit = spec.get("unit", "cargo")
    if unit == "cargo":
        return [(u, last_used(u)) for u in units_in(area, triples)]
    if unit == "depth":
        return [(u, build_dir_last_used(u)) for u in units_at_depth(area, int(spec["depth"]))]
    if unit == "cli-target":
        return [(u, last_used(u) if (u / ".fingerprint").is_dir() or any(u.glob("*/.fingerprint"))
                 else shallow_last_used(u)) for u in cli_target_units(area)]
    raise ValueError(f"unknown unit kind {unit!r}")


def budget_of(kind: str, spec: dict) -> int:
    """`budget_gib`, or `NROS_CACHE_BUDGET_<AREA>_GIB` for this host."""
    env = "NROS_CACHE_BUDGET_" + kind.upper().replace("-", "_") + "_GIB"
    return int(float(os.environ.get(env) or spec["budget_gib"]) * GIB)


def trim(apply: bool, budgets_file: Path = BUDGETS) -> int:
    cfg = tomllib.loads(budgets_file.read_text())
    triples = target_triples()
    if not triples:
        print("trim-caches: `rustc --print target-list` failed; refusing to guess unit boundaries",
              file=sys.stderr)
        return 1
    held = open_paths()
    freed = 0
    log: list[tuple[Path, int, float, str]] = []
    over: list[str] = []
    for kind, spec in cfg.get("area", {}).items():
        area = area_path(kind, spec)
        if area is None or not area.is_dir():
            continue
        budget = budget_of(kind, spec)
        if spec.get("prune_dead_roots"):
            dead = [e for prof in profiles_in(area) for e in dead_entries(prof)]
            dead_size = freed_by(dead)
            print(f"trim-caches: {kind}: {'pruning' if apply else 'would prune'} "
                  f"{len(dead)} entr{'y' if len(dead) == 1 else 'ies'} of deleted workspaces "
                  f"({dead_size / GIB:.1f} G)")
            if apply:
                remove(dead)
                freed += dead_size
                log.extend((e, 0, 0.0, "sources deleted") for e in dead)
        members: dict[Path, list[Path]] = {}
        if spec.get("unit") == "artifacts":
            # GitHub #6847: never the whole dir. A profile whose cargo lock is
            # held is in use as a whole; otherwise a group is in use when a
            # live process holds one of its files.
            groups = artifact_groups(area)
            total = size_of(area)
            locked = {pr for pr in profiles_in(area) if total > budget and cargo_locked(pr)}
            units = [(u, freed_by(m), used) for u, m, used in groups]
            members = {u: m for u, m, _ in groups}
            busy = {u for u, m, _ in groups if total > budget and (
                u.parent.parent in locked or any(in_use(x, held) for x in m))}
        else:
            seen: set[tuple[int, int]] = set()
            listed = area_units(area, spec, triples)
            units = [(u, size_of(u, seen), used) for u, used in listed]
            total = sum(s for _, s, _ in units)
            busy = {u for u, _, _ in units if total > budget and in_use(u, held)}
        drop = plan(units, budget, busy, total)
        gone = sum(s for p, s, _ in units if p in drop)
        after = total - gone
        if drop:
            verdict = (f"{'evicting' if apply else 'would evict'} {len(drop)} "
                       f"({gone / GIB:.1f} G), least recently used first")
        elif total <= budget:
            verdict = "within budget"
        else:
            verdict = "nothing evictable"
        if after > budget:
            # GitHub #6847: what is left is in use, by this run or another.
            # Reported, never a failure: a check may not judge the run it is
            # part of, and the next trim takes it once it is free.
            verdict += (f"; still {after / GIB:.1f} G, over budget: the rest is in use by a "
                        f"running build ({len(busy)} unit(s)), left for the next trim")
            over.append(kind)
        print(f"trim-caches: {kind}: {len(units)} unit(s), {total / GIB:.1f} G "
              f"/ {budget / GIB:.0f} G budget -> {verdict}")
        if apply:
            for p, size, used in units:
                if p in drop:
                    if p in members:
                        remove(members[p])
                    else:
                        shutil.rmtree(p, ignore_errors=True)
                    log.append((p, size, used,
                                f"over budget: {kind} {total / GIB:.1f}/{budget / GIB:.0f} G"))
            freed += gone
    path = write_log(log) if apply else None
    if apply and freed:
        print(f"trim-caches: freed {freed / GIB:.1f} G"
              + (f"; deletion log {path}" if path else ""))
    if over:
        print(f"trim-caches: WARNING: over budget after eviction, all of it in use: "
              f"{', '.join(over)}", file=sys.stderr)
    return 0


def area_sizes(cfg: dict) -> dict[str, int]:
    out = {}
    for kind, spec in cfg.get("area", {}).items():
        area = area_path(kind, spec)
        out[kind] = size_of(area) if area is not None and area.is_dir() else 0
    return out


def measure_run(cmd: str, budgets_file: Path = BUDGETS, interval: float = 5.0) -> int:
    """Run `cmd` (a shell command) and print what it wrote: each area's growth,
    and the filesystem's LOW POINT of free space while it ran, sampled every
    `interval` seconds (a run that writes 50 G and deletes 20 G before it ends
    needed the 50 G). The command runs with `NROS_KEEP_CACHES=1`, so a trim
    inside it (`just ci gate` ends with one) reports instead of deleting, and
    the deltas are growth, not growth minus evictions. Says whether the run
    started warm (every area already populated) or cold."""
    import threading

    cfg = tomllib.loads(budgets_file.read_text())
    before, free0 = area_sizes(cfg), shutil.disk_usage(ROOT).free
    low = [free0]
    done = threading.Event()

    def sample() -> None:
        while not done.wait(interval):
            low[0] = min(low[0], shutil.disk_usage(ROOT).free)

    t = threading.Thread(target=sample, daemon=True)
    t.start()
    env = dict(os.environ, NROS_KEEP_CACHES="1")
    rc = subprocess.run(cmd, shell=True, cwd=ROOT, env=env).returncode
    done.set()
    t.join()
    after, free1 = area_sizes(cfg), shutil.disk_usage(ROOT).free
    low[0] = min(low[0], free1)
    cold = [k for k, v in before.items() if v == 0]
    start = "cold (empty before the run: " + ", ".join(cold) + ")" if cold else "warm"
    print(f"trim-caches: measure: `{cmd}`, started {start}, exit {rc}")
    for kind in before:
        print(f"trim-caches: measure: {kind}: {before[kind] / GIB:.1f} -> "
              f"{after[kind] / GIB:.1f} G ({(after[kind] - before[kind]) / GIB:+.1f} G)")
    print(f"trim-caches: measure: filesystem free {free0 / GIB:.1f} G before, "
          f"{low[0] / GIB:.1f} G at its lowest, {free1 / GIB:.1f} G after: "
          f"peak write {(free0 - low[0]) / GIB:.1f} G")
    return rc


def floor_of(run: str, budgets_file: Path = BUDGETS) -> dict | None:
    """`[floor.<run>]` when it is measured (has `free_gib`), else None."""
    f = tomllib.loads(budgets_file.read_text()).get("floor", {}).get(run, {})
    return f if "free_gib" in f else None


def guard_gib() -> int:
    """The host's during-run guard, read the way `disk-guard.py` reads it:
    one source for the number the guard stops a run at."""
    spec = importlib.util.spec_from_file_location(
        "disk_guard", ROOT / "scripts" / "build" / "disk-guard.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod.guard_min_free_gib()


def floor(run: str, budgets_file: Path = BUDGETS) -> int:
    """Print a run's free-space floor and its source, or say it is
    unmeasured (exit 1): never a default."""
    f = floor_of(run, budgets_file)
    if f is None:
        print(f"trim-caches: the `{run}` floor is not measured yet: run "
              f"`just trim-caches --measure-run '<the {run} run>'` on a warm gate host "
              f"and record it as [floor.{run}] in .config/cache-budgets.toml",
              file=sys.stderr)
        return 1
    print(f"{f['free_gib']}\t{f.get('source', '')}")
    return 0


def start_free(run: str, budgets_file: Path = BUDGETS) -> int:
    """Print what a host needs free to START `run`: its measured floor plus
    the host's during-run guard, in whole GiB. Exit `UNMEASURED_RC` when
    unmeasured; any other failure (an unreadable budgets file) raises."""
    f = floor_of(run, budgets_file)
    if f is None:
        print(f"trim-caches: the `{run}` floor is not measured yet", file=sys.stderr)
        return UNMEASURED_RC
    print(int(f["free_gib"]) + guard_gib())
    return 0


def self_test() -> None:
    with tempfile.TemporaryDirectory(prefix="nros-trim-test-") as t:
        t = Path(t)
        now = time.time()
        # Three target dirs: one tagged inside a triple dir, one nested inside a
        # unit (must not count as its own), one plain.
        for name, age_h in (("old", 48), ("mid", 24), ("new", 1)):
            u = t / "area" / name
            (u / "x86_64-unknown-linux-gnu").mkdir(parents=True)
            (u / "x86_64-unknown-linux-gnu" / "CACHEDIR.TAG").write_text("")
            fp = u / "debug" / ".fingerprint" / "c-0123456789abcdef"
            fp.mkdir(parents=True)
            (u / "debug" / "blob").write_bytes(b"x" * 8192)
            ts = now - age_h * 3600
            (fp / "lib-c").write_text("0")
            os.utime(fp / "lib-c", (ts, ts))
        (t / "area" / "old" / "nested").mkdir()
        (t / "area" / "old" / "nested" / "CACHEDIR.TAG").write_text("")
        triples = {"x86_64-unknown-linux-gnu"}
        units = units_in(t / "area", triples)
        assert [u.name for u in units] == ["mid", "new", "old"], units
        # Discovery must not refresh the evidence: walking the area twice
        # leaves the oldest unit as old as it was.
        units_in(t / "area", triples)
        assert now - last_used(t / "area" / "old") > 47 * 3600, "the scan refreshed atimes"
        rows = [(u, 10, last_used(u)) for u in units]
        # Budget 15 of 30: oldest goes first, then the next.
        drop = plan(rows, 15)
        assert [p.name for p in drop] == ["old", "mid"], drop
        # Within budget: nothing goes.
        assert plan(rows, 30) == []
        # GitHub #6735: the budget wins over recency. A unit used an hour ago
        # goes when the area is still over; only one in use is kept.
        assert [p.name for p in plan(rows, 0)] == ["old", "mid", "new"]
        busy = {t / "area" / "new"}
        assert [p.name for p in plan(rows, 0, busy)] == ["old", "mid"]
        # In use: a live process's open file or cwd inside the unit.
        assert in_use(t / "area" / "new", [str(t / "area" / "new" / "debug" / "x")])
        assert not in_use(t / "area" / "new", [str(t / "area" / "newer")])
        # In use: a cargo lock someone holds.
        import fcntl
        lock = t / "area" / "mid" / "debug" / ".cargo-lock"
        lock.write_text("")
        with open(lock, "rb") as fh:
            fcntl.flock(fh, fcntl.LOCK_EX)
            import multiprocessing
            q = multiprocessing.get_context("fork").Queue()
            pr = multiprocessing.get_context("fork").Process(
                target=lambda: q.put(cargo_locked(t / "area" / "mid")))
            pr.start()
            pr.join()
            assert q.get() is True, "a held cargo lock is in use"
        assert not cargo_locked(t / "area" / "mid"), "a released lock is not"
        # Depth units (a Zephyr line's build dirs) and the CLI target's units.
        for d in ("3.7/build-a", "3.7/build-b", "4.4/build-c"):
            (t / "zw" / d).mkdir(parents=True)
        assert [u.relative_to(t / "zw").as_posix() for u in units_at_depth(t / "zw", 2)] == [
            "3.7/build-a", "3.7/build-b", "4.4/build-c"]
        ct = t / "cli-target"
        for d in ("debug/deps", "nextest", "release/deps", "release/build"):
            (ct / d).mkdir(parents=True)
        (ct / "release" / "nros").write_text("bin")
        got = [u.relative_to(ct).as_posix() for u in cli_target_units(ct)]
        assert got == ["debug", "nextest", "release/build", "release/deps"], got
        assert all("nros" != u.name for u in cli_target_units(ct)), "the gate's CLI is never a unit"
        # GitHub #6735 follow-up: `release/`'s caches go last whatever their
        # age, and only once `debug/` alone does not fit.
        crow = [(ct / "release" / "deps", 10, now - 90 * 3600), (ct / "debug", 10, now)]
        assert [p.name for p in plan(crow, 10)] == ["debug"], "release/ went before debug/"
        assert [p.name for p in plan(crow, 0)] == ["debug", "deps"]
        # Of two units last used in the same second, the larger goes first.
        tie = [(t / "a", 5, now), (t / "b", 9, now)]
        assert [p.name for p in plan(tie, 9)] == ["b"]
        # A build dir's recency is its ninja witnesses, not a per-visit stamp.
        bd = t / "zw" / "3.7" / "build-a"
        (bd / ".ninja_log").write_text("")
        os.utime(bd / ".ninja_log", (now - 48 * 3600, now - 48 * 3600))
        (bd / "nros-ament-prefix.txt").write_text("/opt/ros")
        assert now - build_dir_last_used(bd) > 47 * 3600, "a visit stamp refreshed a build dir"
        bare = t / "zw" / "3.7" / "build-b"
        (bare / "nros-ament-prefix.txt").write_text("/opt/ros")
        os.utime(bare / "nros-ament-prefix.txt", (now, now))
        (bare / "CMakeCache.txt").write_text("")
        os.utime(bare / "CMakeCache.txt", (now - 24 * 3600, now - 24 * 3600))
        assert now - build_dir_last_used(bare) > 23 * 3600, "a never-built dir read the visit stamp"
        # A hardlinked file is counted once, not once per link.
        blob = t / "area" / "old" / "debug" / "blob"
        os.link(blob, t / "area" / "old" / "debug" / "blob-link")
        assert size_of(t / "area" / "old") == size_of(t / "area" / "mid"), "a hardlink was counted twice"
        # A key dir named like a triple to a regex is still a unit.
        k = t / "keys" / "nros-c-image_9d89b"
        k.mkdir(parents=True)
        (k / "CACHEDIR.TAG").write_text("")
        assert [u.name for u in units_in(t / "keys", triples)] == ["nros-c-image_9d89b"]

        # GitHub #6728: units of a deleted workspace go; units whose sources
        # exist stay, and so does a dep-info naming a path with a space.
        src = t / "ws live"
        src.mkdir()
        (src / "lib.rs").write_text("")
        gone = t / "ws-gone" / "lib.rs"
        p = t / "probe" / "debug"
        for sub in ("deps", ".fingerprint", "build/msgs-cccc"):
            (p / sub).mkdir(parents=True)
        live = str(src / "lib.rs").replace(" ", "\\ ")
        (p / "deps" / "live-aaaa.d").write_text(f"{p}/deps/live-aaaa.d: {live}\n")
        (p / "deps" / "liblive-aaaa.rlib").write_text("x")
        (p / ".fingerprint" / "live-aaaa").mkdir()
        (p / "deps" / "msgs-bbbb.d").write_text(f"{p}/deps/msgs-bbbb.d: {gone}\n")
        (p / "deps" / "libmsgs-bbbb.rlib").write_text("x")
        (p / ".fingerprint" / "msgs-bbbb").mkdir()
        (p / "build" / "msgs-cccc" / "build_script_build-cccc.d").write_text(
            f"x: {t / 'ws-gone' / 'build.rs'}\n")
        (p / ".fingerprint" / "msgs-cccc").mkdir()
        (p / "probe-x-1234.d").write_text(f"{p}/probe-x-1234: {gone}\n")
        (p / "probe-x-1234").write_text("bin")
        assert dep_info_sources(p / "deps" / "live-aaaa.d") == [str(src / "lib.rs")]
        assert profiles_in(t / "probe") == [p]
        dead = sorted(str(e.relative_to(p)) for e in dead_entries(p))
        assert dead == sorted([
            "deps/msgs-bbbb.d", "deps/libmsgs-bbbb.rlib", ".fingerprint/msgs-bbbb",
            "build/msgs-cccc", ".fingerprint/msgs-cccc", "probe-x-1234.d", "probe-x-1234",
        ]), dead
        # A link a live unit keeps frees nothing.
        os.link(p / "deps" / "libmsgs-bbbb.rlib", p / "deps" / "kept-link")
        assert freed_by([p / "deps" / "libmsgs-bbbb.rlib"]) == 0, "a kept link was counted"
        assert freed_by([p / "deps" / "libmsgs-bbbb.rlib", p / "deps" / "kept-link"]) > 0
        (p / "deps" / "kept-link").unlink()
        remove(dead_entries(p))
        assert (p / "deps" / "liblive-aaaa.rlib").exists() and (p / ".fingerprint" / "live-aaaa").exists()
        assert dead_entries(p) == [], "a second pass finds nothing"

        # GitHub #6847: a warm target dir over budget loses its OLDEST
        # artifacts, never the whole dir, and keeps what fits.
        tgt = t / "target"
        prof = tgt / "debug"
        for i in range(4):
            h = f"{i:016x}"
            fpd = prof / ".fingerprint" / f"crate{i}-{h}"
            fpd.mkdir(parents=True)
            (fpd / "lib-crate").write_text("x")
            (prof / "deps").mkdir(exist_ok=True)
            (prof / "deps" / f"libcrate{i}-{h}.rlib").write_bytes(b"\0" * 1_000_000)
            (prof / "deps" / f"crate{i}-{h}.d").write_text("")
            (prof / "build" / f"crate{i}-{h}").mkdir(parents=True)
            (prof / "incremental" / f"crate{i}-{h}").mkdir(parents=True)
            age = now - (4 - i) * 3600  # crate0 oldest
            os.utime(fpd / "lib-crate", (age, age))
        groups = artifact_groups(tgt)
        assert len(groups) == 4, groups
        assert all(len(m) == 5 for _, m, _ in groups), [m for _, m, _ in groups]
        units = [(u, freed_by(m), used) for u, m, used in groups]
        drop = plan(units, 2_500_000, total=size_of(tgt))
        names = sorted(u.name.split("-")[0] for u in drop)
        assert names == ["crate0", "crate1"], f"evicted {names}, wanted the two oldest"
        busy = {u for u in (g[0] for g in groups) if u.name.startswith("crate0")}
        drop = plan(units, 2_500_000, busy, total=size_of(tgt))
        names = sorted(u.name.split("-")[0] for u in drop)
        assert names == ["crate1", "crate2"], f"a unit in use was evicted or skipped wrongly: {names}"
        cfgf = t / "budgets-artifacts.toml"
        cfgf.write_text(f'[area.t]\nbudget_gib = 0.0025\nbase = "repo"\npath = "{tgt}"\nunit = "artifacts"\n')
        # An absolute `path` is taken as is (`ROOT / "/abs"` is `/abs`). The
        # real deletion log must not record a synthetic tree.
        global write_log
        real_log, write_log = write_log, lambda rows: None
        try:
            assert trim(True, cfgf) == 0
            assert tgt.is_dir() and (prof / ".fingerprint").is_dir(), "the target dir went whole"
            left = sorted(e.name.split("-")[0] for e in os.scandir(prof / ".fingerprint"))
            assert left == ["crate2", "crate3"], f"kept {left}, wanted the two newest"
            assert not any(e.name.startswith("libcrate0") for e in os.scandir(prof / "deps"))
            assert not (prof / "build" / f"crate0-{0:016x}").exists()
            # A remainder still over budget because it is in use is a WARNING,
            # exit 0: the gate whose own target dir this is must not go red.
            import fcntl
            lock = prof / ".cargo-lock"
            lock.write_text("")
            with open(lock, "rb") as fh:
                fcntl.flock(fh, fcntl.LOCK_EX)
                cfgf.write_text(f'[area.t]\nbudget_gib = 0.000001\nbase = "repo"\npath = "{tgt}"\nunit = "artifacts"\n')
                assert trim(True, cfgf) == 0, "an in-use remainder failed the trim"
                left = sorted(e.name.split("-")[0] for e in os.scandir(prof / ".fingerprint"))
                assert left == ["crate2", "crate3"], f"evicted from a profile a build holds: {left}"
        finally:
            write_log = real_log


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--apply", action="store_true", help="delete (default: report)")
    ap.add_argument("--measure-run", metavar="CMD",
                    help="run CMD and print how much each area grew")
    ap.add_argument("--floor", metavar="RUN", nargs="?", const="gate",
                    help="print a run's measured free-space floor (default: gate)")
    ap.add_argument("--guard", action="store_true",
                    help="print this host's during-run guard (GiB)")
    ap.add_argument("--start-free", metavar="RUN",
                    help="print the free GiB a host needs to start RUN: its floor plus "
                         "the host's during-run guard")
    args = ap.parse_args()
    if args.guard:
        print(guard_gib())
        return 0
    if args.start_free:
        return start_free(args.start_free)
    self_test()
    if args.floor:
        return floor(args.floor)
    if args.measure_run:
        return measure_run(args.measure_run)
    apply = args.apply and os.environ.get("NROS_KEEP_CACHES") != "1"
    if args.apply and not apply:
        print("trim-caches: NROS_KEEP_CACHES=1 — reporting only")
    return trim(apply)


if __name__ == "__main__":
    sys.exit(main())
