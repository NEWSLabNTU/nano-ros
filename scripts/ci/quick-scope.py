#!/usr/bin/env python3
"""What `just ci quick` runs for this diff: `docs`, `quick` with a test scope, or `full`.

#5199 (dev-workflow migration, user ruling 2026-12-02). The merge queue's
batch run is the full verdict; before a push, the local tier is the cheapest
one that can still catch what this diff could break. `scripts/ci/gate-tier.py`
already separates a documentation diff from everything else, so this file
reuses its classifier, and asks one more question about the rest: is every
changed path inside a Rust package whose tests can be selected with
nextest's `rdeps()`?

THE TIERS.
  * `docs`  — gate-tier.py says `docs`. `check fast` alone, exactly as
    `just ci gate` does today.
  * `quick` — every non-doc path is inside a package of the root workspace or
    of the `packages/cli` workspace, and none is a workspace-wide input (below).
    `check fast`, clippy over the changed packages, and the unit tests of every
    package that depends on one of them: `rdeps(=<pkg>)` per changed package.
  * `full`  — anything else, or a diff this script cannot see. That is
    `just ci gate`, unchanged.

A WORKSPACE-WIDE INPUT changes what every package compiles to, so no
`rdeps()` set describes its reach. It always gives `full`:
  * a workspace root's `Cargo.toml` or `Cargo.lock`;
  * any `rust-toolchain*` file, `.cargo/` directory or `.config/nextest.toml`;
  * a path outside every package: `scripts/`, `just/`, `cmake/`, `.github/`,
    `third-party/`, `.config/` and the rest. The gates read these, and they are
    `check fast`'s and the full lane's business, not a unit test's;
  * a submodule pin (a gitlink), even one inside a package's directory: it
    moves vendored C or a nested tree that `rdeps()` knows nothing of.

ONE PACKAGE, TWO WORKSPACES. The `nros` CLI's workspace compiles some
root-workspace crates by path (`packages/cli/cli-source-dirs.txt`, generated and
gated). A change to one of those runs the CLI workspace's whole unit suite as
well, written `*`: `rdeps()` there cannot name a crate that is not a member.

A package's tests do not cover everything that reads it. A package the unit
lane never tests (`nros-tests`, the integration crate, and the `-cffi` shims
`test-unit` excludes) is still CLIPPED when it changes, which compiles its test
targets, but none of its tests run, because they need fixtures. The queue's
batch run and the matrix lanes remain the verdict for those.

Usage:
  quick-scope.py [--base <ref>]    the local tree against the merge base
  quick-scope.py --self-test
Prints the tier on line 1 and one reason on line 2. For `quick` it then prints
one line per workspace with work: `<workspace-dir>\t<pkg> <pkg>...`, the
changed packages, where `.` is the root workspace and `*` means every package. Exits 0, except 2 on a
usage error.
"""
from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]

# The other workspaces a quick run may cover, besides the root (`.`). A
# package in a workspace NOT listed here is outside every known package, which
# is `full`.
WORKSPACES = (".", "packages/cli", "packages/runners")

# Workspace-wide inputs inside a package tree (see the module doc).
WIDE_NAMES = {"Cargo.lock"}
WIDE_PREFIXES = (".config/nextest.toml",)


def _gate_tier():
    spec = importlib.util.spec_from_file_location(
        "gate_tier", REPO / "scripts" / "ci" / "gate-tier.py")
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(mod)
    return mod


class Unmeasured(Exception):
    """A workspace's package list could not be read."""


def packages(workspace: str) -> dict[str, str]:
    """`{package dir (repo-relative, no trailing /): package name}`.

    `cargo metadata --no-deps --offline` reads manifests only: it builds and
    fetches nothing.
    """
    cwd = REPO / workspace
    try:
        r = subprocess.run(
            ["cargo", "metadata", "--no-deps", "--offline", "--format-version", "1"],
            cwd=cwd, capture_output=True, text=True, timeout=120)
    except (OSError, subprocess.TimeoutExpired) as e:
        raise Unmeasured(f"cargo metadata in {workspace}: {e}") from e
    if r.returncode != 0:
        raise Unmeasured(f"cargo metadata in {workspace} exited {r.returncode}: "
                         f"{r.stderr.strip()[:300]}")
    out = {}
    for p in json.loads(r.stdout)["packages"]:
        d = Path(p["manifest_path"]).parent.resolve()
        try:
            out[d.relative_to(REPO).as_posix()] = p["name"]
        except ValueError:
            continue
    return out


