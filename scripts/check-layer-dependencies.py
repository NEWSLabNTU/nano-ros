#!/usr/bin/env python3
"""Dependencies follow the layer map (GL-0016).

Every crate under `packages/` gets a layer from `config/layer-map.toml`: its
directory's, or a per-crate override's. Every normal and build dependency on
another in-tree crate must point to the same layer or a lower one. The edges
come from `cargo metadata` over every workspace and loose package
(`scripts/lib/cargo_workspaces.py`), with a manifest read for the packages
cargo cannot load, so no sub-workspace is out of reach.

The upward edges main carried when the gate landed are listed in
`config/layer-map-ratchet.toml`, each with a reason and a tracking issue. The
list only shrinks: an entry that no longer matches a live edge fails too, so a
fix also deletes its entry.

  --self-test   synthetic crates through the same checker (negative control)
  --check       the tree (default)
  --list        every cross-layer edge, for a reader
"""

from __future__ import annotations

import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))

MAP = ROOT / "config" / "layer-map.toml"
RATCHET = ROOT / "config" / "layer-map-ratchet.toml"


class LayerMap:
    def __init__(self, doc: dict):
        self.layers: list[str] = list(doc["layers"])
        self.rank = {name: i for i, name in enumerate(self.layers)}
        self.directories: dict[str, str] = dict(doc.get("directories", {}))
        self.overrides: dict[str, dict] = dict(doc.get("overrides", {}))
        # A proc-macro runs on the host at build time, so its own
        # dependencies are build-time edges: they are judged from this layer,
        # not from the macro crate's. Edges INTO the macro keep its layer.
        self.proc_macro: str | None = doc.get("proc-macro")
        self.problems: list[str] = []
        if self.proc_macro is not None and self.proc_macro not in self.rank:
            self.problems.append(f"`proc-macro` names unknown layer `{self.proc_macro}`")
        for d, layer in self.directories.items():
            if layer not in self.rank:
                self.problems.append(f"directory `{d}` names unknown layer `{layer}`")
        for p, o in self.overrides.items():
            if o.get("layer") not in self.rank:
                self.problems.append(f"override `{p}` names unknown layer `{o.get('layer')}`")
            if not str(o.get("reason", "")).strip():
                self.problems.append(f"override `{p}` has no reason")

    def layer_of(self, rel: str) -> str | None:
        """`rel` is a crate directory relative to the repo root."""
        best = None
        for prefix, o in self.overrides.items():
            if rel == prefix or rel.startswith(prefix + "/"):
                if best is None or len(prefix) > len(best[0]):
                    best = (prefix, o["layer"])
        if best:
            return best[1]
        parts = rel.split("/")
        if len(parts) >= 2 and parts[0] == "packages":
            return self.directories.get(parts[1])
        return None


def edges(pkgs: list[dict], root: Path) -> list[tuple[str, str, str, str, str]]:
    """(crate, crate dir, dep, dep dir, kind) for every non-dev path
    dependency between two crates under `root/packages`."""
    base = (root / "packages").resolve()
    out = []
    for p in pkgs:
        src = Path(p["manifest_path"]).resolve().parent
        for d in p.get("dependencies", []):
            if d.get("kind") == "dev" or not d.get("path"):
                continue
            dst = Path(d["path"]).resolve()
            if base not in dst.parents:
                continue
            out.append((p["name"], src.relative_to(root.resolve()).as_posix(), d["name"],
                        dst.relative_to(root.resolve()).as_posix(), d.get("kind") or "normal"))
    return sorted(set(out))


