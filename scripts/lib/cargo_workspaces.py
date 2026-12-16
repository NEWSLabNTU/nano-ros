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


@functools.lru_cache(maxsize=None)
def _packages(scope: str) -> tuple:
    return tuple(_collect(scope))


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


if __name__ == "__main__":
    pkgs = packages(sys.argv[1] if len(sys.argv) > 1 else "packages")
    by = {"metadata": 0, "manifest": 0}
    for p in pkgs:
        by[p["source"]] += 1
    print(f"{len(pkgs)} packages ({by['metadata']} from cargo metadata, {by['manifest']} from their manifests)")
