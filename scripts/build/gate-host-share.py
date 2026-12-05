#!/usr/bin/env python3
"""How much of this host a gate may use, measured once at gate start.

Issues 3124 and 3125.

3124 -- the pool. `gate-lane.sh` sized its token pool and its nextest job count
from `nproc`, i.e. it assumed an idle host. A gate host that is shared is not
idle: newslab-142 (aarch64, 80 CPUs) measured a 1-minute load of 25-40 from
other users' work with no nano-ros gate running (2026-12-05), and its full
gate's two longest build lanes (`build::check::workspace-all`,
`build::check::built-feature-sets-clippy`) ran past their 2400 s nextest
timeout three runs in a row. Alone, `workspace-all` took 545 s there.
So, when the caller has not chosen, the size is the CPUs nothing else is
using: max(floor, nproc - ceil(load1)), floor = max(4, nproc // 4).

It is measured ONCE, by the outermost runner, and exported. Every lane the
gate starts afterwards, nested or sequential, inherits the numbers and does
not measure again. A lane measuring for itself would count its own gate's
earlier lanes in load1 and shrink on account of its own siblings. An explicit
NROS_GATE_TOKENS / NROS_GATE_JOBS always wins and is never touched.

3125 -- the warning. Above load1 > nproc / 2 at start, the gate says so in its
first lines and names the top consumers by USER and COMMAND NAME only: the
kernel's `comm`, never arguments or paths, which on a shared host belong to
other people. With NROS_GATE_MAX_LOAD=<n> set and load1 above it, the gate
refuses to start instead (exit 3). Opt-in, like NROS_GATE_MIN_FREE_GIB, because
a refusal by default would stop the one host that has to share.

Usage:
  gate-host-share.py exports     shell `export` lines on stdout, notes on stderr
  gate-host-share.py --self-test
"""

import math
import os
import pwd
import sys
import time
from collections import Counter

FLOOR_MIN = 4
SAMPLES = 5
SAMPLE_GAP_S = 0.2
TOP = 5


