"""The in-tree board packages' examples: where they are and which board each is
for (phase-577 W7, RFC-0135 D7).

One home for the rule, read by `scripts/gen-board-examples.py` (which writes
the examples and gates them) and `scripts/build/fixtures-manifest.py` (which
derives a build row from each). The Rust side of the same rule is
`nros-cli-core/src/cmd/board_examples.rs` (`nros board show`, `nros new
--example`).

- An in-tree board package's examples are the directories under `examples/`
  beside its `nros-board.toml`.
- Each board key has a `talker` and a `listener`; a descriptor file with
  several `[[board]]` entries names them `<role>-<key>`.
- An example is FOR a board when one of its `system.toml` files has an
  `[image.<id>]` whose `board` is one of that board's names.
"""
from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

from tracked import tracked

REPO = Path(__file__).resolve().parents[2]
BOARDS_REL = "packages/boards"
ROLES = ("talker", "listener")
BUILD_OUTPUT = {"build", "install", "log", "target"}


@dataclass(frozen=True)
class Board:
    pkg: Path  # the descriptor directory (also the package root)
    key: str  # the first of its names that no other board claims
    names: frozenset[str]
    several: bool  # the descriptor file holds more than one [[board]]


@dataclass(frozen=True)
class Example:
    board: Board
    role: str
    dir: Path
    bringup: str  # relative to `dir`
    image: str  # the `[image.<id>]` naming the board
    lang: str  # "rust" or "cpp": its node package's build file decides


def node_lang(example: Path, bringup: str, root: Path = REPO) -> str:
    """The example's node language: a tracked `Cargo.toml` in a package of
    `src/` other than the bringup is Rust, else C/C++ (`cpp`)."""
    for f in tracked(example / "src", name="Cargo.toml", repo=root):
        if f.parent != example / bringup:
            return "rust"
    return "cpp"


def boards(root: Path = REPO) -> list[Board]:
    """Every in-tree board, sorted by package path then declaration order.

    The key is the board's first name that no other board also claims, so
    `nros new --board <key>` resolves to this board: `threadx` is an alias on
    both ThreadX boards."""
    entries: list[tuple[Path, list[str], int]] = []
    for f in sorted(tracked(root / BOARDS_REL, name="nros-board.toml", repo=root)):
        if "examples" in f.relative_to(root / BOARDS_REL).parts:
            continue
        found = [b["names"] for b in tomllib.loads(f.read_text()).get("board", [])
                 if b.get("names")]
        entries += [(f.parent, names, len(found)) for names in found]
    claims: dict[str, int] = {}
    for _, names, _ in entries:
        for n in names:
            claims[n] = claims.get(n, 0) + 1
    return [
        Board(pkg, next((n for n in names if claims[n] == 1), names[0]),
              frozenset(names), count > 1)
        for pkg, names, count in entries
    ]


def holds_tracked_files(d: Path, root: Path = REPO) -> bool:
    """Does `d` hold a file this repository tracks? An example is committed
    files; a directory with none (the build output a checkout of another
    revision left behind) is not one, whatever its `system.toml` says."""
    return any(True for _ in tracked(d, repo=root))


def zephyr_west_board(board: Board) -> str | None:
    """The board's `[board.zephyr] west_board`, the `-b` a west build takes,
    or None for a board that is not a Zephyr one."""
    for b in tomllib.loads((board.pkg / "nros-board.toml").read_text()).get("board", []):
        if board.key in b.get("names", []):
            return b.get("zephyr", {}).get("west_board")
    return None


def example_dir(board: Board, role: str) -> Path:
    name = f"{role}-{board.key}" if board.several else role
    return board.pkg / "examples" / name


def images(example: Path, root: Path = REPO) -> dict[str, tuple[str, str]]:
    """`{image id: (board, bringup dir relative to the example)}` over every
    tracked `system.toml` in the example, build output excluded."""
    out: dict[str, tuple[str, str]] = {}
    for f in tracked(example, name="system.toml", repo=root):
        rel = f.relative_to(example)
        if BUILD_OUTPUT & set(rel.parts):
            continue
        for iid, img in tomllib.loads(f.read_text()).get("image", {}).items():
            if isinstance(img, dict) and isinstance(img.get("board"), str):
                out[iid] = (img["board"], rel.parent.as_posix())
    return out


def examples(root: Path = REPO) -> list[Example]:
    """Every committed example that is for its board by the rule above."""
    out = []
    for b in boards(root):
        for role in ROLES:
            d = example_dir(b, role)
            if not d.is_dir() or not holds_tracked_files(d, root):
                continue
            for iid, (board, bringup) in sorted(images(d, root).items()):
                if board in b.names:
                    out.append(Example(b, role, d, bringup, iid, node_lang(d, bringup, root)))
                    break
    return out
