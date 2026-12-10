#!/usr/bin/env python3
"""Emit a cargo-nextest filterset selecting the real failed tests from a JUnit report.

A "real" failure is a `<testcase>` with a `<failure>` whose message/body does
NOT contain `[SKIPPED]` (the marker emitted by `nros_tests::skip!` for
environment-conditional skips — see `just _count-real-failures`).

Usage:
  failed-filterset.py [JUNIT]            # print one nextest -E filterset (empty if none)
  failed-filterset.py [JUNIT] --names    # print "<binary-id>\\t<test-name>" lines
  failed-filterset.py [JUNIT] --cargo-args  # the cargo target selection that
                                            # builds only the failing binaries

`--cargo-args` (#6196): a re-run that passes only `-E <filterset>` makes
nextest build EVERY test target in the workspace, so a lane that provisions
only its own sources (QemuBaremetal has no cyclonedds) fails to BUILD the
re-run and gets no result at all. The binary id names its package and target,
so the re-run can build exactly what failed: `-p <pkg> --test <name>` (or
`--lib`, `--bin <name>`, ...), plus `--features <pkg>/<f>` for a target
behind `required-features`, read from `cargo metadata --no-deps`.

The nextest binary id equals the JUnit `classname`, so each failure maps to
`(binary_id(=<classname>) & test(=<name>))`, unioned with `|`.
"""
import json
import subprocess
import sys
import xml.etree.ElementTree as ET

import skip_marker  # one spelling for the marker (issue 0658)

DEFAULT_JUNIT = "target/nextest/default/junit.xml"


def real_failures(junit_path):
    try:
        root = ET.parse(junit_path).getroot()
    except (FileNotFoundError, ET.ParseError):
        return []
    seen = set()
    out = []
    for tc in root.iter("testcase"):
        fails = tc.findall("failure")
        if not fails:
            continue
        # The shared classifier, not a substring: `[SKIPPED:<class>]` does not
        # contain `[SKIPPED]`, so the literal filed every CLASSED skip as a real
        # failure and re-ran it (issue 0658; found by the 2026-10-01 gate
        # re-run once `check-skip-marker-matching` read Python).
        streams = skip_marker.testcase_streams(tc)
        if any(
            skip_marker.skip_class_in((f.get("message"), f.text), streams) is not None
            for f in fails
        ):
            continue
        name = tc.get("name")
        cls = tc.get("classname")
        if not name or not cls:
            continue
        key = (cls, name)
        if key not in seen:
            seen.add(key)
            out.append(key)
    return sorted(out)


# nextest binary-id kind prefix -> cargo target flag (`<crate>::<kind>/<name>`).
_KIND_FLAG = {"bin": "--bin", "example": "--example", "bench": "--bench", "test": "--test"}


def target_selection(binary_ids, required=None):
    """Cargo args building exactly the targets behind `binary_ids`.

    A binary id is `<crate>` (the lib's unit tests), `<crate>::<name>` (an
    integration test) or `<crate>::<kind>/<name>`. `required` maps
    `(crate, kind, name)` to that target's `required-features`.
    """
    required = required or {}
    pkgs, targets, feats = [], [], []
    for bid in binary_ids:
        crate, _, rest = bid.partition("::")
        if not rest:
            kind, name, flag = "lib", None, ["--lib"]
        elif "/" in rest:
            kind, name = rest.split("/", 1)
            flag = [_KIND_FLAG.get(kind, "--test"), name]
        else:
            kind, name, flag = "test", rest, ["--test", rest]
        if crate not in pkgs:
            pkgs.append(crate)
        if flag not in targets:
            targets.append(flag)
        for f in required.get((crate, kind, name), []):
            if f"{crate}/{f}" not in feats:
                feats.append(f"{crate}/{f}")
    out = []
    for p in pkgs:
        out += ["-p", p]
    for t in targets:
        out += t
    if feats:
        out += ["--features", ",".join(feats)]
    return out


def required_features():
    """`(crate, kind, name) -> [feature]` for every workspace target that has
    `required-features`. Empty when cargo cannot answer: the re-run then builds
    without them, and cargo says which target needs what."""
    try:
        meta = json.loads(subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1"],
            capture_output=True, text=True, check=True).stdout)
    except (OSError, subprocess.CalledProcessError, ValueError):
        return {}
    out = {}
    for pkg in meta.get("packages", []):
        for t in pkg.get("targets", []):
            if t.get("required-features"):
                for kind in t.get("kind", []):
                    out[(pkg["name"], kind, t["name"])] = t["required-features"]
    return out


def self_test(quiet=False):
    cases = [
        (["nros-tests::emulator"], {}, ["-p", "nros-tests", "--test", "emulator"]),
        (["nros-tests::emulator", "nros-tests::emulator", "nros-cli-core"], {},
         ["-p", "nros-tests", "-p", "nros-cli-core", "--test", "emulator", "--lib"]),
        (["nros-tests::xrce_deadline"], {("nros-tests", "test", "xrce_deadline"): ["xrce-wake-test"]},
         ["-p", "nros-tests", "--test", "xrce_deadline", "--features", "nros-tests/xrce-wake-test"]),
        (["nros::bin/nros"], {}, ["-p", "nros", "--bin", "nros"]),
    ]
    bad = 0
    for ids, req, want in cases:
        got = target_selection(ids, req)
        if got != want:
            bad += 1
            print(f"  FAIL {ids}: {got} != {want}", file=sys.stderr)
    if bad or not quiet:
        print("failed-filterset self-test: " + ("OK" if not bad else f"FAILED ({bad})"),
              file=sys.stderr if quiet else sys.stdout)
    return 1 if bad else 0


def main():
    args = [a for a in sys.argv[1:]]
    if args[:1] == ["--self-test"]:
        sys.exit(self_test())
    names_mode = "--names" in args
    cargo_mode = "--cargo-args" in args
    args = [a for a in args if a not in ("--names", "--cargo-args")]
    junit = args[0] if args else DEFAULT_JUNIT

    failures = real_failures(junit)
    if names_mode:
        for cls, name in failures:
            print(f"{cls}\t{name}")
        return
    if cargo_mode:
        # The negative control on the normal path. A broken selection prints
        # nothing, and the re-run falls back to building the whole workspace,
        # which is slower but never re-runs the wrong tests.
        if failures and self_test(quiet=True) == 0:
            ids = list(dict.fromkeys(cls for cls, _ in failures))
            print(" ".join(target_selection(ids, required_features())))
        return
    print(" | ".join(f"(binary_id(={cls}) & test(={name}))" for cls, name in failures))


if __name__ == "__main__":
    main()