def check(pkgs: list[dict], root: Path, lmap: LayerMap, ratchet: list[dict]):
    """(problems, upward edges allowed by the ratchet)."""
    problems = list(lmap.problems)
    allowed = {(r["from"], r["to"]): r for r in ratchet}
    for r in ratchet:
        for f in ("from", "to", "reason", "issue"):
            if not str(r.get(f, "")).strip():
                problems.append(f"ratchet entry {r.get('from')} -> {r.get('to')}: no `{f}`")
    unmapped = set()
    for p in pkgs:
        rel = Path(p["manifest_path"]).resolve().parent.relative_to(root.resolve()).as_posix()
        if lmap.layer_of(rel) is None:
            unmapped.add(rel.split("/")[1])
    for d in sorted(unmapped):
        problems.append(f"`packages/{d}/` has no layer in {MAP.relative_to(ROOT)} [directories]")
    used = set()
    seeded = []
    macros = {p["name"] for p in pkgs if p.get("proc_macro")}
    for crate, src, dep, dst, kind in edges(pkgs, root):
        a, b = lmap.layer_of(src), lmap.layer_of(dst)
        if crate in macros and lmap.proc_macro is not None and a is not None:
            a = lmap.proc_macro
        if a is None or b is None or lmap.rank[b] <= lmap.rank[a]:
            continue
        key = (crate, dep)
        if key in allowed:
            used.add(key)
            seeded.append((crate, a, dep, b, kind))
            continue
        problems.append(
            f"{crate} ({a}, {src}) -> {dep} ({b}, {dst}) [{kind}]: depends on a higher layer")
    for key in sorted(set(allowed) - used):
        problems.append(
            f"ratchet entry {key[0]} -> {key[1]} matches no upward edge any more: delete it")
    return problems, seeded


# ---------------------------------------------------------------- self-test

def _self_test(quiet: bool = False) -> int:
    import tempfile
    with tempfile.TemporaryDirectory(prefix="layer-selftest-") as d:
        return _self_test_in(Path(d), quiet)


def _self_test_in(root: Path, quiet: bool) -> int:
    lmap = LayerMap({
        "layers": ["low", "mid", "high"],
        "directories": {"lo": "low", "mi": "mid", "hi": "high"},
        "overrides": {"packages/hi/pac": {"layer": "low", "reason": "registers"}},
        "proc-macro": "high",
    })

    def pkg(name, d, deps=(), proc_macro=False):
        return {"name": name, "manifest_path": str(root / "packages" / d / "Cargo.toml"),
                "proc_macro": proc_macro,
                "dependencies": [{"name": n, "path": str(root / "packages" / p), "kind": k}
                                 for n, p, k in deps]}

    def run(pkgs, ratchet=()):
        return check(pkgs, root, lmap, list(ratchet))[0]

    cases = []
    def case(name, got, want_fail, needle=""):
        ok = bool(got) == want_fail and (not needle or any(needle in g for g in got))
        cases.append((name, ok, got))

    base = [pkg("a", "lo/a"), pkg("b", "mi/b"), pkg("c", "hi/c"), pkg("pac", "hi/pac")]
    case("downward edges pass",
         run(base + [pkg("m", "mi/m", [("a", "lo/a", None)])]), False)
    case("a same-layer edge passes in both directions",
         run(base + [pkg("m", "mi/m", [("b", "mi/b", None)]),
                     pkg("n", "mi/n", [("m", "mi/m", None)])]), False)
    case("an upward edge fails",
         run(base + [pkg("m", "mi/m", [("c", "hi/c", None)])]), True, "depends on a higher layer")
    case("an upward BUILD edge fails",
         run(base + [pkg("m", "mi/m", [("c", "hi/c", "build")])]), True, "[build]")
    case("an upward dev edge is a test's business",
         run(base + [pkg("m", "mi/m", [("c", "hi/c", "dev")])]), False)
    case("an override places a crate below its directory",
         run(base + [pkg("m", "mi/m", [("pac", "hi/pac", None)])]), False)
    case("the override's crate may not reach above its own layer",
         run(base + [pkg("pac2", "hi/pac/x", [("b", "mi/b", None)])]), True, "depends on a higher layer")
    case("a directory with no layer fails",
         run(base + [pkg("z", "zz/z")]), True, "has no layer")
    ratchet = [{"from": "m", "to": "c", "reason": "r", "issue": "#1"}]
    case("a ratchet entry allows its edge",
         run(base + [pkg("m", "mi/m", [("c", "hi/c", None)])], ratchet), False)
    case("a ratchet entry allows ONLY its edge",
         run(base + [pkg("m", "mi/m", [("c", "hi/c", None)]),
                     pkg("q", "lo/q", [("c", "hi/c", None)])], ratchet), True, "q (low")
    case("a ratchet entry with no live edge fails (the list only shrinks)",
         run(base, ratchet), True, "matches no upward edge")
    case("a ratchet entry with no issue fails",
         run(base + [pkg("m", "mi/m", [("c", "hi/c", None)])],
             [{"from": "m", "to": "c", "reason": "r"}]), True, "no `issue`")
    case("a proc-macro's own dependencies are judged at the proc-macro layer",
         run(base + [pkg("mac", "mi/mac", [("c", "hi/c", None)], proc_macro=True)]), False)
    case("a proc-macro's build dependencies too",
         run(base + [pkg("mac", "mi/mac", [("c", "hi/c", "build")], proc_macro=True)]), False)
    case("an edge INTO a proc-macro keeps the macro crate's layer",
         run(base + [pkg("mac", "mi/mac", proc_macro=True),
                     pkg("q", "lo/q", [("mac", "mi/mac", None)])]), True, "q (low")
    case("a ratchet entry for a proc-macro's edge is stale",
         run(base + [pkg("mac", "mi/mac", [("c", "hi/c", None)], proc_macro=True)],
             [{"from": "mac", "to": "c", "reason": "r", "issue": "#1"}]), True,
         "matches no upward edge")
    case("a dependency outside packages/ is not layered",
         run(base + [{"name": "m", "manifest_path": str(root / "packages/lo/m/Cargo.toml"),
                      "dependencies": [{"name": "t", "path": str(root / "third-party/t"),
                                        "kind": None}]}]), False)

    bad = [c for c in cases if not c[1]]
    for name, ok, got in cases:
        if not ok:
            print(f"  FAIL {name}: {got}", file=sys.stderr)
    if bad:
        print(f"check-layer-dependencies: self-test FAILED ({len(bad)} of {len(cases)})",
              file=sys.stderr)
        return 1
    if not quiet:
        print(f"check-layer-dependencies: self-test OK ({len(cases)} cases)")
    return 0


