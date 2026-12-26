#!/usr/bin/env python3
"""Fast-line gates get a time budget, enforced from what each gate measured.

GitHub #7128 (tracking #7127). A slow check used to land quietly and be hunted
down afterwards: `check-user-text-dev-verbs.py` sliced its text at every
character before a `re.match`, 73 s of pure CPU on every run of the fast line,
and nothing refused it. This gate refuses that shape by its COST, whatever
the code looks like.

Inputs: one `name\\twall_ms\\tcpu_ms` record per gate, written by the gate
harness (`packages/testing/nros-gates/tests/gates.rs`, `record_usage`) into
`NROS_GATE_RUSAGE_DIR`, which `just check nextest-gates` sets per run. The
CPU is `getrusage(RUSAGE_CHILDREN)` across the gate's one child tree, so it
does not depend on what else the host ran at the same time. Wall time does,
by up to 3x on the hosted runners (measured over six merge-group runs), so
wall time is judged loosely and only where it was measured.

The same work costs a GitHub-hosted runner more CPU than the machine the
budgets were measured on (#7162's first hosted run: 3134 s over 762 gates
against 2041 s over 756 here, 1.54x; and the slowest of six other hosted
runs took 1.29x that run's summed gate time). So on a hosted runner every CPU budget
below, the total included, is multiplied by `hosted_cpu_scale`.

Any other host is not one machine either (GitHub #7215: an aarch64 host spent
3100-3600 s on an unchanged tree, 1.5-1.8x, and every local gate read red).
So elsewhere the run MEASURES the host: its factor is the run's mean CPU per
gate over the budgets file's (`total_cpu_s / total_gates`), clamped to
[1, hosted_cpu_scale], and every per-gate budget is multiplied by it. One
runaway gate barely moves the mean (40 s in a 2041 s tier is 2 %), so it is
still refused by name; what the factor absorbs is a slower machine, which
slows every gate alike. The total is then the measuring stick, so off a
hosted runner it is refused only above the hosted ceiling (`hosted_cpu_scale`
x the margin below): a host slower than that, or a tree that regressed
everywhere, still reads red. A partial run (under the coverage below) has no
mean to trust and uses 1.

Rules, for the fast tier (`fast::...` test names):

  cpu    a gate's CPU over max(2 x budget, budget + 10 s), CONFIRMED by
         measuring that gate again alone. The budget is the default, or the
         gate's own `[[gate]]` entry in .config/gate-time-budgets.toml, which
         carries a reason.

A gate's CPU time is not independent of the host's load, whatever
getrusage suggests: under contention (SMT siblings, shared caches, memory
bandwidth) the same instructions take more cycles, and gates differ in how
much. GitHub #7275 measured it twice: `codegen-size-bound-golden` at 28-30 s
on a busy aarch64 gate host against a 26.8 s limit, and
`default-gates-run-somewhere` at 18.4 s against 18 s at load ~12, each in
a gate run of a pull request that did not touch the gate. The run's mean
(the host factor below) cannot absorb that, because the inflation is
uneven. So a gate over its limit is run once more, by itself, after the
lane (`just <target>`, as the harness runs it), and refused only if that
measurement is over too; one that passes alone is reported as over only
under load. A real regression costs the same CPU alone, so it is still
refused. At most MAX_REMEASURE gates are re-run: past that the host or the
tree is slow as a whole, which the total and the host factor judge.

GitHub #7842: a host can also be slow at one KIND of work while fast at the
rest. `zenoh-feature-off-compile` is about 680 compiler start-ups; on an
i5-7600K running a PREEMPT_RT kernel inside a distrobox it took 24.2 s of
CPU alone against a 24.0 s limit, while that host's mean CPU per gate was
below the budgets' (factor x1.00). The run's mean cannot see a host whose
process and compiler start-up costs more, because most gates are not
start-up bound. So a gate still over its limit ALONE is judged once more
against the host's measured start-up cost: a fixed probe (`measure_startup`:
N runs of `python3 -S -c pass` and of `cc -fsyntax-only` on a libc-header
TU, the minimum of three rounds) against the reference numbers in
`[fast.startup_probe]`. The larger of the two ratios, clamped like the host
factor, scales that gate's limit. A runaway gate costs the same CPU whatever
the start-up price, so it is still refused; the probe only lifts the limit by
what this host's start-ups cost over the reference's. It runs only when some
gate is over alone, so a clean run pays nothing for it.
  total  the tier's summed CPU over `total_cpu_s` x 1.25 (x the scale), when
         the run covered at least 90 % of the gates the total was measured
         over. Off a hosted runner the scale is `hosted_cpu_scale`: the run's
         own factor is measured from that total, so it cannot judge it.
  cap    any gate's wall time over `wall_cap_s`, on any host, times the
         host's contention factor (GitHub #7860): a fixed probe's wall time
         over its CPU time, `scripts/lib/host_contention.py`, clamped to
         [1, 4], measured once and only when a gate is over the cap. A host
         other tenants load stretches every gate's wall while its CPU stays
         put (957-1074 s of wall for 136-183 s of CPU, one gate, a 4-core
         host at load 20-25); the cap is for a gate that grew, not for a
         queue. Past the lifted cap it is refused, naming the factor.
  wall   on a GitHub-hosted runner only: a gate's wall time over
         max(3 x its median, median + 30 s), the median taken over recent
         hosted runs (.config/gate-wall-medians.tsv), CONFIRMED by running
         that gate again alone, as the cpu rule is. Another host's wall
         times are a different machine's and are only reported.

GitHub #7810: a saturated hosted runner stretches wall time far past what a
gate controls. `pyo3-path-stable` took 34.9 s of wall for 2.4 s of CPU, and
`cmake-ament-surface` 41.5 s for 32.1 s, each failing a pull request that did
not touch it. So a wall overrun is re-measured alone after the lane, and
refused only if it reproduces there. A gate that really waits (a sleep, a lock
it holds itself, serial subprocesses) waits alone too, so it is still refused.
Every gate over its wall limit is re-run, one after another, so a change that
slows many gates together (a shared helper) is refused gate by gate rather
than mistaken for a slow runner. The re-runs are bounded: at most
MAX_WALL_REMEASURE, the worst overruns (wall over limit) first; any past that
are reported, since the gates already re-run carry the verdict for a change
that slows everything alike.

Every gate's wall-minus-CPU is printed for the slowest waiters, pass or
fail, so a gate that is slow because it WAITS (a sleep, a lock, serial
subprocesses) is visible even while it passes.

The budgets file is a ratchet (`--ratchet`, a fast-line gate of its own):
against the branch's base, an entry may be removed or lowered, never added
or raised, unless a commit that changes files carries
`Gate-Budget: <gate> <why>` (or `Gate-Budget: default|total|cap|scale <why>`,
or `Gate-Budget: arch:<machine> <why>` for an architecture's floor, or
`Gate-Budget: startup <why>` for a lowered start-up probe reference).

Usage:
  check-gate-time-budget.py --records <dir>        judge one run
  check-gate-time-budget.py --ratchet [--base <ref>]
  check-gate-time-budget.py --write-budgets <dir>   seed from one measured run
  check-gate-time-budget.py --write-wall-medians <run.txt>...
                       (each file: `<seconds> <test name>` lines, one run)
  check-gate-time-budget.py --startup-probe       this host's start-up probe numbers
  check-gate-time-budget.py --self-test
"""

