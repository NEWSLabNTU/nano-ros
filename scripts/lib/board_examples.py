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
import functools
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


@functools.lru_cache(maxsize=None)
def _board_tree(root: Path) -> tuple[Path, ...]:
    """Every tracked file under `packages/boards`, listed ONCE per process and
    root. Asking git per example and per question was 85 forks a manifest
    read, paid by every reader of the derived rows (each Rust test that loads
    the manifest among them)."""
    return tuple(tracked(root / BOARDS_REL, repo=root))


def _tracked_in(d: Path, root: Path, name: str | None = None) -> list[Path]:
    """`tracked(d, name=name, repo=root)`, answered from the one listing when
    `d` is under `packages/boards` (where every caller here asks)."""
    base = root / BOARDS_REL
    try:
        Path(d).relative_to(base)
    except ValueError:
        return tracked(d, name=name, repo=root)
    # A string prefix, not `d in f.parents`: that walks every parent of every
    # file per question and was most of a manifest read's CPU (85 questions
    # over ~5k files measured 1.2 s of 1.9 s), which a loaded 4-vCPU runner
    # stretched past a test's 60 s ceiling.
    d = Path(d)
    prefix = str(d) + "/"
    return [f for f in _board_tree(root)
            if (f == d or str(f).startswith(prefix))
            and (name is None or f.name == name)]


def node_lang(example: Path, bringup: str, root: Path = REPO) -> str:
    """The example's node language: a tracked `Cargo.toml` in a package of
    `src/` other than the bringup is Rust, else C/C++ (`cpp`)."""
    for f in _tracked_in(example / "src", root, name="Cargo.toml"):
        if f.parent != example / bringup:
            return "rust"
    return "cpp"


def boards(root: Path = REPO) -> list[Board]:
    """Every in-tree board, sorted by package path then declaration order.

    The key is the board's first name that no other board also claims, so
    `nros new --board <key>` resolves to this board: `threadx` is an alias on
    both ThreadX boards.

    Read once per process and root, like `_board_tree`: a manifest read asked
    13 times, re-parsing every descriptor each time (~290 TOML parses, about
    a third of every `fixtures-manifest.py` start). A fresh list each call;
    the `Board`s are frozen."""
    return list(_boards(Path(root)))


@functools.lru_cache(maxsize=None)
def _boards(root: Path) -> tuple[Board, ...]:
    entries: list[tuple[Path, list[str], int]] = []
    for f in sorted(_tracked_in(root / BOARDS_REL, root, name="nros-board.toml")):
        if "examples" in f.relative_to(root / BOARDS_REL).parts:
            continue
        found = [b["names"] for b in tomllib.loads(f.read_text()).get("board", [])
                 if b.get("names")]
        entries += [(f.parent, names, len(found)) for names in found]
    claims: dict[str, int] = {}
    for _, names, _ in entries:
        for n in names:
            claims[n] = claims.get(n, 0) + 1
    return tuple(
        Board(pkg, next((n for n in names if claims[n] == 1), names[0]),
              frozenset(names), count > 1)
        for pkg, names, count in entries
    )


def holds_tracked_files(d: Path, root: Path = REPO) -> bool:
    """Does `d` hold a file this repository tracks? An example is committed
    files; a directory with none (the build output a checkout of another
    revision left behind) is not one, whatever its `system.toml` says."""
    return bool(_tracked_in(d, root))


def index_board_name(board: Board, index_boards) -> str | None:
    """The name `nros-sdk-index.toml` gives this board's `[board.<name>]` row,
    or None when no row names it.

    GitHub #7221: a board's KEY is the first of its names no other board
    claims, which is right for `nros new --board <key>` and is not the index's
    name. The mps2-an385 FreeRTOS board's key is `freertos`, a word that is
    also the platform's name, while its index row is `mps2-an385-freertos`; a
    reader that looked the key up in the index found nothing and asked for a
    `nros setup` that had already succeeded. The key wins when the index has
    it; otherwise the one other name of the board the index has."""
    if board.key in index_boards:
        return board.key
    hits = sorted(n for n in board.names if n in index_boards)
    if len(hits) > 1:
        raise ValueError(f"board `{board.key}`: index rows {hits} all name it; "
                         "the index must name a board once")
    return hits[0] if hits else None


def index_board_name_self_test() -> None:
    def b(key, *names):
        return Board(Path("."), key, frozenset((key, *names)), False)
    index = {"mps2-an385-freertos": {}, "linux": {}, "a": {}, "b": {}}
    assert index_board_name(b("freertos", "mps2-an385-freertos"), index) == "mps2-an385-freertos", \
        "a board whose key is a platform word answers with its index name"
    assert index_board_name(b("linux"), index) == "linux", "the key wins when the index has it"
    assert index_board_name(b("ghost", "phantom"), index) is None, "no index row is None"
    try:
        index_board_name(b("k", "a", "b"), index)
    except ValueError:
        pass
    else:
        raise AssertionError("a board two index rows name was accepted")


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
    for f in _tracked_in(example, root, name="system.toml"):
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
