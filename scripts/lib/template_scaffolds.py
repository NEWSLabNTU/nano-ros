#!/usr/bin/env python3
"""The stock-template scaffolds the fixture lanes build (issue 2837).

`nros new <name> --template <role> --lang <lang> --rmw <rmw> --board <board>`
writes a project a user's first `nros build` compiles. Nothing built those
projects on a merge, so a stock template could break on a board unseen. This
is the ONE reader of which scaffolds are built, derived, never listed:

- **floor**  every template image of the stack-floor table
  (`config/stack-floors.toml`: any row, `[[observed]]` or `[[drift]]`, whose
  `image = "<role>/<lang>/<rmw>@<board>"` names a stock role);
- **book**   every `nros new … --board <b>` a book chapter shows a reader
  (tracked `book/src/**/*.md`), with the flags it states and `nros new`'s
  defaults for the rest (`--template talker --lang rust --rmw zenoh`);
- **host**   every role × language on the host board, `linux`, so each
  template compiles at least once.

Roles are the role templates' own files
(`packages/cli/cargo-nano-ros/templates/roles/rust/<role>.rs`) and languages
their directories, so a new template is built with no edit here.

A scaffold that cannot build is REFUSED in
`config/template-scaffold-refusals.toml` with its reason and an issue, never
skipped quietly: `refusals()` reads it, and every consumer reports a refused
scaffold as not built, naming why.

    python3 scripts/lib/template_scaffolds.py --list       # key and source per line
    python3 scripts/lib/template_scaffolds.py --self-test
    python3 scripts/lib/template_scaffolds.py --check      # the gate rule `template-scaffolds` of `just check fixture-lint`

`--check` holds the refusal list to the set both ways: every scaffold has a
lane (`[board_example_lanes]` in examples/fixtures.toml) or a refusal, and
every refusal names a scaffold the set still derives, so a stale entry fails
instead of hiding nothing.
"""
from __future__ import annotations

import re
import shlex
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent))
from tracked import tracked  # noqa: E402

REPO = Path(__file__).resolve().parents[2]
ROLES_REL = "packages/cli/cargo-nano-ros/templates/roles"
FLOORS_REL = "config/stack-floors.toml"
REFUSALS_REL = "config/template-scaffold-refusals.toml"
BOOK_REL = "book/src"
HOST_BOARD = "linux"
# `nros new`'s own defaults for a board scaffold (`cmd/new.rs`).
DEFAULT_TEMPLATE = "talker"
DEFAULT_LANG = "rust"
DEFAULT_RMW = "zenoh"
FLOOR_IMAGE = re.compile(r"^([a-z][a-z-]*)/([a-z+]+)/([a-z]+)@([a-z0-9][a-z0-9_-]*)$")


@dataclass(frozen=True, order=True)
class Scaffold:
    role: str
    lang: str
    rmw: str
    board: str

    @property
    def key(self) -> str:
        return f"{self.role}/{self.lang}/{self.rmw}@{self.board}"


def roles(root: Path = REPO) -> list[str]:
    """Every stock role: the Rust role templates' file stems."""
    d = root / ROLES_REL / "rust"
    return sorted(p.stem for p in d.glob("*.rs"))


def langs(root: Path = REPO) -> list[str]:
    """Every scaffold language: the role-template directories."""
    return sorted(p.name for p in (root / ROLES_REL).iterdir() if p.is_dir())


def floor_scaffolds(root: Path = REPO) -> list[Scaffold]:
    """The template images of the stack-floor table."""
    doc = tomllib.loads((root / FLOORS_REL).read_text())
    known_roles, known_langs = set(roles(root)), set(langs(root))
    out = []
    rows = [r for v in doc.values() if isinstance(v, list) for r in v if isinstance(r, dict)]
    for row in rows:
        m = FLOOR_IMAGE.match(row.get("image", ""))
        if m and m[1] in known_roles and m[2] in known_langs:
            out.append(Scaffold(m[1], m[2], m[3], m[4]))
    return out


def _book_command(line: str) -> dict | None:
    """The flags of one `nros new … --board` command, or None when the line is
    not a board scaffold a reader can copy (a placeholder, `--image`)."""
    try:
        words = shlex.split(line.split("#")[0])
    except ValueError:
        return None
    if words[:2] != ["nros", "new"]:
        return None
    flags: dict[str, str] = {}
    positional = []
    it = iter(words[2:])
    for w in it:
        if w.startswith("--"):
            flags[w[2:]] = next(it, "")
        else:
            positional.append(w)
    if "board" not in flags or "image" in flags or not positional:
        return None
    if any("<" in w or ">" in w for w in [*positional, *flags.values()]):
        return None
    return flags


