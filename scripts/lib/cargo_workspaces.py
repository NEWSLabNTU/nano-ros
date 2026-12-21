"""Every Rust package the checkout tracks, as cargo resolves it.

A gate that decides which crates to check should not decide it by walking
directories and testing `src/lib.rs`: a crate's library target may live
elsewhere (`[lib] path`), a directory with a `Cargo.toml` may be a workspace
and not a package, and two scopes drift apart one ad hoc walk at a time.

`packages()` asks cargo, once per workspace root:
`cargo metadata --no-deps --offline` over every tracked manifest that declares
`[workspace]`, plus every tracked package no such workspace claims. Each
answer is cargo's own `manifest_path`, library target and dependency list
(build- and dev-dependencies included, with their `kind`).

A root cargo cannot read offline (a test fixture whose members are generated
at build time) is not dropped: its packages are read from their manifests,
marked `source = "manifest"`, so a caller can say how many it saw that way.
"""

from __future__ import annotations

import functools
import json
import os
import subprocess
from concurrent.futures import ThreadPoolExecutor
import sys

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
from tracked import tracked  # noqa: E402


def _manifests(scope: str) -> list[Path]:
    return sorted(p for p in tracked(scope, name="Cargo.toml") if p.is_file())


def _metadata(manifest: Path) -> dict | None:
    r = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--offline", "--format-version", "1",
         "--manifest-path", str(manifest)],
        capture_output=True, text=True, cwd=ROOT,
    )
    if r.returncode != 0:
        return None
    try:
        return json.loads(r.stdout)
    except ValueError:
        return None


def _lib_from_metadata(pkg: dict) -> str | None:
    for t in pkg.get("targets", []):
        if set(t.get("kind", [])) & {"lib", "rlib", "staticlib", "cdylib", "dylib", "proc-macro"}:
            return t["src_path"]
    return None


def _from_metadata(pkg: dict) -> dict:
    """A package as `cargo metadata` reports it, in this module's shape."""
    return {
        "name": pkg["name"],
        "manifest_path": pkg["manifest_path"],
        "lib": _lib_from_metadata(pkg),
        "dependencies": pkg.get("dependencies", []),
        "proc_macro": any("proc-macro" in t.get("kind", []) for t in pkg.get("targets", [])),
        "source": "metadata",
    }


def _from_manifest(manifest: Path) -> dict | None:
    """A package read straight from its manifest: cargo's own default
    (`src/lib.rs`) unless `[lib] path` says otherwise."""
    try:
        doc = tomllib.loads(manifest.read_text())
    except (OSError, ValueError):
        return None
    pkg = doc.get("package")
    if not isinstance(pkg, dict) or "name" not in pkg:
        return None
    lib = (doc.get("lib") or {}).get("path", "src/lib.rs")
    lib_path = manifest.parent / lib
    return {
        "name": pkg["name"],
        "manifest_path": str(manifest.resolve()),
        "lib": str(lib_path.resolve()) if lib_path.is_file() else None,
        "dependencies": _manifest_path_deps(manifest, doc),
        "proc_macro": bool((doc.get("lib") or {}).get("proc-macro")
                           or (doc.get("lib") or {}).get("proc_macro")),
        "source": "manifest",
    }


_KINDS = {"dependencies": None, "build-dependencies": "build", "dev-dependencies": "dev"}


def _inherited(manifest: Path, name: str) -> dict | None:
    """`[workspace.dependencies] <name>` of the nearest enclosing workspace,
    for a `name = { workspace = true }` row."""
    for d in manifest.parent.parents:
        root = d / "Cargo.toml"
        if not root.is_file():
            continue
        try:
            ws = tomllib.loads(root.read_text()).get("workspace")
        except (OSError, ValueError):
            continue
        if ws is None:
            continue
        spec = (ws.get("dependencies") or {}).get(name)
        if isinstance(spec, dict) and "path" in spec:
            return {**spec, "path": str((d / spec["path"]).resolve())}
        return None
    return None


