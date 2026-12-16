#!/usr/bin/env python3
"""Does a cargo lock follow OUR ros-launch-manifest pins, or another repo's?

`scripts/bump-manifest.sh` moves every nano-ros manifest that pins
ros-launch-manifest (rlm) to one tag, then refreshes every other tracked lock
that holds rlm. A lock can hold rlm without reaching any of those manifests:
`packages/cli/nros-launch-resolve` reaches it only through the play_launch
submodule, whose own manifests pin their own tag. Such a lock follows that
pin and moves when the submodule's pin moves; refreshing it to our tag can
only fail or pull in a second revision. So the bump skips it, and says so.

A lock follows our pins when one of the bumped manifests is a package in its
graph, as `cargo metadata --offline --locked` run in the lock's directory
reports it.

Usage:
  lock_follows_pins.py <dir> <manifest>...   prints ours | foreign | unknown
  lock_follows_pins.py --self-test

`unknown` (exit 0) means cargo could not answer offline against the current
lock, for example a lock already stale against a bumped manifest. The caller
then refreshes as before and lets the refresh decide.
"""

import json
import os
import subprocess
import sys


def classify(metadata_text, manifests):
    """`ours`, `foreign` or `unknown` for one `cargo metadata` output."""
    if not metadata_text:
        return "unknown"
    try:
        doc = json.loads(metadata_text)
    except json.JSONDecodeError:
        return "unknown"
    wanted = {os.path.realpath(m) for m in manifests}
    for pkg in doc.get("packages", []):
        if os.path.realpath(pkg.get("manifest_path", "")) in wanted:
            return "ours"
    return "foreign"


def metadata(directory):
    try:
        out = subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--offline", "--locked"],
            cwd=directory,
            capture_output=True,
            text=True,
        )
    except OSError:
        return None
    return out.stdout if out.returncode == 0 else None


def self_test(quiet=False):
    ours = "/r/packages/core/nros-node/Cargo.toml"
    sub = "/r/packages/cli/third-party/play_launch/src/x/Cargo.toml"
    doc = lambda *paths: json.dumps(
        {"packages": [{"name": f"p{i}", "manifest_path": p} for i, p in enumerate(paths)]}
    )
    cases = [
        ("a graph holding a bumped manifest follows our pins",
         classify(doc(sub, ours), [ours]), "ours"),
        ("a graph reaching rlm only through a submodule follows another pin",
         classify(doc(sub), [ours]), "foreign"),
        ("no metadata (cargo refused offline) cannot be told",
         classify(None, [ours]), "unknown"),
        ("unparseable metadata cannot be told",
         classify("not json", [ours]), "unknown"),
    ]
    bad = [f"{what}: got {got}, want {want}" for what, got, want in cases if got != want]
    if bad:
        for b in bad:
            print(f"lock_follows_pins --self-test: FAIL {b}", file=sys.stderr)
        return 1
    if not quiet:
        print(f"lock_follows_pins --self-test: {len(cases)} case(s) OK")
    return 0


def main(argv):
    if argv[1:] == ["--self-test"]:
        return self_test()
    if len(argv) < 3:
        print("usage: lock_follows_pins.py <dir> <manifest>...", file=sys.stderr)
        return 2
    # The negative controls run on every classification too, so a classifier
    # that has stopped telling the cases apart refuses instead of answering.
    if self_test(quiet=True) != 0:
        return 1
    print(classify(metadata(argv[1]), argv[2:]))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