def book_scaffolds(root: Path = REPO) -> list[Scaffold]:
    """Every board scaffold a book chapter shows, with `nros new`'s defaults."""
    out = []
    for md in tracked(root / BOOK_REL, suffix=".md", repo=root):
        for raw in md.read_text().splitlines():
            for frag in re.findall(r"nros new [^`\n]*", raw):
                flags = _book_command(frag.strip())
                if flags is None:
                    continue
                out.append(
                    Scaffold(
                        flags.get("template", DEFAULT_TEMPLATE),
                        flags.get("lang", DEFAULT_LANG),
                        flags.get("rmw", DEFAULT_RMW),
                        flags["board"],
                    )
                )
    return out


def host_scaffolds(root: Path = REPO) -> list[Scaffold]:
    """Every role × language on the host board."""
    return [Scaffold(r, l, DEFAULT_RMW, HOST_BOARD) for r in roles(root) for l in langs(root)]


def scaffolds(root: Path = REPO) -> dict[Scaffold, list[str]]:
    """Every scaffold, each with the sources that ask for it."""
    out: dict[Scaffold, list[str]] = {}
    for source, found in (
        ("floor", floor_scaffolds(root)),
        ("book", book_scaffolds(root)),
        ("host", host_scaffolds(root)),
    ):
        for s in found:
            out.setdefault(s, [])
            if source not in out[s]:
                out[s].append(source)
    return dict(sorted(out.items()))


def refusals(root: Path = REPO) -> dict[str, dict]:
    """`key -> {reason, issue}` for every scaffold that cannot build."""
    p = root / REFUSALS_REL
    if not p.exists():
        return {}
    doc = tomllib.loads(p.read_text())
    out = {}
    for r in doc.get("refusal", []):
        for field in ("scaffold", "reason", "issue"):
            if not r.get(field):
                raise SystemExit(f"{REFUSALS_REL}: a [[refusal]] states no `{field}`: {r}")
        out[r["scaffold"]] = r
    return out


# The image id `nros new --board <b>` writes, `[image.<id>]`: the board's
# platform as a deploy word. The CLI's own rule is `PlatformKind::cmake_deploy`
# (`orchestration/board_descriptor.rs`); a drift fails the row's first build
# loudly (`nros build` refuses an image the scaffold did not declare).
DEPLOY_WORD = {
    "posix": "linux",
    "freertos": "freertos",
    "bare-metal": "baremetal",
    "nuttx": "nuttx",
    "zephyr": "zephyr",
    "threadx-linux": "threadx",
    "threadx-riscv64": "threadx",
}


@dataclass(frozen=True)
class CatalogBoard:
    key: str  # the name `nros new --board` resolves uniquely (board_examples)
    platform: str  # the descriptor's `platform`
    image: str  # the image id `nros new` gives it


def catalog(root: Path = REPO) -> dict[str, CatalogBoard]:
    """Every in-tree board, by each of its names."""
    import board_examples as _bx

    platforms: dict[frozenset, str] = {}
    for f in tracked(root / "packages/boards", name="nros-board.toml", repo=root):
        if "examples" in f.relative_to(root / "packages/boards").parts:
            continue
        for b in tomllib.loads(f.read_text()).get("board", []):
            if b.get("names"):
                platforms[frozenset(b["names"])] = b.get("platform", "")
    out = {}
    for b in _bx.boards(root):
        plat = platforms.get(b.names, "")
        entry = CatalogBoard(b.key, plat, DEPLOY_WORD.get(plat, ""))
        for n in b.names:
            out[n] = entry
    return out


def row_name(s: Scaffold) -> str:
    """The scaffold's project name: a valid ROS package-name stem."""
    return "s_" + re.sub(r"[^a-z0-9]+", "_", f"{s.role}_{s.lang}_{s.rmw}_{s.board}").strip("_")


