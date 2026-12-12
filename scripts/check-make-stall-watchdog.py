#!/usr/bin/env python3
"""The jobserver stall watchdog fires on a stall, and ONLY on a stall — issue 1403.

`scripts/build/make-stall-watchdog.py` wraps every fixture/jobserver `make`. A
watchdog that cannot fire is a comment, and one that fires on a slow-but-working
build turns a real verdict into a false "no verdict" — so both directions are
exercised here, deterministically, against fake makes rather than a real
deadlock (which nobody can produce on demand; that is the whole issue):

  stall       a fake make that holds a jobserver FIFO and blocks READING it,
              with no children. A second process OUTSIDE its tree also holds
              the FIFO. Must: exit NO_VERDICT_RC, print the NO VERDICT line,
              leave a diagnostic naming the FIFO, its FIONREAD count and the
              outside holder, kill the fake's tree, and NOT kill the holder.
  productive  a fake make whose only child runs LONGER than the threshold.
              Busy is not stalled: exit 0, no output, no diagnostic.
  passthrough a failing fake make keeps its own exit status; a quick one
              returns at once even with the default 15 s poll.
  disabled    NROS_JOBSERVER_STALL_SECS=0 execs the command in place.
  scan-hang   the scan of OTHER processes blocks (fault-injected, the way a
              read on a hung FUSE mount does — issue 1773). The verdict must
              still land inside the budget, the diagnostic saying the scan
              is INCOMPLETE and where it stuck.
  diag-hang   make's OWN diagnostics block (fault-injected: the stat of one
              of make's fds never returns — issue 1785). The whole
              diagnostics phase has a deadline, so the verdict, the kill and
              the partial report still land, saying DIAGNOSTICS INCOMPLETE.
  no-follow   a foreign process's fds are classified by LINK TEXT: no
              `os.stat` reaches a file another process holds open (a followed
              link on a hung FUSE mount never returns — issue 1773).

The stall case is this gate's negative control and runs on every invocation
(`self_test()` below). Buildless; ~10 s, most of it the productive child.
"""

import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WATCHDOG = os.path.join(ROOT, "scripts", "build", "make-stall-watchdog.py")
NO_VERDICT_RC = 75
STALL = "2"
POLL = "0.5"

errors = []


def check(cond, msg):
    if not cond:
        errors.append(msg)
    return cond


def group_members(pgid):
    out = []
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        try:
            with open(f"/proc/{d}/stat") as fh:
                data = fh.read()
        except OSError:
            continue
        rest = data[data.rfind(")") + 2:].split()
        if rest[0] != "Z" and int(rest[2]) == pgid:
            out.append(int(d))
    return out


def run_watchdog(tmp, fake_body, env_extra, timeout=40):
    """Run the watchdog over `bash -c fake_body` in a NEW session we own, so
    whatever it leaves behind is findable by that group id and killable by it
    — never by a name."""
    diag = tempfile.mkdtemp(prefix="diag-", dir=tmp)
    os.rmdir(diag)  # the watchdog must create it, and only when it fires
    env = dict(os.environ, NROS_JOBSERVER_STALL_SECS=STALL, NROS_JOBSERVER_STALL_POLL_SECS=POLL)
    env.update(env_extra)
    start = time.monotonic()
    p = subprocess.Popen(
        [sys.executable, WATCHDOG, "--label", "selftest", "--diag-dir", diag,
         "--", "bash", "-c", fake_body],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env,
        start_new_session=True)
    try:
        out, err = p.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        out, err = p.communicate()
        errors.append(f"watchdog did not return within {timeout}s — it never fired "
                      f"(stderr tail: {err[-300:]!r})")
    elapsed = time.monotonic() - start
    time.sleep(0.2)
    leftovers = group_members(p.pid)
    for pid in leftovers:
        try:
            os.kill(pid, signal.SIGKILL)
        except OSError:
            pass
    return p.returncode, out, err, diag, elapsed, leftovers, p.pid


