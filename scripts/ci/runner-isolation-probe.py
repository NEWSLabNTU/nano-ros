#!/usr/bin/env python3
"""#5203 / phase-596 W5 acceptance -- two consecutive jobs on ONE self-hosted
runner see no file from each other.

`.github/workflows/runner-isolation-probe.yml` runs two jobs back to back on
the same runner (one host label plus one role label, which only one runner
carries). The first job PLANTS a marker named for the run in every place a job
can write and a later job could read; the second job CHECKS:

  plant   writes `nros-isolation-probe-<id>` into the job workspace, its parent
          (`_work/<repo>`), the run-matrix fixture tree beside it
          (`_work/<repo>/nros-fixture-tree`), `$HOME` and the temp dir, and
          prints the runner
          name and the container's identity as `key=value` lines for
          `$GITHUB_OUTPUT`.
  check   fails unless ALL of:
            * it runs on the SAME runner as the plant (else the run proves
              nothing: it says so, and fails as inconclusive);
            * in a DIFFERENT container (the runner is ephemeral);
            * the runner sets NROS_RUNNER_FRESH_WORK=1 (it was rolled out);
            * no file named for the run exists under those places.

The fixture tree IS checked (the user's ruling, 2026-12-05: every job starts
clean, with no build output kept between jobs). It used to be a named volume
kept warm on purpose and was excluded here; on a runner that still links it
from a volume, the tree is searched through the link, so a warm tree fails.
Elsewhere the search follows no symlink and crosses no filesystem.

Paths can be overridden (PROBE_WORKSPACE, PROBE_HOME, PROBE_TMP) for the
self-test, which plays both jobs against scratch directories: a reused set of
directories is a leak, fresh ones are clean, a different runner is
inconclusive, the same container is not ephemeral.

  runner-isolation-probe.py plant <id>
  runner-isolation-probe.py check <id> <first-runner> <first-container>
  runner-isolation-probe.py --self-test
"""
from __future__ import annotations

import os
import sys
import tempfile
from pathlib import Path

PREFIX = "nros-isolation-probe-"
FIXTURE_TREE = "nros-fixture-tree"  # scripts/ci/fixture-tree.sh's TREE_NAME


def places() -> list[Path]:
    ws = Path(os.environ.get("PROBE_WORKSPACE") or os.environ.get("GITHUB_WORKSPACE") or ".")
    home = Path(os.environ.get("PROBE_HOME") or os.path.expanduser("~"))
    tmp = Path(os.environ.get("PROBE_TMP") or tempfile.gettempdir())
    return [ws, ws.parent, ws.parent / FIXTURE_TREE, home, tmp]


def container_id() -> str:
    """The container's identity: its hostname, which the engine sets per
    container, plus the boot-time of PID 1, so a recreated container with a
    reused name still reads differently."""
    host = os.environ.get("PROBE_CONTAINER") or os.uname().nodename
    try:
        start = Path("/proc/1/stat").read_text().rsplit(")", 1)[1].split()[19]
    except (OSError, IndexError):
        start = "?"
    return f"{host}:{start}"


def runner_name() -> str:
    return os.environ.get("RUNNER_NAME", "")


def plant(run_id: str) -> int:
    name = PREFIX + run_id
    for p in places():
        p.mkdir(parents=True, exist_ok=True)
        (p / name).write_text(f"planted by job 1 of run {run_id}\n")
        print(f"planted {p / name}", file=sys.stderr)
    # A tree shaped like a real job's checkout: directories this job's user
    # owns with mode 0755. On a host that empties `_work` from outside the
    # container, that mode narrows the ACL mask and the host cannot delete the
    # tree, which stopped 241's queue runner on 2026-12-07 after the first real
    # job (issue 5677). Flat files alone never exercised it, so the probe
    # passed while the next real job's container could not start. With this
    # tree, a runner that cannot clean up never starts job 2, and the probe
    # fails instead of passing.
    tree = places()[1] / (name + ".tree")
    leaf = tree / "a" / "b"
    leaf.mkdir(parents=True, exist_ok=True)
    (leaf / "f").write_text("x\n")
    for d in (tree, tree / "a", leaf):
        d.chmod(0o755)
    (leaf / "f").chmod(0o644)
    print(f"planted {tree} (0755 directories)", file=sys.stderr)
    print(f"runner={runner_name()}")
    print(f"container={container_id()}")
    return 0


