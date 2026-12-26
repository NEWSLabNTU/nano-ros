#!/usr/bin/env python3
"""Write, or check, every in-tree board package's examples (phase-577 W7).

Each board key gets the template's talker/listener pair (RFC-0135 D7). An
example's content is exactly what `nros new <name> --board <key> --template
<name>` writes, so a template change is one regeneration here rather than an
edit per board. The examples are committed because a user copies them from an
installed package, where no scaffold has run.

Where they go and how they are named (phase-577 W7, "The shape of a board
example"):

  <descriptor dir>/examples/talker/     and  .../listener/
  <descriptor dir>/examples/talker-<key>/ ...  when the descriptor file holds
                                               several [[board]] entries

Which board an example is for is NOT recorded here: `nros board show` reads it
from the example's own `system.toml` (`[image.<id>] board`). This script only
writes the files that say it.

    python3 scripts/gen-board-examples.py               # refresh every committed example
    python3 scripts/gen-board-examples.py --key linux   # write one (repeatable)
    python3 scripts/gen-board-examples.py --check       # report drift, write nothing

`--check` is the gate `just check board-examples`, in two halves:

  coverage   every in-tree key has its pair, each for its board by the rule,
             except the keys still PENDING (a ratchet that reaches empty);
             needs no CLI;
  freshness  every committed example equals what `nros new` writes now; with
             no in-tree CLI, or a stale one, this half is NOT VERIFIED.
"""
from __future__ import annotations

import argparse
import filecmp
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/lib"))

import board_examples as bx  # noqa: E402  (the rule's one home)

ROLES = bx.ROLES
# Pinned, so the committed files do not depend on the host's sourced ROS.
ROS_EDITION = "humble"
FIXTURES = ROOT / "examples/fixtures.toml"

# The ratchet: in-tree keys whose pair has not landed yet (phase-577 W7 adds
# them by platform). A key here with its pair present, or a key not here
# without one, fails the gate; the list reaches empty with the last PR.
PENDING = {
    "nuttx", "nuttx-riscv", "qemu-cortex-a53", "rv-virt-threadx", "fvp-aemv8r-smp",
    # GitHub #7726 -- the ChibiOS board has no transport yet, so a talker has
    # nothing to publish over; its pair comes with the serial zenoh link
    # (#7694 step b).
    "nucleo-h753zi-chibios",
}

NAME = "board-examples"


def image_boards(example: Path) -> set[str]:
    """Every `[image.<id>] board` in the example's system.toml files."""
    return {board for board, _ in bx.images(example, ROOT).values()}


def descriptors() -> list[tuple[Path, list[str]]]:
    """Each descriptor directory and its board keys, in order."""
    out: dict[Path, list[str]] = {}
    for b in bx.boards(ROOT):
        out.setdefault(b.pkg, []).append(b.key)
    return sorted(out.items())


def example_dir(pkg: Path, role: str, key: str, several: bool) -> Path:
    return pkg / "examples" / (f"{role}-{key}" if several else role)


def coverage() -> list[str]:
    """The gate's first half: every key not PENDING has its pair, each for its
    board by the rule, and no PENDING key has one. Needs no CLI."""
    bad: list[str] = []
    seen: set[str] = set()
    for b in bx.boards(ROOT):
        seen.add(b.key)
        have = []
        for role in ROLES:
            d = bx.example_dir(b, role)
            rel = d.relative_to(ROOT)
            if d.is_dir() and not bx.holds_tracked_files(d, ROOT):
                # Build output from a checkout of another revision: not an
                # example, so not a verdict about this tree. Said, not hidden.
                print(f"{NAME}: note: {rel} holds no tracked file (left-over "
                      f"build output?); it is not an example", file=sys.stderr)
            if not d.is_dir() or not bx.holds_tracked_files(d, ROOT):
                if b.key not in PENDING:
                    bad.append(f"board `{b.key}` has no {role}: expected {rel}")
                continue
            have.append(role)
            if not image_boards(d) & b.names:
                bad.append(f"{rel} is not for board `{b.key}`: no [image.*] in its "
                           f"system.toml names it (it names {sorted(image_boards(d)) or 'none'})")
        if b.key in PENDING and have:
            bad.append(f"board `{b.key}` now has {' and '.join(have)}: remove it from "
                       f"PENDING in scripts/gen-board-examples.py")
    for k in sorted(PENDING - seen):
        bad.append(f"PENDING names `{k}`, which is not an in-tree board key")
    return bad + lanes()


