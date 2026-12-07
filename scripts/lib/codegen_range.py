#!/usr/bin/env python3
"""The codegen accepted range, read the way every reader reads it (issue 3148).

The range lives in `packages/core/nros-core/src/codegen_version.range`: one
line, exactly `<min> <max>`. Rust compiles `NROS_CODEGEN_VERSION_MIN` /
`NROS_CODEGEN_VERSION` from it (`parse_range` in `codegen_version.rs`), cmake
reads it with `nros_codegen_range_read`, the CLI's guard with the same Rust
`parse_range`. This is the Python and shell reader: the gates import it, and a
workflow runs it as a command. Nothing parses `codegen_version.rs` as text, with
ONE exception kept here, `legacy_rs_range`, for a commit cut before the range
file existed (the nightly's `git show <sha>:`); it is never used on a tree that
has the range file.

As a command:

    codegen_range.py <file|->             # prints `<min> <max>`
    codegen_range.py --legacy-rs <file|-> # the same, from an old codegen_version.rs

Exit 0 with the range; 2 when the file is malformed (refuse); 3 when it is
absent (not checked -- say so and continue). Every case is in the shared table
`packages/core/nros-core/tests/codegen_range_cases.tsv`.
"""

from __future__ import annotations

import os
import re
import sys

RANGE_FILE = os.path.join("packages", "core", "nros-core", "src", "codegen_version.range")
_SEPARATORS = " \t\r\n"
_U32_MAX = 2**32 - 1


def parse_range(text: str) -> tuple[int, int] | None:
    """`(min, max)`, or `None` when malformed: not exactly two unsigned decimal
    integers that fit a u32, separated by spaces, tabs, CRs and newlines, with
    min <= max. The rule of the Rust `parse_range`."""
    toks = []
    cur = ""
    for ch in text:
        if ch in _SEPARATORS:
            if cur:
                toks.append(cur)
                cur = ""
            continue
        if not ("0" <= ch <= "9"):
            return None
        cur += ch
    if cur:
        toks.append(cur)
    if len(toks) != 2:
        return None
    lo, hi = int(toks[0]), int(toks[1])
    if lo > _U32_MAX or hi > _U32_MAX or lo > hi:
        return None
    return lo, hi


def read_range(path: str | os.PathLike) -> tuple[str, tuple[int, int] | None]:
    """`("ok", (min, max))`, `("absent", None)` or `("malformed", None)`. A file
    that exists but cannot be read is malformed: it is the tree's own
    declaration, so it is refused rather than skipped."""
    if not os.path.exists(path):
        return "absent", None
    try:
        with open(path, encoding="utf-8") as f:
            text = f.read()
    except (OSError, UnicodeDecodeError):
        return "malformed", None
    rng = parse_range(text)
    return ("ok", rng) if rng else ("malformed", None)


def tree_range(root: str | os.PathLike) -> tuple[str, tuple[int, int] | None]:
    """`read_range` of a nano-ros tree's range file."""
    return read_range(os.path.join(root, RANGE_FILE))


def verdict(status: str, rng: tuple[int, int] | None, emitted: int | None) -> str:
    """The contract, one of the shared table's spellings: `unchecked-range`
    (absent), `malformed`, `unchecked-cli` (the CLI could not answer), `refuse`
    or `accept`. The range is judged before the CLI's answer."""
    if status == "absent":
        return "unchecked-range"
    if status != "ok" or rng is None:
        return "malformed"
    if emitted is None:
        return "unchecked-cli"
    return "accept" if rng[0] <= emitted <= rng[1] else "refuse"


# The one `.rs` text parse left, for a commit older than the range file. Never
# reached when the range file is readable.
_LEGACY = {
    name: re.compile(rf"^pub const {name}:[ \t]*u32[ \t]*=[ \t]*([0-9]+)[ \t]*;", re.M)
    for name in ("NROS_CODEGEN_VERSION", "NROS_CODEGEN_VERSION_MIN")
}


def legacy_rs_range(text: str) -> tuple[int, int] | None:
    """`(min, max)` out of a PRE-range-file `codegen_version.rs`, or `None`."""
    hi = _LEGACY["NROS_CODEGEN_VERSION"].search(text)
    lo = _LEGACY["NROS_CODEGEN_VERSION_MIN"].search(text)
    if not hi or not lo or int(lo.group(1)) > int(hi.group(1)):
        return None
    return int(lo.group(1)), int(hi.group(1))


def main(argv: list[str]) -> int:
    legacy = "--legacy-rs" in argv
    args = [a for a in argv if a != "--legacy-rs"]
    if len(args) != 1:
        sys.stderr.write(__doc__)
        return 64
    src = args[0]
    if src == "-":
        text = sys.stdin.read()
    elif not os.path.exists(src):
        sys.stderr.write(f"codegen_range: {src} is absent; codegen version not checked\n")
        return 3
    else:
        try:
            with open(src, encoding="utf-8") as f:
                text = f.read()
        except (OSError, UnicodeDecodeError) as e:
            sys.stderr.write(f"codegen_range: {src} is unreadable: {e}\n")
            return 2
    rng = legacy_rs_range(text) if legacy else parse_range(text)
    if rng is None:
        what = "an old codegen_version.rs declaring both constants" if legacy \
            else "exactly `<min> <max>`, two integers with min <= max"
        sys.stderr.write(f"codegen_range: {src} is malformed: it must hold {what}\n")
        return 2
    print(f"{rng[0]} {rng[1]}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
