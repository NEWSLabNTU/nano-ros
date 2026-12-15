"""Where each generated cmake image builds, as the CLI answers it.

A `[[workspace_fixture]]` row naming an `image` on the cmake road builds into
the directory `nros build` picks: `build/<coordinate>/cmake`, where the
coordinate carries a hash of the image's configuration (`-cfg<hash>`). That is
a fact of the CLI's planner (`cmake_build_dir_for`), so the manifest asks it
rather than restating it: `nros dev image facts --all --json --workspace <dir>`
plans every image of a workspace without writing anything and reports each
one's `cmake_build_dir`, before any configure.

The answer is cached under the checkout's ignored `build/`, keyed on the CLI's
source stamp and on the size and mtime of every tracked file the answer can
depend on (the workspaces asked about, the board packages and the SDK index).
A miss costs one query per workspace (~1.7 s for all of them, warm).

Concurrent callers share ONE miss. A test run starts many processes that ask
this at once (every `nros-tests` fixture-table test reads the manifest), and on
a fresh checkout each found no cache and made every query itself -- 70 CLI
calls per process. So the check, the queries and the write happen under an
exclusive `flock` on `<cache>.lock`: the first caller fills the cache, and the
rest wait for it and read it.

When the question cannot be asked -- no in-tree CLI, or one stale against its
sources -- the answer is UNKNOWN, never a guess and never a smaller table:
`dirs()` returns `(None, reason)` and every consumer treats such a row as
unattributable, so it is always built and always run (fail closed).
"""

from __future__ import annotations

import fcntl
import hashlib
import json
import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CACHE = ROOT / "build" / "fixture-cmake-build-dirs.json"
# Tracked inputs outside the workspaces: the board descriptors the image's
# board resolves through, and the index the platform rows live in.
SHARED_INPUTS = ("packages/boards", "nros-sdk-index.toml")


def _cli_and_stamp(cli: str | None) -> tuple[str | None, str]:
    """The CLI and its source stamp, or `(None, reason)`."""
    if cli is None:
        from source_locate import nros_cli_bin

        cli = nros_cli_bin(checkout_only=True)
        if not cli:
            return None, "no in-tree nros CLI (`just setup-cli`)"
    try:
        r = subprocess.run([cli, "source-stamp"], capture_output=True, text=True, cwd=ROOT)
    except OSError as e:
        return None, f"cannot run {cli}: {e}"
    if r.returncode != 0:
        return None, (
            "the in-tree nros CLI is stale against its sources "
            f"({(r.stdout + r.stderr).strip()}); rebuild it with `just setup-cli`"
        )
    return cli, r.stdout.strip()


def _inputs_key(workspaces: list[str]) -> str:
    # A workspace outside this checkout (a self-test's) has no tracked files;
    # naming it to `git ls-files` would be an error, not an empty answer.
    inside = [w for w in workspaces if not Path(w).is_absolute() or Path(w).is_relative_to(ROOT)]
    paths = sorted(set(inside) | set(SHARED_INPUTS))
    r = subprocess.run(
        ["git", "ls-files", "-z", "--", *paths],
        capture_output=True, cwd=ROOT, check=True,
        env={k: v for k, v in os.environ.items() if not k.startswith("GIT_")},
    )
    h = hashlib.sha256()
    for rel in sorted(p for p in r.stdout.decode().split("\0") if p):
        try:
            st = (ROOT / rel).stat()
        except FileNotFoundError:
            h.update(f"{rel}\0-\n".encode())
            continue
        h.update(f"{rel}\0{st.st_size}\0{st.st_mtime_ns}\n".encode())
    return h.hexdigest()


def query(cli: str, workspace: str) -> dict[str, dict]:
    """`qualified -> {driver, cmake_build_dir}` for every image of one
    workspace, straight from the CLI. Raises on a refusal."""
    r = subprocess.run(
        [cli, "dev", "image", "facts", "--all", "--json", "--workspace", str(ROOT / workspace)],
        capture_output=True, text=True, cwd=ROOT,
    )
    if r.returncode != 0:
        raise RuntimeError(
            f"`nros dev image facts --all --json --workspace {workspace}` failed: "
            f"{(r.stderr or r.stdout).strip()}"
        )
    return {
        f["qualified"]: {"driver": f["driver"], "cmake_build_dir": f["cmake_build_dir"]}
        for f in json.loads(r.stdout)
    }


def dirs(workspaces: list[str], cli: str | None = None, cache: Path | None = CACHE):
    """`({workspace: {qualified: facts}}, None)`, or `(None, reason)` when the
    CLI cannot be asked. `cli` and `cache` are parameters for the self-test."""
    cli, stamp = _cli_and_stamp(cli)
    if cli is None:
        return None, stamp
    workspaces = sorted(set(workspaces))
    key = f"{stamp}:{_inputs_key(workspaces)}"
    if cache is None:
        return {w: query(cli, w) for w in workspaces}, None
    lock = _lock(cache)
    try:
        return _dirs_locked(cli, workspaces, key, cache), None
    finally:
        if lock is not None:
            lock.close()


def _lock(cache: Path):
    """An exclusive `flock` on `<cache>.lock`, held until the file is closed,
    or None when it cannot be taken (no writable `build/`): then the caller
    computes alone, as it did before the lock existed."""
    try:
        cache.parent.mkdir(parents=True, exist_ok=True)
        f = open(cache.with_suffix(".lock"), "a")
    except OSError:
        return None
    try:
        fcntl.flock(f, fcntl.LOCK_EX)
    except OSError:
        f.close()
        return None
    return f


def _dirs_locked(cli: str, workspaces: list[str], key: str, cache: Path):
    try:
        doc = json.loads(cache.read_text())
        if doc.get("key") == key and sorted(doc.get("dirs", {})) == workspaces:
            return doc["dirs"]
    except (OSError, ValueError):
        pass
    out = {w: query(cli, w) for w in workspaces}
    try:
        tmp = cache.with_suffix(f".{os.getpid()}.tmp")
        tmp.write_text(json.dumps({"key": key, "dirs": out}, indent=1, sort_keys=True))
        tmp.replace(cache)
    except OSError:
        pass
    return out
