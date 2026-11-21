"""The one Python reader of `config-exemptions.toml` (RFC-0140 D7, phase-581 W16).

`packages/tooling/nros-knob-catalog/config-exemptions.toml` lists every
configuration name that is NOT a registry row, each with its reason. One file,
three Python readers and one Rust one, all through this module or its Rust twin
(`nros_knob_catalog::exemptions`):

  - `check-hand-kept-config-lists` (RFC-0140 G4): the `kconfig`, `tenant`,
    `cmake` and `build-env` lists, held to the tree;
  - `check-config-reads-through-registry` (G3): the `read` list, an
    environment read that names something other than a row;
  - the naming lint (`config_names`, G1): a `kconfig` exemption is a hand
    Kconfig symbol that is structure, not a setting, so no owner word applies.
    This was `config-names.toml`'s own `[[framework]]` list until phase-581
    W16 merged it here; it repeated five of these symbols.

Entries are `[[exempt]]` (stays) or `[[pending]]` (classified a row, not yet
folded; the count is `pending_entries`, and it is 0 since phase-581 W9).
"""

from __future__ import annotations

from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

REPO = Path(__file__).resolve().parents[2]
PATH = REPO / "packages/tooling/nros-knob-catalog/config-exemptions.toml"
LISTS = ("kconfig", "tenant", "cmake", "build-env", "read")
KINDS = ("exempt", "pending")


def load(path: Path = PATH, text: str | None = None):
    """`(entries, problems)`: entries maps `(list, name)` to
    `{"kind": "exempt"|"pending", "reason": str}`; problems are sentences for
    a bad entry (unknown list, empty reason, listed twice) and a
    `pending_entries` that is not the count, or not zero."""
    doc = tomllib.loads(text if text is not None else path.read_text())
    problems = []
    entries = {}
    for kind in KINDS:
        for i, e in enumerate(doc.get(kind, [])):
            where = f"[[{kind}]] #{i + 1} ({e.get('name', '?')})"
            if e.get("list") not in LISTS:
                problems.append(f"{where}: `list` is one of {list(LISTS)}")
                continue
            if not isinstance(e.get("reason"), str) or not e["reason"].strip():
                problems.append(f"{where}: an entry with an empty reason fails -- say why "
                                "it is not a registry row")
            k = (e["list"], e.get("name"))
            if k in entries:
                problems.append(f"{where}: `{k[1]}` ({k[0]}) is listed twice")
            entries[k] = {"kind": kind, "reason": e.get("reason", "")}
    n_pending = sum(1 for v in entries.values() if v["kind"] == "pending")
    if doc.get("pending_entries") != n_pending:
        problems.append(f"`pending_entries = {doc.get('pending_entries')}` but the file holds "
                        f"{n_pending} [[pending]] entries; the number only goes down, so lower "
                        "it with every fold (a new name is a row or an exemption, never pending)")
    # phase-581 W9 ended at zero (RFC-0140 G4): the table stays so a later
    # campaign can classify before it folds, but the ceiling is now 0.
    if n_pending or doc.get("pending_entries", 0) != 0:
        problems.append(f"{n_pending} [[pending]] entries: the count reached zero with "
                        "phase-581 W9 and stays there -- fold the name into a row or "
                        "exempt it with a reason")
    return entries, problems


def names(lists=None, path: Path = PATH, text: str | None = None) -> set:
    """Exempted names (`[[exempt]]` only) of `lists`, or of every list."""
    entries, _ = load(path, text)
    return {n for (lst, n), e in entries.items()
            if e["kind"] == "exempt" and (lists is None or lst in lists)}


def reasons(lst: str, path: Path = PATH, text: str | None = None) -> dict:
    """`{name: reason}` of one list's `[[exempt]]` entries."""
    entries, _ = load(path, text)
    return {n: e["reason"] for (l, n), e in entries.items() if l == lst and e["kind"] == "exempt"}
