#!/usr/bin/env python3
"""Clippy under the PINNED NIGHTLY, and how far that lint reaches.

The repo pins two toolchains: stable in `rust-toolchain.toml` and a nightly in
`tools/rust-toolchain.toml`, which is the one every `-Z build-std` image builds
with. Their clippies disagree (the nightly pin is OLDER than the stable one, so
the drift runs both ways), and until this pass only the scheduled feature
sweep's NuttX row ever linted with the nightly. Three `nonminimal_bool` sites
reached main that way (GitHub #7595); one turned the scheduled run red, two sat
latent behind features nothing linted.

So this runs the passes in `PASSES` with the pinned nightly, and then measures
REACH: which tracked `.rs` files of the host members those passes actually
compiled, read from rustc's own dep-info for exactly the units this run built
(cargo's `compiler-artifact` messages name them, fresh or not, so a stale
`.d` from an older feature set can never count). A file no pass reaches is
linted by nothing here, and a feature-gated file is exactly what a pass with
the wrong features silently skips -- the workspace pass alone missed 61 files,
among them the one hiding the third site.

`config/nightly-clippy-unreached.txt` lists the files known to be reachable
only by the scheduled feature sweep, each with a reason. `--check` fails when a
file falls outside every pass and is not listed (add a pass that reaches it,
or list it with a reason), and when a listed file is reached or gone (drop the
line). A file is in scope when its nearest `Cargo.toml` is a host member's own
manifest, so nested fixture roots and build output never count.

Run: python3 scripts/nightly-clippy.py [--check | --write-baseline | --list | --self-test]
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "config" / "nightly-clippy-unreached.txt"

# Each pass mirrors a feature set a stable lane already names, so the nightly
# sees what stable sees:
#   ws    -- `check test-targets`' first pass (no features, whole workspace).
#   node  -- `check node-std-tests`' clippy set; reaches nros-node's unit-test
#            modules, which are gated `not(rmw-cffi)` and so are out of reach
#            of `--all-features`.
#   node-all, tests-all -- `--all-features` where the crate accepts it.
# `{host_uncheckable}` is `scripts/build/embedded-only-members.sh`, the same
# exclusions `check test-targets` passes.
PASSES = [
    (
        "ws",
        ["--workspace", "--all-targets", "--no-default-features", "{host_uncheckable}"],
    ),
    (
        "node",
        [
            "-p",
            "nros-node",
            "--lib",
            "--tests",
            "--features",
            "alloc,log,sim-time,param-services,lifecycle-services",
        ],
    ),
    ("node-all", ["-p", "nros-node", "--lib", "--tests", "--all-features"]),
    ("tests-all", ["-p", "nros-tests", "--all-targets", "--all-features"]),
]


def _toml():
    try:
        import tomllib
    except ModuleNotFoundError:  # 3.10 backport, same spelling as the sibling gates
        import tomli as tomllib
    return tomllib


def pinned_nightly():
    """The channel `tools/rust-toolchain.toml` pins -- read, never restated."""
    doc = _toml().loads(
        (ROOT / "tools" / "rust-toolchain.toml").read_text(encoding="utf8")
    )
    return doc["toolchain"]["channel"]


def host_uncheckable():
    out = subprocess.run(
        ["bash", str(ROOT / "scripts" / "build" / "embedded-only-members.sh")],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    return out.split()


def target_dir():
    base = os.environ.get("CARGO_TARGET_DIR")
    base = Path(base) if base else ROOT / "target"
    if not base.is_absolute():
        base = ROOT / base
    # Its own directory: a different rustc shares no fingerprints with the
    # stable passes anyway, and keeping the units apart keeps the reach read
    # about THIS toolchain's build alone.
    return base / "nightly-clippy"


def preflight(channel):
    """Red, never a skip, when the pinned nightly cannot run clippy."""
    try:
        ok = (
            subprocess.run(
                ["rustup", "run", channel, "cargo", "clippy", "--version"],
                cwd=ROOT,
                capture_output=True,
                text=True,
            ).returncode
            == 0
        )
    except FileNotFoundError:
        ok = False
    if ok:
        return True
    print(
        f"nightly-clippy: the pinned nightly `{channel}` (tools/rust-toolchain.toml) "
        "cannot run `cargo clippy` here.\n"
        "  on an image or a workstation: bash scripts/lib/install-rust-toolchains.sh\n"
        "    (installs every channel config/rust-toolchains.txt lists, components included)\n"
        "  on a self-hosted runner: just runner-bootstrap <labels>\n"
        "    (its toolchains live in the runner's rustup volume, which nothing else fills)",
        file=sys.stderr,
    )
    return False


def pass_args(args, excl):
    out = []
    for a in args:
        if a == "{host_uncheckable}":
            out += excl
        else:
            out.append(a)
    return out


def dep_info_for(filename):
    """The `.d` rustc wrote beside an artifact: same directory, same hash."""
    p = Path(filename)
    # `deps/libfoo-<hash>.rmeta` carries the hash in its name; a build script's
    # artifact is the bare `build/<pkg>-<hash>/build-script-build`, whose hash
    # is the directory's.
    for name in (p.name.split(".")[0], p.parent.name):
        h = name.rsplit("-", 1)[-1]
        if "-" in name and len(h) == 16 and all(c in "0123456789abcdef" for c in h):
            # A directory that is missing or unreadable holds no dep-info we
            # can use; `Path.glob` raises on the latter (#7624).
            try:
                return sorted(p.parent.glob(f"*-{h}.d"))
            except OSError:
                return []
    return []


def read_dep_info(path, out):
    """Every source path a `.d` names, made repo-relative."""
    try:
        text = path.read_text(encoding="utf8", errors="replace")
    except OSError:
        return
    for line in text.splitlines():
        if ":" not in line:
            continue
        _, _, deps = line.partition(": ")
        for dep in deps.replace("\\ ", "\0").split():
            dep = dep.replace("\0", " ")
            if not dep.endswith(".rs"):
                continue
            q = Path(dep)
            if not q.is_absolute():
                q = ROOT / q
            try:
                out.add(q.resolve().relative_to(ROOT).as_posix())
            except ValueError:
                pass  # outside the checkout: a dependency's source


def run_passes(channel, excl, tdir):
    """Run every pass; return (failed pass names, reached repo-relative files)."""
    reached = set()
    failed = []
    for name, args in PASSES:
        cmd = [
            "cargo",
            f"+{channel}",
            "clippy",
            "--quiet",
            "--message-format=json-render-diagnostics",
            "--target-dir",
            str(tdir),
            *pass_args(args, excl),
            "--",
            "-D",
            "warnings",
        ]
        proc = subprocess.Popen(cmd, cwd=ROOT, stdout=subprocess.PIPE, text=True)
        assert proc.stdout is not None
        for line in proc.stdout:
            try:
                msg = json.loads(line)
            except ValueError:
                continue
            if msg.get("reason") != "compiler-artifact":
                continue
            for f in msg.get("filenames") or []:
                for d in dep_info_for(f):
                    read_dep_info(d, reached)
        if proc.wait() != 0:
            failed.append(name)
            shown = " ".join(a for a in pass_args(args, excl))
            print(
                f"nightly-clippy: pass `{name}` failed. Reproduce:\n"
                f"  cargo +{channel} clippy {shown} -- -D warnings",
                file=sys.stderr,
            )
    return failed, reached


def member_dirs(excl):
    out = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    skip = {
        excl[i + 1]
        for i, a in enumerate(excl)
        if a == "--exclude" and i + 1 < len(excl)
    }
    return sorted(
        Path(p["manifest_path"]).parent
        for p in json.loads(out)["packages"]
        if p["name"] not in skip
    )


def universe(members):
    """Tracked `.rs` files whose nearest `Cargo.toml` is a member's manifest."""
    files = set()
    for m in members:
        rel = m.relative_to(ROOT).as_posix()
        listed = subprocess.run(
            ["git", "ls-files", "-z", "--", rel],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=True,
        ).stdout.split("\0")
        for f in listed:
            if not f.endswith(".rs"):
                continue
            d = (ROOT / f).parent
            while d != ROOT and not (d / "Cargo.toml").is_file():
                d = d.parent
            if d.resolve() == m.resolve():
                files.add(f)
    return files


