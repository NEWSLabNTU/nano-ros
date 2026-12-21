#!/usr/bin/env python3
"""check-ported-store-identity — a port repository's store copy is the in-tree port.

RFC-0157 D4 / Migration step 3. Each ported ROS library is a package of a port
repository (`geometry2`, `angles`, `cpp_polyfills`), a `[source.<repo>]` row of
`nros-sdk-index.toml` that `nros setup --source <repo>` clones into the store.
`_nros_ported_library` prefers that located copy and falls back to the in-tree
one (`packages/api/nros-<pkg>/`) while it exists. Switching a build between the
two must change nothing, so for every package a find module names with `REPO`:

  1. its `UPSTREAM.toml` lists the same files in both trees, with the same
     carried hashes (what the port IS agrees);
  2. every listed file is byte-identical in the two trees.

And so the copy this compares is the one the gates read:

  3. the row is a store row with `version`, `git` and `ref` (no `submodule`,
     no `dest`);
  4. the located copy is a checkout at `ref` (a clone the store keeps by
     `version`, so a moved `ref` without a moved `version` would be stale);
  5. `scripts/lib/claim-provision.sh`'s `claim_sources` provisions the row, so
     `just setup-worktree` and every lane claiming `sources` have the copy;
  6. the store copy's `<pkg>/include/` holds no file its UPSTREAM.toml does not
     list. That directory is what a consumer's include path gets, so an
     unported upstream header there would resolve where the in-tree copy has
     nothing (RFC-0157 D2: the patch line carries only the ported subset);
  7. the located copy has no uncommitted change, so being at `ref` means
     holding `ref`'s files.

The package list is READ from the find modules (`cmake/find/Find*.cmake`), the
one place that names repository, package and in-tree directory together, so
there is no second list to drift. A repository not provisioned here is NOT
VERIFIED (`check_skip`), never a pass.

The negative control runs on the normal path: an in-memory pair of trees with
one edited byte, one missing file, one disagreeing manifest and one unlisted
include file must produce all four refusals, and a planted find-module call must parse.

Buildless; a few file reads and one `nros locate` per repository.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import check_skip  # noqa: E402
import source_locate  # noqa: E402
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

NAME = "ported-store-identity"
FIND_DIR = ROOT / "cmake" / "find"
CLAIMS = ROOT / "scripts" / "lib" / "claim-provision.sh"
CALL = re.compile(r"_nros_ported_library\(([^)]*)\)", re.S)


def parse_calls(text: str) -> list[dict]:
    """Each `_nros_ported_library(<dir> <target> REPO <r> PACKAGE <p> ...)` call
    naming a REPO, as {dir, target, repo, package}."""
    out = []
    for m in CALL.finditer(text):
        words = m.group(1).split()
        if len(words) < 2 or words[0].startswith("$"):
            continue  # the function's own definition
        kw: dict[str, str] = {}
        for i, w in enumerate(words[2:], start=2):
            if w in ("REPO", "PACKAGE") and i + 1 < len(words):
                kw[w] = words[i + 1]
        if "REPO" in kw:
            out.append({"dir": words[0], "target": words[1], "repo": kw["REPO"],
                        "package": kw.get("PACKAGE", "")})
    return out


def ported_packages() -> list[dict]:
    pkgs: list[dict] = []
    for f in sorted(FIND_DIR.glob("Find*.cmake")):
        for call in parse_calls(f.read_text()):
            call["module"] = f.name
            pkgs.append(call)
    return pkgs


def listed(manifest: dict) -> set[str]:
    return set(manifest.get("carried", {})) | set(manifest.get("authored", {}))


def compare(name: str, in_manifest: dict, store_manifest: dict,
            in_files: dict[str, bytes | None], store_files: dict[str, bytes | None]) -> list[str]:
    """`*_files` map each listed path to its bytes (None: missing)."""
    errs: list[str] = []
    a, b = listed(in_manifest), listed(store_manifest)
    for p in sorted(a - b):
        errs.append(f"{name}: `{p}` is listed in-tree but not in the store copy's UPSTREAM.toml")
    for p in sorted(b - a):
        errs.append(f"{name}: `{p}` is listed in the store copy's UPSTREAM.toml but not in-tree")
    ca, cb = in_manifest.get("carried", {}), store_manifest.get("carried", {})
    for p in sorted(set(ca) & set(cb)):
        if ca[p] != cb[p]:
            errs.append(f"{name}: carried `{p}` records {ca[p]} in-tree and {cb[p]} in the store copy")
    for p in sorted(a | b):
        x, y = in_files.get(p), store_files.get(p)
        if x is None:
            errs.append(f"{name}: `{p}` is missing in-tree")
        elif y is None:
            errs.append(f"{name}: `{p}` is missing from the store copy")
        elif x != y:
            errs.append(f"{name}: `{p}` differs between the in-tree copy and the store copy")
    return errs


def unlisted(name: str, manifest: dict, present: set[str]) -> list[str]:
    """`present`: every file under the store copy's include/, package-relative."""
    return [f"{name}: the store copy's `{p}` is under include/ but not in its UPSTREAM.toml -- "
            "the port repository's patch line carries only the ported subset (RFC-0157 D2)"
            for p in sorted(present - listed(manifest))]


