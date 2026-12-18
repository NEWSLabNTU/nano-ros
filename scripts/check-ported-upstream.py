#!/usr/bin/env python3
"""A ported ROS library's carried upstream files are upstream's, byte for byte.

RFC-0156 D2. Each ported library (`packages/api/nros-<pkg>/`) has an
`UPSTREAM.toml` naming the upstream release it carries from and, per file under
its `include/`, whether the file is CARRIED (upstream's, with its SHA-256) or
AUTHORED (nano-ros's, at upstream's path, with a note saying what it keeps and
leaves out).

Refuses:
  1. a carried file whose SHA-256 is not the recorded one (it was edited);
  2. a file under `include/` that the manifest does not list, or lists twice
     (a header nobody classified is neither checked nor explained);
  3. a listed file that does not exist;
  4. a manifest missing `package`, `version`, `distro`, `source` or `license`.

The negative control runs on the normal path: an in-memory manifest with one
wrong hash and one unlisted file must produce both refusals, so a checker that
stopped checking fails here rather than passing every tree.

Run: python3 scripts/check-ported-upstream.py
"""
from __future__ import annotations

import hashlib
import subprocess
import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:
    import tomli as tomllib

ROOT = Path(__file__).resolve().parent.parent
REQUIRED = ("package", "version", "distro", "source", "license")


def tracked(prefix: str) -> list[str]:
    out = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "--cached", "--others", "--exclude-standard", "--", prefix],
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    return [line for line in out.splitlines() if line]


def check_manifest(name: str, manifest: dict, files: dict[str, bytes]) -> list[str]:
    """`files` maps each path under the package's include/ to its bytes."""
    errs: list[str] = []
    for key in REQUIRED:
        if not manifest.get(key):
            errs.append(f"{name}: UPSTREAM.toml has no `{key}`")
    carried = manifest.get("carried", {})
    authored = manifest.get("authored", {})
    for path in sorted(set(carried) & set(authored)):
        errs.append(f"{name}: `{path}` is listed both carried and authored")
    for path, want in sorted(carried.items()):
        data = files.get(path)
        if data is None:
            errs.append(f"{name}: carried `{path}` does not exist")
            continue
        got = hashlib.sha256(data).hexdigest()
        if got != want:
            errs.append(
                f"{name}: carried `{path}` is not upstream's (sha256 {got}, recorded {want}) -- "
                "a carried file is never edited; fix around it (RFC-0156 D5)"
            )
    for path in sorted(authored):
        if path not in files:
            errs.append(f"{name}: authored `{path}` does not exist")
    for path in sorted(set(files) - set(carried) - set(authored)):
        errs.append(
            f"{name}: `{path}` is in neither [carried] nor [authored] -- classify it in UPSTREAM.toml"
        )
    return errs


def self_test() -> None:
    good = b"upstream\n"
    manifest = {
        "package": "p",
        "version": "1",
        "distro": "humble",
        "source": "s",
        "license": "BSD",
        "carried": {"include/a.h": hashlib.sha256(good).hexdigest()},
        "authored": {},
    }
    errs = check_manifest("selftest", manifest, {"include/a.h": good + b"edit", "include/b.h": b""})
    if not any("is not upstream's" in e for e in errs) or not any("neither" in e for e in errs):
        sys.exit(f"check-ported-upstream: self-test did not refuse an edit and an unlisted file: {errs}")
    if check_manifest("selftest", manifest, {"include/a.h": good}):
        sys.exit("check-ported-upstream: self-test refused a clean package")


def main() -> int:
    self_test()
    manifests = sorted(p for p in tracked("packages/api") if p.endswith("/UPSTREAM.toml"))
    if not manifests:
        print("check-ported-upstream: no UPSTREAM.toml under packages/api -- nothing to check would pass on absence", file=sys.stderr)
        return 1
    errs: list[str] = []
    n_carried = 0
    for rel in manifests:
        pkg = rel.rsplit("/", 1)[0]
        manifest = tomllib.loads((ROOT / rel).read_text())
        files = {
            f[len(pkg) + 1 :]: (ROOT / f).read_bytes()
            for f in tracked(f"{pkg}/include")
            if (ROOT / f).is_file()
        }
        n_carried += len(manifest.get("carried", {}))
        errs += check_manifest(pkg, manifest, files)
    if errs:
        for e in errs:
            print(f"  {e}", file=sys.stderr)
        print(f"check-ported-upstream: {len(errs)} problem(s)", file=sys.stderr)
        return 1
    print(f"check-ported-upstream: OK ({len(manifests)} ported package(s), {n_carried} carried file(s) match upstream; self-test red)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
