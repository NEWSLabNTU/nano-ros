#!/usr/bin/env python3
"""What CI must never publish: images that link ChibiOS (GitHub #7726).

ChibiOS/RT is GPLv3. The maintainer ruling on #7694 (2026-12-25) allows
ChibiOS-linked test images in CI on two conditions: ChibiOS is fetched, never
committed (`[source.chibios]`, store only), and an image that links it is never
published -- no CI artifact, no release asset, no container image -- so it stays
an internal test result and no distribution obligation arises.

This module answers ONE question for both enforcers: may this repo path leave
the runner? The roots are DERIVED, never listed:

* every `examples/fixtures.toml` row whose `platform` is a ChibiOS one (its
  `dir`, which holds the row's build output);
* every board package whose `nros-board.toml` states a ChibiOS `platform` (its
  target dirs are the twin's build output);
* any path whose text names ChibiOS at all (the store tree, `CHIBIOS_DIR`).

Enforcers:

* `scripts/check/check-chibios-images-never-published.py` -- the static gate
  over every workflow step that publishes;
* `scripts/ci/fixture-shards.sh pack` -- refuses, at run time, a paths file
  naming anything under a root, because a packed shard is uploaded as an
  artifact.

CLI: `never_published.py roots` prints the roots; `never_published.py refuse
<paths-file>` exits 1 naming each listed path under a root.
"""

from __future__ import annotations

import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # 3.10 backport, same spelling as the sibling helpers
    import tomli as tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent))
from tracked import tracked  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]

# The platform names a ChibiOS port answers to. A board or row on any of them
# links ChibiOS.
CHIBIOS_PLATFORMS = frozenset({"chibios"})

# Glob metacharacters: a pattern's literal prefix ends at the first one.
_GLOB = "*?[{"


def roots(root: Path = ROOT) -> list[str]:
    """Repo-relative directories whose contents link ChibiOS, sorted."""
    found: set[str] = set()
    manifest = root / "examples" / "fixtures.toml"
    if manifest.is_file():
        # Imported here: a throwaway repo with no manifest (fixture-shards.sh's
        # self-test) need not carry the reader.
        from fixture_rows import load_manifest

        doc = load_manifest(manifest)
        for rows in doc.values():
            if not isinstance(rows, list):
                continue
            for row in rows:
                if (
                    isinstance(row, dict)
                    and row.get("platform") in CHIBIOS_PLATFORMS
                    and isinstance(row.get("dir"), str)
                ):
                    found.add(row["dir"].rstrip("/"))
    for path in tracked("packages/boards", name="nros-board.toml", repo=root):
        boards = tomllib.loads(path.read_text()).get("board", [])
        if any(isinstance(b, dict) and b.get("platform") in CHIBIOS_PLATFORMS for b in boards):
            found.add(str(path.parent.relative_to(root)))
    return sorted(found)


def _normal(path: str) -> str:
    while path.startswith("./"):
        path = path[2:]
    return path


def may_include(pattern: str, chibios_roots: list[str]) -> str | None:
    """The reason `pattern` (a path or glob a publishing step names) can pick up
    ChibiOS output, or None. Conservative where it cannot tell: a pattern with
    no literal directory in front of its first wildcard matches anywhere."""
    p = _normal(pattern.strip())
    if not p:
        return None
    if "chibios" in p.lower():
        return "it names ChibiOS"
    # Outside the checkout: the runner's temp dir or an env-named file. What is
    # packed INTO such a file is the packer's to refuse (fixture-shards.sh pack).
    if p.startswith(("/", "$", "~")):
        return None
    cut = min((p.find(c) for c in _GLOB if c in p), default=-1)
    literal = p if cut < 0 else p[:cut]
    if cut >= 0 and "/" not in literal:
        # `*.json` matches the top level only; `**` recurses into every root.
        if "**" in p and chibios_roots:
            return f"its `**` has no directory in front of it, so it reaches {chibios_roots[0]}"
        return None
    for r in chibios_roots:
        if literal == r or literal.startswith(r + "/"):
            return f"it is under {r}"
        if r.startswith(literal.rstrip("/") + "/") or (literal.endswith("/") and r.startswith(literal)):
            return f"it contains {r}"
        if cut >= 0 and r.startswith(literal):
            return f"its wildcard can reach {r}"
    return None


def refuse(paths_file: Path, root: Path = ROOT) -> int:
    rs = roots(root)
    bad = []
    for line in paths_file.read_text().splitlines():
        why = may_include(line, rs)
        if why:
            bad.append(f"  {line.strip()}: {why}")
    if bad:
        print(
            "never-published: REFUSED -- these paths would be uploaded and link ChibiOS "
            "(GPLv3: ChibiOS-linked images are never published, maintainer ruling on #7694):",
            file=sys.stderr,
        )
        print("\n".join(bad), file=sys.stderr)
        return 1
    return 0


def main(argv: list[str]) -> int:
    if argv == ["roots"]:
        print("\n".join(roots()))
        return 0
    if len(argv) == 2 and argv[0] == "refuse":
        return refuse(Path(argv[1]))
    print("usage: never_published.py roots | refuse <paths-file>", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