# ---------------------------------------------------------------- main

def _load():
    import cargo_workspaces
    lmap = LayerMap(tomllib.loads(MAP.read_text()))
    ratchet = tomllib.loads(RATCHET.read_text()).get("edge", []) if RATCHET.is_file() else []
    return cargo_workspaces.packages("packages"), lmap, ratchet


def main(argv: list[str]) -> int:
    mode = argv[1] if len(argv) > 1 else "--check"
    if mode == "--self-test":
        return _self_test()
    # Always, not only behind the flag: a negative control nobody runs decays
    # into a comment.
    if _self_test(quiet=True):
        return 1
    import cargo_workspaces

    cargo_workspaces.self_test(quiet=True)  # its cache, which `_load` reads through
    pkgs, lmap, ratchet = _load()
    if mode == "--list":
        for crate, src, dep, dst, kind in edges(pkgs, ROOT):
            a, b = lmap.layer_of(src), lmap.layer_of(dst)
            if a != b:
                arrow = "UP  " if a and b and lmap.rank[b] > lmap.rank[a] else "down"
                print(f"{arrow} {a:>7} {crate} -> {dep} {b} [{kind}]")
        return 0
    if mode != "--check":
        print(__doc__, file=sys.stderr)
        return 2
    problems, seeded = check(pkgs, ROOT, lmap, ratchet)
    if problems:
        print("layer dependencies: FAIL", file=sys.stderr)
        for p in problems:
            print(f"  {p}", file=sys.stderr)
        print(f"  (layers, lowest first: {', '.join(lmap.layers)}; table: "
              f"{MAP.relative_to(ROOT)}. Move the dependency down, or the crate to the "
              f"layer it belongs in -- never add a ratchet entry for a new edge.)",
              file=sys.stderr)
        return 1
    n = len(edges(pkgs, ROOT))
    print(f"layer dependencies: OK ({len(pkgs)} crates, {n} in-tree edges; "
          f"{len(seeded)} upward edge(s) held by the ratchet)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