def self_test(tmp):
    """The negative control: a stalled make MUST be caught."""
    fifo = os.path.join(tmp, "GMfifo-selftest")
    os.mkfifo(fifo)
    # A second FIFO with two bytes queued proves FIONREAD reports a real count
    # rather than a constant 0.
    fifo2 = os.path.join(tmp, "GMfifo-queued")
    os.mkfifo(fifo2)
    pidfile = os.path.join(tmp, "fake.pid")
    # An unrelated process holding the SAME fifo, outside the watchdog's tree
    # — the "other jobserver holder" the diagnostic must name, and must spare.
    holder = subprocess.Popen(["bash", "-c", f"exec 3<>{fifo}; exec sleep 60"],
                              start_new_session=True)
    try:
        # A live child until the FIFOs are open: the watchdog counts "no live
        # child and no CPU" as idle, and under load a bash still waiting to be
        # SCHEDULED shows no CPU either, so a 2 s stall fired before the fds
        # existed and the diag had no fd lines (a 4-core host at load 5, 2026-12-12).
        # The guard makes the idle window start only once this is blocked in
        # `read`, whatever the host's load.
        body = (f"sleep 600 & guard=$!; "
                f"echo $$ > {pidfile}; export MAKEFLAGS=' -j4 --jobserver-auth=fifo:{fifo}'; "
                f"exec 4<>{fifo2}; printf xx >&4; exec 3<>{fifo}; "
                f"kill $guard; wait $guard 2>/dev/null; read -r -u 3 line")
        rc, out, err, diag, _el, leftovers, _ = run_watchdog(tmp, body, {})
        check(rc == NO_VERDICT_RC, f"stall: rc {rc}, want {NO_VERDICT_RC}")
        m = re.search(r"^NO VERDICT: jobserver stall — (\S+)$", err, re.M)
        if check(m, f"stall: no `NO VERDICT: jobserver stall — <path>` line in stderr: {err[-400:]!r}"):
            path = m.group(1)
            check(os.path.dirname(path) == os.path.abspath(diag),
                  f"stall: diag {path} not in --diag-dir {diag}")
            text = open(path).read() if os.path.exists(path) else ""
            check(text, f"stall: diag file {path} missing or empty")
            fake = open(pidfile).read().strip()
            for needle, why in (
                (f"make pid:       {fake}", "the stalled pid"),
                (f"/proc/{fake}/wchan", "the wchan (or its unreadable reason)"),
                (f"/proc/{fake}/stack", "the stack (or its unreadable reason)"),
                (f"jobserver-auth", None),
                (f"fifo:{fifo}", "the jobserver FIFO from MAKEFLAGS"),
                # Blocked in read on an EMPTY fifo — the issue's shape, zero tokens.
                (f"-> {fifo}  [named FIFO]  bytes-available(FIONREAD)=0", "the FIFO fd and its token count"),
                (f"-> {fifo2}  [named FIFO]  bytes-available(FIONREAD)=2", "a real FIONREAD count"),
                (f"pid {holder.pid} ", "the outside holder"),
                (f"-> {fifo} is one of THIS make's pipe/FIFO fds", "that the holder shares make's FIFO"),
                ("NOT in this make's tree", "that the holder is outside the tree"),
                ("-- gdb backtrace --", "the gdb section"),
            ):
                check(needle in text, f"stall: diag lacks {why or needle!r} ({needle!r})")
            if any(e.startswith("stall: diag lacks") for e in errors):
                errors.append("stall: the diag it wrote:\n    " + "\n    ".join(text.splitlines()))
            check(text in err, "stall: diagnostics not also printed to stderr")
        check(not leftovers, f"stall: process group not gone, survivors {leftovers}")
        check(holder.poll() is None, "stall: the watchdog killed a process OUTSIDE make's tree")
    finally:
        holder.kill()
        holder.wait()


def scan_hang_test(tmp):
    """A blocked other-process scan must not stop the verdict (issue 1773)."""
    fifo = os.path.join(tmp, "GMfifo-scanhang")
    os.mkfifo(fifo)
    body = f"exec 3<>{fifo}; read -r -u 3 line"
    rc, _out, err, _diag, elapsed, leftovers, _ = run_watchdog(
        tmp, body, {"NROS_JOBSERVER_SCAN_FAULT": "hang", "NROS_JOBSERVER_SCAN_SECS": "1"})
    check(rc == NO_VERDICT_RC, f"scan-hang: rc {rc}, want {NO_VERDICT_RC} — a hung scan ate the verdict")
    check(re.search(r"^NO VERDICT: jobserver stall — ", err, re.M),
          f"scan-hang: no NO VERDICT line: {err[-300:]!r}")
    check("SCAN INCOMPLETE: no answer within 1s, stuck reading /proc/" in err,
          f"scan-hang: diagnostic does not say the scan was cut short: {err[-400:]!r}")
    check("-- gdb backtrace --" in err, "scan-hang: the diagnostic stopped at the scan")
    check(elapsed < 30, f"scan-hang: returned after {elapsed:.1f}s, the budget was 1s")
    check(not leftovers, f"scan-hang: survivors {leftovers}")


