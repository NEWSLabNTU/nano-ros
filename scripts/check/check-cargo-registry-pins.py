#!/usr/bin/env python3
"""check-cargo-registry-pins — one Rust registry pin set, and the roots obey it.

RFC-0104 D2 / phase-485 W1. `nros-sdk-index.toml` names the pin set
(`[rust] registry_pins`) and the closed-graph roots that keep a tracked
`Cargo.lock` (`[rust] locked_roots`). This gate holds three things:

  * the pin set holds ONE version per semver-compatible range (two cannot
    coexist in one resolve, so a second one could only ever be dead weight
    or a disagreement);
  * every locked root's registry entries are IN the pin set at that version,
    so `heapless` cannot be 0.8.1 in the repo root and 0.8.0 in the examples;
  * every pin's dependency edges are some locked root's edges for that
    version, exactly as `nros update --pins` writes them -- else the next
    `--pins` run rewrites them, and that hunk lands in somebody else's bump
    (GitHub #7199);
  * a `Cargo.lock` is tracked IFF its directory is a locked root (phase-485
    W2) -- every other cargo root is a leaf, seeded from the pins on its first
    build by `nros build` / `nros dev lock seed`, never committed.

Remedy for every failure: `nros update --crate <name> [--precise <v>]`, which
moves every locked root and the pin set together; or, after a manual `cargo
update` / manifest edit in one root, `nros update --pins`. Review both diffs.
(A moved root lock with a stale pin set is caught by the subset check: the
root then holds a version the pins do not.)

Buildless, ~0.2 s. Self-tests its two set checks against planted locks on
every run, so a check that can no longer fail fails here.
"""

import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
import cargo_pins as cp  # noqa: E402

REG = "registry+https://github.com/rust-lang/crates.io-index"


def _pkg(name, version):
    return {"name": name, "version": version, "source": REG}


def _dep(name, version, deps):
    return {**_pkg(name, version), "dependencies": deps}


def self_test():
    pins = {"package": [_pkg("heapless", "0.8.0"), _pkg("serde", "1.0.200")]}
    good = {"package": [_pkg("heapless", "0.8.0"), {"name": "local", "version": "0.0.0"}]}
    planted = {"package": [_pkg("heapless", "0.8.1")]}
    unpinned = {"package": [_pkg("libc", "0.2.1")]}
    other_major = {"package": [_pkg("heapless", "0.9.0")]}
    assert cp.subset_violations(pins, good) == [], "a subset lock was reported"
    assert cp.subset_violations(pins, planted) == [("heapless", "0.8.1", "0.8.0")], "planted mismatch missed"
    assert cp.subset_violations(pins, unpinned) == [("libc", "0.2.1", None)], "unpinned crate missed"
    assert cp.subset_violations(pins, other_major) == [("heapless", "0.9.0", None)], "other range missed"
    dup = {"package": [_pkg("heapless", "0.8.0"), _pkg("heapless", "0.8.1"), _pkg("heapless", "0.9.0")]}
    assert cp.one_per_range_violations(dup) == [("heapless", "0.8", ["0.8.0", "0.8.1"])], "duplicate missed"
    assert cp.compat_range("0.0.5") == "0.0.5" and cp.compat_range("2.1.0+x") == "2"
    # Issue 1873 — a range no root resolves must be kept on purpose.
    left = {"package": [_pkg("quick-xml", "0.37.5"), _pkg("quick-xml", "0.41.0"), _pkg("nom", "7.1.3")]}
    root = {"package": [_pkg("quick-xml", "0.41.0")]}
    orphans, stale = cp.unclaimed_pins(left, [root], {("nom", "7"): "a leaf"})
    assert orphans == [("quick-xml", "0.37", "0.37.5")], f"superseded pin missed: {orphans}"
    assert stale == [], stale
    _, stale = cp.unclaimed_pins(left, [root], {("nom", "7"): "", ("quick-xml", "0.41"): ""})
    assert stale == [("quick-xml", "0.41")], f"keep entry for a root-used range missed: {stale}"
    # GitHub #7199 -- a pin's edges must be one root's, exactly.
    ra = {"package": [_dep("errno", "0.3.14", ["libc", "windows-sys 0.61.2"])]}
    rb = {"package": [_dep("errno", "0.3.14", ["libc", "windows-sys 0.59.0"])]}
    for edges in (["libc", "windows-sys 0.61.2"], ["libc", "windows-sys 0.59.0"]):
        ok = {"package": [_dep("errno", "0.3.14", edges)]}
        assert cp.edge_violations(ok, [ra, rb]) == [], f"a root's edges were reported: {edges}"
    gone = {"package": [_dep("errno", "0.3.14", ["libc", "windows-sys 0.52.0"])]}
    assert cp.edge_violations(gone, [ra, rb]) == [
        ("errno", "0.3.14", ["libc", "windows-sys 0.52.0"])], "edges no root holds were missed"
    assert cp.edge_violations(gone, [{"package": []}]) == [], "a pin no root holds was judged"