def find(root: Path, name: str, depth: int = 6) -> list[Path]:
    """Files called `name` under root: no symlink followed, no filesystem
    crossed (the fixture volume is a different mount, linked by a symlink)."""
    hits: list[Path] = []
    try:
        dev = root.stat().st_dev
    except OSError:
        return hits
    for dirpath, dirnames, filenames in os.walk(root, followlinks=False):  # walk-ok: searches for UNTRACKED planted files, which git cannot list
        here = Path(dirpath)
        if len(here.relative_to(root).parts) >= depth:
            dirnames[:] = []
        keep = []
        for d in dirnames:
            try:
                if (here / d).lstat().st_dev == dev:
                    keep.append(d)
            except OSError:
                pass
        dirnames[:] = keep
        if name in filenames:
            hits.append(here / name)
    return hits


def check(run_id: str, first_runner: str, first_container: str) -> int:
    problems = []
    if runner_name() != first_runner:
        print(f"INCONCLUSIVE: job 2 ran on {runner_name()!r}, job 1 on {first_runner!r}; "
              f"only one runner may carry the labels the probe was given.", file=sys.stderr)
        return 2
    if container_id() == first_container:
        problems.append(f"job 2 ran in the SAME container as job 1 ({first_container}): "
                        f"the runner is not ephemeral")
    if os.environ.get("NROS_RUNNER_FRESH_WORK", "") != "1":
        problems.append("NROS_RUNNER_FRESH_WORK is not 1: this runner predates the "
                        "per-job workspace (#5427 is not rolled out here)")
    name = PREFIX + run_id
    seen = set()
    for p in places():
        for hit in find(p, name):
            if hit not in seen:
                seen.add(hit)
                problems.append(f"job 1's file is visible to job 2: {hit}")
    if problems:
        print("FAIL: two consecutive jobs on one runner are not isolated (#5203)", file=sys.stderr)
        for line in problems:
            print("  " + line, file=sys.stderr)
        return 1
    print(f"OK: job 2 on {first_runner} saw no file of job 1 (fixture tree included), in a "
          f"different container ({first_container} -> {container_id()}).")
    return 0