def load_baseline(path=BASELINE):
    """{file: reason} from `<path>  # <reason>` lines."""
    out = {}
    if not path.is_file():
        return out
    for raw in path.read_text(encoding="utf8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        f, _, reason = line.partition("#")
        out[f.strip()] = reason.strip()
    return out


def diff(unreached, scope, baseline):
    """(new, stale, unexplained): unlisted misses, listed lines no longer true,
    listed lines with no reason."""
    new = sorted(unreached - set(baseline))
    stale = sorted(f for f in baseline if f in scope and f not in unreached)
    stale += sorted(f for f in baseline if f not in scope)
    unexplained = sorted(
        f for f, r in baseline.items() if not r or r.startswith("TODO")
    )
    return new, stale, unexplained


def write_baseline(unreached, baseline):
    lines = [
        "# Files no pass of scripts/nightly-clippy.py reaches: linted under the pinned",
        "# nightly only by the scheduled feature sweep. One per line, with a reason.",
        "# Regenerate with `python3 scripts/nightly-clippy.py --write-baseline`, then",
        "# write the reason for any new line; `--check` refuses a TODO.",
        "",
    ]
    for f in sorted(unreached):
        lines.append(
            f"{f}  # {baseline.get(f) or 'TODO: say which feature or cfg gates it'}"
        )
    BASELINE.write_text("\n".join(lines) + "\n", encoding="utf8")


def self_test(quiet=False):
    scope = {"a.rs", "b.rs", "c.rs", "d.rs"}
    unreached = {"a.rs", "b.rs"}
    baseline = {
        "a.rs": "embedded only",
        "c.rs": "was gated",
        "gone.rs": "deleted",
        "b.rs": "TODO: x",
    }
    new, stale, unexplained = diff(unreached, scope, baseline)
    assert new == [], new
    assert stale == ["c.rs", "gone.rs"], stale
    assert unexplained == ["b.rs"], unexplained
    new, _, _ = diff({"a.rs", "d.rs"}, scope, {"a.rs": "r"})
    assert new == ["d.rs"], new
    # #7624: paths under a directory this test makes, never a fixed absolute
    # path -- `/nonexistent` is `nobody`'s home on Debian/Ubuntu, and where it
    # exists (mode 700) globbing under it raised PermissionError.
    with tempfile.TemporaryDirectory() as tmp:
        deps = Path(tmp) / "deps"
        art = "libfoo-0123456789abcdef.rmeta"
        assert dep_info_for(str(deps / art)) == [], "a missing directory"
        deps.mkdir()
        (deps / "foo-0123456789abcdef.d").write_text("", encoding="utf8")
        (deps / "foo-fedcba9876543210.d").write_text("", encoding="utf8")
        assert dep_info_for(str(deps / art)) == [deps / "foo-0123456789abcdef.d"]
        # The 142 shape: a missing directory under one we may not search.
        # Searching it raises PermissionError, not FileNotFoundError, so the
        # check fails before glob reads anything. Root may search it anyway.
        locked = Path(tmp) / "locked"
        locked.mkdir()
        locked.chmod(0)
        try:
            assert dep_info_for(str(locked / "deps" / art)) == []
        finally:
            locked.chmod(0o700)
    assert pass_args(["{host_uncheckable}", "-p"], ["--exclude", "x"]) == [
        "--exclude",
        "x",
        "-p",
    ]
    if not quiet:
        print("nightly-clippy self-test: ok")


def main():
    ap = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument(
        "--check", action="store_true", help="fail on reach drift against the baseline"
    )
    mode.add_argument(
        "--write-baseline", action="store_true", help="rewrite the unreached list"
    )
    mode.add_argument(
        "--list", action="store_true", help="print the passes, run nothing"
    )
    mode.add_argument(
        "--self-test", action="store_true", help="run the diff controls only"
    )
    a = ap.parse_args()

    if a.self_test:
        self_test()
        return 0
    # The negative controls run on every path, so they cannot decay unrun.
    self_test(quiet=True)
    channel = pinned_nightly()
    excl = host_uncheckable()
    if a.list:
        for name, args in PASSES:
            print(
                f"{name}: cargo +{channel} clippy {' '.join(pass_args(args, excl))} -- -D warnings"
            )
        return 0
    if not preflight(channel):
        return 1

    failed, reached = run_passes(channel, excl, target_dir())
    if failed:
        print(
            f"nightly-clippy: {len(failed)} pass(es) failed ({', '.join(failed)}); reach "
            "not measured, since a failed crate compiles none of its dependents",
            file=sys.stderr,
        )
        return 1

    scope = universe(member_dirs(excl))
    unreached = scope - reached
    baseline = load_baseline()
    print(
        f"nightly-clippy: {len(PASSES)} passes clean under {channel}; reach "
        f"{len(scope) - len(unreached)}/{len(scope)} host-member sources, "
        f"{len(unreached)} reachable only by the scheduled feature sweep"
    )
    if a.write_baseline:
        write_baseline(unreached, baseline)
        print(f"nightly-clippy: wrote {BASELINE.relative_to(ROOT)}")
        return 0
    new, stale, unexplained = diff(unreached, scope, baseline)
    for f in new:
        print(
            f"  UNREACHED {f}: no pass compiles it -- add a pass (PASSES) whose "
            f"features reach it, or list it in {BASELINE.relative_to(ROOT)} with a reason"
        )
    for f in stale:
        print(
            f"  STALE     {f}: listed as unreached, but a pass reaches it or it is gone -- drop the line"
        )
    for f in unexplained:
        print(f"  NO REASON {f}: say which feature or cfg gates it")
    if a.check and (new or stale or unexplained):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