def floor_for(nproc):
    return max(FLOOR_MIN, nproc // 4)


def size_for(nproc, load1):
    return max(floor_for(nproc), nproc - math.ceil(load1))


def busy(nproc, load1):
    return load1 > nproc / 2


def host_nproc():
    try:
        return len(os.sched_getaffinity(0))
    except (AttributeError, OSError):
        return os.cpu_count() or 4


def host_load1():
    with open("/proc/loadavg") as f:
        return float(f.read().split()[0])


def runnable_by_owner(samples=SAMPLES, gap=SAMPLE_GAP_S):
    """Runnable THREADS per (user, comm), summed over a few samples.

    Reads `/proc/<pid>/task/<tid>/stat` (state and comm) and the owner's uid.
    Nothing else of another user's process is read, so nothing else can reach
    the log."""
    me = os.getpid()
    names = {}
    counts = Counter()
    for i in range(samples):
        if i:
            time.sleep(gap)
        for pid in os.listdir("/proc"):
            if not pid.isdigit() or int(pid) == me:
                continue
            try:
                uid = os.stat(f"/proc/{pid}").st_uid
                tids = os.listdir(f"/proc/{pid}/task")
            except OSError:
                continue
            for tid in tids:
                try:
                    with open(f"/proc/{pid}/task/{tid}/stat") as f:
                        s = f.read()
                except OSError:
                    continue
                lp, rp = s.find("("), s.rfind(")")
                if lp < 0 or rp < 0 or s[rp + 2:rp + 3] != "R":
                    continue
                if uid not in names:
                    try:
                        names[uid] = pwd.getpwuid(uid).pw_name
                    except KeyError:
                        names[uid] = str(uid)
                counts[(names[uid], s[lp + 1:rp])] += 1
    return {k: v / samples for k, v in counts.items()}


def top_lines(owners, n=TOP):
    rows = sorted(owners.items(), key=lambda kv: (-kv[1], kv[0]))[:n]
    # `comm` is at most 15 bytes and has no path; a '/' in it (a kernel
    # thread's `kworker/3:1`) is kept, but nothing longer can get in.
    return [f"{user} {comm[:15]} ~{v:.1f}" for (user, comm), v in rows]


def plan(env, nproc, load1, owners_fn):
    """Return (exports, notes, refuse). Pure apart from `owners_fn`."""
    exports, notes = {}, []
    have_t, have_j = env.get("NROS_GATE_TOKENS"), env.get("NROS_GATE_JOBS")
    if have_t and have_j:
        return exports, notes, False  # chosen, or inherited from the gate's start
    size = size_for(nproc, load1)
    if not have_t:
        exports["NROS_GATE_TOKENS"] = size
    if not have_j:
        exports["NROS_GATE_JOBS"] = size
    chosen = ", ".join(f"{k}={v}" for k, v in exports.items())
    notes.append(f"gate host share: nproc {nproc}, load1 {load1:.1f} at gate start -> {chosen} "
                 f"(free CPUs, floor {floor_for(nproc)}; set NROS_GATE_TOKENS / "
                 "NROS_GATE_JOBS to choose; issue 3124)")
    refuse = False
    if busy(nproc, load1):
        notes.append(f"gate host share: WARNING -- this host is already busy (load1 {load1:.1f} "
                     f"> {nproc // 2}, half of {nproc} CPUs). Long lanes may run past their "
                     "timeout; a red here can be the host's. Top runnable, by user and "
                     "command (issue 3125):")
        notes.extend("    " + ln for ln in top_lines(owners_fn()))
    limit = env.get("NROS_GATE_MAX_LOAD")
    if limit:
        try:
            lim = float(limit)
        except ValueError:
            notes.append(f"gate host share: NROS_GATE_MAX_LOAD={limit!r} is not a number")
            return exports, notes, True
        if load1 > lim:
            notes.append(f"gate host share: REFUSED -- load1 {load1:.1f} is above "
                         f"NROS_GATE_MAX_LOAD={limit}; no gate ran. Unset it to run anyway.")
            refuse = True
    return exports, notes, refuse


def exports_main():
    exports, notes, refuse = plan(os.environ, host_nproc(), host_load1(), runnable_by_owner)
    for n in notes:
        print(n, file=sys.stderr)
    if refuse:
        return 3
    for k, v in exports.items():
        print(f"export {k}={int(v)}")
    return 0


def self_test():
    bad = 0

    def case(name, ok):
        nonlocal bad
        print(f"  {'ok  ' if ok else 'FAIL'} {name}")
        bad += not ok

    owners_called = []

    def owners():
        owners_called.append(1)
        return {("thsxw", "python"): 8.0, ("aeon", "rustc"): 3.0, ("root", "kworker/3:1"): 1.0,
                ("thsxw", "pt_data_worker"): 6.0, ("allen", "gnome-shell"): 0.4,
                ("x", "y"): 0.1}

    e, n, r = plan({}, 80, 0.0, owners)
    case("an idle host gets every CPU", e == {"NROS_GATE_TOKENS": 80, "NROS_GATE_JOBS": 80} and not r)
    case("an idle host is not warned about, and nobody's processes are read",
         not any("WARNING" in x for x in n) and not owners_called)
    e, n, r = plan({}, 80, 31.0, owners)
    case("a shared host gets the free CPUs (80 - 31 = 49)",
         e == {"NROS_GATE_TOKENS": 49, "NROS_GATE_JOBS": 49})
    case("the size is stated in the first note", "load1 31.0" in n[0] and "NROS_GATE_TOKENS=49" in n[0])
    case("half busy is not yet a warning", not any("WARNING" in x for x in n))
    e, n, r = plan({}, 80, 200.0, owners)
    case("a saturated host keeps the floor (80 // 4 = 20)", e["NROS_GATE_TOKENS"] == 20)
    case("a small host keeps the absolute floor", size_for(4, 3.5) == 4 and size_for(2, 0) == 4)
    case("load1 is rounded up, never down", size_for(80, 30.1) == 49)
    # Negative control for the double count: a gate whose own lanes are busy
    # inherits its start numbers and does not shrink.
    owners_called.clear()
    e, n, r = plan({"NROS_GATE_TOKENS": "49", "NROS_GATE_JOBS": "49"}, 80, 75.0, owners)
    case("inherited numbers are kept, however busy its own lanes make the host",
         e == {} and n == [] and not r and not owners_called)
    e, n, r = plan({"NROS_GATE_JOBS": "1"}, 80, 31.0, owners)
    case("an explicit choice is never overridden; only the unset one is sized",
         e == {"NROS_GATE_TOKENS": 49})
    e, n, r = plan({}, 80, 45.0, owners)
    warn = [x for x in n if "WARNING" in x]
    tops = [x.strip() for x in n if x.startswith("    ")]
    case("above half the CPUs, a warning", len(warn) == 1 and not r)
    case("it names the top consumers by user and command, largest first",
         tops[:2] == ["thsxw python ~8.0", "thsxw pt_data_worker ~6.0"] and len(tops) == TOP)
    case("only user, command and a count reach the log",
         all(len(t.split()) == 3 for t in tops))
    case("a warning alone never refuses", not r)
    e, n, r = plan({"NROS_GATE_MAX_LOAD": "40"}, 80, 45.0, owners)
    case("NROS_GATE_MAX_LOAD refuses above it", r and any("REFUSED" in x for x in n))
    e, n, r = plan({"NROS_GATE_MAX_LOAD": "60"}, 80, 45.0, owners)
    case("NROS_GATE_MAX_LOAD does not refuse below it", not r)
    e, n, r = plan({"NROS_GATE_MAX_LOAD": "lots"}, 80, 1.0, owners)
    case("a malformed NROS_GATE_MAX_LOAD refuses, naming itself", r and any("not a number" in x for x in n))
    # The live readers run, so the probes this host would use are exercised.
    live = runnable_by_owner(samples=1, gap=0)
    case("the live reader returns (user, comm) keys", all(len(k) == 2 for k in live))
    case("the live load and nproc are read", host_nproc() >= 1 and host_load1() >= 0)
    if bad:
        print(f"gate-host-share: SELF-TEST FAILED ({bad} case(s))", file=sys.stderr)
        return 1
    print("gate-host-share: self-test OK (free-CPU sizing, inherited numbers kept, "
          "busy-host warning by user and command, opt-in refusal)")
    return 0


if __name__ == "__main__":
    arg = sys.argv[1] if len(sys.argv) > 1 else ""
    if arg == "--self-test":
        sys.exit(self_test())
    if arg == "exports":
        sys.exit(exports_main())
    print(__doc__, file=sys.stderr)
    sys.exit(2)