def _manifest_path_deps(manifest: Path, doc: dict) -> list[dict]:
    """The path dependencies a manifest names, in the shape `cargo metadata`
    reports them (`name`, `path`, `kind`), for a package cargo could not read.
    Registry and git dependencies are left out: no layer rule is about them."""
    tables = [doc] + [t for t in (doc.get("target") or {}).values() if isinstance(t, dict)]
    out = []
    for t in tables:
        for section, kind in _KINDS.items():
            for key, spec in (t.get(section) or {}).items():
                if not isinstance(spec, dict):
                    continue
                name = spec.get("package", key)
                if spec.get("workspace") is True:
                    spec = _inherited(manifest, key) or {}
                    path = spec.get("path")
                elif "path" in spec:
                    path = str((manifest.parent / spec["path"]).resolve())
                else:
                    path = None
                if path:
                    out.append({"name": spec.get("package", name), "path": path, "kind": kind})
    return out


# Two fast-lane gates (capability-flavour-guards, layer-dependencies) each
# asked cargo the same ~270 `--no-deps` questions, about 12 s of CPU apiece.
# The answer is cached per TREE under build/gates/cargo-packages/, so the
# second asker (and every re-run on an unchanged tree) reads it:
# - the key is HEAD, the full `git diff HEAD`, every untracked file that is
#   not ignored (path and content) and `cargo --version`. That covers what
#   `cargo metadata --no-deps` reads: manifests anywhere up the tree (a
#   package's workspace root may sit above the scope) and the files target
#   auto-discovery looks for. Ignored files are not keyed: no tracked scope
#   holds an ignored manifest (measured on a built tree);
# - the root is this checkout's own build/, never shared between checkouts;
# - writes are atomic; at most CACHE_KEEP entries are kept;
# - NROS_CARGO_PACKAGES_CACHE=0 bypasses it.
CACHE_ROOT = ROOT / "build" / "gates" / "cargo-packages"
CACHE_KEEP = 8


def tree_key() -> str | None:
    """The tree `packages()` answers for, or None when git or cargo cannot say."""
    import hashlib

    def run(*cmd: str) -> bytes:
        return subprocess.run(list(cmd), check=True, capture_output=True, cwd=ROOT).stdout

    try:
        h = hashlib.sha256()
        h.update(run("git", "rev-parse", "HEAD"))
        h.update(run("git", "diff", "HEAD", "--binary"))
        for rel in run("git", "ls-files", "-o", "--exclude-standard", "-z").split(b"\0"):
            if not rel:
                continue
            h.update(b"\0untracked\0" + rel + b"\0")
            f = ROOT / os.fsdecode(rel)
            if f.is_file() and not f.is_symlink():
                h.update(f.read_bytes())
        h.update(b"\0cargo\0" + run("cargo", "--version"))
    except (OSError, subprocess.CalledProcessError):
        return None
    return h.hexdigest()[:24]


def cache_load(root: Path, key: str, scope: str) -> list[dict] | None:
    try:
        data = json.loads((root / f"{key}-{scope.replace('/', '_')}.json").read_text())
    except (OSError, ValueError):
        return None
    return data if isinstance(data, list) else None


def cache_store(root: Path, key: str, scope: str, pkgs: list[dict]) -> None:
    try:
        root.mkdir(parents=True, exist_ok=True)
        name = f"{key}-{scope.replace('/', '_')}.json"
        tmp = root / f".{name}.{os.getpid()}.tmp"
        tmp.write_text(json.dumps(pkgs))
        os.replace(tmp, root / name)
        olds = sorted((p for p in root.glob("*.json") if p.name != name),
                      key=lambda p: p.stat().st_mtime, reverse=True)
        for old in olds[CACHE_KEEP - 1:]:
            old.unlink(missing_ok=True)
    except OSError:
        pass  # a cache that cannot be written is only a slower run


@functools.lru_cache(maxsize=None)
def _packages(scope: str) -> tuple:
    key = tree_key() if os.environ.get("NROS_CARGO_PACKAGES_CACHE", "1") != "0" else None
    if key is not None:
        hit = cache_load(CACHE_ROOT, key, scope)
        if hit is not None:
            return tuple(hit)
    pkgs = _collect(scope)
    if key is not None:
        cache_store(CACHE_ROOT, key, scope, pkgs)
    return tuple(pkgs)