def cli_source_dirs() -> list[str]:
    """The root-workspace dirs the CLI workspace compiles (see the module doc)."""
    f = REPO / "packages" / "cli" / "cli-source-dirs.txt"
    return [ln.strip().rstrip("/") for ln in f.read_text().splitlines()
            if ln.strip() and not ln.startswith("#")]


def gitlinks() -> set[str]:
    out = subprocess.run(["git", "ls-files", "-s"], cwd=REPO, check=True,
                         capture_output=True, text=True).stdout
    return {ln.split("\t", 1)[1] for ln in out.splitlines() if ln.startswith("160000 ")}


def owner(path: str, pkgs: dict[str, tuple[str, str]]) -> tuple[str, str] | None:
    """The (workspace, package) of the DEEPEST package dir holding `path`."""
    best = None
    for d, wp in pkgs.items():
        if path == d or path.startswith(d + "/"):
            if best is None or len(d) > len(best[0]):
                best = (d, wp)
    return best[1] if best else None


def scope(paths: list[str], is_doc, pkgs: dict[str, tuple[str, str]],
          links: set[str] = frozenset(), cli_dirs: list[str] = ()):
    """`(tier, reason, {workspace: sorted packages})` for the non-doc paths."""
    if not paths:
        return "full", "no changed path to judge", {}
    roots = {("" if w == "." else w + "/") for w in WORKSPACES}
    by_ws: dict[str, set[str]] = {}
    for p in paths:
        if is_doc(p):
            continue
        name = p.rsplit("/", 1)[-1]
        parent = p.rsplit("/", 1)[0] + "/" if "/" in p else ""
        if name in WIDE_NAMES or p.startswith(WIDE_PREFIXES) \
                or name.startswith("rust-toolchain") or "/.cargo/" in "/" + p \
                or (name == "Cargo.toml" and parent in roots):
            return "full", f"{p} is a workspace-wide input", {}
        if p in links:
            return "full", f"{p} is a submodule pin", {}
        hit = owner(p, pkgs)
        if hit is None:
            return "full", f"{p} is outside every package", {}
        ws, pkg = hit
        by_ws.setdefault(ws, set()).add(pkg)
        if ws == "." and any(p == d or p.startswith(d + "/") for d in cli_dirs):
            by_ws.setdefault("packages/cli", set()).add("*")
    if not by_ws:
        return "docs", "every changed path is documentation", {}
    n = sum(len(v) for v in by_ws.values())
    return "quick", f"{n} changed package(s), all inside a workspace", \
        {w: sorted(v) for w, v in by_ws.items()}


