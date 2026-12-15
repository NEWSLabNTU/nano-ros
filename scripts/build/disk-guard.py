#!/usr/bin/env python3
"""#5201 -- stop a build or gate that is filling the disk, while it runs.

The entry floor (scripts/build/disk-floor.sh) checks free space when a run
STARTS. On 2026-12-02 two full gates on newslab-118 each started above it and
then grew about 200 GiB, and /mnt/renegade reached 0 B: the second gate died
in three unrelated places with ENOSPC, and every other session on the host
lost its disk with it. This wraps a run and watches the free space DURING it:

    disk-guard.py --who <name> [--dir D]... -- <command> [args...]

Every poll it measures each `--dir` (default: the cwd and $TMPDIR). When one
drops below its floor, it prints which, how much is free, and the cleanup list
(nros_disk_floor_remedy, the entry floor's own text), then stops the run:
TERM, then KILL, to the process it started and that process's descendants,
found by parent pid from the one pid it spawned, never by name or process
group (make-stall-watchdog.py's rule, issue 0762). It exits STOPPED_RC with

    STOPPED: disk below the floor during the run -- <dir>: <n> GiB free

Otherwise it is silent and returns the command's own status (128+N for a
signal).

The floor here is a HARD floor, below the entry floor. The entry floor asks
"is there room to start?", and a run is expected to use most of what is above
it. This one asks "is the host about to run out?", so it sits where a stop
still leaves the host usable:

  NROS_DISK_GUARD_MIN_FREE_GIB      floor for the run's dirs; default 10.
                                    0 disables the guard (the command is
                                    exec'd in place).
  NROS_DISK_GUARD_MIN_FREE_TMP_GIB  floor for $TMPDIR; default 2.
  NROS_DISK_GUARD_POLL_SECS         sampling interval; default 10.

`--self-test` runs the decision logic against fake measurements, and runs a
real child that it stops, so the kill path is exercised too.
"""
import argparse
import importlib.util
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time

STOPPED_RC = 75
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))


