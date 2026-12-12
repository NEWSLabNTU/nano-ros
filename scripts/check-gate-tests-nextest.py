#!/usr/bin/env python3
"""A gate's test run goes through scripts/test/gate-nextest.sh (#5204 follow-up).

The flake quarantine (`scripts/test/quarantine.py --demote`) rewrites a nextest
junit, and a plain `cargo test` writes none. A quarantine entry for a test only
a `cargo test` gate runs is therefore INERT: it reads as quarantined while the
test still blocks. Issue 3080 found that in `check cli-tests`.

This refuses a `cargo test` that RUNS tests in a recipe under `just/` or the
justfile, or in a tracked shell script under `scripts/` or `tests/` (a recipe
that runs `bash scripts/x.sh` reaches its tests through the script, which is
how `excluded-crate-tests` stayed on plain `cargo test` past the first sweep),
unless it is one of the shapes nextest cannot take over, or its recipe (for a
script, the script) is in KEPT with the reason. Not refused:
  * `--no-run`: a compile check, which runs no test and so cannot flake;
  * `--doc`: doctests, which nextest does not run.

#6381 widens the rule to a bare `cargo nextest run` in the same places. It
writes a junit, but nothing demotes it: a recipe that exits with nextest's
status, or tallies the junit itself, keeps a quarantined flake blocking. #5204
found that in `cli-tests` and the rt-sched step, and listed a dozen platform
recipes (`just linux test-ros2*`, `just freertos test-all`, `just px4
test-bridge-*`, `just ci quick`, ...) still inert. Such a run goes through
gate-nextest.sh too, or is in NEXTEST_KEPT with the reason. A kept site of the
"own junit runner" kind (`test-unit`, `test-all`, `_nextest-tolerant`, ...)
must still pass its junit through `_rewrite-skipped-junit` -- the step that runs
`quarantine.py --demote` -- or the reason it was kept is no longer true, and
the check says so. `--no-run` is not refused here either.
"""
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# "<file>:<recipe>" (a script: "<file>") -> the reason it keeps a plain `cargo test`.
KEPT = {
    "just/check/rmw.just:declared-qos-registration":
        "the assertion IS cargo's exact pass count per carrier (2, 5, then 0 "
        "tests, and the inventory's 0, 3, 0), a cfg oracle a demotion would defeat",
    "scripts/test/can-frame-socketcan.sh":
        "a hand-run hardware probe (`just linux test-can-frames IFACE`) "
        "against a real CAN FD interface; no gate or CI lane runs it, and its "
        "verdict is the probe's frame count, not a test result",
    "scripts/test/doctest-verdict.sh":
        "doctests (#5468): nextest does not run them, so this runs `cargo test "
        "--doc` itself, reads its output into a junit and decides it with "
        "`gate-nextest.sh --verdict`, so the quarantine DOES reach them",
}
# #6381: "<file>:<recipe>" (a script: "<file>") -> why it keeps a bare
# `cargo nextest run`. OWN_RUNNER is the reason for a recipe that is itself a
# junit-reading runner; the check holds such a recipe to it (see main()).
OWN_RUNNER = ("its own junit runner: `_rewrite-skipped-junit` runs `quarantine.py "
              "--demote` before the real-failure tally, and later steps read that "
              "junit at the default store path")
NEXTEST_KEPT = {
    "justfile:test-unit": OWN_RUNNER,
    "justfile:test-select": OWN_RUNNER,
    "justfile:_test-focused": OWN_RUNNER + " (`test-live-peer-regression` copies "
        "it per binary, and `check-interop-verdicts --assert-ran` reads the copies)",
    "justfile:test-integration": OWN_RUNNER,
    "justfile:_nextest-tolerant": OWN_RUNNER + " (every `_nextest-platform` lane; "
        "`nros_nextest_junit_keep_lane` keeps a per-lane copy for the CI upload)",
    "justfile:test": OWN_RUNNER + " (`NROS_NEXTEST_RECORD` profiling exports it)",
    "justfile:test-failed": OWN_RUNNER + " (re-runs the failures of the junit it reads)",
    "justfile:test-all": OWN_RUNNER + " (run-matrix.yml uploads "
        "`target/nextest/default`; `retest-failures-solo` reads it)",
    "scripts/test/gate-nextest.sh": "the runner itself: the match is its usage string",
    "scripts/check-peer-sweep-lanes.sh": "synthetic recipe text in that gate's own "
        "self-test; nothing runs it",
    "scripts/test/lane-census-run.sh": "the lane census measures every target's RAW "
        "verdict to decide admission (phase-475); a demotion would admit a flaky "
        "target",
    "scripts/dev/measure-sched-task-priority-cell.sh": "a hand-run measurement loop "
        "whose result is a pass RATE parsed from the output; no lane runs it",
    "tests/flake-start-race-acceptance.sh": "the start-race acceptance test runs a "
        "planted crate in a temp dir and reads its default junit; demoting would "
        "defeat the red it plants",
}
OWN_RUNNER_MARK = "_rewrite-skipped-junit"