def packages(scope: str = "packages") -> list[dict]:
    """Cached per process; see `_collect`."""
    return list(_packages(scope))


def _collect(scope: str) -> list[dict]:
    """`[{name, manifest_path, lib, dependencies, proc_macro, source}]` for every package
    tracked under `scope`, each once. `lib` is the library target's root
    source (absolute), or None when the package has no library target."""
    manifests = _manifests(scope)
    docs = {}
    for m in manifests:
        try:
            docs[m] = tomllib.loads(m.read_text())
        except (OSError, ValueError):
            continue
    roots = [m for m, d in docs.items() if "workspace" in d]
    seen: dict[str, dict] = {}

    def take(pkg: dict) -> None:
        key = str(Path(pkg["manifest_path"]).resolve())
        if key.startswith(str((ROOT / scope).resolve())) and key not in seen:
            seen[key] = pkg

    # One `cargo metadata` per root, in parallel: each is a process that
    # mostly waits on cargo's manifest parse.
    workers = min(16, (os.cpu_count() or 2) * 2)
    with ThreadPoolExecutor(workers) as pool:
        root_meta = dict(zip(roots, pool.map(_metadata, roots)))
    unreadable = []
    for root in roots:
        meta = root_meta[root]
        if meta is None:
            unreadable.append(root.parent)
            continue
        for p in meta.get("packages", []):
            take(_from_metadata(p))
    loose = [
        m for m, d in docs.items()
        if "package" in d and str(m.resolve()) not in seen
        and not any(m.parent == u or u in m.parent.parents for u in unreadable)
    ]
    with ThreadPoolExecutor(workers) as pool:
        loose_meta = dict(zip(loose, pool.map(_metadata, loose)))
    for m, d in docs.items():
        if "package" not in d or str(m.resolve()) in seen:
            continue
        meta = loose_meta.get(m)
        if meta is not None:
            for p in meta.get("packages", []):
                if Path(p["manifest_path"]).resolve() == m.resolve():
                    take(_from_metadata(p))
        if str(m.resolve()) not in seen:
            pkg = _from_manifest(m)
            if pkg is not None:
                take(pkg)
    return [seen[k] for k in sorted(seen)]


def self_test(quiet: bool = False) -> None:
    """The cache answers what `_collect` answered: a stored list reads back
    equal, another key or scope is a miss, a truncated entry is a miss, and the
    count is bounded."""
    import tempfile

    pkgs = [{"name": "a", "manifest_path": "/x/a/Cargo.toml", "lib": None,
             "dependencies": [{"name": "b", "path": "/x/b", "kind": "dev"}],
             "proc_macro": False, "source": "metadata"}]
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        assert cache_load(root, "k", "packages") is None, "an empty cache hit"
        cache_store(root, "k", "packages", pkgs)
        assert cache_load(root, "k", "packages") == pkgs, "the cached list differs"
        assert cache_load(root, "k2", "packages") is None, "another tree's list was read"
        assert cache_load(root, "k", "examples") is None, "another scope's list was read"
        # The entry is one JSON list, so any cut leaves its bracket open and
        # the parse fails: no trailer is needed, but the format must stay one.
        entry = root / "k-packages.json"
        whole = entry.read_text()
        for cut in range(len(whole)):
            entry.write_text(whole[:cut])
            assert cache_load(root, "k", "packages") is None, (
                f"an entry cut to {cut} of {len(whole)} characters was read")
        entry.write_text(whole)
        assert cache_load(root, "k", "packages") == pkgs, "the restored entry differs"
        for i in range(CACHE_KEEP + 3):
            cache_store(root, f"old{i}", "packages", pkgs)
        left = list(root.glob("*.json"))
        assert len(left) == CACHE_KEEP, f"the cache kept {len(left)} entries"
    if not quiet:
        print("cargo_workspaces self-test: OK")


if __name__ == "__main__":
    pkgs = packages(sys.argv[1] if len(sys.argv) > 1 else "packages")
    by = {"metadata": 0, "manifest": 0}
    for p in pkgs:
        by[p["source"]] += 1
    print(f"{len(pkgs)} packages ({by['metadata']} from cargo metadata, {by['manifest']} from their manifests)")
