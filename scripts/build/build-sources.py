#!/usr/bin/env python3
"""Print the index's top-level `build_sources`, one name per line.

GitHub #6914: the `_require-build-sources` preflight narrows the union for a
narrowed fixture build, so it needs the union's names. On a Python with
no TOML reader (3.10 without `tomli`, which is Ubuntu 22.04's) it reads the
one flat array directly: quoted names between `build_sources = [` and `]`,
comments dropped. `--self-test` holds the two readers to each other.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:
    try:
        import tomli as tomllib
    except ModuleNotFoundError:
        tomllib = None

ROOT = Path(__file__).resolve().parents[2]


def flat_array(text: str) -> list[str] | None:
    """`build_sources` read without a TOML library: the top-level array of
    plain quoted names. None when there is no such array."""
    m = re.search(r"^build_sources\s*=\s*\[(.*?)^\]", text, re.S | re.M)
    if not m:
        return None
    body = "\n".join(line.split("#", 1)[0] for line in m.group(1).splitlines())
    return re.findall(r'"([^"]+)"', body)


def members(text: str) -> list[str] | None:
    if tomllib is not None:
        return list(tomllib.loads(text).get("build_sources", []))
    return flat_array(text)


def main() -> int:
    if sys.argv[1:] == ["--self-test"]:
        text = (ROOT / "nros-sdk-index.toml").read_text()
        got = flat_array(text)
        assert got, "no build_sources array found"
        if tomllib is not None:
            want = list(tomllib.loads(text)["build_sources"])
            assert got == want, f"the flat reader says {got}, TOML says {want}"
        assert flat_array('build_sources = [\n  "a",  # "b" in a comment\n  "c",\n]\n') == ["a", "c"]
        print(f"build-sources: OK ({len(got)} members"
              + (", both readers agree)" if tomllib else ", flat reader only here)"))
        return 0
    names = members((ROOT / "nros-sdk-index.toml").read_text())
    if not names:
        return 1
    print("\n".join(names))
    return 0


if __name__ == "__main__":
    sys.exit(main())
