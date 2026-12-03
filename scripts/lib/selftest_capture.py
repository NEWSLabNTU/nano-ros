"""Quiet a self-test's planted cases: what a check prints for a planted
failure is evidence only when the case FAILS.

A negative-control self-test calls the real reporter on a planted fixture, so
the reporter prints its real message: "the committed snapshot is STALE",
"REFUSED -- the release owner has declared a runner quiet window". Printed on a
passing run, those lines read exactly like a live failure, and a reader of a
700-gate log has only a `/tmp/tmpXXXX` path to tell them apart. On 2026-12-03
that cost a merge-queue ejection misread as a host-dependent census mismatch,
and a planted `NROS_RUNNER_QUIET=true` refusal misread as a live one.

One spelling, so a self-test never prints a planted case's output on a pass:

    from selftest_capture import planted

    with planted() as cap:
        rc = check(fixture)
    if rc != want:
        print(f"self-test: {name}: exit {rc}, want {want}")
        cap.replay()

`planted()` captures what the code inside it writes to `sys.stdout` and
`sys.stderr` (Python-level writes, which is how every reporter here prints;
a child process writing to the inherited file descriptor is not captured).
`cap.text` holds it; `cap.replay()` writes it to stderr, indented and fenced,
so a failing case still shows what the reporter said.
"""

from __future__ import annotations

import contextlib
import io
import sys


class Captured:
    """What a planted case printed, kept until the case is judged."""

    def __init__(self) -> None:
        self._buf = io.StringIO()

    @property
    def text(self) -> str:
        return self._buf.getvalue()

    def replay(self, file=None) -> None:
        """Write the captured output, marked as a planted case's, to `file`
        (default stderr). Called only when the case failed."""
        out = file if file is not None else sys.stderr
        body = self.text.rstrip("\n")
        if not body:
            print("  (the planted case printed nothing)", file=out)
            return
        print("  --- the planted case printed: ---", file=out)
        for line in body.splitlines():
            print("  | " + line, file=out)
        print("  --- end ---", file=out)


@contextlib.contextmanager
def planted():
    """Capture stdout and stderr for the duration of one planted case."""
    cap = Captured()
    with contextlib.redirect_stdout(cap._buf), contextlib.redirect_stderr(cap._buf):
        yield cap


def self_test() -> int:
    """The helper's own negative control: a pass is silent, a fail replays."""
    failures = 0
    outer = io.StringIO()
    with contextlib.redirect_stdout(outer), contextlib.redirect_stderr(outer):
        with planted() as cap:
            print("REFUSED -- planted")
            print("STALE -- planted", file=sys.stderr)
    if outer.getvalue():
        print("selftest_capture self-test: a planted case leaked %r" % outer.getvalue())
        failures += 1
    if "REFUSED -- planted" not in cap.text or "STALE -- planted" not in cap.text:
        print("selftest_capture self-test: the capture lost a line: %r" % cap.text)
        failures += 1
    replayed = io.StringIO()
    cap.replay(replayed)
    if "| REFUSED -- planted" not in replayed.getvalue():
        print("selftest_capture self-test: replay dropped the output: %r" % replayed.getvalue())
        failures += 1
    print("selftest_capture self-test: %s" % ("FAILED (%d)" % failures if failures else "ok"))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(self_test())
