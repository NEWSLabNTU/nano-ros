"""How contended this host is right now, as one number (GitHub #7860).

A gate's WALL time is the work it does times the wait for a CPU. On an idle
host a short CPU-bound process runs about as long as its CPU time; on a host
other tenants load, it waits in the run queue and its wall time stretches while
its CPU time does not. So the contention factor is the wall time of a fixed
probe over its CPU time: STARTUP_RUNS runs of `python3 -S -c pass` (the process
most probes are made of), the median ratio of PROBE_ROUNDS rounds, clamped to
[1, CEILING].

It measures the wait, not the speed of the machine: a slow CPU stretches both
halves alike and reads 1. The CPU side of that class is the start-up probe in
`scripts/check/check-gate-time-budget.py` (GitHub #7842).

Readers: `scripts/check-hook-repo-side-effects.sh` scales its per-probe and gate
budgets by it, and `check-gate-time-budget.py` lifts the fast line's wall cap
by it. Both name the factor in the verdicts it decides, and a scaled budget is still
finite, so a probe that hangs is still killed and reported.

    python3 scripts/lib/host_contention.py    # prints `<factor> <wall_s> <cpu_s>`
"""

from __future__ import annotations

import os
import resource
import statistics
import subprocess
import sys
import time

PROBE_RUNS = 10
PROBE_ROUNDS = 3
# The most a budget is lifted. wtf's 4-core host at load 20-25 measured its
# gate at 957-1074 s of wall for 136-183 s of CPU; four times the fast line's
# 900 s cap holds that with room, and stays inside the CI job limit when the
# hook gate's own budget is capped (NROS_HOOK_GATE_BUDGET_MAX).
CEILING = 4.0
# The environment knob that pins the factor: a self-test, or a host whose
# operator would rather draw the line by hand.
PIN_ENV = "NROS_HOST_CONTENTION"


def measure(runs: int = PROBE_RUNS, rounds: int = PROBE_ROUNDS) -> tuple[float, float, float]:
    """`(factor, wall_s, cpu_s)`: the clamped factor, and the median round's
    wall and CPU seconds. `(1.0, 0.0, 0.0)` when the probe cannot run or
    spent no measurable CPU, so a broken probe never lifts a budget."""
    pinned = os.environ.get(PIN_ENV)
    if pinned:
        return clamp(float(pinned)), 0.0, 0.0
    samples: list[tuple[float, float, float]] = []
    for _ in range(rounds):
        before = resource.getrusage(resource.RUSAGE_CHILDREN)
        t0 = time.monotonic()
        try:
            for _ in range(runs):
                subprocess.run([sys.executable, "-S", "-c", "pass"], check=True,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except (OSError, subprocess.CalledProcessError):
            return 1.0, 0.0, 0.0
        wall = time.monotonic() - t0
        after = resource.getrusage(resource.RUSAGE_CHILDREN)
        cpu = (after.ru_utime + after.ru_stime) - (before.ru_utime + before.ru_stime)
        if cpu > 0:
            samples.append((wall / cpu, wall, cpu))
    if not samples:
        return 1.0, 0.0, 0.0
    samples.sort()
    ratio, wall, cpu = samples[len(samples) // 2]
    return clamp(ratio), wall, cpu


def clamp(factor: float) -> float:
    return min(max(factor, 1.0), CEILING)


def selftest() -> int:
    assert clamp(0.4) == 1.0 and clamp(2.5) == 2.5 and clamp(9.0) == CEILING
    os.environ[PIN_ENV] = "2.5"
    assert measure() == (2.5, 0.0, 0.0)
    os.environ[PIN_ENV] = "40"
    assert measure()[0] == CEILING
    del os.environ[PIN_ENV]
    f, wall, cpu = measure(runs=2, rounds=1)
    assert 1.0 <= f <= CEILING and wall > 0 and cpu > 0, (f, wall, cpu)
    print("host_contention self-test: OK (clamp, pin, a real probe)")
    return 0


def main(argv: list[str]) -> int:
    if argv[1:] == ["--selftest"]:
        return selftest()
    f, wall, cpu = measure()
    print("%.2f %.3f %.3f" % (f, wall, cpu))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