def self_test(quiet: bool = False) -> int:
    fails = []

    def case(label, want, env, argv):
        saved = {k: os.environ.get(k) for k in env}
        os.environ.update(env)
        try:
            out, err = sys.stdout, sys.stderr
            sys.stdout = open(os.devnull, "w")  # noqa: SIM115
            if quiet:
                sys.stderr = sys.stdout
            try:
                rc = check(*argv) if argv[0] != "plant" else plant(argv[1])
            finally:
                sys.stdout.close()
                sys.stdout, sys.stderr = out, err
        finally:
            for k, v in saved.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
        ok = rc == want
        if not (quiet and ok):
            print(f"  {'ok  ' if ok else 'FAIL'} {label} (rc {rc}, wanted {want})")
        if not ok:
            fails.append(label)

    with tempfile.TemporaryDirectory() as t:
        def dirs(tag):
            return {"PROBE_WORKSPACE": f"{t}/{tag}/_work/repo/repo", "PROBE_HOME": f"{t}/{tag}/home",
                    "PROBE_TMP": f"{t}/{tag}/tmp"}
        job1 = {**dirs("c1"), "RUNNER_NAME": "r1", "PROBE_CONTAINER": "c1"}
        case("job 1 plants", 0, job1, ["plant", "42"])
        first = f"c1:{container_id().split(':', 1)[1]}"
        fresh = {**dirs("c2"), "RUNNER_NAME": "r1", "PROBE_CONTAINER": "c2",
                 "NROS_RUNNER_FRESH_WORK": "1"}
        case("a fresh container on the same runner is isolated", 0, fresh, ["42", "r1", first])
        leaky = {**dirs("c1"), "RUNNER_NAME": "r1", "PROBE_CONTAINER": "c2",
                 "NROS_RUNNER_FRESH_WORK": "1"}
        case("reused directories are a leak", 1, leaky, ["42", "r1", first])
        only_home = {**dirs("c2"), "PROBE_HOME": f"{t}/c1/home", "RUNNER_NAME": "r1",
                     "PROBE_CONTAINER": "c2", "NROS_RUNNER_FRESH_WORK": "1"}
        case("a leak through $HOME alone is caught", 1, only_home, ["42", "r1", first])
        same = {**dirs("c2"), "RUNNER_NAME": "r1", "PROBE_CONTAINER": "c1",
                "NROS_RUNNER_FRESH_WORK": "1"}
        case("the same container is not ephemeral", 1, same, ["42", "r1", first])
        old = {**dirs("c2"), "RUNNER_NAME": "r1", "PROBE_CONTAINER": "c2",
               "NROS_RUNNER_FRESH_WORK": ""}
        case("a runner that was not rolled out fails", 1, old, ["42", "r1", first])
        other = {**dirs("c2"), "RUNNER_NAME": "r2", "PROBE_CONTAINER": "c2",
                 "NROS_RUNNER_FRESH_WORK": "1"}
        case("a different runner is inconclusive", 2, other, ["42", "r1", first])
        # The fixture tree, kept in a volume and linked from `_work/<repo>`
        # (the warm shape this ruling retired), is searched THROUGH the link.
        linked = Path(t) / "c3" / "_work" / "repo"
        linked.mkdir(parents=True)
        (linked / FIXTURE_TREE).symlink_to(Path(t) / "c1" / "_work" / "repo" / FIXTURE_TREE)
        via_link = {"PROBE_WORKSPACE": str(linked / "repo"), "PROBE_HOME": f"{t}/c3/home",
                    "PROBE_TMP": f"{t}/c3/tmp", "RUNNER_NAME": "r1", "PROBE_CONTAINER": "c3",
                    "NROS_RUNNER_FRESH_WORK": "1"}
        case("a warm fixture tree, linked from a volume, is a leak", 1, via_link,
             ["42", "r1", first])
        # Any other link stays unfollowed: a link to job 1's $HOME is not a leak.
        other_link = Path(t) / "c4" / "_work" / "repo"
        other_link.mkdir(parents=True)
        (other_link / "elsewhere").symlink_to(Path(t) / "c1" / "home")
        via_other = {"PROBE_WORKSPACE": str(other_link / "repo"), "PROBE_HOME": f"{t}/c4/home",
                     "PROBE_TMP": f"{t}/c4/tmp", "RUNNER_NAME": "r1", "PROBE_CONTAINER": "c4",
                     "NROS_RUNNER_FRESH_WORK": "1"}
        case("an unrelated symlink is not followed", 0, via_other, ["42", "r1", first])
    if not (quiet and not fails):
        print(f"runner-isolation-probe self-test: {'OK' if not fails else 'FAILED'}")
    return 1 if fails else 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    if len(argv) == 2 and argv[0] == "plant":
        return plant(argv[1])
    if len(argv) == 4 and argv[0] == "check":
        # The verdict's own negative control runs first, every time: a probe
        # that could no longer see a leak would otherwise report isolation.
        if self_test(quiet=True):
            print("FAIL: the probe's self-test failed, so its verdict cannot be trusted",
                  file=sys.stderr)
            return 1
        return check(*argv[1:])
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
