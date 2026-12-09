#!/usr/bin/env python3
"""Write the stock-template scaffold fixture rows' projects (issue 2837).

Each `scaffold` row of `examples/fixtures.toml`'s derived rows (see
`scaffold_rows` in fixtures-manifest.py, which reads the set from
`scripts/lib/template_scaffolds.py`) is a project `nros new` writes:

    nros new <name> --template <role> --lang <lang> --rmw <rmw> --board <board>

into the row's ignored `dir` (`build/scaffolds/<name>`). The fixture builder
then builds it with `nros build`, like every other workspace row. This step
runs BEFORE the builder lists its rows, so a C/C++ row's build dir can be
asked of the CLI.

The project is regenerated every time, into a sibling temp dir, and a file is
copied in only when what the TEMPLATE writes for it moved since the last run
(the record holds a hash of each generated file). A build legitimately edits
some of them -- `nros configure` rewrites a node's `Cargo.toml` `# nros-managed`
lines -- and comparing against the file on disk would revert that edit every
run, moving the sources under the build's metadata probe so the image refuses
as stale. So an unchanged template leaves every file alone, and a template edit
reaches the row's sources (so it re-stales and rebuilds). A file the new
scaffold no longer writes is removed; the build's own output (`build/`) is
never touched. Progress goes to stderr: a caller may read stdout as records.

Parallel fixture groups can select the same row, so two of these may scaffold
one `build/scaffolds/<name>` at once (issue 3162: three half-written project
files, and a tier-2 run reporting 193 fixtures missing). Each row is therefore
written under an exclusive lock held across the copy, the record and `nros
configure` (`<dir>.lock`, beside the row so the build never sees it), and every
file lands by `os.replace` from a temp file in the same directory, so a reader
holding no lock sees the old file or the new one, never part of one.

    scaffold-fixtures.py [--platform <lane> | --west] [--lang L] [--rmw R] [--id ROW] [--coords-from FILE]

With neither --platform nor --west, every scaffold row the filters select.

The filters are `fixtures-manifest.py`'s (`matches_filters`): pass the ones the
caller passes to its own listing.
"""
from __future__ import annotations

import argparse
import contextlib
import fcntl
import hashlib
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
MANIFEST = REPO / "examples" / "fixtures.toml"
# What `nros new` writes is the project; what a build writes is not.
BUILD_OUTPUT = {"build", "install", "log", "target"}
RECORD = ".nros-scaffold-files.json"


def _manifest():
    spec = importlib.util.spec_from_file_location(
        "fixtures_manifest", REPO / "scripts" / "build" / "fixtures-manifest.py"
    )
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def rows(fm, args) -> list[dict]:
    """The scaffold rows the CALLER is about to list, by the manifest's own
    predicate (`matches_filters`, as `list-workspaces` and `census-images`
    apply it), so a builder never lists a row this step did not write.
    `--west` is every Zephyr west platform (`ZEPHYR_WEST_PLATFORMS`)."""
    ws_rows = fm.load_workspace_fixtures(str(MANIFEST))
    out = []
    for r in ws_rows:
        if not r.get("scaffold"):
            continue
        if args.west and r.get("platform") not in fm.ZEPHYR_WEST_PLATFORMS:
            continue
        if fm.matches_filters(r, args, all_entries=ws_rows, kind="workspace_fixture"):
            out.append(r)
    return out


def project_files(d: Path) -> set[str]:
    found = set()
    # walk-ok: a scaffold `nros new` just wrote into a temp dir, never tracked files
    for top, dirs, files in os.walk(d):
        rel_top = Path(top).relative_to(d)
        if rel_top == Path("."):
            dirs[:] = [x for x in dirs if x not in BUILD_OUTPUT]
        for f in files:
            rel = (rel_top / f).as_posix()
            if rel != RECORD:
                found.add(rel)
    return found