def lanes() -> list[str]:
    """Every board with examples is placed: in exactly one of
    `[board_example_lanes]` (the lane that builds its fixture rows) and
    `[board_example_no_lane]` (why none does yet), and every key either table
    names is a board with examples. Both directions, so neither table can
    drift from the packages."""
    doc = tomllib.loads(FIXTURES.read_text())
    lane = doc.get("board_example_lanes", {})
    none = doc.get("board_example_no_lane", {})
    with_examples = {e.board.key for e in bx.examples(ROOT)}
    bad = []
    for k in sorted(set(lane) & set(none)):
        bad.append(f"examples/fixtures.toml places `{k}` in both [board_example_lanes] "
                   f"and [board_example_no_lane]")
    for k in sorted((set(lane) | set(none)) - with_examples):
        bad.append(f"examples/fixtures.toml names board `{k}`, which has no examples")
    for k in sorted(with_examples - set(lane) - set(none)):
        bad.append(f"board `{k}` has examples but examples/fixtures.toml does not say which "
                   f"lane builds them: add it to [board_example_lanes], or to "
                   f"[board_example_no_lane] with the reason")
    for k, why in sorted(none.items()):
        if not isinstance(why, str) or not why.strip():
            bad.append(f"[board_example_no_lane] `{k}` needs a reason")
    return bad


def language(cli: str, key: str) -> str:
    """The example's language: Rust where the board has a Rust entry, else C++
    (else C). Asked of the CLI (`nros board show --json`'s `entries`), which
    answers with the one check `nros new` refuses with (issue 3040), so the
    generator can never write a pairing the scaffold would refuse."""
    # GitHub #7130 -- asked once per board per run (each role scaffolds the
    # same board), through the shared cached call.
    from nros_cli_json import CliJsonError, cli_json

    try:
        doc = cli_json(["board", "show", key], cli=cli, workspace=ROOT, cwd=ROOT)
    except CliJsonError as e:
        sys.exit(f"gen-board-examples: `nros board show {key}` failed:\n{e.stderr}")
    entries = doc["item"].get("entries", [])
    for lang in ("rust", "cpp", "c"):
        if lang in entries:
            return lang
    sys.exit(f"gen-board-examples: board `{key}` has an entry for no node language")