def self_test(quiet: bool = False) -> int:
    pkgs = {
        "packages/core/nros-node": (".", "nros-node"),
        "packages/core/nros-node/sub": (".", "nros-node-sub"),
        "packages/testing/nros-tests": (".", "nros-tests"),
        "packages/cli/nros-cli-core": ("packages/cli", "nros-cli-core"),
        "packages/cli": ("packages/cli", "nros-cli"),
        "packages/core/nros-core": (".", "nros-core"),
    }
    links = {"packages/core/nros-node/vendor"}
    cli_dirs = ["packages/core/nros-core"]
    is_doc = lambda p: p.endswith(".md")  # noqa: E731
    cases = [
        ("one crate's source", ["packages/core/nros-node/src/lib.rs"],
         "quick", {".": ["nros-node"]}),
        ("the deepest package owns a path", ["packages/core/nros-node/sub/src/a.rs"],
         "quick", {".": ["nros-node-sub"]}),
        ("two workspaces", ["packages/core/nros-node/src/lib.rs",
                            "packages/cli/nros-cli-core/src/x.rs"],
         "quick", {".": ["nros-node"], "packages/cli": ["nros-cli-core"]}),
        ("docs alongside a crate", ["README.md", "packages/testing/nros-tests/tests/a.rs"],
         "quick", {".": ["nros-tests"]}),
        ("negative control: a script", ["packages/core/nros-node/src/lib.rs",
                                        "scripts/ci/gate-tier.py"], "full", {}),
        ("the root Cargo.toml", ["Cargo.toml"], "full", {}),
        ("a sub-workspace Cargo.toml", ["packages/cli/Cargo.toml"], "full", {}),
        ("a package's own Cargo.toml", ["packages/core/nros-node/Cargo.toml"],
         "quick", {".": ["nros-node"]}),
        ("a lock", ["packages/cli/Cargo.lock"], "full", {}),
        ("a .cargo dir", ["packages/core/nros-node/.cargo/config.toml"], "full", {}),
        ("the toolchain pin", ["rust-toolchain.toml"], "full", {}),
        ("nextest's config", [".config/nextest.toml"], "full", {}),
        ("an empty diff", [], "full", {}),
        ("only docs", ["a.md"], "docs", {}),
        ("a gitlink inside a package", ["packages/core/nros-node/vendor"], "full", {}),
        ("a crate the CLI compiles", ["packages/core/nros-core/src/lib.rs"],
         "quick", {".": ["nros-core"], "packages/cli": ["*"]}),
    ]
    fail = 0
    for name, paths, want, want_scope in cases:
        got, why, sc = scope(paths, is_doc, pkgs, links, cli_dirs)
        ok = got == want and sc == want_scope
        fail |= not ok
        if not quiet or not ok:
            print(f"  {'ok  ' if ok else 'FAIL'} {name}: {got} {sc} ({why})",
                  file=sys.stderr if quiet else sys.stdout)
    # The consumer of this output: just/ci.just turns each line into a nextest
    # filterset through scripts/ci/quick-filter.sh, and its `*` once globbed
    # against the repo root (a packages/cli-wide diff could never go green).
    # Its own self-test runs here so the producer and the consumer are checked
    # together.
    qf = Path(__file__).resolve().parent / "quick-filter.sh"
    r = subprocess.run(["bash", str(qf), "--self-test"], capture_output=True, text=True)
    if r.returncode != 0:
        print(r.stdout + r.stderr, file=sys.stderr, end="")
        fail = True
    if fail:
        print("quick-scope self-test: FAILED", file=sys.stderr)
        return 1
    if not quiet:
        print(f"quick-scope self-test: OK ({len(cases)} cases, plus quick-filter.sh's)")
    return 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    if argv and not (argv[0] == "--base" and len(argv) == 2):
        print(__doc__, file=sys.stderr)
        return 2
    # The negative control on the normal path, as gate-tier.py does: a scope
    # that has drifted toward less must not get to choose what runs.
    if self_test(quiet=True) != 0:
        print("full")
        print("the quick-scope self-test failed")
        return 0
    base = argv[1] if argv else "origin/main"
    gt = _gate_tier()
    try:
        paths = gt.changed_paths(base)
        included = gt.included_markdown()
    except Exception as e:  # noqa: BLE001 — any failure to see the diff is `full`
        print("full")
        print(f"could not diff {base}: {getattr(e, 'stderr', '') or e}")
        return 0
    t, why = gt.tier(paths, included)
    if t == "docs":
        print("docs")
        print(why)
        return 0

    def is_doc(p: str) -> bool:
        return p not in included and (p.startswith(gt.BOOK_DIRS) or p.endswith(".md"))

    try:
        pkgs = {d: (w, n) for w in WORKSPACES for d, n in packages(w).items()}
        links, cli_dirs = gitlinks(), cli_source_dirs()
    except (Unmeasured, OSError, subprocess.CalledProcessError) as e:
        print("full")
        print(str(e))
        return 0
    t, why, sc = scope(paths, is_doc, pkgs, links, cli_dirs)
    print(t)
    print(why)
    for w, names in sorted(sc.items()):
        print(f"{w}\t{' '.join(names)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