def diag_hang_test(tmp):
    """A blocked stat in make's OWN diagnostics must not stop the verdict (issue 1785)."""
    fifo = os.path.join(tmp, "GMfifo-diaghang")
    os.mkfifo(fifo)
    body = f"exec 3<>{fifo}; read -r -u 3 line"
    rc, _out, err, _diag, elapsed, leftovers, _ = run_watchdog(
        tmp, body, {"NROS_JOBSERVER_DIAG_FAULT": "hang", "NROS_JOBSERVER_DIAG_SECS": "2"})
    check(rc == NO_VERDICT_RC, f"diag-hang: rc {rc}, want {NO_VERDICT_RC} — a hung diagnostic ate the verdict")
    check(re.search(r"^NO VERDICT: jobserver stall — ", err, re.M),
          f"diag-hang: no NO VERDICT line: {err[-300:]!r}")
    check("DIAGNOSTICS INCOMPLETE: no answer within 2s" in err,
          f"diag-hang: report does not say the diagnostics were cut short: {err[-400:]!r}")
    # The lines BEFORE the stuck step survive: the kernel-state section precedes
    # the fd stat that hangs.
    check("-- make's kernel state --" in err,
          f"diag-hang: the partial report was lost: {err[-400:]!r}")
    check(elapsed < 30, f"diag-hang: returned after {elapsed:.1f}s, the budget was 2s")
    check(not leftovers, f"diag-hang: survivors {leftovers}")


def no_follow_test(tmp):
    """`_pipe_fds` on a FOREIGN pid must never stat what its fds point at."""
    import importlib.util
    spec = importlib.util.spec_from_file_location("make_stall_watchdog", WATCHDOG)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    regular = os.path.join(tmp, "a-regular-file")
    open(regular, "w").close()
    fifo = os.path.join(tmp, "GMfifo-nofollow")
    os.mkfifo(fifo)
    holder = subprocess.Popen(
        ["bash", "-c", f"exec 5<{regular}; exec 6<>{fifo}; exec 7< <(sleep 60); exec sleep 60"],
        start_new_session=True)
    seen = []
    real_stat = os.stat

    def spy(path, *a, **kw):
        seen.append(str(path))
        return real_stat(path, *a, **kw)

    try:
        time.sleep(0.5)
        os.stat = spy
        try:
            pipes, err = mod._pipe_fds(holder.pid, {fifo})
        except TypeError as exc:
            pipes, err = [], f"no foreign-process mode: {exc}"
        finally:
            os.stat = real_stat
        check(err is None, f"no-follow: {err}")
        check(not seen, f"no-follow: stat followed a foreign fd link: {seen}")
        links = {link for _fd, link, _key in pipes}
        check(fifo in links, f"no-follow: the named FIFO was not recognised by its path: {links}")
        check(any(link.startswith("pipe:[") for link in links),
              f"no-follow: the anonymous pipe was not recognised: {links}")
        check(regular not in links, f"no-follow: a regular file counted as a FIFO: {links}")
    finally:
        os.killpg(holder.pid, signal.SIGKILL)
        holder.wait()


def main():
    base = os.path.join(ROOT, "tmp")
    os.makedirs(base, exist_ok=True)
    tmp = tempfile.mkdtemp(prefix="make-stall-watchdog-", dir=base)
    try:
        self_test(tmp)
        scan_hang_test(tmp)
        diag_hang_test(tmp)
        no_follow_test(tmp)

        # Busy, not stalled: the only child outlives the threshold 2.5x.
        rc, out, err, diag, _el, leftovers, _ = run_watchdog(
            tmp, "sleep 5; echo built", {})
        check(rc == 0, f"productive: rc {rc}, want 0 (err {err[-300:]!r})")
        check(out == "built\n" and err == "", f"productive: extra output {out!r} {err!r}")
        check(not os.path.exists(diag), "productive: wrote a diagnostic for a working build")
        check(not leftovers, f"productive: survivors {leftovers}")

        # Exit status passes through; the default 15 s poll must not delay return.
        rc, out, err, _d, elapsed, leftovers, _ = run_watchdog(
            tmp, "exit 3", {"NROS_JOBSERVER_STALL_POLL_SECS": ""})
        check(rc == 3 and err == "", f"passthrough: rc {rc} err {err!r}, want 3 and silence")
        check(elapsed < 5, f"passthrough: returned after {elapsed:.1f}s, poll must not delay exit")
        rc, _o, _e, _d, _el, _l, _ = run_watchdog(tmp, "kill -TERM $$", {})
        check(rc == 128 + signal.SIGTERM, f"passthrough: signal death rc {rc}, want 143")

        # Disabled: exec in place, so the command IS the wrapper's pid.
        rc, out, err, _d, _el, _l, wpid = run_watchdog(
            tmp, "echo $$", {"NROS_JOBSERVER_STALL_SECS": "0"})
        check(rc == 0 and out.strip() == str(wpid),
              f"disabled: want exec in place (pid {wpid}), got rc {rc} out {out!r}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    if errors:
        print("check-make-stall-watchdog: FAILED (issue 1403)", file=sys.stderr)
        for e in errors:
            print(f"  - {e}", file=sys.stderr)
        return 1
    print("check-make-stall-watchdog: OK — stall caught with diagnostics and a NO VERDICT "
          "exit, even when the other-process scan hangs; productive, failing, quick and "
          "disabled runs untouched")
    return 0


if __name__ == "__main__":
    sys.exit(main())
