#!/usr/bin/env python3
"""Every zenoh router nano-ros starts takes the shared router config.

GitHub #7143. With the router's 1 ms default drop deadline, a burst under CPU
load can leave a zenoh-pico session receiving nothing for good. The fix is
router config, and it lives in ONE list,
`packages/rmw/zenoh/nros-zenoh-session-config/router-overrides.txt`, which
`nros run`, the test harness's router fixture and `scripts/dev/zenohd.sh`
read (`router_overrides()` in Rust, `nros_router_overrides` /
`nros_router_exec` / `nros_router_hint` in shell).

A router is configured through `ZENOH_CONFIG_OVERRIDE`, and what makes an
override a ROUTER's is that it listens: a client override connects. So the
rule is: a tracked source file whose code (comments stripped) spells a
`listen/endpoints` entry must also take the shared list. A new starter that
builds its own override is the one way a router can come up without it, and
that is what this catches.

Granularity is the file: a Rust starter assembles its override over several
lines (the listen entry here, the shared list appended there), so a per-line
rule would refuse the correct spelling.

Exemptions are by path, each with its reason, and an exemption that no
longer matches anything is itself a failure, so the list cannot rot.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import comments  # noqa: E402

LISTEN = re.compile(r"listen/endpoints")
TAKES = re.compile(r"\b(?:nros_)?router_overrides|\bnros_router_(?:exec|hint)\b")

# path -> why it may spell a listen entry without the shared list.
EXEMPT = {
    "scripts/check-zenohd-flag-invocations.py": "a gate's remedy text, not a router start",
    "scripts/check-image-locator-bake.py": "a gate's pattern for recognising a router start",
    "packages/tooling/nros-zephyr-build/src/config_rows.rs": "a refusal message naming the override, not a router start",
    "scripts/probe/verify-zenoh-interop.sh": "a book probe: it runs the book page's printed steps in a "
    "container with no checkout scripts, one message, no load",
    "scripts/probe/twin/smoke.sh": "a book probe: it runs in a container with the installed release "
    "and no checkout scripts, one message over a serial twin, no load",
}

LANG = {".rs": "rust", ".py": "python", ".sh": "sh", ".just": "just"}


def lang_of(path: str) -> str | None:
    if path == "justfile":
        return "just"
    return LANG.get(Path(path).suffix)


def tracked() -> list[str]:
    out = subprocess.run(
        ["git", "ls-files", "-z", "--", "*.rs", "*.py", "*.sh", "*.just", "justfile"],
        cwd=ROOT,
        check=True,
        capture_output=True,
    ).stdout.decode()
    return [p for p in out.split("\0") if p]


def is_test_path(path: str) -> bool:
    # A test that asserts on an override's text is not a router start.
    return "/tests/" in path and path.endswith(".rs")


def offenders(paths: list[str]) -> tuple[list[str], set[str]]:
    bad: list[str] = []
    exempt_hit: set[str] = set()
    for path in paths:
        lang = lang_of(path)
        if lang is None or is_test_path(path):
            continue
        try:
            text = (ROOT / path).read_text(errors="replace")
        except OSError:
            continue
        code = comments.strip_comments(text, lang)
        if not LISTEN.search(code):
            continue
        if path in EXEMPT:
            exempt_hit.add(path)
            continue
        if not TAKES.search(code):
            bad.append(path)
    return bad, exempt_hit


def self_test() -> None:
    import tempfile

    global ROOT
    saved = ROOT
    with tempfile.TemporaryDirectory() as d:
        ROOT = Path(d)
        (ROOT / "bad.sh").write_text(
            "ZENOH_CONFIG_OVERRIDE='listen/endpoints=[\"tcp/127.0.0.1:7447\"]' rmw_zenohd &\n"
        )
        (ROOT / "good.sh").write_text(
            "ZENOH_CONFIG_OVERRIDE=\"listen/endpoints=[\\\"x\\\"];$(nros_router_overrides)\" rmw_zenohd &\n"
        )
        (ROOT / "comment.sh").write_text("# listen/endpoints=[...] in prose only\n")
        bad, _ = offenders(["bad.sh", "good.sh", "comment.sh"])
    ROOT = saved
    if bad != ["bad.sh"]:
        print(f"check-zenohd-router-overrides: self-test failed: flagged {bad}, wanted ['bad.sh']")
        sys.exit(2)


def main() -> int:
    self_test()
    bad, exempt_hit = offenders(tracked())
    stale = sorted(set(EXEMPT) - exempt_hit)
    rc = 0
    if bad:
        print("[FAIL] a router is started without the shared router config (GitHub #7143):")
        for p in bad:
            print(f"         {p}")
        print()
        print("       Shell: start it with `nros_router_exec`, or append")
        print("       `;$(nros_router_overrides)` to its ZENOH_CONFIG_OVERRIDE")
        print("       (scripts/dev/zenohd.sh); print `nros_router_hint` for a user.")
        print("       Rust: append `nros_zenoh_session_config::router_overrides()`.")
        rc = 1
    if stale:
        print("[FAIL] exemptions that no longer spell a listen entry; remove them:")
        for p in stale:
            print(f"         {p}")
        rc = 1
    if rc == 0:
        print(
            "check-zenohd-router-overrides: OK (every router start takes the shared "
            f"router config; {len(EXEMPT)} exemption(s), each with its reason)"
        )
    return rc


if __name__ == "__main__":
    sys.exit(main())
