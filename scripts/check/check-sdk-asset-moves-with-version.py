#!/usr/bin/env python3
"""A tool's version in nros-sdk-index.toml moves only with its prebuilt assets.

The SDK store lays a tool out as `<store>/sdk/<tool>/<version>`, and the
directory's NAME is what every reader trusts (`nros_sdk_pinned_bin`, `nros
setup`'s plan). So an index whose `[tool.<t>] version` moved while a `dist.*`
row still names the previous version's asset (same sha256) installs the OLD
binary under the NEW name, and once that directory exists the real new asset
is never fetched. That happened once, with sccache: `version` went from
`0.17.0-nros3` to `0.17.0-nros4` with nros3's rows, and setup filled
`sccache/0.17.0-nros4` with nros3's binary.

`nros setup` refuses that install now (`sdk_store::plan_install_on`). This
gate catches the authoring mistake before anyone runs setup: for every tool
whose version differs from the baseline, no `dist.*` sha256 may equal one of
the baseline's for that tool.

The baseline is the one `check-submodule-pins` and
`check-toolchain-paths-persist` use, by the same channel:
`$NROS_SUBMODULE_PIN_BASELINE` (CI exports it from `scripts/ci/pin-baseline.sh
provide`), else `pin-baseline.sh resolve` (locally the merge-base with
origin/main). One file at one commit, read bounded through the history helper.
No baseline, or a read that fails: in CI a failure naming `pin-baseline.sh
provide`, locally NOT VERIFIED (exit 78, the recipe records it in the skip
ledger). Never a pass.

Self-test on the normal path: planted cases, each must give its verdict.
"""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11 (the ros2 box's 3.10)
    import tomli as tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from lib.git_history import HistoryUnknown, history_git  # noqa: E402

REPO = Path(__file__).resolve().parents[2]
INDEX = "nros-sdk-index.toml"
GIT_TIMEOUT_S = 30
GIT_ENV = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
GIT_ENV["GIT_TERMINAL_PROMPT"] = "0"


def dist_shas(tool: dict) -> dict[str, str]:
    """host -> sha256 of a `[tool.<t>]` table's prebuilt rows."""
    rows = tool.get("dist", {})
    return {
        host: row["sha256"].lower()
        for host, row in rows.items()
        if isinstance(row, dict) and isinstance(row.get("sha256"), str)
    }


def problems(now: dict, base: dict) -> list[str]:
    """Each tool whose version moved while a prebuilt asset stayed."""
    out = []
    now_tools, base_tools = now.get("tool", {}), base.get("tool", {})
    for name in sorted(now_tools):
        t, b = now_tools[name], base_tools.get(name)
        if not isinstance(t, dict) or not isinstance(b, dict):
            continue
        if t.get("version") == b.get("version"):
            continue
        old = {sha: host for host, sha in dist_shas(b).items()}
        for host, sha in sorted(dist_shas(t).items()):
            if sha in old:
                out.append(
                    f"  [tool.{name}] version {b.get('version')} -> {t.get('version')}, but "
                    f"dist.{host} still names the {b.get('version')} asset (sha256 {sha}, "
                    f"the baseline's dist.{old[sha]}).\n"
                    f"      Setup would install the old asset as {name}/{t.get('version')}. "
                    "Give the new version its own url and sha256, or keep the old version."
                )
    return out


def selftest() -> None:
    def index(version: str, sha: str, extra: str = "") -> dict:
        return tomllib.loads(
            f'[tool.sccache]\nversion = "{version}"\n'
            f'dist.linux-x86_64 = {{ url = "u", sha256 = "{sha}" }}\n{extra}'
        )

    cases = [
        ("the incident: version moved, asset did not",
         problems(index("0.17.0-nros4", "aa"), index("0.17.0-nros3", "aa")), 1),
        ("version and asset moved together",
         problems(index("0.17.0-nros4", "bb"), index("0.17.0-nros3", "aa")), 0),
        ("nothing moved",
         problems(index("0.17.0-nros3", "aa"), index("0.17.0-nros3", "aa")), 0),
        ("an asset moved to another host row keeps its identity",
         problems(tomllib.loads('[tool.t]\nversion = "2"\n'
                                'dist.linux-arm64 = { url = "u", sha256 = "AA" }\n'),
                  tomllib.loads('[tool.t]\nversion = "1"\n'
                                'dist.linux-x86_64 = { url = "u", sha256 = "aa" }\n')), 1),
        ("a new tool has no baseline to compare",
         problems(index("1", "aa"), {}), 0),
    ]
    bad = [f"{what}: {len(got)} problem(s), want {want}"
           for what, got, want in cases if len(got) != want]
    if bad:
        print("check-sdk-asset-moves-with-version: SELF-TEST FAILED")
        print("\n".join(f"  {b}" for b in bad))
        sys.exit(1)


def resolve_baseline() -> str | None:
    env = os.environ.get("NROS_SUBMODULE_PIN_BASELINE", "").strip()
    if env:
        return env
    try:
        r = subprocess.run(["bash", str(REPO / "scripts/ci/pin-baseline.sh"),
                            "resolve", "HEAD"], cwd=REPO, capture_output=True,
                           text=True, env=GIT_ENV, stdin=subprocess.DEVNULL,
                           timeout=GIT_TIMEOUT_S)
    except subprocess.TimeoutExpired:
        return None
    out = r.stdout.strip()
    return out if r.returncode == 0 and out else None


def baseline_index(base: str) -> tuple[dict | None, str | None]:
    """(the index at <base>, None), or (None, why it cannot be read here)."""
    try:
        r = history_git(REPO, "rev-parse", "--verify", "--quiet", f"{base}^{{commit}}",
                        check=False)
        if r.returncode != 0:
            return None, (f"the baseline {base} is not in this clone "
                          "(CI: `scripts/ci/pin-baseline.sh provide` fetches it)")
        # One path at one commit: two trees and a blob, so a LAZY fetch is
        # allowed and still bounded.
        r = history_git(REPO, "rev-parse", "--verify", "--quiet", f"{base}:{INDEX}",
                        check=False, fetch=True)
        if r.returncode != 0:
            return {}, None
        text = history_git(REPO, "show", f"{base}:{INDEX}", fetch=True).stdout
    except HistoryUnknown as e:
        return None, f"reading {INDEX} at {base}: {e}"
    try:
        return tomllib.loads(text), None
    except tomllib.TOMLDecodeError as e:
        return None, f"{INDEX} at {base} does not parse: {e}"


def main() -> int:
    selftest()
    now = tomllib.loads((REPO / INDEX).read_text(encoding="utf-8"))
    base = resolve_baseline()
    if base is None:
        base_doc, unverified = None, "no baseline commit resolves (pin-baseline.sh resolve)"
    else:
        base_doc, unverified = baseline_index(base)
    if base is not None and base_doc is not None:
        found = problems(now, base_doc)
        if found:
            print(f"check-sdk-asset-moves-with-version FAILED: {len(found)} problem(s)")
            print("\n".join(found))
            return 1
        print(f"check-sdk-asset-moves-with-version: OK ({len(now.get('tool', {}))} tool(s) "
              f"against baseline {base[:12]})")
        return 0
    msg = (f"NOT VERIFIED: {unverified}, so a version that moved without its "
           "prebuilt assets cannot be seen")
    if os.environ.get("GITHUB_ACTIONS") == "true":
        print(f"check-sdk-asset-moves-with-version FAILED: {msg}. In CI the baseline "
              "is provided by `bash scripts/ci/pin-baseline.sh provide`, which must run "
              "before the gate lane.")
        return 1
    print(msg)
    return 78


if __name__ == "__main__":
    sys.exit(main())