def include_files(pkg_dir: Path) -> set[str]:
    inc = pkg_dir / "include"
    # walk-ok: one small include/ in the SDK store, outside this checkout; an
    # untracked or ignored file there is reachable too, and `git ls-files` hides it.
    return {f.relative_to(pkg_dir).as_posix() for f in inc.rglob("*") if f.is_file()} if inc.is_dir() else set()


def read_listed(base: Path, paths: set[str]) -> dict[str, bytes | None]:
    return {p: ((base / p).read_bytes() if (base / p).is_file() else None) for p in paths}


def claim_sources_rows() -> set[str]:
    text = CLAIMS.read_text()
    m = re.search(r"^claim_sources\(\)\s*\{(.*?)^\}", text, re.S | re.M)
    return set(re.findall(r"--source\s+([A-Za-z0-9_.-]+)", m.group(1))) if m else set()


def self_test() -> None:
    m_in = {"carried": {"include/a.h": "1"}, "authored": {"include/b.h": "x"}}
    m_st = {"carried": {"include/a.h": "2"}, "authored": {"include/b.h": "x", "include/c.h": "y"}}
    errs = compare("selftest", m_in, m_st,
                   {"include/a.h": b"a", "include/b.h": b"b", "include/c.h": None},
                   {"include/a.h": b"A", "include/b.h": b"b", "include/c.h": b"c"})
    want = ("not in-tree", "records 1 in-tree", "differs", "missing in-tree")
    missing = [w for w in want if not any(w in e for e in errs)]
    if missing:
        sys.exit(f"check-{NAME}: self-test did not refuse {missing}: {errs}")
    if not unlisted("selftest", m_in, {"include/a.h", "include/b.h", "include/z.h"}) or \
            unlisted("selftest", m_in, {"include/a.h", "include/b.h"}):
        sys.exit(f"check-{NAME}: self-test: the unlisted-include refusal is wrong")
    if compare("selftest", m_in, m_in, {"include/a.h": b"a", "include/b.h": b"b"},
               {"include/a.h": b"a", "include/b.h": b"b"}):
        sys.exit(f"check-{NAME}: self-test refused identical trees")
    calls = parse_calls("function(_nros_ported_library dir target)\n"
                        "_nros_ported_library(nros-x nros-x\n    REPO r PACKAGE x LINKS a::a MSGS m)\n"
                        "_nros_ported_library(nros-y nros-y MSGS m)\n")
    if calls != [{"dir": "nros-x", "target": "nros-x", "repo": "r", "package": "x"}]:
        sys.exit(f"check-{NAME}: self-test misparsed a find-module call: {calls}")