from __future__ import annotations

import os
import platform
import resource
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass, field
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import check_skip  # noqa: E402  the NOT VERIFIED ledger
import commit_trailers  # noqa: E402
import git_history  # noqa: E402
import host_contention  # noqa: E402  GitHub #7860, the wall cap's factor
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

NAME = "gate-time-budget"
BUDGETS = Path(".config/gate-time-budgets.toml")
MEDIANS = Path(".config/gate-wall-medians.tsv")
TRAILER = "Gate-Budget"
TIER = "fast::"

CPU_FACTOR, CPU_SLACK_S = 2.0, 10.0
MAX_REMEASURE = 3
# GitHub #7810: fast gates are small (medians of seconds), so re-running every
# wall overrun alone is cheap; this only bounds a pathologically slow runner.
MAX_WALL_REMEASURE = 20
TOTAL_FACTOR, TOTAL_COVERAGE = 1.25, 0.9
WALL_FACTOR, WALL_SLACK_S = 3.0, 30.0
SCALARS = ("default_cpu_s", "total_cpu_s", "wall_cap_s", "hosted_cpu_scale")
SCALAR_KEYS = ("default", "total", "cap", "scale")
# GitHub #7842: the start-up probe's two parts, and how many runs each.
STARTUP_PARTS = ("python_cpu_s", "cc_cpu_s")
STARTUP_RUNS, STARTUP_ROUNDS = 40, 3
STARTUP_TU = ("#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n"
              "#include <stdint.h>\n#include <pthread.h>\n#include <errno.h>\n"
              "int main(void) { return 0; }\n")


@dataclass
class Budgets:
    default_cpu_s: float
    total_cpu_s: float
    total_gates: int
    wall_cap_s: float
    # CPU budgets on a GitHub-hosted runner are these times larger; 1 (the
    # value when the file names none) means a host like the one measured.
    hosted_cpu_scale: float = 1.0
    gates: dict[str, float] = field(default_factory=dict)  # name -> cpu_s
    reasons: dict[str, str] = field(default_factory=dict)
    # GitHub #7275: a floor under the host factor per CPU architecture
    # (`platform.machine()`), from `[fast.arch_cpu_scale]`.
    arch_cpu_scale: dict[str, float] = field(default_factory=dict)
    # GitHub #7842: the start-up probe's reference CPU seconds, from
    # `[fast.startup_probe]` (`python_cpu_s`, `cc_cpu_s`); empty = no probe.
    startup_ref: dict[str, float] = field(default_factory=dict)


def parse_budgets(text: str) -> Budgets:
    doc = tomllib.loads(text)
    fast = doc["fast"]
    b = Budgets(float(fast["default_cpu_s"]), float(fast["total_cpu_s"]),
                int(fast["total_gates"]), float(fast["wall_cap_s"]),
                float(fast.get("hosted_cpu_scale", 1.0)))
    if b.hosted_cpu_scale < 1:
        raise ValueError("hosted_cpu_scale is below 1")
    for arch, f in (fast.get("arch_cpu_scale") or {}).items():
        f = float(f)
        if f < 1:
            raise ValueError("arch_cpu_scale.%s is %g, below 1" % (arch, f))
        b.arch_cpu_scale[arch] = f
    probe = fast.get("startup_probe") or {}
    for key in STARTUP_PARTS:
        if key in probe:
            v = float(probe[key])
            if v <= 0:
                raise ValueError("startup_probe.%s is %g, not above 0" % (key, v))
            b.startup_ref[key] = v
    if probe and not str(probe.get("measured", "")).strip():
        raise ValueError("startup_probe does not say where it was measured")
    for g in doc.get("gate", []):
        name = g["name"]
        if name in b.gates:
            raise ValueError("%s is listed twice" % name)
        if not str(g.get("reason", "")).strip():
            raise ValueError("%s has no reason" % name)
        b.gates[name] = float(g["cpu_s"])
        b.reasons[name] = g["reason"]
    return b


def parse_medians(text: str) -> dict[str, float]:
    out = {}
    for line in text.splitlines():
        if line.strip() and not line.startswith("#"):
            ms, name = line.split("\t")
            out[name] = int(ms) / 1000
    return out


def read_records(d: Path) -> dict[str, tuple[float, float]]:
    """{test name: (wall_s, cpu_s)} from the harness's per-gate files."""
    out = {}
    for f in sorted(d.iterdir()):
        for line in f.read_text().splitlines():
            name, wall, cpu = line.split("\t")
            out[name] = (int(wall) / 1000, int(cpu) / 1000)
    return out


def hosted() -> bool:
    return (os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted")


def cpu_limit(budget: float) -> float:
    return max(CPU_FACTOR * budget, budget + CPU_SLACK_S)


def wall_limit(median: float) -> float:
    return max(WALL_FACTOR * median, median + WALL_SLACK_S)


def host_factor(fast: dict, b: Budgets, machine: str = "") -> float:
    """Off a hosted runner: this host's CPU per gate over the budgets' basis,
    clamped to [1, hosted_cpu_scale]. 1 for a partial run (no mean to trust).

    Never below the architecture's measured floor (`arch_cpu_scale`, GitHub
    #7275): the mean absorbs a machine that slows every gate alike, and an
    architecture does not. On aarch64 a gate that is mostly process start-ups
    (`just`, Python) costs ~3x its x86 CPU while the tier's mean moves 1.2-1.8x,
    so those gates read red on every run there however clean the tree.
    The floor may sit above hosted_cpu_scale: it is that architecture's own
    measured cost, not a hosted runner's, and it raises the cap with it."""
    floor = b.arch_cpu_scale.get(machine, 1.0)
    if not fast or len(fast) < TOTAL_COVERAGE * b.total_gates:
        return floor
    mean = sum(cpu for _, cpu in fast.values()) / len(fast)
    basis = b.total_cpu_s / b.total_gates
    return min(max(mean / basis, floor, 1.0), max(b.hosted_cpu_scale, floor))


def startup_factor(measured: dict[str, float], b: Budgets, machine: str = "") -> float:
    """This host's start-up cost over the reference's (GitHub #7842): the
    larger ratio of the probe parts both sides measured, clamped like the host
    factor, to [1, max(hosted_cpu_scale, the architecture's floor)]. 1 when
    nothing comparable was measured."""
    ratios = [measured[k] / b.startup_ref[k] for k in STARTUP_PARTS
              if k in measured and k in b.startup_ref]
    if not ratios:
        return 1.0
    floor = b.arch_cpu_scale.get(machine, 1.0)
    return min(max(max(ratios), 1.0), max(b.hosted_cpu_scale, floor))


def measure_startup() -> dict[str, float]:
    """Run the start-up probe (GitHub #7842): CPU seconds for STARTUP_RUNS
    runs of `python3 -S -c pass`, and of the C compiler on STARTUP_TU with
    `-fsyntax-only`, each the minimum of STARTUP_ROUNDS rounds so load from
    other tenants inflates it as little as it can. A part that cannot run
    (no compiler) is left out."""
    def part(cmd: list[str]) -> float | None:
        best = None
        for _ in range(STARTUP_ROUNDS):
            before = resource.getrusage(resource.RUSAGE_CHILDREN)
            try:
                for _ in range(STARTUP_RUNS):
                    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL)
            except (OSError, subprocess.CalledProcessError):
                return None
            after = resource.getrusage(resource.RUSAGE_CHILDREN)
            spent = (after.ru_utime + after.ru_stime) - (before.ru_utime + before.ru_stime)
            best = spent if best is None else min(best, spent)
        return best

    out: dict[str, float] = {}
    py = part([sys.executable, "-S", "-c", "pass"])
    if py is not None:
        out["python_cpu_s"] = py
    cc = next((c for c in (os.environ.get("CC"), "gcc", "cc") if c and shutil.which(c)), None)
    if cc is not None:
        with tempfile.TemporaryDirectory(prefix="nros-budget-startup-") as tmp:
            tu = Path(tmp) / "probe.c"
            tu.write_text(STARTUP_TU)
            got = part([cc, "-fsyntax-only", str(tu)])
        if got is not None:
            out["cc_cpu_s"] = got
    return out


