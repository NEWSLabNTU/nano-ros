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
        "tests), a cfg oracle a demotion would defeat",
    "just/check/lanes.just:address-sanitizer":
        "a daily nightly-toolchain `-Zsanitizer` run, not merge-gating; moving it "
        "needs an instrumented nextest run this change could not exercise "
        "(follow-up on #5204)",
    "scripts/test/can-frame-socketcan.sh":
        "a hand-run hardware probe (`just linux test-can-frames IFACE`) "
        "against a real CAN FD interface; no gate or CI lane runs it, and its "
        "verdict is the probe's frame count, not a test result",
}
RECIPE = re.compile(r"^@?([A-Za-z_][A-Za-z0-9_-]*)(?:\s[^:]*)?:(?!=)")

CARGO_TEST = re.compile(r"\bcargo\s+(?:\+\S+\s+)?test\b")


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


def scan(path, text, by_recipe=True):
    bad = []
    where = recipe_at(text) if by_recipe else {}
    for n, line in logical_lines(text):
        code = line.split("#", 1)[0] if line.lstrip().startswith("#") else line
        if line.lstrip().startswith("#"):
            continue
        m = CARGO_TEST.search(code)
        if not m:
            continue
        if re.search(r"\b(echo|printf)\b", code[: m.start()]):
            continue
        if "[metadata(" in code:
            continue
        rest = code[m.end():]
        if "--no-run" in rest or re.search(r"(^|\s)--doc(\s|$)", rest):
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
    if bad:
        print("check-gate-tests-nextest: FAIL -- a gate runs tests with plain `cargo test`, so the "
              "flake quarantine cannot reach them (issue 3080):", file=sys.stderr)
        for b in bad:
            print(f"  {b}", file=sys.stderr)
        print("Run them through `bash scripts/test/gate-nextest.sh <name> <cargo nextest run args>`, "
              "or add the file to KEPT with the reason it cannot move.", file=sys.stderr)
        return 1
    print(f"check-gate-tests-nextest: OK ({len(recipes)} recipe file(s), {len(scripts)} script(s); "
          f"{len(KEPT)} kept, each with its reason)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
