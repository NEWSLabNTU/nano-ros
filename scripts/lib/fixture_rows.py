"""The rows of `examples/fixtures.toml`, as every reader must see them.

Since phase-577 W7 the manifest is not the whole set of rows: each board
package's examples become `[[workspace_fixture]]` rows DERIVED from the
packages (`fixtures-manifest.py`'s `board_example_rows`), routed to a lane by
`[board_example_lanes]`. A reader that parses the file itself sees none of
them, so a board example's row "does not exist" for it (re-cut 6's tier 2
nightly red). `check-fixture-row-readers` refuses such a reader.

`load_manifest(path)` returns the parsed document with the derived rows
appended to `workspace_fixture`, so a reader that indexes the document by
table keeps its shape. It does not fill derived FIELDS (a generated cmake
image's `build_subdir` asks the CLI); a reader that needs those asks
`fixtures-manifest.py` (`row`, `coords`).
"""

from __future__ import annotations

import importlib.util
import sys
try:
    import tomllib
except ModuleNotFoundError:  # Python 3.10
    import tomli as tomllib
from pathlib import Path

_MANIFEST_SCRIPT = Path(__file__).resolve().parents[1] / "build" / "fixtures-manifest.py"


def _fixtures_manifest():
    """`fixtures-manifest.py`, loaded once (hyphenated filename, so importlib)."""
    mod = sys.modules.get("_nros_fixtures_manifest")
    if mod is None:
        spec = importlib.util.spec_from_file_location("_nros_fixtures_manifest", _MANIFEST_SCRIPT)
        mod = importlib.util.module_from_spec(spec)
        sys.modules["_nros_fixtures_manifest"] = mod
        spec.loader.exec_module(mod)
    return mod


def load_manifest(path) -> dict:
    """The manifest at `path`, its derived board-example rows included."""
    path = Path(path)
    with open(path, "rb") as fh:
        doc = tomllib.load(fh)
    derived = _fixtures_manifest().board_example_rows(path, doc)
    if derived:
        doc["workspace_fixture"] = list(doc.get("workspace_fixture", [])) + derived
    return doc


def loads_manifest(text: str, path) -> dict:
    """[`load_manifest`] over already-read `text` (its derivation reads `path`'s
    checkout for the board packages)."""
    doc = tomllib.loads(text)
    derived = _fixtures_manifest().board_example_rows(Path(path), doc)
    if derived:
        doc["workspace_fixture"] = list(doc.get("workspace_fixture", [])) + derived
    return doc