def judge_run(records, b: Budgets, medians, on_hosted: bool,
              remeasure=None, machine: str | None = None,
              startup=None, contention=None) -> tuple[list[str], list[str]]:
    """(refusals, report lines) for one run's fast-tier records.

    `remeasure(name)` runs one gate alone and returns its `(wall_s, cpu_s)`,
    or None if it could not be measured; None (the default) refuses on the
    run alone. Each gate is re-run at most once, whichever rules ask.

    `startup()` runs the start-up probe and returns its parts (GitHub #7842);
    it is called at most once, and only for a gate still over its limit
    alone. None (the default) judges without it.

    `contention()` returns `(factor, wall_s, cpu_s)` from
    `host_contention.measure` (GitHub #7860); it is called at most once, and
    only for a gate over the wall cap. None (the default) judges the cap
    unscaled."""
    fast = {n: v for n, v in records.items() if n.startswith(TIER)}
    bad, report = [], []
    if machine is None:
        machine = platform.machine()
    scale = b.hosted_cpu_scale if on_hosted else host_factor(fast, b, machine)
    over = [n for n, (_, c) in fast.items()
            if c > cpu_limit(b.gates.get(n, b.default_cpu_s) * scale)]
    confirm = remeasure is not None and len(over) <= MAX_REMEASURE
    wall_over = [n for n, (w, _) in fast.items()
                 if on_hosted and n in medians and w > wall_limit(medians[n])]
    alone_cache: dict[str, tuple[float, float] | None] = {}
    startup_cache: list[tuple[float, dict[str, float]]] = []
    contention_cache: list[tuple[float, float, float]] = []

    def contention_factor() -> tuple[float, float, float]:
        if not contention_cache:
            contention_cache.append(contention() if contention is not None else (1.0, 0.0, 0.0))
        return contention_cache[0]

    def startup_scale() -> tuple[float, dict[str, float]]:
        if not startup_cache:
            got = startup() if startup is not None and b.startup_ref else {}
            startup_cache.append((startup_factor(got, b, machine), got))
        return startup_cache[0]

    def measured_alone(name: str) -> tuple[float, float] | None:
        if name not in alone_cache:
            alone_cache[name] = remeasure(name)
        return alone_cache[name]

    # The worst overruns first, so the bound keeps the ones that matter.
    wall_over.sort(key=lambda n: fast[n][0] / wall_limit(medians[n]), reverse=True)
    wall_rerun = set(wall_over[:MAX_WALL_REMEASURE])
    if len(wall_over) > MAX_WALL_REMEASURE:
        report.append("  runner %d gates over their hosted wall medians; the %d worst were "
                      "re-run alone, and these were not (reported, not refused): %s"
                      % (len(wall_over), MAX_WALL_REMEASURE,
                         ", ".join(sorted(wall_over[MAX_WALL_REMEASURE:]))))
    for name, (wall, cpu) in sorted(fast.items()):
        budget = b.gates.get(name, b.default_cpu_s) * scale
        limit = cpu_limit(budget)
        if cpu > limit:
            line = ("  cpu   %s: %.1f s of CPU, budget %.1f s (refused above %.1f s); "
                    "wall %.1f s" % (name, cpu, budget, limit, wall))
            got = measured_alone(name) if confirm else None
            alone = got[1] if got is not None else None
            if alone is not None and alone <= limit:
                report.append("  load  %s: %.1f s of CPU in the run, %.1f s alone (refused "
                              "above %.1f s): over only under load, not refused"
                              % (name, cpu, alone, limit))
                continue
            if alone is not None and not on_hosted:
                sf, parts = startup_scale()
                lifted = cpu_limit(b.gates.get(name, b.default_cpu_s) * max(scale, sf))
                probe = ", ".join("%s %.3f s against %.3f s" % (k, parts[k], b.startup_ref[k])
                                  for k in STARTUP_PARTS if k in parts and k in b.startup_ref)
                if sf > scale and alone <= lifted:
                    report.append("  start %s: %.1f s of CPU alone, over %.1f s but inside "
                                  "%.1f s at this host's start-up cost x%.2f (%s): not refused"
                                  % (name, alone, limit, lifted, sf, probe))
                    continue
                if sf > scale:
                    bad.append(line + "; %.1f s alone too, over %.1f s even at this host's "
                               "start-up cost x%.2f (%s)" % (alone, lifted, sf, probe))
                    continue
            if alone is not None:
                line += "; %.1f s alone too" % alone
            elif remeasure is not None and not confirm:
                line += ("; not re-measured: %d gates are over, which is the host or the "
                         "tree, not load on one gate" % len(over))
            elif remeasure is not None:
                line += "; could not be re-measured alone"
            bad.append(line)
        if wall > b.wall_cap_s:
            cf, pw, pc = contention_factor()
            lifted = b.wall_cap_s * cf
            probe = ("host contention x%.2f (probe %.3f s wall for %.3f s of CPU)"
                     % (cf, pw, pc)) if cf > 1.0 else ""
            if wall <= lifted:
                report.append("  load  %s: %.1f s wall, over the fast line's cap of %.0f s but "
                              "inside %.0f s at %s; cpu %.1f s: not refused"
                              % (name, wall, b.wall_cap_s, lifted, probe, cpu))
            else:
                bad.append("  cap   %s: %.1f s wall, over the fast line's cap of %.0f s%s "
                           "(cpu %.1f s)" % (name, wall, b.wall_cap_s,
                                             (" (%.0f s at %s)" % (lifted, probe)) if probe
                                             else "", cpu))
        if name in wall_rerun:
            med = medians[name]
            line = ("  wall  %s: %.1f s wall against a hosted median of %.1f s "
                    "(refused above %.1f s); cpu %.1f s" % (name, wall, med, wall_limit(med), cpu))
            got = measured_alone(name) if remeasure is not None else None
            if got is not None and got[0] <= wall_limit(med):
                report.append("  load  %s: %.1f s wall in the run, %.1f s alone (refused above "
                              "%.1f s; cpu %.1f s): the runner was contended, not refused"
                              % (name, wall, got[0], wall_limit(med), cpu))
            elif got is not None:
                bad.append(line + "; %.1f s alone too" % got[0])
            elif remeasure is not None:
                bad.append(line + "; could not be re-measured alone")
            else:
                bad.append(line)
    total = sum(cpu for _, cpu in fast.values())
    covered = len(fast) >= TOTAL_COVERAGE * b.total_gates
    base = b.total_cpu_s * (scale if on_hosted else b.hosted_cpu_scale)
    if covered and total > TOTAL_FACTOR * base:
        bad.append("  total the fast tier used %.0f s of CPU over %d gates, against a baseline "
                   "of %.0f s (refused above %.0f s)"
                   % (total, len(fast), base, TOTAL_FACTOR * base))
    waits = sorted(((w - c, n, w, c) for n, (w, c) in fast.items()), reverse=True)[:10]
    report.append("%s: %d fast gate(s), %.0f s of CPU in all%s; the longest waits "
                  "(wall minus CPU):" % (NAME, len(fast), total,
                                          "" if covered else " (a partial run: no total judged)"))
    report += ["  %6.1f s waiting  %s (wall %.1f s, cpu %.1f s)" % (d, n, w, c)
               for d, n, w, c in waits]
    if on_hosted:
        report.append("  a GitHub-hosted runner: CPU budgets x %g (hosted_cpu_scale)." % scale)
    else:
        mean = total / len(fast) if fast else 0.0
        floor = b.arch_cpu_scale.get(machine)
        if floor is not None:
            report.append("  this host is %s: its CPU budgets are never scaled below x%g "
                          "(arch_cpu_scale, GitHub #7275)." % (machine, floor))
        report.append("  this host: CPU budgets x %.2f = this run's %.2f s CPU per gate over the "
                      "budgets' %.2f s (%g s / %d gates), clamped to [1, %g]%s. The total is "
                      "not judged against that factor (it is measured from the total); it is "
                      "refused only above the hosted ceiling, %.0f s, so a tier-wide regression "
                      "under that shows on a hosted runner, not here."
                      % (scale, mean, b.total_cpu_s / b.total_gates, b.total_cpu_s, b.total_gates,
                         b.hosted_cpu_scale, "" if covered else "; a partial run uses 1",
                         TOTAL_FACTOR * base))
        report.append("  wall times are judged against the hosted medians only on a "
                      "GitHub-hosted runner; here they are reported.")
    return bad, report