def problems(root: Path = REPO) -> list[str]:
    """What `--check` refuses: a scaffold neither built nor refused, a refusal
    of a scaffold the set no longer derives."""
    import fixture_rows

    lanes = fixture_rows.load_manifest(root / "examples/fixtures.toml").get(
        "board_example_lanes", {}
    )
    found = scaffolds(root)
    keys = {s.key for s in found}
    refused = refusals(root)
    cat = catalog(root)
    out = []
    for s in found:
        if s.key in refused:
            continue
        board = cat.get(s.board)
        if board is None:
            out.append(f"{s.key}: `{s.board}` is not a board in the catalog; refuse it with the reason")
        elif not lanes.get(board.key):
            out.append(f"{s.key}: no lane builds board `{board.key}`; map it in [board_example_lanes] or refuse it")
        elif not board.image:
            out.append(f"{s.key}: no image id for platform `{board.platform}` (DEPLOY_WORD)")
    for key in sorted(set(refused) - keys):
        out.append(f"{REFUSALS_REL}: `{key}` is refused, but no source asks for it any more; delete the entry")
    return out


def _self_test() -> None:
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        import subprocess

        from git_hook_env import nros_clear_inherited_git_env

        env = nros_clear_inherited_git_env(dict(__import__("os").environ))
        subprocess.run(["git", "init", "-q", str(root)], check=True, env=env)
        roles_dir = root / ROLES_REL
        for lang in ("rust", "c", "cpp"):
            (roles_dir / lang).mkdir(parents=True)
        for role in ("talker", "server"):
            (roles_dir / "rust" / f"{role}.rs").write_text("")
        (root / "config").mkdir()
        (root / FLOORS_REL).write_text(
            '[[observed]]\nimage = "talker/rust/zenoh@nucleo-f767zi-zephyr"\n'
            '[[observed]]\nimage = "qemu_bsp_talker_bringup@mps2-an385-baremetal"\n'
            '[[drift]]\nimage = "server/c/zenoh@mps2-an385-freertos"\n'
        )
        book = root / BOOK_REL
        book.mkdir(parents=True)
        (book / "ch.md").write_text(
            "```console\n"
            "$ nros new a_ws --board mps2-an385-freertos --template talker --lang c\n"
            "$ nros new b_ws --board linux --rmw cyclonedds\n"
            "$ nros new <ws> --board <board>\n"
            "$ nros new --image freertos --board mps2-an385-freertos\n"
            "```\n"
        )
        subprocess.run(["git", "-C", str(root), "add", "-A"], check=True, env=env)
        got = {s.key: src for s, src in scaffolds(root).items()}
        want = {
            "talker/rust/zenoh@nucleo-f767zi-zephyr": ["floor"],
            "talker/c/zenoh@mps2-an385-freertos": ["book"],
            "server/c/zenoh@mps2-an385-freertos": ["floor"],
            "talker/rust/cyclonedds@linux": ["book"],
            "talker/rust/zenoh@linux": ["host"],
            "talker/c/zenoh@linux": ["host"],
            "talker/cpp/zenoh@linux": ["host"],
            "server/rust/zenoh@linux": ["host"],
            "server/c/zenoh@linux": ["host"],
            "server/cpp/zenoh@linux": ["host"],
        }
        assert got == want, f"self-test: got {got}"
        assert row_name(Scaffold("action-server", "cpp", "zenoh", "mps2-an385-freertos")) == (
            "s_action_server_cpp_zenoh_mps2_an385_freertos"
        )
        (root / REFUSALS_REL).write_text('[[refusal]]\nscaffold = "x"\nreason = "y"\n')
        try:
            refusals(root)
        except SystemExit as e:
            assert "issue" in str(e), e
        else:
            raise AssertionError("a refusal with no issue was accepted")
    print("template_scaffolds: self-test OK")


def main(argv: list[str]) -> int:
    if argv == ["--self-test"]:
        _self_test()
        return 0
    if argv == ["--check"]:
        _self_test()
        found = problems()
        for p in found:
            print(f"template-scaffolds: {p}", file=sys.stderr)
        if found:
            return 1
        print(f"template-scaffolds: OK -- {len(scaffolds())} scaffold(s), each built by a lane or refused")
        return 0
    if argv == ["--list"]:
        refused = refusals()
        for s, sources in scaffolds().items():
            state = f"REFUSED ({refused[s.key]['reason']})" if s.key in refused else ""
            print(f"{s.key}\t{','.join(sources)}\t{state}".rstrip())
        return 0
    print("usage: template_scaffolds.py --list | --check | --self-test", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