RECIPE = re.compile(r"^@?([A-Za-z_][A-Za-z0-9_-]*)(?:\s[^:]*)?:(?!=)")

CARGO_TEST = re.compile(r"\bcargo\s+(?:\+\S+\s+)?test\b")
CARGO_NEXTEST = re.compile(r"\bcargo\s+(?:\+\S+\s+)?nextest\s+run\b")


def logical_lines(text):
    buf, start = "", 0
    for n, line in enumerate(text.splitlines(), 1):
        if not buf:
            start = n
        if line.rstrip().endswith("\\"):
            buf += line.rstrip()[:-1] + " "
            continue
        yield start, buf + line
        buf = ""
    if buf:
        yield start, buf


def recipe_at(text):
    """{line number: the recipe whose body it is in}."""
    out, cur = {}, ""
    for n, line in enumerate(text.splitlines(), 1):
        m = RECIPE.match(line)
        if m:
            cur = m.group(1)
        out[n] = cur
    return out


def recipe_bodies(text):
    """{recipe: its text} -- header and body, for the OWN_RUNNER check."""
    out, where = {}, recipe_at(text)
    for n, line in enumerate(text.splitlines(), 1):
        out.setdefault(where[n], []).append(line)
    return {k: "\n".join(v) for k, v in out.items()}


def scan(path, text, by_recipe=True, pattern=CARGO_TEST):
    bad = []
    where = recipe_at(text) if by_recipe else {}
    for n, line in logical_lines(text):
        code = line.split("#", 1)[0] if line.lstrip().startswith("#") else line
        if line.lstrip().startswith("#"):
            continue
        m = pattern.search(code)
        if not m:
            continue
        if re.search(r"\b(echo|printf)\b", code[: m.start()]):
            continue
        if "[metadata(" in code:
            continue
        rest = code[m.end():]
        if "--no-run" in rest or (pattern is CARGO_TEST
                                  and re.search(r"(^|\s)--doc(\s|$)", rest)):
            continue
        key = f"{path}:{where.get(n, '')}" if by_recipe else path
        bad.append((key, f"{path}:{n}: {code.strip()[:140]}"))
    return bad


def self_test():
    cases = {
        "cargo test -p a --lib": 1,
        "cargo test -p a --no-run": 0,
        "cargo test -p a --doc --quiet": 0,
        "bash scripts/test/gate-nextest.sh x -p a": 0,
        "# cargo test -p a": 0,
        "echo 'cargo test -p a'": 0,
        "cargo test -p a \\\n    --features b": 1,
    }
    bad = [c for c, want in cases.items() if len(scan("t", c)) != want]
    # #6381: the same shapes for a bare `cargo nextest run`.
    nx_cases = {
        "cargo nextest run -p a --test b": 1,
        'cargo nextest run "${nx[@]}" "${args[@]}"': 1,
        "cargo nextest run -p a --no-run": 0,
        'bash scripts/test/gate-nextest.sh x "${nx[@]}" -p a': 0,
        "# cargo nextest run -p a": 0,
        "echo 'cargo nextest run -p a'": 0,
        "cargo nextest run -p a \\\n    --test b": 1,
        "cargo test -p a --lib": 0,
    }
    bad += [f"nextest: {c}" for c, want in nx_cases.items()
            if len(scan("t", c, pattern=CARGO_NEXTEST)) != want]
    # A recipe is the key, so NEXTEST_KEPT can name it.
    if [k for k, _ in scan("j", "r a:\n    cargo nextest run -p a\n", pattern=CARGO_NEXTEST)] != ["j:r"]:
        bad.append("nextest: a recipe's key is file:recipe")
    # An OWN_RUNNER keep holds only while the recipe still rewrites its junit.
    body = recipe_bodies("r:\n    cargo nextest run\n    just _rewrite-skipped-junit\nq:\n    x\n")
    if OWN_RUNNER_MARK not in body.get("r", "") or OWN_RUNNER_MARK in body.get("q", ""):
        bad.append("nextest: recipe_bodies splits recipes")
    # A script is keyed by its path, so KEPT can name it.
    if [k for k, _ in scan("s.sh", "x() {\n  cargo test -p a\n}", by_recipe=False)] != ["s.sh"]:
        bad.append("a script's key is its path")
    if bad:
        print(f"check-gate-tests-nextest self-test: FAILED on {bad}", file=sys.stderr)
        return 1
    return 0