def main() -> int:
    nros_clear_inherited_git_env()
    self_test()
    pkgs = ported_packages()
    if not pkgs:
        print(f"check-{NAME}: no find module names a port repository (REPO) -- "
              "nothing to compare would pass on absence", file=sys.stderr)
        return 1
    index = tomllib.loads((ROOT / "nros-sdk-index.toml").read_text())
    sources = index.get("source", {})
    claimed = claim_sources_rows()
    errs: list[str] = []
    unverified: list[str] = []
    repos = sorted({p["repo"] for p in pkgs})
    trees: dict[str, Path] = {}
    for repo in repos:
        row = sources.get(repo)
        if row is None:
            errs.append(f"{repo}: a find module names it, but nros-sdk-index.toml has no [source.{repo}]")
            continue
        for key in ("version", "git", "ref"):
            if not row.get(key):
                errs.append(f"[source.{repo}] has no `{key}`")
        if row.get("location") != "store":
            errs.append(f"[source.{repo}] is not location = \"store\"")
        for key in ("submodule", "dest"):
            if key in row:
                errs.append(f"[source.{repo}] sets `{key}`: a port repository is a store clone")
        if repo not in claimed:
            errs.append(f"{repo}: claim_sources in {CLAIMS.relative_to(ROOT)} does not provision it "
                        f"(add `--source {repo}`)")
        tree = source_locate.source_dir(repo)
        if tree is None:
            unverified.append(repo)
            continue
        if (tree / ".git").exists():
            head = subprocess.run(["git", "-C", str(tree), "rev-parse", "HEAD"],
                                  capture_output=True, text=True).stdout.strip()
            if row.get("ref") and head != row["ref"]:
                errs.append(f"{repo}: the located copy {tree} is at {head or '<no HEAD>'}, the row pins "
                            f"{row['ref']} -- re-provision it (nros setup --source {repo})")
            dirty = subprocess.run(["git", "-C", str(tree), "status", "--porcelain"],
                                   capture_output=True, text=True).stdout.strip()
            if dirty:
                errs.append(f"{repo}: the located copy {tree} has uncommitted changes -- "
                            f"re-provision it (nros setup --source {repo}):\n{dirty}")
        trees[repo] = tree
    files = 0
    for p in pkgs:
        tree = trees.get(p["repo"])
        if tree is None:
            continue
        name = f"{p['package']} ({p['repo']} vs packages/api/{p['dir']})"
        in_dir = ROOT / "packages" / "api" / p["dir"]
        st_dir = tree / p["package"]
        for d, what in ((in_dir, "in-tree copy"), (st_dir, "store copy")):
            if not (d / "UPSTREAM.toml").is_file():
                errs.append(f"{name}: the {what} has no UPSTREAM.toml at {d}")
        if not (in_dir / "UPSTREAM.toml").is_file() or not (st_dir / "UPSTREAM.toml").is_file():
            continue
        m_in = tomllib.loads((in_dir / "UPSTREAM.toml").read_text())
        m_st = tomllib.loads((st_dir / "UPSTREAM.toml").read_text())
        paths = listed(m_in) | listed(m_st)
        if not paths:
            errs.append(f"{name}: UPSTREAM.toml lists no file -- nothing to compare would pass on absence")
        files += len(paths)
        errs += compare(name, m_in, m_st, read_listed(in_dir, paths), read_listed(st_dir, paths))
        errs += unlisted(name, m_st, include_files(st_dir))
    if errs:
        for e in errs:
            print(f"  {e}", file=sys.stderr)
        print(f"check-{NAME}: {len(errs)} problem(s)", file=sys.stderr)
        return 1
    if trees:
        n = sum(p["repo"] in trees for p in pkgs)
        print(f"check-{NAME}: OK ({files} listed file(s) of {n} package(s) byte-identical "
              f"in {', '.join(sorted(trees))}; self-test red)")
    if unverified:
        return check_skip.unverified(
            NAME, f"port repositories not provisioned: {', '.join(unverified)} "
                  f"(nros setup {' '.join('--source ' + r for r in unverified)})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