def remeasure_gate(name: str) -> tuple[float, float] | None:
    """Run one fast gate alone, as the harness does (`just <target>` from the
    root, `NROS_GATE_UNIT` for a unit, a TMPDIR of its own, nextest's
    environment removed), and return its `(wall, CPU)` seconds. None if it fails or
    does not run: then the run's measurement stands."""
    target = name[len(TIER):]
    target, _, unit = target.partition("#")
    env = {k: v for k, v in os.environ.items()
           if not k.startswith("NEXTEST") and k not in (
               "NROS_GATE_RUSAGE_DIR", "NROS_GATE_LIST_UNITS", "NROS_GATE_FAMILY_OUT",
               "NROS_GATE_UNIT")}
    if unit:
        env["NROS_GATE_UNIT"] = unit
    env["NROS_GATE_TEST"] = name
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    start = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="nros-budget-remeasure-") as tmp:
        env["TMPDIR"] = tmp
        try:
            rc = subprocess.run(["just", target], cwd=ROOT, env=env,
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode
        except OSError:
            return None
    wall = time.monotonic() - start
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    if rc != 0:
        return None
    return (wall, (after.ru_utime + after.ru_stime) - (before.ru_utime + before.ru_stime))


def remedy() -> str:
    return ("\nA gate on the fast line runs on every push and every pull request. Find what\n"
            "it repeats (a whole-tree walk, a regex over text[i:], a process per file) and\n"
            "fix that. If the cost is real and wanted, give the gate its own entry in\n"
            "%s with the reason, and put `%s: <gate> <why>` on the\n"
            "commit; the ratchet (`just check gate-time-budget-ratchet`) asks for it.\n"
            % (BUDGETS, TRAILER))


def records_main(d: Path) -> int:
    try:
        b = parse_budgets((ROOT / BUDGETS).read_text())
    except (OSError, ValueError, KeyError, tomllib.TOMLDecodeError) as e:
        print("%s: cannot read %s: %s" % (NAME, BUDGETS, e), file=sys.stderr)
        return 1
    medians_path = ROOT / MEDIANS
    medians = parse_medians(medians_path.read_text()) if medians_path.exists() else {}
    if not d.is_dir():
        print("%s: no usage records at %s (the harness wrote none)" % (NAME, d), file=sys.stderr)
        return 1
    bad, report = judge_run(read_records(d), b, medians, hosted(), remeasure_gate,
                            startup=measure_startup, contention=host_contention.measure)
    print("\n".join(report))
    if bad:
        print("%s: FAIL, fast-line gate(s) over budget:\n%s%s"
              % (NAME, "\n".join(bad), remedy()), file=sys.stderr)
        return 1
    return 0


# ---------------------------------------------------------------- the ratchet

def raised(old: Budgets | None, new: Budgets) -> list[str]:
    """Keys a trailer must name: each entry added or raised, and each scalar raised.
    A base with no budgets file is the commit that lands the ratchet: its
    numbers are measured (`--write-budgets`) and reviewed as one file, so
    there is nothing to have raised."""
    if old is None:
        return []
    keys = []
    for k, short in zip(SCALARS, SCALAR_KEYS):
        if getattr(new, k) > getattr(old, k):
            keys.append(short)
    for name, cpu in new.gates.items():
        if name not in old.gates or cpu > old.gates[name]:
            keys.append(name)
    for arch, f in new.arch_cpu_scale.items():
        if f > old.arch_cpu_scale.get(arch, 1.0):
            keys.append("arch:" + arch)
    # GitHub #7842: a LOWER start-up reference makes every host look slower
    # and lifts its limits, and so does a reference where there was none.
    if any(k in new.startup_ref and new.startup_ref[k] < old.startup_ref.get(k, float("inf"))
           for k in STARTUP_PARTS):
        keys.append("startup")
    return keys


def judge_ratchet(cwd: Path, base: str, head: str = "HEAD") -> tuple[bool, str]:
    def show(rev):
        p = git_history.history_git(str(cwd), "show", "%s:%s" % (rev, BUDGETS),
                                    check=False, fetch=True)
        return p.stdout if p.returncode == 0 else None
    new_text = show(head)
    if new_text is None:
        return False, "%s: %s is missing at %s" % (NAME, BUDGETS, head)
    try:
        new = parse_budgets(new_text)
        old_text = show(base)
        old = parse_budgets(old_text) if old_text is not None else None
    except (ValueError, KeyError, tomllib.TOMLDecodeError) as e:
        return False, "%s: %s does not parse: %s" % (NAME, BUDGETS, e)
    need = raised(old, new)
    if not need:
        return True, "%s: OK (the budgets moved only down, if at all)" % NAME
    rows = commit_trailers.scan(cwd, base, head, fetch=True)
    empty = commit_trailers.empty_carriers(rows, TRAILER)
    if empty:
        return False, commit_trailers.refusal(NAME, TRAILER, empty)
    stated, _ = commit_trailers.values(rows, TRAILER)
    named = {v.split()[0] for v in stated if v.split() and len(v.split()) > 1}
    missing = [k for k in need if k not in named]
    if not missing:
        return True, "%s: OK (%d raised budget(s), each with a %s trailer)" % (
            NAME, len(need), TRAILER)
    return False, ("%s: FAIL, %s adds or raises budget(s) no commit explains:\n%s\n\n"
                   "A raised budget is how a slow check lands, so each one is a stated\n"
                   "decision: put `%s: <name> <why>` on a commit that changes files,\n"
                   "e.g.  %s: %s <what the gate needs the time for>\n"
                   % (NAME, BUDGETS, "\n".join("    " + k for k in missing),
                      TRAILER, TRAILER, missing[0]))


def ratchet_main(argv) -> int:
    audit = _audit()
    event = audit.run_event()
    if event in audit.NO_PR_EVENTS:
        print("%s: OK (%s: %s)" % (NAME, event, audit.NO_PR_EVENTS[event]))
        return 0
    if "--base" in argv:
        base = argv[argv.index("--base") + 1]
    else:
        base, why = audit.branch_base(str(ROOT))
        if base is None:
            return check_skip.unverified(NAME, why)
    try:
        ok, msg = judge_ratchet(ROOT, base)
    except (git_history.HistoryUnknown, RuntimeError, OSError) as e:
        return check_skip.unverified(NAME, "cannot read the branch here: %s" % e)
    print(msg, file=sys.stdout if ok else sys.stderr)
    return 0 if ok else 1


def _audit():
    import importlib.util
    spec = importlib.util.spec_from_file_location("changelog_audit",
                                                  str(ROOT / "scripts/changelog-audit.py"))
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


# ------------------------------------------------------------ the wall medians

def read_run(text: str) -> dict[str, float]:
    """{test name: wall seconds} from one run's `<seconds> <test name>` lines."""
    run = {}
    for line in text.splitlines():
        if line.strip():
            secs, name = line.split()
            run[name] = float(secs)
    return run


def render_medians(runs: list[dict[str, float]]) -> str:
    names = sorted(set().union(*runs)) if runs else []
    lines = ["# Median wall time (ms) of each fast-line gate over %d GitHub-hosted runs." % len(runs),
             "# Generated by scripts/check/check-gate-time-budget.py --write-wall-medians;",
             "# regenerate from recent runs, never edit by hand (GitHub #7128)."]
    for n in names:
        vals = [r[n] for r in runs if n in r]
        lines.append("%d\t%s" % (round(statistics.median(vals) * 1000), n))
    return "\n".join(lines) + "\n"


def write_medians(files: list[str]) -> int:
    runs = [read_run(Path(f).read_text()) for f in files]
    (ROOT / MEDIANS).write_text(render_medians(runs))
    print("%s: wrote %d median(s) from %d run(s) to %s"
          % (NAME, len(set().union(*runs)), len(runs), MEDIANS))
    return 0


def write_budgets(d: Path, default_cpu_s: float = 10.0, wall_cap_s: float = 900.0,
                  hosted_cpu_scale: float = 2.0) -> int:
    """Seed the budgets from one measured run: every fast gate over the default
    gets its measured CPU, rounded up to the next second, as its budget. Run
    once when the budget lands; afterwards the file only moves by hand, under
    the ratchet."""
    import math
    fast = {n: v for n, v in read_records(d).items() if n.startswith(TIER)}
    total = sum(c for _, c in fast.values())
    out = ["# Fast-line gate CPU budgets (GitHub #7128). Judged by",
           "# scripts/check/check-gate-time-budget.py after every `nextest-gates` run;",
           "# a ratchet: entries may be removed or lowered, never added or raised",
           "# without a `%s: <gate> <why>` commit trailer." % TRAILER,
           "",
           "[fast]",
           "# Every fast gate without an entry below.",
           "default_cpu_s = %g" % default_cpu_s,
           "# The tier's summed CPU, and how many gates it was measured over.",
           "total_cpu_s = %d" % math.ceil(total),
           "total_gates = %d" % len(fast),
           "# Any one fast gate's wall time, on any host.",
           "wall_cap_s = %g" % wall_cap_s,
           "# Every CPU budget, the total included, is this many times larger on a",
           "# GitHub-hosted runner, which spends more CPU on the same work than the",
           "# host these were measured on. #7162's first hosted run: 3134 s over 762",
           "# gates against 2041 s over 756 here, 1.54x. Hosted runners also differ",
           "# from each other: over that run and six merge-group runs, the slowest",
           "# took 1.29x that run's summed gate time, so a slow runner may spend about",
           "# 1.98x. 2.0 keeps such a runner inside the total's 1.25 margin.",
           "hosted_cpu_scale = %g" % hosted_cpu_scale]
    for name, (_, cpu) in sorted(fast.items()):
        if cpu > default_cpu_s:
            out += ["", "[[gate]]", 'name = "%s"' % name, "cpu_s = %d" % math.ceil(cpu),
                    'reason = "already this slow when the budget landed; lower it as it is fixed"']
    (ROOT / BUDGETS).write_text("\n".join(out) + "\n")
    print("%s: wrote %s: %d fast gate(s), %d over the default"
          % (NAME, BUDGETS, len(fast), sum(1 for _, c in fast.values() if c > default_cpu_s)))
    return 0


# ----------------------------------------------------------------- self-test

SAMPLE = """\
[fast]
default_cpu_s = 10
total_cpu_s = 100
total_gates = 4
wall_cap_s = 600
hosted_cpu_scale = 1.6

[[gate]]
name = "fast::check::big"
cpu_s = 40
reason = "builds a crate"
"""


def _refuses(text: str) -> bool:
    try:
        parse_budgets(text)
    except ValueError:
        return True
    return False


def self_test(quiet: bool = False) -> int:
    failures = []

    def expect(label, cond):
        if not cond:
            failures.append(label)

    b = parse_budgets(SAMPLE)
    expect("the commit that lands the file raises nothing", raised(None, b) == [])
    med = {"fast::check::a": 5.0}
    ok = {"fast::check::a": (6, 3), "fast::check::b": (2, 1),
          "fast::check::big": (50, 45), "fast::check::c": (1, 1)}
    bad, _ = judge_run(ok, b, med, True)
    expect("a run inside every budget passes", not bad)

    def one(records, hosted_=False, budgets=b):
        bad, _ = judge_run(records, budgets, med, hosted_)
        return bad

    r = dict(ok, **{"fast::check::b": (75, 73)})
    expect("an unlisted gate at 73 s of CPU is refused by name",
           any("cpu   fast::check::b:" in x for x in one(r)))
    r = dict(ok, **{"fast::check::b": (19, 19)})
    expect("CPU inside max(2x, +10 s) of the default passes", not one(r))
    r = dict(ok, **{"fast::check::big": (90, 85)})
    expect("a listed gate over twice its own budget is refused",
           any("fast::check::big" in x for x in one(r)))
    # GitHub #7275: a gate over its limit is measured again alone.
    asked = []

    def alone(cpu, wall=1.0):
        def f(name):
            asked.append(name)
            return None if cpu is None else (wall, cpu)
        return f

    r = dict(ok, **{"fast::check::b": (25, 25)})
    bad, rep = judge_run(r, b, med, False, alone(12.0))
    expect("a gate over only under load is not refused", not bad)
    expect("...and is reported with both numbers",
           any(x.startswith("  load  fast::check::b: 25.0 s") and "12.0 s alone" in x
               for x in rep))
    expect("...and only the gate over its limit is re-run", asked == ["fast::check::b"])
    bad, _ = judge_run(r, b, med, False, alone(24.0))
    expect("a gate over alone too is refused, naming both numbers",
           any("cpu   fast::check::b: 25.0 s" in x and "24.0 s alone too" in x for x in bad))
    bad, _ = judge_run(r, b, med, False, alone(None))
    expect("a gate that cannot be re-measured is refused on the run's number",
           any("cpu   fast::check::b:" in x and "could not be re-measured" in x for x in bad))
    many = dict(ok, **{"fast::check::n%d" % i: (25, 25) for i in range(MAX_REMEASURE + 1)})
    asked.clear()
    bad, _ = judge_run(many, b, med, False, alone(1.0))
    expect("past MAX_REMEASURE gates over, none is re-run and all are refused",
           not asked and sum("not re-measured" in x for x in bad) == MAX_REMEASURE + 1)
    # GitHub #7275: an architecture's floor under the host factor. 142's
    # aarch64 numbers in miniature: the run's mean leaves the factor at 1,
    # and one start-up-bound gate is 2.5x its budget on that machine.
    arch = parse_budgets(SAMPLE.replace("hosted_cpu_scale = 1.6\n",
                                        "hosted_cpu_scale = 1.6\n[fast.arch_cpu_scale]\naarch64 = 1.6\n"))
    r = dict(ok, **{"fast::check::b": (25, 25)})
    bad, _ = judge_run(r, arch, med, False, None, "aarch64")
    expect("an aarch64 run is judged against its architecture's floor", not bad)
    bad, _ = judge_run(r, arch, med, False, None, "x86_64")
    expect("...and the same numbers on x86_64 are still refused, by name",
           any("cpu   fast::check::b:" in x for x in bad))
    bad, _ = judge_run(dict(ok, **{"fast::check::b": (75, 73)}), arch, med, False, None, "aarch64")
    expect("...and the floor does not wave a runaway gate through on aarch64",
           any("cpu   fast::check::b:" in x for x in bad))
    expect("a floor below 1 does not parse", _refuses(
        SAMPLE.replace("hosted_cpu_scale = 1.6\n", "hosted_cpu_scale = 1.6\n[fast.arch_cpu_scale]\naarch64 = 0.9\n")))
    high = parse_budgets(SAMPLE.replace(
        "hosted_cpu_scale = 1.6\n", "hosted_cpu_scale = 1.6\n[fast.arch_cpu_scale]\naarch64 = 2.8\n"))
    expect("a floor above hosted_cpu_scale is that architecture's, and lifts its cap",
           host_factor({}, high, "aarch64") == 2.8
           and host_factor({}, high, "x86_64") == 1.0)
    # GitHub #7842: a host slow only at start-ups. wtf's numbers in miniature:
    # the run's mean leaves the factor at 1, and one start-up-bound gate is
    # just over its limit ALONE. The probe says this host's compiler start-up
    # costs 1.5x the reference's, so the gate's limit is lifted by that much.
    probed = parse_budgets(SAMPLE.replace(
        "hosted_cpu_scale = 1.6\n",
        "hosted_cpu_scale = 1.6\n[fast.startup_probe]\npython_cpu_s = 0.2\n"
        "cc_cpu_s = 0.4\nmeasured = \"a reference host\"\n"))
    calls = []

    def probe(py, cc=None):
        def f():
            calls.append(1)
            return {k: v for k, v in (("python_cpu_s", py), ("cc_cpu_s", cc)) if v is not None}
        return f

    r = dict(ok, **{"fast::check::b": (21, 21)})
    bad, rep_ = judge_run(r, probed, med, False, alone(20.5), "x86_64", probe(0.2, 0.6))
    expect("a gate over alone on a host with dear start-ups passes at its measured cost",
           not bad and any(x.startswith("  start fast::check::b: 20.5 s") and "x1.50" in x
                           for x in rep_))
    calls.clear()
    bad, _ = judge_run(r, probed, med, False, alone(20.5), "x86_64", probe(0.2, 0.4))
    expect("...and the same gate on a host with the reference's start-ups is refused",
           any("cpu   fast::check::b:" in x and "20.5 s alone too" in x for x in bad)
           and calls == [1])
    bad, _ = judge_run(dict(ok, **{"fast::check::b": (75, 73)}), probed, med, False,
                       alone(73.0), "x86_64", probe(0.2, 0.6))
    expect("...and a runaway gate is refused even at the dearer start-up cost",
           any("cpu   fast::check::b:" in x and "even at this host's start-up cost x1.50" in x
               for x in bad))
    calls.clear()
    bad, _ = judge_run(dict(ok, **{"fast::check::b": (25, 25)}), probed, med, False,
                       alone(12.0), "x86_64", probe(0.2, 0.6))
    expect("...and a gate over only under load never runs the probe", not bad and not calls)
    judge_run(ok, probed, med, False, alone(1.0), "x86_64", probe(0.2, 0.6))
    expect("...and a clean run never runs the probe", not calls)
    bad, _ = judge_run(r, b, med, False, alone(20.5), "x86_64", probe(0.2, 0.6))
    expect("...and a budgets file with no probe reference judges without it",
           any("cpu   fast::check::b:" in x for x in bad) and not calls)
    expect("the start-up factor is clamped to the hosted ceiling",
           startup_factor({"cc_cpu_s": 4.0}, probed) == probed.hosted_cpu_scale)
    expect("...never drops below 1, and takes the dearer part",
           startup_factor({"python_cpu_s": 0.1, "cc_cpu_s": 0.2}, probed) == 1.0
           and abs(startup_factor({"python_cpu_s": 0.3, "cc_cpu_s": 0.4}, probed) - 1.5) < 1e-9)
    expect("...and is 1 with nothing comparable measured", startup_factor({}, probed) == 1.0)
    expect("a probe reference that does not say where it was measured does not parse",
           _refuses(SAMPLE.replace("hosted_cpu_scale = 1.6\n",
                                   "hosted_cpu_scale = 1.6\n[fast.startup_probe]\ncc_cpu_s = 0.4\n")))
    expect("a new probe reference is a raise a trailer must name",
           raised(b, probed) == ["startup"])
    lowered = parse_budgets(SAMPLE.replace(
        "hosted_cpu_scale = 1.6\n",
        "hosted_cpu_scale = 1.6\n[fast.startup_probe]\npython_cpu_s = 0.2\n"
        "cc_cpu_s = 0.3\nmeasured = \"a reference host\"\n"))
    expect("...and so is a lowered one, while a raised one or none is not",
           raised(probed, lowered) == ["startup"] and raised(lowered, probed) == []
           and raised(probed, b) == [])
    expect("a new architecture floor is a raise a trailer must name",
           raised(b, arch) == ["arch:aarch64"])
    expect("removing the floor raises nothing", raised(arch, b) == [])
    r = dict(ok, **{"fast::check::a": (40, 3)})
    expect("a hosted wall time over 3x the median + 30 s is refused",
           any(x.startswith("  wall  fast::check::a") for x in one(r, hosted_=True)))
    # GitHub #7810: pyo3-path-stable's numbers. 34.9 s of wall for 2.4 s of
    # CPU against a 4.7 s median, then fast when run alone: contention.
    pyo3 = {"fast::check::p": 4.7}
    r = dict(ok, **{"fast::check::p": (34.9 + 1, 2.4)})
    asked.clear()
    bad, rep_ = judge_run(r, b, dict(med, **pyo3), True, alone(2.4, wall=5.0))
    expect("a hosted wall overrun that is fast alone is not refused", not bad)
    expect("...and is reported with both walls",
           any(x.startswith("  load  fast::check::p: 35.9 s wall") and "5.0 s alone" in x
               for x in rep_))
    expect("...and only that gate is re-run", asked == ["fast::check::p"])
    # Negative control: a gate that really waits (a new sleep) waits alone too.
    bad, _ = judge_run(r, b, dict(med, **pyo3), True, alone(2.4, wall=36.0))
    expect("a wall overrun that reproduces alone is refused, naming both walls",
           any(x.startswith("  wall  fast::check::p: 35.9 s") and "36.0 s alone too" in x
               for x in bad))
    bad, _ = judge_run(r, b, dict(med, **pyo3), True, alone(None))
    expect("a wall overrun that cannot be re-measured is refused",
           any("wall  fast::check::p" in x and "could not be re-measured" in x for x in bad))
    # A saturated runner: four gates over their walls, every one fast alone.
    sat_med = {"fast::check::w%d" % i: 2.0 for i in range(4)}
    sat = dict(ok, **{n: (40, 1) for n in sat_med})
    asked.clear()
    bad, _ = judge_run(sat, b, dict(med, **sat_med), True, alone(1.0, wall=3.0))
    expect("four wall overruns from contention are each re-run, and none is refused",
           not bad and sorted(asked) == sorted(sat_med))
    # Negative control: four gates slowed together (a shared helper) stay slow alone.
    bad, _ = judge_run(sat, b, dict(med, **sat_med), True, alone(1.0, wall=40.0))
    expect("four gates that regress together are each refused, not called the runner",
           sum(x.startswith("  wall  fast::check::w") and "alone too" in x for x in bad) == 4)
    # ...and a real CPU regression on a saturated runner still fails.
    sat_cpu = dict(sat, **{"fast::check::b": (75, 73)})
    bad, _ = judge_run(sat_cpu, b, dict(med, **sat_med), True, alone(73.0, wall=3.0))
    expect("...while a CPU regression on a saturated runner is still refused",
           any("cpu   fast::check::b:" in x for x in bad))
    # The bound: past MAX_WALL_REMEASURE, the worst overruns are re-run first.
    big_med = {"fast::check::x%02d" % i: 2.0 for i in range(MAX_WALL_REMEASURE + 2)}
    big = dict(ok, **{n: (40 + i, 1) for i, n in enumerate(sorted(big_med))})
    asked.clear()
    bad, rep_ = judge_run(big, b, dict(med, **big_med), True, alone(1.0, wall=3.0))
    expect("past MAX_WALL_REMEASURE, only the worst are re-run and the rest reported",
           len(asked) == MAX_WALL_REMEASURE and "fast::check::x00" not in asked
           and "fast::check::x%02d" % (MAX_WALL_REMEASURE + 1) in asked
           and any(x.startswith("  runner") and "fast::check::x00" in x for x in rep_)
           and not bad)
    # One re-run serves both rules.
    both = dict(ok, **{"fast::check::p": (40, 25)})
    asked.clear()
    judge_run(both, b, dict(med, **pyo3), True, alone(25.0, wall=40.0))
    expect("a gate over on CPU and on wall is re-run once", asked == ["fast::check::p"])
    expect("the same wall time elsewhere is only reported", not one(r))
    r = dict(ok, **{"fast::check::c": (700, 1)})
    expect("the wall cap holds on every host",
           any(x.startswith("  cap") for x in one(r, hosted_=False)))
    # GitHub #7860: a contended host lifts the cap by its measured factor, and
    # only that far; the probe runs once, and only when a gate is over.
    calls = []

    def contended(f):
        def probe():
            calls.append(f)
            return (f, 0.4, 0.1)
        return probe
    bad_, rep_ = judge_run(r, b, med, False, contention=contended(1.5))
    expect("a gate under its cap at the host's contention is reported, not refused",
           not bad_ and any(x.startswith("  load") and "x1.50" in x for x in rep_))
    bad_, _ = judge_run(dict(ok, **{"fast::check::c": (1000, 1)}), b, med, False,
                        contention=contended(1.5))
    expect("a gate over its cap even at the host's contention is refused, naming it",
           any(x.startswith("  cap") and "x1.50" in x for x in bad_))
    bad_, _ = judge_run(r, b, med, False, contention=contended(1.0))
    expect("an idle host's cap is the stated cap", any(x.startswith("  cap") for x in bad_))
    calls.clear()
    judge_run(ok, b, med, False, contention=contended(2.0))
    expect("no gate over the cap, no contention probe", calls == [])
    expect("the contention probe's own self-test passes", host_contention.selftest() == 0)
    r = {k: (v[0], v[1] + 20) for k, v in ok.items()}
    expect("a total over 1.25x the baseline is refused on a hosted runner",
           any("total" in x for x in one({k: (w, c * 1.6) for k, (w, c) in r.items()}, True)))
    # #7162: the first hosted run of an unchanged tree spent 1.54x the CPU of
    # the run the budgets were measured from, gate for gate. It must pass on
    # a hosted runner, and the same records must still be refused elsewhere,
    # or the scale is doing nothing.
    measured = {"fast::check::a": (3, 3), "fast::check::b": (8, 8),
                "fast::check::big": (40, 40), "fast::check::c": (9, 9)}
    tight = parse_budgets(SAMPLE.replace("total_cpu_s = 100", "total_cpu_s = 60"))
    expect("the measured run passes where it was measured", not one(measured, False, tight))
    hosted_run = {k: (w * 1.54, c * 1.54) for k, (w, c) in measured.items()}
    expect("the first hosted run of an unchanged tree passes on a hosted runner",
           not one(hosted_run, True, tight))
    # #7215: the same 1.54x on a slower non-hosted host (an aarch64 box spent
    # 1.5-1.8x) passes too: the run measures the host. Over the hosted
    # ceiling it is still refused, and one runaway gate still is by name.
    expect("a slower host running an unchanged tree passes (its factor is measured)",
           not one(hosted_run, False, tight))
    # What #7215 actually measured: on a host ~1.8x slower overall, single
    # gates ran 2-3x their budget (declared-qos-registration 110 s vs 37,
    # codegen-size-bound-golden 29 vs 10), over the unscaled 2x limit.
    arm = {k: (w * 1.6, c * 1.6) for k, (w, c) in measured.items()}
    arm["fast::check::b"] = (25, 25)
    expect("on a slower host a gate at 2.5x its budget passes inside the measured factor",
           not one(arm, False, tight))
    slow = {k: (w * 2.6, c * 2.6) for k, (w, c) in measured.items()}
    expect("a host (or tree) over the hosted ceiling is refused on the total",
           any("total" in x for x in one(slow, False, tight)))
    burn = dict(hosted_run, **{"fast::check::a": (45, 45)})
    expect("on a slower host one gate burning 40 s more is still refused by name",
           any("cpu   fast::check::a:" in x for x in one(burn, False, tight)))
    expect("a measured factor never drops below 1",
           host_factor({k: (w, c / 4) for k, (w, c) in measured.items()}, tight) == 1.0)
    expect("a measured factor never rises above hosted_cpu_scale (a 3x host is clamped)",
           host_factor({k: (w * 3, c * 3) for k, (w, c) in measured.items()}, tight)
           == tight.hosted_cpu_scale)
    expect("a partial run's factor is 1, however slow its gates ran",
           host_factor({"fast::check::a": (90, 90)}, tight) == 1.0)
    expect("a file naming no scale judges a hosted run as written",
           parse_budgets(SAMPLE.replace("hosted_cpu_scale = 1.6\n", "")).hosted_cpu_scale == 1.0)
    try:
        parse_budgets(SAMPLE.replace("hosted_cpu_scale = 1.6", "hosted_cpu_scale = 0.5"))
        expect("a scale below 1 is refused", False)
    except ValueError:
        pass
    r = {"fast::check::a": (9, 9)}
    expect("a partial run judges no total", not any("total" in x for x in one(
        r, budgets=parse_budgets(SAMPLE.replace("total_cpu_s = 100", "total_cpu_s = 1")))))
    r = dict(ok, **{"build::check::slow": (900, 900)})
    expect("another tier's gate is not judged", not one(r))
    try:
        parse_budgets(SAMPLE + '\n[[gate]]\nname = "fast::check::x"\ncpu_s = 1\nreason = ""\n')
        expect("an entry with no reason is refused", False)
    except ValueError:
        pass

    # GL-0162: the medians are written and read back through the same key,
    # the test name exactly as the harness records it.
    runs = [read_run("4.0 fast::check::a\n1.0 fast::check::b#unit\n"),
            read_run("6.0 fast::check::a\n")]
    back = parse_medians(render_medians(runs))
    expect("a written median reads back under the name the harness records",
           back == {"fast::check::a": 5.0, "fast::check::b#unit": 1.0})

    # The ratchet, on a scratch repository.
    with tempfile.TemporaryDirectory() as tmp:
        repo = Path(tmp)
        env = nros_clear_inherited_git_env(dict(os.environ))

        def git(*a):
            subprocess.run(["git", "-C", str(repo)] + list(a), check=True,
                           capture_output=True, env=env)

        def commit(text, msg):
            (repo / BUDGETS).parent.mkdir(parents=True, exist_ok=True)
            (repo / BUDGETS).write_text(text)
            git("add", str(BUDGETS))
            git("commit", "-q", "-m", msg)

        git("init", "-q", "-b", "main")
        git("config", "user.email", "t@example.invalid")
        git("config", "user.name", "t")
        commit(SAMPLE, "base")
        git("tag", "base")

        def case(label, text, msg, want):
            git("checkout", "-q", "-B", "b", "base")
            commit(text, msg)
            got, why = judge_ratchet(repo, "base")
            expect("%s (%s)" % (label, why.splitlines()[0]), got == want)

        case("a lowered budget passes", SAMPLE.replace("cpu_s = 40", "cpu_s = 30"), "lower", True)
        case("a raised budget with no trailer is refused",
             SAMPLE.replace("cpu_s = 40", "cpu_s = 60"), "raise", False)
        case("a raised budget with its trailer passes",
             SAMPLE.replace("cpu_s = 40", "cpu_s = 60"),
             "raise\n\nGate-Budget: fast::check::big now builds two crates", True)
        added = SAMPLE + '\n[[gate]]\nname = "fast::check::new"\ncpu_s = 20\nreason = "r"\n'
        case("an added entry with no trailer is refused", added, "add", False)
        case("a trailer with no reason does not count", added,
             "add\n\nGate-Budget: fast::check::new", False)
        case("a raised default needs `Gate-Budget: default`",
             SAMPLE.replace("default_cpu_s = 10", "default_cpu_s = 20"),
             "raise\n\nGate-Budget: fast::check::big wrong key", False)

    if failures:
        print("%s --self-test: FAIL\n%s" % (NAME, "\n".join("  " + f for f in failures)),
              file=sys.stderr)
        return 1
    if not quiet:
        print("%s --self-test: OK" % NAME)
    return 0


def main(argv) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    # Both judging modes run the negative control first, on the normal path
    # (GL-0057): a self-test only a flag reaches is one nobody runs.
    if argv[:1] == ["--records"] and len(argv) == 2:
        return self_test(quiet=True) or records_main(Path(argv[1]))
    if argv[:1] == ["--ratchet"]:
        return self_test(quiet=True) or ratchet_main(argv)
    if argv[:1] == ["--startup-probe"]:
        got = measure_startup()
        print("  ".join("%s = %.3f" % (k, got[k]) for k in STARTUP_PARTS if k in got)
              + "   (%d runs, min of %d rounds; %s)"
              % (STARTUP_RUNS, STARTUP_ROUNDS, platform.machine()))
        return 0
    if argv[:1] == ["--write-budgets"] and len(argv) == 2:
        return write_budgets(Path(argv[1]))
    if argv[:1] == ["--write-wall-medians"] and len(argv) > 1:
        return write_medians(argv[1:])
    print((__doc__ or "").split("Usage:")[1], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