@contextlib.contextmanager
def row_lock(dest: Path):
    """Exclusive, blocking lock for one row's dir, held by the caller across
    the whole write. The lock file sits BESIDE the dir, so the build that
    reads the dir never sees it and `project_files` never lists it."""
    dest.parent.mkdir(parents=True, exist_ok=True)
    with open(dest.parent / f".{dest.name}.lock", "a") as fh:
        fcntl.flock(fh.fileno(), fcntl.LOCK_EX)
        try:
            yield
        finally:
            fcntl.flock(fh.fileno(), fcntl.LOCK_UN)


def replace_into(dst: Path, data: bytes, mode: int | None = None) -> None:
    """Write `dst` whole: a temp file in the same directory, then `os.replace`,
    which is atomic on one filesystem. A reader sees the old file or the new
    one, never a half-written one."""
    dst.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=dst.parent, prefix=f".{dst.name}.")
    try:
        with os.fdopen(fd, "wb") as fh:
            fh.write(data)
        if mode is not None:
            os.chmod(tmp, mode)
        os.replace(tmp, dst)
    except BaseException:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(tmp)
        raise


def scaffold(row: dict, nros: str) -> bool:
    dest = REPO / row["dir"]
    with row_lock(dest):
        return _scaffold_locked(row, nros, dest)