def _watchdog():
    spec = importlib.util.spec_from_file_location(
        "make_stall_watchdog", os.path.join(HERE, "make-stall-watchdog.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _incidents():
    spec = importlib.util.spec_from_file_location(
        "disk_incidents", os.path.join(ROOT, "scripts", "lib", "disk_incidents.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _int_env(name, default):
    v = os.environ.get(name, "")
    try:
        return int(v) if v != "" else default
    except ValueError:
        print(f"disk-guard: {name}={v!r} is not a whole number; using {default}", file=sys.stderr)
        return default


GUARD_MIN_FREE_GIB_DEFAULT = 10


def guard_min_free_gib():
    """The run guard's floor for the run's dirs: NROS_DISK_GUARD_MIN_FREE_GIB,
    else the default. `trim-caches.py --start-free` adds it to a run's
    measured floor, so a host's start check and its guard read one number."""
    return _int_env("NROS_DISK_GUARD_MIN_FREE_GIB", GUARD_MIN_FREE_GIB_DEFAULT)


def free_gib(path):
    try:
        return shutil.disk_usage(path).free // (1024 ** 3)
    except OSError:
        return None


def breached(floors, measure=free_gib):
    """The first (dir, free, floor) below its floor, or None. A dir that cannot
    be measured is not a breach: the guard never stops a run on a guess."""
    for d, floor in floors:
        f = measure(d)
        if f is not None and f < floor:
            return d, f, floor
    return None


def remedy(dirpath, knob):
    try:
        out = subprocess.run(
            ["bash", "-c", 'source "$1"; nros_disk_floor_remedy "$2" "$3"', "_",
             os.path.join(HERE, "disk-floor.sh"), dirpath, knob],
            capture_output=True, text=True, timeout=60)
        return out.stdout
    except (OSError, subprocess.TimeoutExpired):
        return ""


def kill_tree(proc, wd):
    victims = [proc.pid] + wd._descendants(proc.pid)
    for p in victims:
        try:
            os.kill(p, signal.SIGTERM)
        except OSError:
            pass
    try:
        proc.wait(timeout=20)
    except subprocess.TimeoutExpired:
        pass
    for p in [proc.pid] + wd._descendants(proc.pid) + victims:
        try:
            os.kill(p, signal.SIGKILL)
        except OSError:
            pass
    proc.wait()


def run(who, floors, knob, cmd, poll, measure=free_gib):
    wd = _watchdog()
    proc = subprocess.Popen(cmd)
    while True:
        try:
            rc = proc.wait(timeout=poll)
            return rc if rc >= 0 else 128 - rc
        except subprocess.TimeoutExpired:
            pass
        hit = breached(floors, measure)
        if hit:
            d, f, floor = hit
            print(f"\n{who}: STOPPING — {f} GiB free under {d}, below the {floor} GiB "
                  f"floor this run may not cross (#5201). The run filled the disk; "
                  f"free space before running it again:", file=sys.stderr)
            print(remedy(d, knob), file=sys.stderr, end="")
            kill_tree(proc, wd)
            # Counted (phase-596 W4); never in the way of the stop itself.
            _incidents().record("stopped", who=who, dir=d, free_gib=f, floor_gib=floor, knob=knob)
            print(f"STOPPED: disk below the floor during the run -- {d}: {f} GiB free",
                  file=sys.stderr)
            return STOPPED_RC


def self_test():
    ok = bad = 0

    def check(name, cond):
        nonlocal ok, bad
        print(f"  {'ok  ' if cond else 'FAIL'} {name}")
        ok, bad = ok + bool(cond), bad + (not cond)

    fake = {"/a": 50, "/b": 3, "/c": None}
    m = fake.get
    check("above every floor is no breach", breached([("/a", 10)], m) is None)
    check("below its floor is a breach, naming the dir", breached([("/a", 10), ("/b", 5)], m) == ("/b", 3, 5))
    check("an unmeasurable dir is never a breach", breached([("/c", 10)], m) is None)
    # The kill path, for real: a child (and ITS child) that would run for
    # minutes, against a measurement that says the disk is full.
    with tempfile.TemporaryDirectory() as t:
        events = os.path.join(t, "incidents.jsonl")
        saved = os.environ.get("NROS_DISK_INCIDENTS_FILE")
        os.environ["NROS_DISK_INCIDENTS_FILE"] = events
        pidf = os.path.join(t, "grandchild.pid")
        cmd = ["bash", "-c", f'sleep 300 & echo $! > "{pidf}"; sleep 300']
        t0 = time.monotonic()
        rc = run("self-test", [(t, 10)], "NROS_DISK_GUARD_MIN_FREE_GIB", cmd, 0.2,
                 measure=lambda d: 1)
        check("a run that crosses the floor is stopped with STOPPED_RC", rc == STOPPED_RC)
        check("and stopped promptly", time.monotonic() - t0 < 30)
        def alive(pid):
            try:
                os.kill(pid, 0)
            except OSError:
                return False
            # A reaped zombie still answers kill(0); its state says it is dead.
            try:
                with open(f"/proc/{pid}/stat") as fh:
                    return fh.read().rsplit(")", 1)[1].split()[0] != "Z"
            except OSError:
                return False
        gpid = int(open(pidf).read().strip()) if os.path.exists(pidf) else 0
        time.sleep(0.5)
        check("its descendants are gone too (the grandchild, by pid)", gpid > 0 and not alive(gpid))
        rc = run("self-test", [(t, 10)], "NROS_DISK_GUARD_MIN_FREE_GIB",
                 ["bash", "-c", "exit 3"], 0.2, measure=lambda d: 999)
        check("an untroubled run returns its own status", rc == 3)
        lines = open(events).read().splitlines() if os.path.exists(events) else []
        check("the stop is recorded once as a 'stopped' disk incident",
              len(lines) == 1 and '"kind": "stopped"' in lines[0] and '"who": "self-test"' in lines[0])
        if saved is None:
            os.environ.pop("NROS_DISK_INCIDENTS_FILE", None)
        else:
            os.environ["NROS_DISK_INCIDENTS_FILE"] = saved
    print(f"disk-guard self-test: {ok} ok, {bad} failed")
    return 0 if bad == 0 else 1


def main(argv):
    if argv[:1] == ["--self-test"]:
        return self_test()
    ap = argparse.ArgumentParser()
    ap.add_argument("--who", required=True)
    ap.add_argument("--dir", action="append", default=[])
    ap.add_argument("cmd", nargs=argparse.REMAINDER)
    a = ap.parse_args(argv)
    cmd = a.cmd[1:] if a.cmd[:1] == ["--"] else a.cmd
    if not cmd:
        ap.error("no command given after --")
    floor = guard_min_free_gib()
    if floor <= 0:
        os.execvp(cmd[0], cmd)
    tmp_floor = _int_env("NROS_DISK_GUARD_MIN_FREE_TMP_GIB", 2)
    floors = [(d, floor) for d in (a.dir or [os.getcwd()])]
    if not a.dir:
        floors.append((tempfile.gettempdir(), tmp_floor))
    poll = max(1, _int_env("NROS_DISK_GUARD_POLL_SECS", 10))
    return run(a.who, floors, "NROS_DISK_GUARD_MIN_FREE_GIB", cmd, poll)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