def scaffold(cli: str, role: str, key: str, into: Path) -> Path:
    """The example as it is committed: `nros new <role> --board <key>
    --template <role> --lang <language(key)>`, then `nros configure`, keeping only the files the example's
    own `.gitignore` does not ignore. Returns that tree.

    Configured, because a build runs `nros configure`, which writes each message
    dependency into the node's tracked `Cargo.toml` as a `# nros-managed` row;
    an unconfigured example would be dirtied by its first build, and the in-tree
    workspaces commit those rows too. Both the generator and the freshness half
    compare against THIS tree, so they cannot disagree."""
    from git_hook_env import nros_clear_inherited_git_env

    env = {k: v for k, v in os.environ.items() if k != "ROS_DISTRO"}
    env["NROS_WORKSPACE_ROOT"] = str(ROOT)
    # The `git ls-files` below runs in a temp tree, never in this checkout,
    # even when a hook's GIT_DIR is inherited (issue 0986).
    env = nros_clear_inherited_git_env(env)
    # `nros new` names the package's maintainer from `git config user.*`.
    # Hide the global and system config so the example says the scaffold's
    # placeholder on every host: otherwise it held whoever regenerated it,
    # their email included, and read as STALE on every other host that has
    # a git identity.
    env["GIT_CONFIG_GLOBAL"] = os.devnull
    env["GIT_CONFIG_NOSYSTEM"] = "1"
    # `--no-metadata` and `--no-provider-index` (#6223): the source-metadata
    # refresh compiles a host probe per node package, and the provider index is
    # a cache for later commands. Neither writes a file an example tracks (the
    # check compares tracked files only, and still matches all 28), but the
    # probe compiles were this gate's whole cost on a cold runner: 68 s of CPU
    # against 9.7 s without them, measured, and 212.8 s on the scheduled
    # tier-1 runner, which refused the fast line over it.
    steps = [
        ([cli, "new", role, "--board", key, "--template", role, "--ros-edition", ROS_EDITION,
          "--lang", language(cli, key)],
         into),
        ([cli, "configure", "--no-metadata", "--no-provider-index"], into / role),
    ]
    for argv, cwd in steps:
        r = subprocess.run(argv, cwd=cwd, env=env, capture_output=True, text=True)
        if r.returncode != 0:
            sys.exit(f"gen-board-examples: `nros {argv[1]}` for {role} on {key} failed:\n{r.stderr}")
    work = into / role
    r = subprocess.run(["git", "init", "-q"], cwd=work, env=env, capture_output=True, text=True)
    if r.returncode != 0:
        sys.exit(f"gen-board-examples: git init in {work}: {r.stderr}")
    r = subprocess.run(["git", "ls-files", "-o", "--exclude-standard", "-z"],
                       cwd=work, env=env, capture_output=True, text=True, check=True)
    source = into / f"{role}-source"
    for rel in sorted(p for p in r.stdout.split("\0") if p):
        (source / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(work / rel, source / rel)
    return source


def tree_diff(a: Path, b: Path) -> list[str]:
    """Paths that differ between two trees (missing on either side or unequal)."""
    from tracked import tracked

    def files(d: Path) -> set[str]:
        # The committed side through the index; the scaffold's temp tree is
        # outside the repo, where `tracked` reads the (small) directory.
        return {str(p.relative_to(d)) for p in tracked(d)}
    fa, fb = files(a), files(b)
    out = sorted(f"only in the committed example: {p}" for p in fa - fb)
    out += sorted(f"missing from the committed example: {p}" for p in fb - fa)
    out += sorted(f"differs: {p}" for p in fa & fb
                  if not filecmp.cmp(a / p, b / p, shallow=False))
    return out


def self_test() -> None:
    """The two halves' comparisons on trees built here (run on every --check)."""
    with tempfile.TemporaryDirectory(prefix="nros-board-examples-selftest-") as t:
        a, b = Path(t) / "a", Path(t) / "b"
        for d in (a, b):
            (d / "src/x_bringup").mkdir(parents=True)
            (d / "src/x_bringup/system.toml").write_text(
                '[system]\nname = "x"\n[image.one]\nboard = "my-board"\n')
        (a / "build/y").mkdir(parents=True)
        (a / "build/y/system.toml").write_text('[image.z]\nboard = "stale"\n')
        assert image_boards(a) == {"my-board"}, image_boards(a)
        assert tree_diff(a, b) == ["only in the committed example: build/y/system.toml"], \
            tree_diff(a, b)
        (b / "extra").write_text("x")
        (a / "src/x_bringup/system.toml").write_text("[system]\n")
        got = tree_diff(a, b)
        assert "missing from the committed example: extra" in got, got
        assert "differs: src/x_bringup/system.toml" in got, got
        assert image_boards(a) == set(), image_boards(a)

    # An example directory holding only UNTRACKED files is not an example.
    from git_hook_env import nros_clear_inherited_git_env

    saved = dict(os.environ)
    nros_clear_inherited_git_env()  # never the caller's repository (issue 0986)
    try:
        with tempfile.TemporaryDirectory(prefix="nros-board-examples-selftest-") as t:
            repo = Path(t)
            subprocess.run(["git", "init", "-q", str(repo)], check=True)
            for name in ("talker", "residue"):
                (repo / name / "src/x_bringup").mkdir(parents=True)
                (repo / name / "src/x_bringup/system.toml").write_text(
                    '[image.one]\nboard = "my-board"\n')
            subprocess.run(["git", "-C", str(repo), "add", "talker"], check=True)
            assert bx.holds_tracked_files(repo / "talker", repo)
            assert not bx.holds_tracked_files(repo / "residue", repo)
    finally:
        os.environ.clear()
        os.environ.update(saved)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--check", action="store_true",
                    help="compare the committed examples with the scaffold; write nothing")
    ap.add_argument("--key", action="append", default=[],
                    help="only this board key (repeatable)")
    args = ap.parse_args()

    if args.check:
        self_test()
        bad = coverage()
        if bad:
            print("gen-board-examples: board examples missing or misplaced:")
            for b in bad:
                print(f"  {b}")
            print("Write a key's pair with: python3 scripts/gen-board-examples.py --key <key>")
            return 1

    from source_locate import nros_cli_bin
    cli = nros_cli_bin(checkout_only=True)
    why = None if cli else "no in-tree nros CLI (`just setup-cli`, or NROS_CLI)"
    if cli:
        # A stale binary scaffolds what an older template wrote; refuse, as
        # gen-cli-reference does, rather than commit (or pass) yesterday's files.
        r = subprocess.run([cli, "source-stamp"], capture_output=True, text=True, cwd=ROOT)
        if r.returncode != 0:
            why = ("the in-tree nros CLI is stale against its sources "
                   f"({(r.stdout + r.stderr).strip()}); rebuild it with `just setup-cli`")
    if why:
        if not args.check:
            sys.exit(f"gen-board-examples: {why}")
        import check_skip

        return check_skip.unverified(
            NAME, f"{why}, so the committed board examples are unread against `nros new`")

    wanted = set(args.key)
    known = {k for _, keys in descriptors() for k in keys}
    if wanted - known:
        sys.exit(f"gen-board-examples: not an in-tree board key: {', '.join(sorted(wanted - known))}")

    drift: list[str] = []
    checked = written = 0
    with tempfile.TemporaryDirectory(prefix="nros-board-examples-") as tmp:
        for pkg, keys in descriptors():
            several = len(keys) > 1
            for key in keys:
                if wanted and key not in wanted:
                    continue
                for role in ROLES:
                    dest = example_dir(pkg, role, key, several)
                    # With no `--key`, both modes read the committed set: a
                    # refresh rewrites the examples a board ships, and adds
                    # none. A board's first pair is `--key <key>`.
                    if not wanted and not dest.exists():
                        continue
                    work = Path(tmp) / f"{key}-{role}"
                    work.mkdir()
                    fresh = scaffold(cli, role, key, work)
                    rel = dest.relative_to(ROOT)
                    if args.check:
                        checked += 1
                        drift += [f"{rel}: {d}" for d in tree_diff(dest, fresh)]
                    else:
                        if dest.exists():
                            shutil.rmtree(dest)
                        dest.parent.mkdir(parents=True, exist_ok=True)
                        shutil.copytree(fresh, dest)
                        written += 1
                        print(f"wrote {rel}")
    if args.check:
        if drift:
            print("gen-board-examples: STALE — committed examples differ from `nros new`:")
            for d in drift:
                print(f"  {d}")
            print("Regenerate with: python3 scripts/gen-board-examples.py, and commit.")
            return 1
        print(f"gen-board-examples: {checked} example(s) match the scaffold")
        return 0
    print(f"gen-board-examples: wrote {written} example(s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