def _scaffold_locked(row: dict, nros: str, dest: Path) -> bool:
    s = row["scaffold"]
    with tempfile.TemporaryDirectory(dir=dest.parent, prefix=".scaffold-") as tmp:
        cmd = [
            nros, "new", s["name"],
            "--template", s["template"],
            "--lang", s["lang"],
            "--rmw", s["rmw"],
            "--board", s["board"],
        ]
        r = subprocess.run(cmd, cwd=tmp, capture_output=True, text=True)
        if r.returncode != 0:
            sys.stderr.write(
                f"  !! {row['id']}: `{' '.join(cmd)}` failed (rc={r.returncode}):\n"
                f"{r.stdout}{r.stderr}"
            )
            return False
        fresh = Path(tmp) / s["name"]
        generated = {
            rel: hashlib.sha256((fresh / rel).read_bytes()).hexdigest()
            for rel in project_files(fresh)
        }
        recorded: dict[str, str] = {}
        if (dest / RECORD).is_file():
            try:
                recorded = json.loads((dest / RECORD).read_text())
            except ValueError:
                recorded = {}
        changed = 0
        for rel, digest in sorted(generated.items()):
            dst = dest / rel
            if dst.is_file() and recorded.get(rel) == digest:
                continue  # the template wrote this before; keep what the build made of it
            src = fresh / rel
            replace_into(dst, src.read_bytes(), src.stat().st_mode & 0o7777)
            changed += 1
        for rel in sorted(set(recorded) - set(generated)):
            (dest / rel).unlink(missing_ok=True)
            changed += 1
        replace_into(dest / RECORD,
                     (json.dumps(generated, indent=1, sort_keys=True) + "\n").encode())
    print(f"  scaffold {row['id']}: {changed} file(s) changed", file=sys.stderr)
    # A user's next step after `nros new` is `nros configure` (or a build that
    # runs it). The west lane builds a leaf with `nros build --dry-run` first,
    # which REFUSES a workspace never synced, and only the census pre-pass of
    # the native_sim platform would have synced it: configure here, where the
    # workspace is made. Up to date, it rewrites nothing (~0.1 s).
    r = subprocess.run(
        [nros, "configure", "--no-provider-index"],
        cwd=dest, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    if r.returncode != 0:
        sys.stderr.write(f"  !! {row['id']}: `nros configure` failed (rc={r.returncode}):\n{r.stdout}")
        return False
    return True


# A stand-in for `nros`: `new <name> ...` writes a project of large files whose
# bytes are a pure function of their path, `configure` does nothing.
_FAKE_NROS = """#!/usr/bin/env python3
import hashlib, os, sys
if sys.argv[1] == "configure":
    sys.exit(0)
name = sys.argv[2]
for rel in ("package.xml", "system.toml", "src/node/Cargo.toml"):
    p = os.path.join(name, rel)
    os.makedirs(os.path.dirname(p) or ".", exist_ok=True)
    seed = hashlib.sha256(rel.encode()).digest()
    with open(p, "wb") as fh:
        fh.write(seed * 65536)  # 2 MiB: slow enough to interleave
"""


def _expected(rel: str) -> bytes:
    return hashlib.sha256(rel.encode()).digest() * 65536


def self_test() -> None:
    """Eight processes scaffold ONE row at once while a reader holding no lock
    re-reads its files: every read must be absent or whole, and the row must
    end whole with a record naming every file. Without the lock and the
    atomic replace, the readers see torn files (issue 3162)."""
    import multiprocessing as mp

    with tempfile.TemporaryDirectory(prefix="scaffold-selftest-") as tmp:
        fake = Path(tmp) / "nros"
        fake.write_text(_FAKE_NROS)
        fake.chmod(0o755)
        row = {"id": "selftest", "dir": str(Path(tmp) / "scaffolds" / "s_row"),
               "scaffold": {"name": "s_row", "template": "talker", "lang": "rust",
                            "rmw": "zenoh", "board": "linux"}}
        dest = Path(row["dir"])
        rels = ("package.xml", "system.toml", "src/node/Cargo.toml")
        stop = mp.Event()
        torn = mp.Value("i", 0)

        def reader():
            while not stop.is_set():
                for rel in rels:
                    try:
                        data = (dest / rel).read_bytes()
                    except FileNotFoundError:
                        continue
                    if data != _expected(rel):
                        with torn.get_lock():
                            torn.value += 1

        ctx = mp.get_context("fork")
        rd = ctx.Process(target=reader)
        rd.start()
        with ctx.Pool(8) as pool:
            ok = pool.starmap(scaffold, [(row, str(fake))] * 8)
        stop.set()
        rd.join()
        if not all(ok):
            raise SystemExit("scaffold-fixtures self-test FAILED: a scaffold returned False")
        if torn.value:
            raise SystemExit(f"scaffold-fixtures self-test FAILED: {torn.value} torn read(s) of a row being scaffolded")
        for rel in rels:
            if (dest / rel).read_bytes() != _expected(rel):
                raise SystemExit(f"scaffold-fixtures self-test FAILED: {rel} is not whole after the run")
        record = json.loads((dest / RECORD).read_text())
        if sorted(record) != sorted(rels):
            raise SystemExit(f"scaffold-fixtures self-test FAILED: record names {sorted(record)}")
        leftovers = [p.name for p in dest.parent.iterdir() if p.name.startswith(".scaffold-")]
        if leftovers:
            raise SystemExit(f"scaffold-fixtures self-test FAILED: temp dirs left behind: {leftovers}")
    print("scaffold-fixtures self-test: OK (8 concurrent scaffolds of one row, no torn read)",
          file=sys.stderr)


def main() -> int:
    if sys.argv[1:] == ["--self-test"]:
        self_test()
        return 0
    ap = argparse.ArgumentParser()
    ap.add_argument("--platform")
    ap.add_argument("--west", action="store_true", help="every Zephyr west platform")
    ap.add_argument("--lang")
    ap.add_argument("--rmw")
    ap.add_argument("--id")
    ap.add_argument("--coords-from", dest="coords_from")
    ap.add_argument("--nros", default=os.environ.get("NROS_CLI", "nros"))
    a = ap.parse_args()
    want = rows(_manifest(), a)
    failed = [r["id"] for r in want if not scaffold(r, a.nros)]
    if failed:
        sys.stderr.write(f"scaffold-fixtures: {len(failed)} scaffold(s) failed: {', '.join(failed)}\n")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