# #5204 / #5388: a DIRECT run of the pinned nextest binary skips rustup's cargo
# proxy, so it must take the proxy's toolchain from the one helper first.
DIRECT_NEXTEST = re.compile(r'"\$\{?[A-Za-z_]+\}?"\s+nextest\s+run\b')
TOOLCHAIN_HELPER = "nros_nextest_toolchain"


def direct_runs_without_helper(path, text):
    """A file that runs `"$<bin>" nextest run` must call nros_nextest_toolchain."""
    if DIRECT_NEXTEST.search(text) and TOOLCHAIN_HELPER not in text:
        return [f"{path}: runs the pinned nextest directly without `{TOOLCHAIN_HELPER}` "
                "(scripts/lib/nextest-toolchain.sh); its tests then see no RUSTUP_TOOLCHAIN"]
    return []


def main():
    if self_test():
        return 1
    if not direct_runs_without_helper("t", '"$nx" nextest run -p a') or \
            direct_runs_without_helper("t", 'nros_nextest_toolchain\n"$nx" nextest run'):
        print("check-gate-tests-nextest self-test: FAILED on the direct-run helper rule",
              file=sys.stderr)
        return 1
    files = subprocess.run(["git", "ls-files", "justfile", "just/", "scripts/", "tests/"], cwd=ROOT,
                           capture_output=True, text=True, check=True).stdout.split()
    recipes = [f for f in files if f.endswith(".just") or f == "justfile"]
    scripts = [f for f in files if f.endswith(".sh")]
    bad, live = [], set()
    for f in recipes + scripts:
        for key, msg in scan(f, (ROOT / f).read_text(), by_recipe=f in recipes):
            if key in KEPT:
                live.add(key)
            else:
                bad.append(msg)
    unpinned = [m for f in recipes + scripts
                for m in direct_runs_without_helper(f, (ROOT / f).read_text())]
    if unpinned:
        print("check-gate-tests-nextest: FAIL --", *unpinned, sep="\n  ", file=sys.stderr)
        return 1
    stale = sorted(set(KEPT) - live)
    if stale:
        print("check-gate-tests-nextest: KEPT entries with no plain `cargo test` left, remove them: "
              + ", ".join(stale), file=sys.stderr)
        return 1
    # #6381: a bare `cargo nextest run`.
    nx_bad, nx_live, untrue = [], set(), []
    for f in recipes + scripts:
        text = (ROOT / f).read_text()
        bodies = recipe_bodies(text) if f in recipes else {}
        for key, msg in scan(f, text, by_recipe=f in recipes, pattern=CARGO_NEXTEST):
            if key not in NEXTEST_KEPT:
                nx_bad.append(msg)
                continue
            nx_live.add(key)
            if NEXTEST_KEPT[key].startswith(OWN_RUNNER) and \
                    OWN_RUNNER_MARK not in bodies.get(key.split(":", 1)[1], ""):
                untrue.append(key)
    nx_stale = sorted(set(NEXTEST_KEPT) - nx_live)
    if nx_stale:
        print("check-gate-tests-nextest: NEXTEST_KEPT entries with no bare `cargo nextest run` "
              "left, remove them: " + ", ".join(nx_stale), file=sys.stderr)
        return 1
    if untrue:
        print("check-gate-tests-nextest: kept as their own junit runner, but no longer pass "
              f"the junit through `{OWN_RUNNER_MARK}` (which runs the quarantine demotion), "
              "so a quarantine entry for their tests is inert (#6381): "
              + ", ".join(sorted(set(untrue))), file=sys.stderr)
        return 1
    if nx_bad:
        print("check-gate-tests-nextest: FAIL -- a bare `cargo nextest run`, which no flake "
              "quarantine demotion reaches (#6381):", file=sys.stderr)
        for b in nx_bad:
            print(f"  {b}", file=sys.stderr)
        print("Run it through `bash scripts/test/gate-nextest.sh <name> <cargo nextest run args>` "
              "(a unique <name> per site; NROS_GATE_NEXTEST_INHERIT=<profile> for a run profile), "
              "or add the site to NEXTEST_KEPT with the reason it cannot move.", file=sys.stderr)
        return 1
    if bad:
        print("check-gate-tests-nextest: FAIL -- a gate runs tests with plain `cargo test`, so the "
              "flake quarantine cannot reach them (issue 3080):", file=sys.stderr)
        for b in bad:
            print(f"  {b}", file=sys.stderr)
        print("Run them through `bash scripts/test/gate-nextest.sh <name> <cargo nextest run args>`, "
              "or add the file to KEPT with the reason it cannot move.", file=sys.stderr)
        return 1
    print(f"check-gate-tests-nextest: OK ({len(recipes)} recipe file(s), {len(scripts)} script(s); "
          f"{len(KEPT)} `cargo test` + {len(NEXTEST_KEPT)} `cargo nextest run` kept, "
          "each with its reason)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
