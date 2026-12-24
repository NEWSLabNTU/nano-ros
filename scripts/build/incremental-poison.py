#!/usr/bin/env python3
"""Repair ONE shape of rustc incremental-cache damage in a release link.

GitHub #7584. A release build killed mid-compile can leave rustc's incremental
cache for a crate inconsistent: rustc carries unchanged work products forward
by hard link and rewrites some of them in place, so a later session reuses
codegen units that reference promoted locals (`<sym>.llvm.<n>`) which no unit
of the same rlib defines any more. The link then fails with

    rust-lld: error: undefined hidden symbol: anon.<hash>.N.llvm.<n>
    >>> referenced by ... in archive <profile>/deps/lib<crate>-<hash>.rlib

and the failure is STICKY: cargo's fingerprint is correct, so a rerun relinks
the same rlib, and even a `touch` of the crate reuses the same poisoned
session. Upstream: rust-lang/rust#81280. Measured on 139 (2026-12-24): 2 of 4
interrupted rebuilds, 0 of 110 uninterrupted ones.

This is not a missing dependency edge in our tree, so the repo's no-wipe rule
does not answer it; the cache cannot converge on its own. The repair is the
smallest one that does: for each crate the linker names, move its
`incremental/<crate>-*` dirs and its `.fingerprint/<pkg>-<hash>` entry aside
into `<target>/nros-incremental-quarantine/` (one generation kept, so the
evidence survives one run), and let the caller rebuild ONCE.

Usage:
    incremental-poison.py <link-log>      exit 0: quarantined, rebuild once
                                          exit 1: not this shape, change nothing
                                          exit 2: this shape, but refused
    incremental-poison.py --self-test
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts" / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

QUARANTINE = "nros-incremental-quarantine"
UNDEFINED = re.compile(r"undefined hidden symbol: (.*)$")
ARCHIVE = re.compile(r"in archive (\S+)/deps/lib([A-Za-z0-9_]+)-([0-9a-f]{16})\.rlib")
PROMOTED = re.compile(r"\.llvm\.\d+")


def poisoned_units(log: str) -> list[tuple[Path, str, str]] | None:
    """The (profile dir, crate, hash) units the link names, or None when the
    log is not EXACTLY this shape: every undefined hidden symbol is a promoted
    `.llvm.<n>` local, and every one is referenced from an rlib in a profile's
    `deps/`. Anything else is some other failure and is left alone."""
    undefined = [m.group(1) for line in log.splitlines() if (m := UNDEFINED.search(line))]
    if not undefined or not all(PROMOTED.search(s) for s in undefined):
        return None
    units = sorted({(Path(m.group(1)), m.group(2), m.group(3)) for m in ARCHIVE.finditer(log)})
    return units or None


def is_ignored(path: Path) -> bool:
    """Whether git ignores `path`, asked of the checkout that holds it."""
    try:
        r = subprocess.run(["git", "-C", str(path.parent), "check-ignore", "-q", str(path)],
                           capture_output=True, check=False,
                           env=nros_clear_inherited_git_env(dict(os.environ)))
    except OSError:
        return False
    return r.returncode == 0


def quarantine(units: list[tuple[Path, str, str]], out=sys.stderr) -> int:
    targets = {profile.parent for profile, _, _ in units}
    for target in targets:
        if not is_ignored(target / QUARANTINE):
            print(f"[setup-cli] refusing to repair: {target / QUARANTINE} is not git-ignored", file=out)
            return 2
    plan = []
    for profile, crate, hash_ in units:
        victims = sorted((profile / "incremental").glob(f"{crate}-*"))
        victims += [p for p in (profile / ".fingerprint").glob(f"*-{hash_}")
                    if p.name[: -len(hash_) - 1].replace("-", "_") == crate]
        if not victims:
            print(f"[setup-cli] refusing to repair: nothing of {crate}-{hash_} under {profile}", file=out)
            return 2
        plan.append((profile.parent / QUARANTINE / profile.name / crate, crate, victims))
    for target in targets:
        shutil.rmtree(target / QUARANTINE, ignore_errors=True)
    for dest, crate, victims in plan:
        dest.mkdir(parents=True, exist_ok=True)
        for v in victims:
            sub = dest / v.parent.name
            sub.mkdir(exist_ok=True)
            shutil.move(str(v), str(sub / v.name))
        print(f"[setup-cli]   moved aside {len(victims)} cache entr{'y' if len(victims) == 1 else 'ies'} "
              f"of {crate} -> {dest}", file=out)
    return 0


def main(argv: list[str]) -> int:
    if argv == ["--self-test"]:
        return self_test()
    if len(argv) != 1:
        print(__doc__, file=sys.stderr)
        return 2
    try:
        log = Path(argv[0]).read_text(errors="replace")
    except OSError as e:
        print(f"[setup-cli] cannot read the link log: {e}", file=sys.stderr)
        return 2
    units = poisoned_units(log)
    if units is None:
        return 1
    names = ", ".join(sorted({c for _, c, _ in units}))
    print("[setup-cli] the release link failed on undefined hidden `.llvm.` symbols in "
          f"{names}: rustc's incremental cache for "
          f"{'that crate' if len(units) == 1 else 'those crates'} is inconsistent, usually after "
          "an interrupted build (rust-lang/rust#81280, GitHub #7584). A rerun would relink "
          "the same objects, so the crate's cache is moved aside and the build runs once more.",
          file=sys.stderr)
    return quarantine(units)


def self_test() -> int:
    good = (
        "  = note: rust-lld: error: undefined hidden symbol: anon.421e.10.llvm.6097778133684748297\n"
        "          >>> referenced by 18du\n"
        "          >>>               x.rcgu.o:(f) in archive {p}/deps/libnros_orchestration_ir-418230e9724b7e6c.rlib\n"
        "          rust-lld: error: undefined hidden symbol: core::ptr::drop_glue::<[Yaml]> (.llvm.17441485693918909217)\n"
        "          >>>               y.rcgu.o:(g) in archive {p}/deps/libnros_cli_core-90827d7fd5df105d.rlib\n"
    )
    failures = []

    def check(cond: bool, what: str) -> None:
        if not cond:
            failures.append(what)

    with tempfile.TemporaryDirectory() as t:
        root = Path(t)
        subprocess.run(["git", "init", "-q", str(root)], check=True,
                       env=nros_clear_inherited_git_env(dict(os.environ)))
        (root / ".gitignore").write_text("/target/\n")
        prof = root / "target" / "release"
        for d in ("incremental/nros_orchestration_ir-3gs6", "incremental/nros_orchestration_ir-1mps",
                  "incremental/nros_orchestration_irx-aaaa",
                  ".fingerprint/nros-orchestration-ir-418230e9724b7e6c",
                  ".fingerprint/nros-orchestration-ir-1111111111111111",
                  "incremental/nros_cli_core-2xyc", ".fingerprint/nros-cli-core-90827d7fd5df105d"):
            (prof / d).mkdir(parents=True)
            (prof / d / "f").write_text("x")
        log = good.format(p=prof)

        units = poisoned_units(log)
        check(units is not None and len(units) == 2, "the reported shape names its two units")
        check(poisoned_units(log.replace(".llvm.6097778133684748297", "")) is None,
              "a non-promoted undefined symbol is another failure")
        check(poisoned_units("error: could not compile `x`\n") is None, "no linker line, no match")
        check(poisoned_units(log.replace("/deps/", "/other/")) is None, "an archive outside deps/ is not ours")

        rc = quarantine(units or [], out=open(os.devnull, "w"))
        check(rc == 0, f"quarantine succeeds (rc={rc})")
        q = root / "target" / QUARANTINE / "release"
        check(not (prof / "incremental/nros_orchestration_ir-3gs6").exists()
              and (q / "nros_orchestration_ir/incremental/nros_orchestration_ir-3gs6/f").is_file(),
              "the crate's incremental dirs are moved, not deleted")
        check((prof / "incremental/nros_orchestration_irx-aaaa").is_dir(),
              "a crate whose name only starts the same stays")
        check(not (prof / ".fingerprint/nros-orchestration-ir-418230e9724b7e6c").exists(),
              "the named unit's fingerprint is moved")
        check((prof / ".fingerprint/nros-orchestration-ir-1111111111111111").is_dir(),
              "another unit of the same crate keeps its fingerprint")

        rc = quarantine([(prof, "nros_cli_core", "90827d7fd5df105d")], out=open(os.devnull, "w"))
        check(rc == 2, "nothing left to move is a refusal, never an empty success")
        check((q / "nros_orchestration_ir").is_dir(), "a refused run leaves the last generation alone")

        (prof / "incremental/nros_cli_core-new").mkdir()
        quarantine([(prof, "nros_cli_core", "90827d7fd5df105d")], out=open(os.devnull, "w"))
        check(not (q / "nros_orchestration_ir").exists(), "one generation is kept, the older one goes")

        (root / ".gitignore").write_text("")
        (prof / "incremental/nros_cli_core-again").mkdir()
        rc = quarantine([(prof, "nros_cli_core", "90827d7fd5df105d")], out=open(os.devnull, "w"))
        check(rc == 2, "a quarantine dir git would track is refused")

    if failures:
        for f in failures:
            print(f"incremental-poison: self-test FAILED: {f}", file=sys.stderr)
        return 1
    print("incremental-poison: self-test OK")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
