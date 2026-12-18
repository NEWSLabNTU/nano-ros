#!/usr/bin/env python3
"""A ported ROS library's carried upstream files are upstream's, byte for byte.

RFC-0156 D2. Each ported library (`packages/api/nros-<pkg>/`) has an
`UPSTREAM.toml` naming the upstream release it carries from and, per file under
its `include/`, whether the file is CARRIED (upstream's, with its SHA-256) or
AUTHORED (nano-ros's, at upstream's path, with a note saying what it keeps and
leaves out).

A WHOLE library is carried as a submodule of the upstream repository instead
(RFC-0156 D2): its manifest has a `[submodule]` table naming the path, the
upstream tag and the commit, and no files under `include/`.

Refuses:
  1. a carried file whose SHA-256 is not the recorded one (it was edited);
  2. a file under `include/` that the manifest does not list, or lists twice
     (a header nobody classified is neither checked nor explained);
  3. a listed file that does not exist;
  4. a manifest missing `package`, `version`, `distro`, `source` or `license`;
  5. for `[submodule]`: a gitlink that is not the recorded commit, a
     `.gitmodules` entry that is missing or sets `branch` (an untouched upstream
     pin follows no patch line), and -- when the submodule is checked out -- a
     checkout at another commit or with local edits.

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

sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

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


def check_submodule(name: str, sub: dict, gitlink: str | None, gitmodules: dict[str, str] | None,
                    checkout_head: str | None, checkout_dirty: bool) -> list[str]:
    """`gitlink` is the commit the index records at `sub["path"]` (None: not a
    submodule); `gitmodules` its `.gitmodules` keys; `checkout_head` the
    checked-out commit (None: not checked out)."""
    errs: list[str] = []
    for key in ("path", "tag", "commit"):
        if not sub.get(key):
            errs.append(f"{name}: [submodule] has no `{key}`")
    if errs:
        return errs
    path, want = sub["path"], sub["commit"]
    if gitlink is None:
        errs.append(f"{name}: [submodule] `{path}` is not a submodule in the index")
    elif gitlink != want:
        errs.append(f"{name}: submodule `{path}` is pinned at {gitlink}, UPSTREAM.toml records {want} "
                    f"(tag {sub['tag']}) -- move both together")
    if gitmodules is None:
        errs.append(f"{name}: `{path}` has no .gitmodules entry")
    elif "branch" in gitmodules:
        errs.append(f"{name}: .gitmodules sets `branch = {gitmodules['branch']}` for `{path}` -- "
                    "an untouched upstream pin follows no patch line")
    if checkout_head is not None and checkout_head != want:
        errs.append(f"{name}: `{path}` is checked out at {checkout_head}, not {want}")
    if checkout_dirty:
        errs.append(f"{name}: `{path}` has local edits -- a carried submodule is upstream's, unchanged")
    return errs


def git(*args: str, cwd: Path = ROOT) -> str | None:
    r = subprocess.run(["git", "-C", str(cwd), *args], capture_output=True, text=True)
    return r.stdout.strip() if r.returncode == 0 else None


def submodule_state(path: str) -> tuple[str | None, dict[str, str] | None, str | None, bool]:
    gitlink = None
    entry = git("ls-files", "--stage", "--", path) or ""
    if entry.startswith("160000 "):
        gitlink = entry.split()[1]
    gitmodules: dict[str, str] | None = None
    names = git("config", "-f", ".gitmodules", "--get-regexp", r"^submodule\..*\.path$") or ""
    for line in names.splitlines():
        key, _, value = line.partition(" ")
        if value == path:
            sect = key[: -len(".path")]
            gitmodules = {}
            for kv in (git("config", "-f", ".gitmodules", "--get-regexp", "^" + sect.replace(".", "\\.") + "\\.") or "").splitlines():
                k, _, v = kv.partition(" ")
                gitmodules[k[len(sect) + 1 :]] = v
    head, dirty = None, False
    sub = ROOT / path
    if (sub / ".git").exists():
        head = git("rev-parse", "HEAD", cwd=sub)
        dirty = bool(git("status", "--porcelain", "--untracked-files=no", cwd=sub))
    return gitlink, gitmodules, head, dirty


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
    sub = {"path": "third-party/x", "tag": "1.0", "commit": "a" * 40}
    errs = check_submodule("selftest", sub, "b" * 40, {"path": "third-party/x", "branch": "main"}, "c" * 40, True)
    if len(errs) != 4:
        sys.exit(f"check-ported-upstream: self-test did not refuse a moved, branch-following, edited submodule: {errs}")
    if check_submodule("selftest", sub, "a" * 40, {"path": "third-party/x"}, None, False):
        sys.exit("check-ported-upstream: self-test refused a clean submodule pin")


def main() -> int:
    # From `pre-push`, an inherited GIT_DIR would answer every `git -C <submodule>`
    # about the superproject instead.
    nros_clear_inherited_git_env()
    self_test()
    manifests = sorted(p for p in tracked("packages/api") if p.endswith("/UPSTREAM.toml"))
    if not manifests:
        print("check-ported-upstream: no UPSTREAM.toml under packages/api -- nothing to check would pass on absence", file=sys.stderr)
        return 1
    errs: list[str] = []
    n_carried = 0
    n_sub = 0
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
        if "submodule" in manifest:
            n_sub += 1
            errs += check_submodule(pkg, manifest["submodule"], *submodule_state(manifest["submodule"].get("path", "")))
    if errs:
        for e in errs:
            print(f"  {e}", file=sys.stderr)
        print(f"check-ported-upstream: {len(errs)} problem(s)", file=sys.stderr)
        return 1
    print(f"check-ported-upstream: OK ({len(manifests)} ported package(s), {n_carried} carried file(s) match upstream, {n_sub} submodule pin(s) untouched; self-test red)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
