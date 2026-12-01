#!/usr/bin/env python3
"""Run one mutation of a source file against a check, and say whether the check caught it.

    scripts/mutant.py <file> --replace OLD NEW [--replace OLD NEW ...] [--no-baseline] -- <command...>

Exit 0: the mutant was CAUGHT (the command failed on it).
Exit 1: the mutant SURVIVED (the command passed on it), or the baseline failed.
Exit 2: usage, or an OLD string that does not occur exactly once.

This is how a gate here is shown to be able to fail, so the answer has to be
about the mutant and nothing else (issue 3062). Python validates a cached
`__pycache__/<module>.*.pyc` by its source's mtime in WHOLE SECONDS plus its
size, so a same-size edit (`==` -> `!=`) restored within the same second
leaves a `.pyc` that still validates. Every later `importlib` load then runs
the mutant: a restored original reads red, or a later mutant reads as caught
by an earlier one's bytecode. This tool:

  - runs the baseline first (the unmutated command must pass, or the mutation
    proves nothing), unless `--no-baseline`;
  - deletes the file's `.pyc` before the mutation, after it, and after the
    restore;
  - runs the command with PYTHONDONTWRITEBYTECODE=1, so nothing it imports
    writes a new one;
  - restores the file byte for byte in every case, an exception included.

Hand-rolled backup/edit/restore of a Python source in a committed script is
refused by `check-mutation-via-helper`; this is the one spelling.
"""

import glob
import os
import subprocess
import sys
import tempfile


def pyc_paths(path):
    """Every cached bytecode file for the module at `path`."""
    d, base = os.path.split(os.path.abspath(path))
    stem = os.path.splitext(base)[0]
    return glob.glob(os.path.join(d, "__pycache__", stem + ".*.pyc"))


def drop_pyc(path):
    for p in pyc_paths(path):
        try:
            os.remove(p)
        except FileNotFoundError:
            pass


def _env():
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    return env


def run(path, replacements, command, baseline=True):
    """(verdict, detail): verdict 0 caught, 1 survived or bad baseline, 2 bad edit."""
    with open(path, "rb") as fh:
        original = fh.read()
    text = original.decode("utf-8")
    mutated = text
    for old, new in replacements:
        n = mutated.count(old)
        if n != 1:
            return 2, "%r occurs %d time(s) in %s; a mutation edits exactly one site" % (old, n, path)
        mutated = mutated.replace(old, new, 1)
    if mutated == text:
        return 2, "the replacements leave %s unchanged" % path
    if baseline:
        drop_pyc(path)
        rc = subprocess.run(command, env=_env()).returncode
        if rc != 0:
            return 1, "the baseline (unmutated) command exited %d; the mutation proves nothing" % rc
    try:
        drop_pyc(path)
        with open(path, "wb") as fh:
            fh.write(mutated.encode("utf-8"))
        rc = subprocess.run(command, env=_env()).returncode
    finally:
        with open(path, "wb") as fh:
            fh.write(original)
        drop_pyc(path)
    if rc != 0:
        return 0, "CAUGHT: the command exited %d on the mutant" % rc
    return 1, "SURVIVED: the command exited 0 on the mutant"


def self_test():
    """The stale-.pyc hazard is real (the control), and `run()` is immune to it."""
    failures = []
    with tempfile.TemporaryDirectory() as tmp:
        mod = os.path.join(tmp, "m.py")
        check = os.path.join(tmp, "check.py")
        good = "def f():\n    return 1 == 1\n"
        with open(mod, "w") as fh:
            fh.write(good)
        with open(check, "w") as fh:
            fh.write("import importlib.util, sys\n"
                     "s = importlib.util.spec_from_file_location('m', %r)\n"
                     "m = importlib.util.module_from_spec(s); s.loader.exec_module(m)\n"
                     "sys.exit(0 if m.f() else 1)\n" % mod)
        py = [sys.executable, check]

        def load_ok():
            # A plain run, bytecode ON: what a later reader of the tree does.
            env = {k: v for k, v in os.environ.items() if k != "PYTHONDONTWRITEBYTECODE"}
            return subprocess.run(py, env=env).returncode == 0

        # The control: the raw way, made deterministic by giving the restored
        # file the mutant's mtime (what a restore within the same second does).
        # Explicit mtimes: original at T1, mutant at T2, restore at T2.
        t1, t2 = 1_000_000_000, 1_000_000_100
        os.utime(mod, (t1, t1))
        if not load_ok():
            failures.append("baseline load failed")
        with open(mod, "w") as fh:
            fh.write(good.replace("==", "!="))
        os.utime(mod, (t2, t2))
        if load_ok():
            failures.append("the mutant was not visible at all")
        with open(mod, "w") as fh:
            fh.write(good)
        os.utime(mod, (t2, t2))
        if load_ok():
            failures.append("control: the raw restore did NOT run stale bytecode, so this test "
                            "no longer models the hazard")
        drop_pyc(mod)
        if not load_ok():
            failures.append("dropping the .pyc did not restore the original")

        # The tool: the same edit, then the original must load as itself.
        verdict, detail = run(mod, [("==", "!=")], py)
        if verdict != 0:
            failures.append("run() did not report the mutant caught: " + detail)
        if open(mod).read() != good:
            failures.append("run() did not restore the file")
        if pyc_paths(mod):
            failures.append("run() left a .pyc behind")
        if not load_ok():
            failures.append("after run(), the original does not load as itself")
        verdict, _ = run(mod, [("== 1", "== 1 ")], py)
        if verdict != 1:
            failures.append("a mutant the check cannot see was not reported SURVIVED")
        verdict, _ = run(mod, [("nowhere", "x")], py)
        if verdict != 2:
            failures.append("an OLD string that does not occur was not refused")
        verdict, _ = run(mod, [("==", "!=")], [sys.executable, "-c", "raise SystemExit(3)"])
        if verdict != 1:
            failures.append("a failing baseline was not reported")
    for f in failures:
        print("mutant self-test: " + f)
    return len(failures)


def main(argv):
    if argv == ["--self-test"]:
        n = self_test()
        print("mutant self-test: %s" % ("FAILED (%d)" % n if n else "ok"))
        return 1 if n else 0
    if "--" not in argv or len(argv) < 2:
        print((__doc__ or "").strip().splitlines()[2], file=sys.stderr)
        return 2
    cut = argv.index("--")
    opts, command = argv[:cut], argv[cut + 1:]
    path, rest = opts[0], opts[1:]
    reps, baseline, i = [], True, 0
    while i < len(rest):
        if rest[i] == "--replace" and i + 2 < len(rest):
            reps.append((rest[i + 1], rest[i + 2]))
            i += 3
        elif rest[i] == "--no-baseline":
            baseline = False
            i += 1
        else:
            print("mutant: unexpected argument %r" % rest[i], file=sys.stderr)
            return 2
    if not reps or not command:
        print("mutant: need at least one --replace and a command after --", file=sys.stderr)
        return 2
    verdict, detail = run(path, reps, command, baseline)
    print("mutant: " + detail)
    return verdict


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