def main():
    self_test()
    pins_rel, roots = cp.pin_config(ROOT)
    pins_path = os.path.join(ROOT, pins_rel)
    if not os.path.exists(pins_path):
        print(f"check-cargo-registry-pins: {pins_rel} is missing -- run "
              "`nros update --pins`", file=sys.stderr)
        return 1
    pins = cp.load_lock(pins_path)
    failed = False

    for name, rng, versions in cp.one_per_range_violations(pins):
        print(f"check-cargo-registry-pins: {pins_rel} pins {name} {rng}.x more than once: "
              f"{', '.join(versions)}", file=sys.stderr)
        failed = True

    # The tracked-lock invariant (RFC-0104 D3, phase-485 W2): a `Cargo.lock` is
    # tracked IFF its directory is a locked root. Every other cargo root is a
    # LEAF, whose lock is seeded from the pins on its first build and never
    # committed — so a leaf lock in git is a second, unreviewed pin source.
    tracked = set(cp.tracked_locks(ROOT))
    declared = {cp.lock_path(r) for r in roots}
    for rel in sorted(tracked - declared):
        print(f"check-cargo-registry-pins: {rel} is tracked, but its directory is not in "
              "`[rust] locked_roots`. A leaf lock is seeded, not committed: `git rm --cached "
              f"{rel}` (or, for a closed-graph tool root, add the directory to locked_roots).",
              file=sys.stderr)
        failed = True
    for rel in sorted(declared - tracked):
        print(f"check-cargo-registry-pins: `[rust] locked_roots` names {os.path.dirname(rel) or '.'}, "
              f"but {rel} is not tracked.", file=sys.stderr)
        failed = True

    for r in roots:
        rel = cp.lock_path(r)
        if rel not in tracked:
            continue
        for name, have, want in cp.subset_violations(pins, cp.load_lock(os.path.join(ROOT, rel))):
            where = f"pinned at {want}" if want else "not pinned in that range"
            print(f"check-cargo-registry-pins: {rel} locks {name} {have}, {where} in {pins_rel}",
                  file=sys.stderr)
            failed = True

    root_locks = [cp.load_lock(os.path.join(ROOT, cp.lock_path(r)))
                  for r in roots if cp.lock_path(r) in tracked]
    orphans, stale = cp.unclaimed_pins(pins, root_locks, cp.leaf_only_pins(ROOT))
    for name, version, edges in cp.edge_violations(pins, root_locks):
        print(f"check-cargo-registry-pins: {pins_rel} gives {name} {version} the dependencies "
              f"{edges}, which no locked root holds for that version -- the next "
              "`nros update --pins` rewrites them. Run it now and commit the result.",
              file=sys.stderr)
        failed = True
    for name, rng, version in orphans:
        print(f"check-cargo-registry-pins: {pins_rel} pins {name} {version} ({rng}.x), which no "
              f"locked root resolves. If a bump left it behind, retire it with "
              f"`nros update --pins --prune`; if a leaf needs it, list it in "
              f"{cp.LEAF_ONLY_PINS} with why (issue 1873).", file=sys.stderr)
        failed = True
    for name, rng in stale:
        print(f"check-cargo-registry-pins: {cp.LEAF_ONLY_PINS} keeps {name} {rng}.x, which is "
              "not pinned, or which a locked root resolves anyway -- drop the entry.",
              file=sys.stderr)
        failed = True

    if failed:
        print("Remedy: `nros update --crate <name> [--precise <v>]` (moves the roots and the "
              "pins together), or `nros update --pins` after a cargo update in one root.",
              file=sys.stderr)
        return 1
    print(f"check-cargo-registry-pins: {len(cp.registry_packages(pins))} pins, one per range; "
          f"{len(roots)} locked root(s) are subsets")
    return 0


if __name__ == "__main__":
    sys.exit(main())
