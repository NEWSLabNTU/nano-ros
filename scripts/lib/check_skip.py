#!/usr/bin/env python3
"""The Python spelling of `nros_check_unverified` — phase-472 F2.

A gate whose precondition is absent here (a tool, a build output, a store)
reaches issue 1043's middle outcome, NOT VERIFIED: never a quiet rc=0. This
records the skip in the SAME ledger the shell lanes read
(`scripts/build/check-skip.sh`), by calling the shell function — so the
ledger's path has exactly one derivation — and returns the exit code the gate
should use: 0, or 1 under `NROS_CHECK_SKIP_STRICT=1`.

    return check_skip.unverified("my-gate", "no store at ...")

(`NROS_CHECK_SKIP_LEDGER`, which two gates read, was never set by any lane —
issue 1345 — so a skip written there reached nobody.)
"""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
LIB = REPO / "scripts" / "build" / "check-skip.sh"


def unverified(name: str, reason: str, _capture: bool = False) -> int:
    """Record NOT VERIFIED for `name` and return the gate's exit code.

    `_capture` is for this module's self-test only: the shell function prints
    its verdict line from a CHILD process, which no Python redirect reaches,
    so a planted call would print a live-looking `[FAIL] ... NOT VERIFIED` on
    every passing run (#5360). Captured, the self-test prints it only
    when the case fails."""
    r = subprocess.run(
        ["bash", "-c", f'. "{LIB}" && nros_check_unverified "$0" "$1"', name, reason],
        cwd=REPO, capture_output=_capture, text=_capture,
    )
    unverified.last_output = (r.stdout or "") + (r.stderr or "") if _capture else ""
    return 0 if r.returncode == 0 else 1


unverified.last_output = ""


# phase-584 W2 -- the self-test is hermetic. A gate the nextest harness runs
# inherits its NROS_GATE_SKIP_ROOT, and inside a lane run in ANOTHER checkout
# (`pristine-checkout`) that reads as nested, which waives strict mode: the
# strict cases below then passed a missing precondition.
_INHERITED = ("NROS_CHECK_SKIP_STRICT", "NROS_GATE_SKIP_ROOT")


def self_test() -> None:
    base = {k: v for k, v in os.environ.items() if k not in _INHERITED}
    r = subprocess.run(["bash", "-c", f'. "{LIB}" && nros_check_unverified_self_test'],
                       cwd=REPO, capture_output=True, text=True, env=base)
    if r.returncode != 0:
        raise SystemExit(f"check_skip self-test FAILED: {r.stderr.strip()}")
    env = dict(base, NROS_CHECK_SKIP_STRICT="1")
    r = subprocess.run(
        ["bash", "-c", f'. "{LIB}" && nros_check_unverified "$0" "$1"', "x", "probe"],
        cwd=REPO, env=env, capture_output=True, text=True)
    if r.returncode == 0:
        raise SystemExit("check_skip self-test FAILED: strict mode passed")
    # The PYTHON entry point too, not only the shell function it wraps: the
    # 2026-10-07 re-audit short-circuited `unverified()` and nothing noticed.
    saved = {k: os.environ.get(k) for k in _INHERITED}
    os.environ.pop("NROS_GATE_SKIP_ROOT", None)
    os.environ["NROS_CHECK_SKIP_STRICT"] = "1"
    try:
        if unverified("check-skip-selftest", "probe", _capture=True) != 1:
            raise SystemExit("check_skip self-test FAILED: unverified() passed under strict "
                             "mode; it printed:\n" + unverified.last_output)
    finally:
        for k, v in saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v


if __name__ == "__main__":
    self_test()
    print("check_skip self-test: OK")
