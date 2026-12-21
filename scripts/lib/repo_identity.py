"""This repository's own `owner/name`, from one place (GitHub #7392).

The one entry is `[workspace.package] repository` in the root `Cargo.toml`,
which every crate of the workspace inherits. When the repository moves, that
line changes and nothing here does.

Two questions, two functions:

- `home_slug()`: where the project lives. For links and names a generator
  writes, whose output must not depend on where it runs.
- `api_slug(...)`: which repository to ask GitHub about. An override variable
  first, then `GITHUB_REPOSITORY` (set in every Actions job, so a fork's lane
  asks about the fork), then the home.

`scripts/lib/repo-identity.sh` is the shell twin. `scripts/install.sh` runs
without a checkout, so it keeps a literal, which
`scripts/check/check-repo-identity.py` holds to the entry.
"""

from __future__ import annotations

import functools
import os
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_ENTRY = re.compile(r'^repository\s*=\s*"(https://github\.com/([\w.-]+)/([\w.-]+?))/?"\s*$', re.M)


def parse(manifest: str) -> tuple[str, str]:
    """`(owner, name)` from a root manifest's text. A missing entry is an
    error: a default here would be a second place that names the owner."""
    m = re.search(r"^\[workspace\.package\]\s*$(.*?)(?=^\[|\Z)", manifest, re.M | re.S)
    e = _ENTRY.search(m.group(1)) if m else None
    if not e:
        raise SystemExit("repo_identity: Cargo.toml has no `[workspace.package] repository = "
                         '"https://github.com/<owner>/<name>"`')
    return e.group(2), e.group(3)


@functools.lru_cache(maxsize=None)
def _home() -> tuple[str, str]:
    return parse((ROOT / "Cargo.toml").read_text())


def home_owner() -> str:
    return _home()[0]


def home_slug() -> str:
    return "/".join(_home())


def home_url() -> str:
    return f"https://github.com/{home_slug()}"


def api_slug(*overrides: str) -> str:
    """The first of the `overrides` variables that is set, else
    `GITHUB_REPOSITORY`, else the home. An empty value counts as unset."""
    for name in (*overrides, "GITHUB_REPOSITORY"):
        if os.environ.get(name):
            return os.environ[name]
    return home_slug()
