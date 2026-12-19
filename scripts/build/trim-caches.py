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
`build/` entries of the same hash; every other `deps/`, `build/`,
`incremental/` and `examples/` entry is a unit of its own), so an over-budget
warm dir loses its oldest artifacts instead of everything (GitHub #6847). Their
recency survives a `relatime` mount only when the run ARMS the trim at its start
(`--arm`, which `just ci gate` does): see `arm`. `cli-target`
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
import json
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
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402


def clean_git_env() -> dict:
    """A copy of the environment without the inherited repository-local git
    variables, for a git command that builds a scratch repository."""
    return nros_clear_inherited_git_env(dict(os.environ))

# NROS_CACHE_BUDGETS_FILE: another budgets file (the start-floor tests).
BUDGETS = Path(os.environ.get("NROS_CACHE_BUDGETS_FILE") or ROOT / ".config" / "cache-budgets.toml")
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


def holder_of(paths: list[Path]) -> str | None:
    """`<comm> (pid N)` of a live process with a file open, or its cwd, under
    one of `paths`, for the report: who keeps a unit (GitHub #6847)."""
    prefixes = [str(p).rstrip("/") for p in paths]

    def under(t: str) -> bool:
        return any(t == q or t.startswith(q + "/") for q in prefixes)

    for pid in _scandir(Path("/proc")):
        if not pid.name.isdigit():
            continue
        base = Path(pid.path)
        targets = []
        try:
            targets.append(os.readlink(base / "cwd"))
        except OSError:
            pass
        for fd in _scandir(base / "fd"):
            try:
                targets.append(os.readlink(fd.path))
            except OSError:
                continue
        if any(under(t) for t in targets):
            try:
                comm = (base / "comm").read_text().strip()
            except OSError:
                comm = "?"
            return f"{comm} (pid {pid.name})"
    return None


CARGO_LOCK_GLOBS = (".cargo*lock", "*/.cargo*lock", "*/*/.cargo*lock")


def cargo_locked(unit: Path) -> bool:
    """Whether a cargo build holds a lock in `unit`'s profile dir(s), whoever
    runs it.

    GitHub #6849: which lock, and in which mode, is cargo's choice and has
    moved. cargo 1.98 holds `.cargo-lock` SHARED for a whole build and takes
    its exclusive locks on `.cargo-build-lock` and `.cargo-artifact-lock`
    (measured with lsof on a live build: `R` on the first, `W` on the other
    two). A shared probe of `.cargo-lock` therefore SUCCEEDED beside a running
    build, and a report planned to evict that build's own artifacts. So: every
    `.cargo*lock`, probed EXCLUSIVE and non-blocking, which any holder in
    either mode refuses. A successful probe holds the lock for no longer than
    the unlock that follows it."""
    import fcntl

    for pattern in CARGO_LOCK_GLOBS:
        for lock in unit.glob(pattern):
            try:
                with open(lock, "rb") as fh:
                    try:
                        fcntl.flock(fh, fcntl.LOCK_EX | fcntl.LOCK_NB)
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


# GitHub #6847 -- recency on a `relatime` mount. Every gate host here mounts
# `relatime`, which updates a file's atime only when it is older than the
# file's mtime or a day old. An artifact every gate reads therefore shows an
# atime up to a day stale, and plain least-recently-used could evict it before
# this morning's one-off. So the gate ARMS the trim when it starts
# (`--arm`): every fingerprint file's atime is set back to its mtime, which is
# exactly the state in which relatime records the next read. At housekeeping,
# a unit whose fingerprint was read since the arm was used by THIS run, and
# the trim stamps it in its own state file (`last-used.json` under the build
# root's `trim-caches/`). A unit's last use is then the newer of that stamp
# and its newest fingerprint mtime (its last rebuild), never an atime alone.
# A trim that was not armed (a dev's own `just trim-caches`) falls back to the
# atime, with relatime's one-day blur, and says so.
ARMED_KEY = "armed_at"


def state_path() -> Path:
    return build_root.build_dir(ROOT, "trim-caches") / "last-used.json"


def load_state() -> dict:
    try:
        return json.loads(state_path().read_text())
    except (OSError, ValueError):
        return {}


def save_state(state: dict) -> None:
    p = state_path()
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_suffix(".tmp")
    tmp.write_text(json.dumps(state, indent=0, sort_keys=True))
    tmp.replace(p)


def _fingerprint_files(area: Path):
    for profile in profiles_in(area):
        for e in _scandir(profile / ".fingerprint"):
            if e.is_dir(follow_symlinks=False):
                yield from (Path(f.path) for f in _scandir(Path(e.path)))


def arm(areas: list[Path], state: dict, now: float) -> int:
    """Make the next read of every fingerprint file visible under relatime:
    atime = mtime. Returns how many files were reset.

    A read made since the last trim (a dev build, cli-tests, a fixture build
    between gates) lives only in that atime, so it is saved as the unit's
    stamp BEFORE the reset; resetting first made an artifact read minutes ago
    look days old (243 measured 72.5 h) and evicted it first."""
    stamps = state.setdefault("units", {})
    n = 0
    for area in areas:
        for profile in profiles_in(area):
            for e in _scandir(profile / ".fingerprint"):
                if not e.is_dir(follow_symlinks=False):
                    continue
                files = []
                for f in _scandir(Path(e.path)):
                    try:
                        files.append((Path(f.path), f.stat(follow_symlinks=False)))
                    except OSError:
                        pass
                read = max((st.st_atime for _, st in files if st.st_atime > st.st_mtime),
                           default=0.0)
                if read > stamps.get(e.path, 0.0):
                    stamps[e.path] = read
                for f, st in files:
                    if st.st_atime > st.st_mtime:
                        try:
                            os.utime(f, (st.st_mtime, st.st_mtime), follow_symlinks=False)
                            n += 1
                        except OSError:
                            pass
    state[ARMED_KEY] = now
    return n


def _newest(paths: list[Path]) -> tuple[float, float]:
    """(newest atime, newest mtime) of the files under `paths`."""
    at = mt = 0.0
    for p in paths:
        walk = [p] if not p.is_dir() or p.is_symlink() else None
        if walk is None:
            walk = []
            for dirpath, _, files in os.walk(p):  # walk-ok: build output under build/, never git-tracked
                walk.extend(Path(dirpath) / f for f in files)
        for f in walk:
            try:
                st = f.stat(follow_symlinks=False)
            except OSError:
                continue
            at, mt = max(at, st.st_atime), max(mt, st.st_mtime)
    return at, mt


def arm_areas(budgets_file: Path = BUDGETS) -> int:
    cfg = tomllib.loads(budgets_file.read_text())
    areas = [a for kind, spec in cfg.get("area", {}).items()
             if spec.get("unit") == "artifacts"
             and (a := area_path(kind, spec)) is not None and a.is_dir()]
    state = load_state()
    n = arm(areas, state, time.time())
    save_state(state)
    print(f"trim-caches: armed: {n} fingerprint file(s) reset to record this run's reads")
    return 0


def artifact_groups(area: Path, state: dict | None = None,
                    now: float | None = None) -> list[tuple[Path, list[Path], float]]:
    """GitHub #6847: one unit per compiled artifact of every profile dir under
    `area`, for a target dir that must never go whole. A unit is
    `.fingerprint/<name>-<hash>` with every entry of `deps/` and `build/`
    carrying the same hash. Evicting one costs a rebuild of that artifact
    alone, and cargo, finding the fingerprint gone, rebuilds it (never links
    a half-evicted unit).

    Every other entry of `deps/`, `build/`, `incremental/` and `examples/` is
    a unit of its own. `incremental/` never matches: its session dirs carry a
    hash of their own (243 measured 55 of 55 unmatched in cli-target's
    `release/`), and as part of no artifact they were unreclaimable. Such an
    orphan is aged by its newest file's mtime: it is written when its crate is
    compiled and read by nothing else.

    Recency: see `arm`. With `state` armed, a fingerprint read since the arm
    stamps its unit `now`; last use = max(stamp, newest fingerprint mtime).
    Unarmed, the newest fingerprint atime/mtime."""
    state = {} if state is None else state
    now = time.time() if now is None else now
    armed = state.get(ARMED_KEY)
    stamps = state.setdefault("units", {})
    out = []
    for profile in profiles_in(area):
        members: dict[str, list[Path]] = {}
        for e in _scandir(profile / ".fingerprint"):
            if e.is_dir(follow_symlinks=False) and "-" in e.name:
                members.setdefault(_hash_of(e.name), []).append(Path(e.path))
        orphans: list[Path] = []
        for sub in ("deps", "build", "incremental", "examples"):
            for e in _scandir(profile / sub):
                h = _hash_of(e.name) if "-" in e.name else None
                if sub != "incremental" and h in members:
                    members[h].append(Path(e.path))
                else:
                    orphans.append(Path(e.path))
        for h, paths in members.items():
            at, mt = _newest([paths[0]])
            key = str(paths[0])
            if armed is not None:
                if at >= armed:
                    stamps[key] = now
                used = max(stamps.get(key, 0.0), mt)
            else:
                used = max(at, mt, stamps.get(key, 0.0))
            out.append((paths[0], paths, used))
        for o in orphans:
            out.append((o, [o], _newest([o])[1]))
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


def area_roots(kind: str, spec: dict, root: Path = ROOT) -> list[Path]:
    """The directories an area is made of. One root for most areas; for a
    `globs` area (GitHub #6893), every directory those repo-relative globs
    match, each its own unit: per-leaf output such as each workspace's
    `build/` or each test bin's `target*` dir has no common parent that is
    only output."""
    if "globs" in spec:
        found = sorted({p for g in spec["globs"] for p in root.glob(g)
                        if p.is_dir() and not p.is_symlink()})
        # A unit is deleted whole, so a directory holding a tracked file is
        # never one, whatever the glob says.
        try:
            tracked = subprocess.run(
                ["git", "-C", str(root), "ls-files", "-z", "--",
                 *[f"{g}/*" for g in spec["globs"]]],
                capture_output=True, text=True, check=True).stdout.split("\0")
        except (OSError, subprocess.CalledProcessError):
            tracked = []
        held = {(root / t).resolve() for t in tracked if t}
        return [p for p in found
                if not any(p.resolve() == h or p.resolve() in h.parents for h in held)]
    area = area_path(kind, spec)
    return [area] if area is not None and area.is_dir() else []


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
    state, now = load_state(), time.time()
    if state.get(ARMED_KEY) is None:
        print("trim-caches: not armed (`--arm` at the run's start): recency is the "
              "fingerprints' atime, which relatime updates at most daily")
    for kind, spec in cfg.get("area", {}).items():
        roots = area_roots(kind, spec)
        if not roots:
            continue
        area = roots[0]
        budget = budget_of(kind, spec)
        if spec.get("prune_dead_roots") and "globs" not in spec:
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
            groups = artifact_groups(area, state, now)
            total = size_of(area)
            locked = {pr for pr in profiles_in(area) if total > budget and cargo_locked(pr)}
            units = [(u, freed_by(m), used) for u, m, used in groups]
            members = {u: m for u, m, _ in groups}
            busy = {u for u, m, _ in groups if total > budget and (
                u.parent.parent in locked or any(in_use(x, held) for x in m))}
        else:
            seen: set[tuple[int, int]] = set()
            # GitHub #6893: in a `globs` area each matched directory IS a unit,
            # last used when a build last ran in it.
            listed = ([(r, build_dir_last_used(r)) for r in roots] if "globs" in spec
                      else area_units(area, spec, triples))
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
            # GitHub #6847: never a failure (a check may not judge the run it
            # is part of), so this line is the only signal and must say WHY:
            # units a build holds (named), or bytes no unit covers.
            busy_size = sum(sz for u, sz, _ in units if u in busy)
            why = []
            if busy:
                names = sorted({h for h in (holder_of(members.get(u, [u])) for u in busy) if h})
                locks = sorted({str(u.parent.parent) for u in busy
                                if spec.get("unit") == "artifacts" and u.parent.parent in locked})
                held_by = "; ".join(
                    ([f"cargo lock held on {', '.join(locks)}"] if locks else [])
                    + ([f"open in {', '.join(names)}"] if names else []))
                why.append(f"{len(busy)} unit(s), {busy_size / GIB:.1f} G, in use "
                           f"({held_by or 'held when checked, released since'})")
            outside = after - busy_size
            if outside > 0:
                why.append(f"{outside / GIB:.1f} G in no evictable unit (files the trim "
                           f"never removes, such as uplifted binaries)")
            verdict += (f"; still {after / GIB:.1f} G, over budget: " + "; ".join(why)
                        + ", left for the next trim")
            over.append(f"{kind} ({'; '.join(why)})")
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
    if apply:
        # Stamps of units that are gone go with them; the arm is spent.
        state["units"] = {k: v for k, v in state.get("units", {}).items() if Path(k).exists()}
        state.pop(ARMED_KEY, None)
        save_state(state)
    path = write_log(log) if apply else None
    if apply and freed:
        print(f"trim-caches: freed {freed / GIB:.1f} G"
              + (f"; deletion log {path}" if path else ""))
    if over:
        print(f"trim-caches: WARNING: over budget after eviction: {'; '.join(over)}",
              file=sys.stderr)
    return 0


def area_sizes(cfg: dict) -> dict[str, int]:
    out = {}
    for kind, spec in cfg.get("area", {}).items():
        seen: set[tuple[int, int]] = set()
        out[kind] = sum(size_of(r, seen) for r in area_roots(kind, spec))
    return out


def outside_area_dirs(cfg: dict) -> list[Path]:
    """Where a run can write that no area counts (GitHub #6838 follow-up: a
    cold tier-1 fixture build on 175 wrote 176 G, 58 G of it outside every
    area). Two sources, neither a hand-kept list: each kind dir under the
    build root that is not an area, and each gitignored directory in the
    checkout outside the build root (`git ls-files --others --ignored
    --directory`: leaf `build/` dirs under `examples/`, `generated/` trees,
    per-leaf target dirs). Area roots, and anything under one, are left out."""
    areas = [r.resolve() for k, sp in cfg.get("area", {}).items()
             for r in area_roots(k, sp)]

    def in_area(p: Path) -> bool:
        p = p.resolve()
        return any(p == a or a in p.parents or p in a.parents for a in areas)

    out: list[Path] = []
    broot = build_root.build_root(ROOT)
    if broot.is_dir():
        out += [c for c in sorted(broot.iterdir()) if c.is_dir() and not in_area(c)]
    try:
        listed = subprocess.run(
            ["git", "-C", str(ROOT), "ls-files", "--others", "--ignored",
             "--exclude-standard", "--directory", "-z"],
            capture_output=True, text=True, check=True).stdout.split("\0")
    except (OSError, subprocess.CalledProcessError):
        listed = []
    broot_r = broot.resolve()
    for rel in listed:
        if not rel.endswith("/"):
            continue  # a loose ignored file, not a directory a run fills
        p = ROOT / rel.rstrip("/")
        pr = p.resolve()
        if pr == broot_r or broot_r in pr.parents or in_area(p):
            continue
        out.append(p)
    return out


def outside_area_sizes(dirs: list[Path]) -> dict[Path, int]:
    return {d: size_of(d) for d in dirs if d.is_dir()}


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
    others0 = outside_area_sizes(outside_area_dirs(cfg))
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
    # GitHub #6838 follow-up -- what the areas do not count, by directory, so
    # a floor's measurement says where the rest of the write went.
    others1 = outside_area_sizes(outside_area_dirs(cfg))
    grew = sorted(((d, others1.get(d, 0) - others0.get(d, 0))
                   for d in set(others0) | set(others1)), key=lambda x: -x[1])
    in_areas = sum(after[k] - before[k] for k in before)
    outside = sum(g for _, g in grew if g > 0)
    print(f"trim-caches: measure: outside the areas: {outside / GIB:+.1f} G "
          f"(the areas: {in_areas / GIB:+.1f} G)")
    for d, g in grew:
        if g < 0.1 * GIB:
            break
        try:
            shown = d.relative_to(ROOT)
        except ValueError:
            shown = d
        print(f"trim-caches: measure:   {shown}: {g / GIB:+.1f} G")
    print(f"trim-caches: measure: filesystem free {free0 / GIB:.1f} G before, "
          f"{low[0] / GIB:.1f} G at its lowest, {free1 / GIB:.1f} G after: "
          f"peak write {(free0 - low[0]) / GIB:.1f} G")
    unseen = (free0 - free1) - in_areas - outside
    if unseen > GIB:
        print(f"trim-caches: measure: {unseen / GIB:.1f} G of the net write is in neither "
              f"(outside this checkout: the shared store, a Zephyr workspace, /tmp)")
    return rc


class FloorError(Exception):
    """A run kind with no `[floor.<run>]` entry, or one that states neither
    a measurement nor why there is none (GitHub #6838 follow-up)."""


# Exit status of `--floor`/`--start-free` for a run kind whose floor is
# STATED unmeasured (`unmeasured = "<reason>"`): its caller's own fallback
# applies. A kind with no entry, or an entry that says neither, is UNKNOWN_RC:
# a refusal, never a fallback, because a misspelt or forgotten table must not
# read as "unmeasured" and let a run start on the guard alone.
UNMEASURED_RC = 4
UNKNOWN_RC = 5


def floor_of(run: str, budgets_file: Path = BUDGETS) -> dict | None:
    """`[floor.<run>]` when measured, None when it says `unmeasured`.
    Raises FloorError for a kind with no entry or a malformed one."""
    floors = tomllib.loads(budgets_file.read_text()).get("floor", {})
    if run not in floors:
        raise FloorError(f"no [floor.{run}] in {budgets_file.name}: every run kind states "
                         f"its floor, or `unmeasured = \"<reason>\"`")
    f = floors[run]
    measured, why = "free_gib" in f, f.get("unmeasured")
    if measured and why is None and str(f.get("source", "")).strip():
        return f
    if not measured and isinstance(why, str) and why.strip():
        return None
    raise FloorError(f"[floor.{run}] states neither a measurement (`free_gib` with its "
                     f"`source`) nor `unmeasured = \"<reason>\"`, or states both")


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
    try:
        f = floor_of(run, budgets_file)
    except FloorError as e:
        print(f"trim-caches: {e}", file=sys.stderr)
        return UNKNOWN_RC
    if f is None:
        print(f"trim-caches: the `{run}` floor is not measured yet: run "
              f"`just trim-caches --measure-run '<the {run} run>'` on a warm gate host "
              f"and record it as [floor.{run}] in .config/cache-budgets.toml",
              file=sys.stderr)
        return UNMEASURED_RC
    print(f"{f['free_gib']}\t{f.get('source', '')}")
    return 0


def start_free(run: str, budgets_file: Path = BUDGETS) -> int:
    """Print what a host needs free to START `run`: its measured floor plus
    the host's during-run guard, in whole GiB. Exit `UNMEASURED_RC` when
    unmeasured; any other failure (an unreadable budgets file) raises."""
    try:
        f = floor_of(run, budgets_file)
    except FloorError as e:
        print(f"trim-caches: {e}", file=sys.stderr)
        return UNKNOWN_RC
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
        # GitHub #6849: cargo 1.98 holds `.cargo-lock` SHARED and its
        # exclusive locks on new names. Both shapes are in use.
        for name, mode in ((".cargo-lock", fcntl.LOCK_SH), (".cargo-build-lock", fcntl.LOCK_EX),
                           (".cargo-artifact-lock", fcntl.LOCK_SH)):
            lk = t / "area" / "mid" / "debug" / name
            lk.write_text("")
            with open(lk, "rb") as fh:
                fcntl.flock(fh, mode)
                q2 = multiprocessing.get_context("fork").Queue()
                pr = multiprocessing.get_context("fork").Process(
                    target=lambda: q2.put(cargo_locked(t / "area" / "mid")))
                pr.start()
                pr.join()
                assert q2.get() is True, f"{name} held {'shared' if mode == fcntl.LOCK_SH else 'exclusive'} is in use"
        assert not cargo_locked(t / "area" / "mid"), "released locks are not"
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
        MB = 1_000_000

        def artifact(i: int, age_h: float) -> None:
            h = f"{i:016x}"
            fpd = prof / ".fingerprint" / f"crate{i}-{h}"
            fpd.mkdir(parents=True)
            (fpd / "lib-crate").write_text("x")
            (prof / "deps").mkdir(exist_ok=True)
            (prof / "deps" / f"libcrate{i}-{h}.rlib").write_bytes(b"\0" * MB)
            (prof / "deps" / f"crate{i}-{h}.d").write_text("")
            (prof / "build" / f"crate{i}-{h}").mkdir(parents=True)
            when = now - age_h * 3600
            os.utime(fpd / "lib-crate", (when, when))

        for i in range(4):
            artifact(i, 4 - i)  # crate0 oldest
        # An incremental session dir carries a hash of its own: a unit of its
        # own, aged by its newest file (243: 55 of 55 matched no artifact).
        inc = prof / "incremental" / "crate0-0011223344556677"
        inc.mkdir(parents=True)
        (inc / "s").write_bytes(b"\0" * MB)
        old = now - 10 * 3600
        os.utime(inc / "s", (old, old))
        groups = artifact_groups(tgt, {}, now)
        by = {u.name: (m, used) for u, m, used in groups}
        assert len(groups) == 5, sorted(by)
        assert all(len(by[f"crate{i}-{i:016x}"][0]) == 4 for i in range(4)), by
        assert by[inc.name][0] == [inc] and abs(by[inc.name][1] - old) < 1, by[inc.name]
        units = [(u, freed_by(m), used) for u, m, used in groups]
        drop = plan(units, int(2.5 * MB), total=size_of(tgt))
        names = sorted(u.name.split("-")[0] for u in drop)
        assert names == ["crate0", "crate0", "crate1"], (
            f"evicted {names}, wanted the incremental dir and the two oldest artifacts")
        busy = {u for u, _, _ in units if u.name.startswith("crate1")}
        drop = plan(units, int(2.5 * MB), busy, total=size_of(tgt))
        names = sorted(u.name.split("-")[0] for u in drop)
        assert names == ["crate0", "crate0", "crate2"], f"in-use handling: {names}"

        # Relatime: an artifact read by this run must count as used NOW even
        # though its atime is a day old. Armed, a read after the arm stamps it.
        st: dict = {}
        stale = now - 26 * 3600
        f2 = prof / ".fingerprint" / f"crate2-{2:016x}" / "lib-crate"
        os.utime(f2, (stale, stale))
        arm([tgt], st, now - 60)
        assert os.stat(f2).st_atime == os.stat(f2).st_mtime, "arm did not reset the atime"
        os.utime(f2, (now - 30, stale))  # what relatime records for a read now
        used = {u.name.split("-")[0]: x for u, _, x in artifact_groups(tgt, st, now)
                if u.parent.name == ".fingerprint"}
        assert used["crate2"] == now, f"a read since the arm was not stamped: {used}"
        assert used["crate3"] < now - 3000, "an unread artifact was stamped"
        # A read BETWEEN runs (after the last trim, before this arm) is saved
        # as the stamp before the arm resets its atime (243: an artifact read
        # 6 minutes earlier looked 72.5 h old after the arm).
        st2: dict = {}
        f3 = prof / ".fingerprint" / f"crate3-{3:016x}" / "lib-crate"
        built = now - 72 * 3600
        between = now - 360
        os.utime(f3, (between, built))
        arm([tgt], st2, now)
        assert os.stat(f3).st_atime == built, "arm did not reset the atime"
        used = {u.name.split("-")[0]: x for u, _, x in artifact_groups(tgt, st2, now + 5)
                if u.parent.name == ".fingerprint"}
        assert abs(used["crate3"] - between) < 1, (
            f"a read between runs was forgotten by the arm: {(now - used['crate3']) / 3600:.1f} h")
        # The stamp outlives the atime: next run, unarmed reads are invisible.
        st.pop(ARMED_KEY)
        os.utime(f2, (stale, stale))
        used = {u.name.split("-")[0]: x for u, _, x in artifact_groups(tgt, st, now + 10)
                if u.parent.name == ".fingerprint"}
        assert used["crate2"] == now, "the stamp was lost"

        cfgf = t / "budgets-artifacts.toml"
        cfgf.write_text(f'[area.t]\nbudget_gib = {2.5 * MB / GIB}\nbase = "repo"\npath = "{tgt}"\nunit = "artifacts"\n')
        # An absolute `path` is taken as is (`ROOT / "/abs"` is `/abs`). The
        # real deletion log and state must not record a synthetic tree.
        global write_log, load_state, save_state
        saved = (write_log, load_state, save_state)
        write_log, load_state, save_state = (lambda rows: None), (lambda: {}), (lambda st: None)
        try:
            for i in range(4):  # back to plain ages
                f = prof / ".fingerprint" / f"crate{i}-{i:016x}" / "lib-crate"
                w = now - (4 - i) * 3600
                os.utime(f, (w, w))
            import contextlib
            import io
            # The self-test runs on every invocation: its trims print nothing.
            with contextlib.redirect_stdout(io.StringIO()):
                assert trim(True, cfgf) == 0
            assert tgt.is_dir() and (prof / ".fingerprint").is_dir(), "the target dir went whole"
            left = sorted(e.name.split("-")[0] for e in os.scandir(prof / ".fingerprint"))
            assert left == ["crate2", "crate3"], f"kept {left}, wanted the two newest"
            assert not inc.exists(), "the incremental dir was never reclaimed"
            assert not any(e.name.startswith("libcrate0") for e in os.scandir(prof / "deps"))
            assert not (prof / "build" / f"crate0-{0:016x}").exists()
            # A remainder over budget because it is in use is a WARNING, exit
            # 0 -- and it names the holder, never a bare "in use".
            import fcntl
            lock = prof / ".cargo-lock"
            lock.write_text("")
            with open(lock, "rb") as fh:
                fcntl.flock(fh, fcntl.LOCK_EX)
                cfgf.write_text(f'[area.t]\nbudget_gib = 0.000001\nbase = "repo"\npath = "{tgt}"\nunit = "artifacts"\n')
                out, err = io.StringIO(), io.StringIO()
                with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                    rc = trim(True, cfgf)
                assert rc == 0, "an in-use remainder failed the trim"
                assert f"cargo lock held on {prof}" in out.getvalue(), out.getvalue()
                left = sorted(e.name.split("-")[0] for e in os.scandir(prof / ".fingerprint"))
                assert left == ["crate2", "crate3"], f"evicted from a profile a build holds: {left}"
            # Nothing running: what is left is named as unreachable, never as
            # "in use by a running build (0 unit(s))".
            (prof / "nros").write_bytes(b"\0" * MB)  # an uplifted binary: no unit
            for e in list(os.scandir(prof / ".fingerprint")):
                shutil.rmtree(e.path)
            out = io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
                assert trim(True, cfgf) == 0
            text = out.getvalue()
            assert "in no evictable unit" in text and "in use" not in text, text
        finally:
            write_log, load_state, save_state = saved
        # GitHub #6893: a `globs` area is every matching directory, each its
        # own unit; a file, a symlink and a non-match are not units.
        g = t / "globs"
        for d in ("examples/workspaces/a/build", "examples/workspaces/b/build",
                  "bins/x/target-linux", "bins/y/target"):
            (g / d).mkdir(parents=True)
        (g / "examples/workspaces/c").mkdir(parents=True)
        (g / "examples/workspaces/c/build").write_text("a file, not a dir")
        (g / "examples/workspaces/d").mkdir(parents=True)
        (g / "examples/workspaces/d/build").symlink_to(g / "bins/x/target-linux")
        spec = {"globs": ["examples/workspaces/*/build", "bins/*/target*"]}
        got = [r.relative_to(g).as_posix() for r in area_roots("leaf", spec, g)]
        assert got == ["bins/x/target-linux", "bins/y/target",
                       "examples/workspaces/a/build", "examples/workspaces/b/build"], got
        subprocess.run(["git", "init", "-q", str(g)], check=True, env=clean_git_env())
        (g / "examples/workspaces/b/build/KEEP").write_text("tracked")
        subprocess.run(["git", "-C", str(g), "add", "examples/workspaces/b/build/KEEP"],
                       check=True, env=clean_git_env())
        got = [r.relative_to(g).as_posix() for r in area_roots("leaf", spec, g)]
        assert "examples/workspaces/b/build" not in got, "a dir with a tracked file became a unit"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--apply", action="store_true", help="delete (default: report)")
    ap.add_argument("--measure-run", metavar="CMD",
                    help="run CMD and print how much each area grew")
    ap.add_argument("--arm", action="store_true",
                    help="at a run's start: make the run's reads of the artifact "
                         "areas visible to the next trim (see `arm`)")
    ap.add_argument("--floor", metavar="RUN", nargs="?", const="gate",
                    help="print a run's measured free-space floor (default: gate)")
    ap.add_argument("--guard", action="store_true",
                    help="print this host's during-run guard (GiB)")
    ap.add_argument("--self-test", action="store_true",
                    help="run the negative controls over a synthetic tree and stop: "
                         "no area of this host is read (the fast-tier gate)")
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
    if args.self_test:
        print("trim-caches: self-test OK")
        return 0
    if args.arm:
        return arm_areas()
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
