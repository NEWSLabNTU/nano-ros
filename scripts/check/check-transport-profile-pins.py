#!/usr/bin/env python3
"""phase-601 W13 -- a white-box transport profile is re-read when its code moves.

A backend's `[rmw.realtime]` (in `nros-rmw.toml`) and a link driver's
`nros-link.toml` restate a topology a reviewer read in the code: which queues,
which task drains them, where retransmission sits. When that code lives in a
submodule, the profile says so with

    describes = { submodule = "<path from the repository root>", pin = "<commit>" }

and this gate refuses a `pin` that is not the commit the superproject's
gitlink records. A pin move (a rebase of the fork, an upstream bump) then
cannot land without someone re-reading the profile against the new code and
moving its `pin` in the same change, the way `check-fork-deltas` holds a delta
page to its pin.

Offline and buildless: it reads tracked files and the index only, never the
submodule's checkout, so it answers the same in a worktree with no
submodules initialised.

    python3 scripts/check/check-transport-profile-pins.py
    python3 scripts/check/check-transport-profile-pins.py --self-test
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib  # type: ignore[no-redef]

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

# Where a `describes` table may sit: (file name, the path of its table).
SITES = (("nros-rmw.toml", ("rmw", "realtime")), ("nros-link.toml", ("link",)))


def git(root: Path, *args: str) -> str:
    return subprocess.run(["git", "-C", str(root), *args], check=True,
                          capture_output=True, text=True).stdout


def gitlinks(root: Path) -> "dict[str, str]":
    """Every submodule path the index records, with its commit."""
    out = {}
    for line in git(root, "ls-files", "-s").splitlines():
        meta, _, path = line.partition("\t")
        mode, sha, _stage = meta.split()
        if mode == "160000":
            out[path] = sha
    return out


def describes_rows(root: Path) -> "list[tuple[str, dict]]":
    rows = []
    for name, table in SITES:
        for rel in git(root, "ls-files", f"*{name}", name).splitlines():
            doc = tomllib.loads((root / rel).read_text())
            node = doc
            for key in table:
                node = node.get(key) if isinstance(node, dict) else None
            if isinstance(node, dict) and "describes" in node:
                rows.append((f"{rel} [{'.'.join(table)}]", node["describes"]))
    return rows


def check(root: Path) -> "list[str]":
    links = gitlinks(root)
    errs = []
    for where, d in describes_rows(root):
        sub, pin = d.get("submodule"), d.get("pin")
        if sub not in links:
            errs.append(f"{where}: describes submodule {sub!r}, which is not a submodule "
                        "of this repository")
        elif pin != links[sub]:
            errs.append(
                f"{where}: describes {sub} at {pin}, but the superproject pins {links[sub]}. "
                "The code this profile restates has moved: re-read the profile's components "
                "and lowering rows against the new commit, then set `pin` to it")
    return errs


def self_test() -> int:
    nros_clear_inherited_git_env()
    fails = 0
    with tempfile.TemporaryDirectory() as td:
        sub = Path(td, "sub")
        sub.mkdir()
        git(sub, "init", "-q")
        git(sub, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q",
            "--allow-empty", "-m", "a")
        old = git(sub, "rev-parse", "HEAD").strip()
        git(sub, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q",
            "--allow-empty", "-m", "b")
        new = git(sub, "rev-parse", "HEAD").strip()
        top = Path(td, "top")
        top.mkdir()
        git(top, "init", "-q")
        git(top, "update-index", "--add", "--cacheinfo", f"160000,{new},third-party/sub")
        link = top / "drivers" / "nros-link.toml"
        link.parent.mkdir()

        def case(name: str, text: str, want: "str | None") -> None:
            nonlocal fails
            link.write_text(text)
            git(top, "add", "drivers/nros-link.toml")
            errs = check(top)
            ok = (not errs) if want is None else any(want in e for e in errs)
            if not ok:
                fails += 1
                print(f"FAIL: {name}: {errs}")

        head = '[link]\nclass = "serial"\nmedium = "point-to-point"\n'
        case("a pin equal to the gitlink holds",
             head + f'describes = {{ submodule = "third-party/sub", pin = "{new}" }}\n', None)
        case("a stale pin is refused",
             head + f'describes = {{ submodule = "third-party/sub", pin = "{old}" }}\n',
             "superproject pins")
        case("a path that is no submodule is refused",
             head + f'describes = {{ submodule = "third-party/none", pin = "{new}" }}\n',
             "not a submodule")
        case("a profile with no describes is not this gate's business", head, None)
        rmw = top / "rmw" / "nros-rmw.toml"
        rmw.parent.mkdir()
        rmw.write_text('[rmw.realtime]\nstatus = "unprofiled"\n'
                       f'describes = {{ submodule = "third-party/sub", pin = "{old}" }}\n')
        git(top, "add", "rmw/nros-rmw.toml")
        link.write_text(head)
        git(top, "add", "drivers/nros-link.toml")
        if not any("rmw/nros-rmw.toml [rmw.realtime]" in e for e in check(top)):
            fails += 1
            print("FAIL: a stale pin in [rmw.realtime] is refused")
    print(f"check-transport-profile-pins self-test: {'OK' if not fails else f'{fails} failed'}")
    return 1 if fails else 0


def main() -> int:
    if "--self-test" in sys.argv[1:]:
        return self_test()
    rc = self_test()
    if rc:
        return rc
    errs = check(ROOT)
    for e in errs:
        print(f"check-transport-profile-pins: FAIL: {e}")
    n = len(describes_rows(ROOT))
    if not errs:
        print(f"check-transport-profile-pins: OK ({n} profile(s) name the code they describe)")
    return 1 if errs else 0


if __name__ == "__main__":
    sys.exit(main())
