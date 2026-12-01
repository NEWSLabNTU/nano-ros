"""Run a gate's self-test with its output held back unless it FAILS (issue 3060).

A gate runs its self-test on every normal run (`check-gate-selftests`), and a
self-test proves the gate can fail by provoking a red and calling the gate's
own reporting code on it. That code prints whatever it prints for a real
finding -- "the snapshot is STALE ... regenerate it", "REFUSED -- ..." -- so a
PASSING run carried a failure report, remedy command included, and two readers
took a green run on main for a stale island snapshot.

`run()` captures everything the self-test writes, at the file-descriptor level
so a child process's output is held too, and:

  - on a pass, prints ONE line: `<name> self-test: ok`;
  - on a failure, prints `<name> self-test: FAILED` and then the captured
    output, which is the evidence of what went wrong.

So nothing verdict-shaped reaches the log of a gate whose self-test passed.
"""

import contextlib
import os
import sys
import tempfile


@contextlib.contextmanager
def captured():
    """Redirect fds 1 and 2 into one temporary file; yield a reader for it."""
    sys.stdout.flush()
    sys.stderr.flush()
    saved = (os.dup(1), os.dup(2))
    with tempfile.TemporaryFile(mode="w+b") as tmp:
        os.dup2(tmp.fileno(), 1)
        os.dup2(tmp.fileno(), 2)

        def read():
            sys.stdout.flush()
            sys.stderr.flush()
            tmp.seek(0)
            return tmp.read().decode("utf-8", "replace")

        try:
            yield read
        finally:
            sys.stdout.flush()
            sys.stderr.flush()
            os.dup2(saved[0], 1)
            os.dup2(saved[1], 2)
            os.close(saved[0])
            os.close(saved[1])


def run(name, fn, *args, **kwargs):
    """Run `fn(*args, **kwargs)` as `name`'s self-test, quietly.

    `fn` passes when it returns 0, None or True; any other return, or an
    exception, is a failure. Returns 0 on a pass and 1 on a failure, so a
    caller can add it to a failure count or return it.
    """
    with captured() as read:
        try:
            result = fn(*args, **kwargs)
            failed = not (result is None or result is True or result == 0)
            why = "" if not failed else "returned %r" % (result,)
        except Exception as e:  # the failure is reported, never swallowed
            failed, why = True, "raised %s: %s" % (type(e).__name__, e)
        out = read()
    if failed:
        print("%s self-test: FAILED (%s); its output:" % (name, why))
        print(out.rstrip("\n") if out.strip() else "  (it printed nothing)")
        return 1
    print("%s self-test: ok" % name)
    return 0


# Words a gate prints when it reports a finding. A passing self-test run
# through `run()` must print none of them; `self_test()` holds `run()` to it.
VERDICT_WORDS = ("FAIL", "STALE", "REFUSED", "REFUSING", "differ", "Regenerate", "error")


def verdict_lines(text):
    """The lines of `text` that read like a gate's verdict."""
    return [line for line in text.splitlines()
            if any(w in line for w in VERDICT_WORDS)]


def self_test():
    """A passing self-test that provokes a red prints nothing verdict-shaped;
    a failing one prints its captured report; an exception is a failure.
    Returns the number of failures."""
    failures = []

    def provokes_a_red_and_passes():
        print("x: the committed snapshot is STALE; Regenerate it")
        print("x: REFUSED -- inside the quiet window", file=sys.stderr)
        os.system("echo 'x: a child process says FAIL'")
        return 0

    def fails():
        print("x: the real report")
        return 1

    def raises():
        raise RuntimeError("boom")

    with captured() as read:
        ok = run("probe", provokes_a_red_and_passes)
        bad = run("probe", fails)
        exc = run("probe", raises)
        out = read()
    passing = out.split("probe self-test: FAILED", 1)[0]
    if ok != 0 or passing.strip() != "probe self-test: ok":
        failures.append("a passing self-test printed more than its ok line: %r" % passing)
    if verdict_lines(passing):
        failures.append("a passing self-test printed verdict lines: %r" % verdict_lines(passing))
    if bad != 1 or "x: the real report" not in out:
        failures.append("a failing self-test did not show its captured report")
    if exc != 1 or "raised RuntimeError: boom" not in out:
        failures.append("a raising self-test was not reported as a failure")
    for f in failures:
        print("quiet_selftest self-test: " + f)
    return len(failures)


if __name__ == "__main__":
    sys.exit(1 if self_test() else 0)
