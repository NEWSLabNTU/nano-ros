#!/usr/bin/env python3
"""Count the tokens a run's jobserver pool did not get back, and say who held them.

    pool-token-leak.py <tokens> <label>
    pool-token-leak.py --self-test

`nros_pool_own` (scripts/build/jobserver-pool.sh) runs this inside its one make
recipe, after the run's command has exited. The pool is a make 4.4 FIFO
jobserver started with `-j<tokens>`: the FIFO holds `<tokens> - 1` bytes and
make keeps the last one as the recipe's own. So once the command is done, the
FIFO should hold `<tokens> - 1` again, and every byte short of that is a token
some process took and never wrote back. A cargo or rustc killed mid-build is
the known way that happens: it holds its tokens in memory and has no chance to
return them.

Make says the same thing when it exits ("INTERNAL: Exiting with N jobserver
tokens available"), but only as a total, after the run, and without names. This
line comes before it and names the gates the lane's harness recorded as
terminated (`NROS_GATE_TERMINATED_DIR`, one file per gate, written by
packages/testing/nros-gates). It prints nothing when the pool is whole and no
gate was terminated. It never changes the run's status.

The count is read with FIONREAD on a non-blocking read end, so it takes no
token and cannot block.
"""

import fcntl
import os
import re
import struct
import sys
import tempfile
import termios
from pathlib import Path


def fifo_path(makeflags: str) -> str | None:
    m = re.search(r"--jobserver-auth=fifo:(\S+)", makeflags)
    return m.group(1) if m else None


def available(path: str) -> int:
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    try:
        buf = fcntl.ioctl(fd, termios.FIONREAD, struct.pack("i", 0))
        return struct.unpack("i", buf)[0]
    finally:
        os.close(fd)


def terminated(dir_: str | None) -> list[str]:
    if not dir_ or not Path(dir_).is_dir():
        return []
    out = []
    for f in sorted(Path(dir_).iterdir()):
        try:
            out.append(f.read_text().strip())
        except OSError:
            out.append(f.name)
    return out


def report(tokens: int, label: str, avail: int, gates: list[str]) -> list[str]:
    lost = (tokens - 1) - avail
    lines = []
    if lost > 0:
        lines.append(f"{label}: token pool: {lost} of {tokens} tokens were not returned "
                     f"(the pool ran {lost} short from the moment they were lost).")
        if gates:
            lines.append("  Gates stopped by a signal (a killed build cannot return the "
                         "tokens it held):")
        else:
            lines.append("  No gate was stopped by a signal, so a process exited holding "
                         "tokens: one that reads the pool without the jobserver protocol, "
                         "or one killed by something other than the gate harness.")
    elif gates:
        lines.append(f"{label}: token pool: all {tokens} tokens returned; gates stopped "
                     "by a signal:")
    lines += [f"    {g}" for g in gates]
    return lines


def self_test() -> int:
    bad = []
    with tempfile.TemporaryDirectory() as d:
        fifo = os.path.join(d, "fifo")
        os.mkfifo(fifo)
        # Keep a writer open, as make does, so the read end sees the bytes.
        r = os.open(fifo, os.O_RDONLY | os.O_NONBLOCK)
        w = os.open(fifo, os.O_WRONLY)
        try:
            os.write(w, b"+++")
            if available(fifo) != 3:
                bad.append("FIONREAD did not count the 3 bytes in the FIFO")
            if available(fifo) != 3:
                bad.append("counting took a token")
        finally:
            os.close(w)
            os.close(r)
        gdir = Path(d, "terminated")
        gdir.mkdir()
        (gdir / "build__check__x").write_text("build::check::x\tsignal 15\n")
        g = terminated(str(gdir))
        if g != ["build::check::x\tsignal 15"]:
            bad.append(f"terminated() read {g!r}")
    if fifo_path("-j4 --jobserver-auth=fifo:/tmp/x/GMfifo1 -- ") != "/tmp/x/GMfifo1":
        bad.append("fifo_path did not parse --jobserver-auth=fifo:")
    if fifo_path("-j4 --jobserver-auth=3,4") is not None:
        bad.append("fifo_path took an fd pair for a FIFO")
    if report(4, "lane", 3, []) != []:
        bad.append("a whole pool with no terminated gate printed something")
    r = report(4, "lane", 0, ["g1\tsignal 15"])
    if not r or "3 of 4" not in r[0] or r[-1] != "    g1\tsignal 15":
        bad.append(f"a 3-token leak with one terminated gate read {r!r}")
    r = report(4, "lane", 1, [])
    if not r or "2 of 4" not in r[0] or "No gate" not in r[1]:
        bad.append(f"a leak with no terminated gate read {r!r}")
    r = report(4, "lane", 3, ["g1\tsignal 15"])
    if len(r) != 2 or "all 4" not in r[0]:
        bad.append(f"a terminated gate with no leak read {r!r}")
    for b in bad:
        print(f"pool-token-leak self-test: {b}", file=sys.stderr)
    return 1 if bad else 0


def main() -> int:
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    if len(sys.argv) != 3 or not sys.argv[1].isdigit():
        print("usage: pool-token-leak.py <tokens> <label> | --self-test", file=sys.stderr)
        return 2
    tokens, label = int(sys.argv[1]), sys.argv[2]
    path = fifo_path(os.environ.get("MAKEFLAGS", ""))
    if path is None:
        return 0
    try:
        avail = available(path)
    except OSError as e:
        print(f"{label}: token pool: could not count the tokens left ({e})", file=sys.stderr)
        return 0
    for line in report(tokens, label, avail, terminated(os.environ.get("NROS_GATE_TERMINATED_DIR"))):
        print(line, file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
