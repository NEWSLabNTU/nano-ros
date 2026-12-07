#!/usr/bin/env python3
"""Issue 3148 -- one codegen range, one contract, readers that agree.

The codegen versions a runtime accepts live in
`packages/core/nros-core/src/codegen_version.range`: one line, exactly
`<min> <max>`. Rust compiles `NROS_CODEGEN_VERSION_MIN` / `NROS_CODEGEN_VERSION`
from it (`parse_range`, `codegen_version.rs`); cmake reads it with
`nros_codegen_range_read` (NanoRosCodegenRange.cmake); the CLI's guard with the
same Rust `parse_range`; scripts, gates and workflows with
`scripts/lib/codegen_range.py`. Before this there were about a dozen readers,
each regexing the `.rs` its own way, and they disagreed on edge cases (cmake
anchored at column 0 where Rust trimmed; Rust refused a half-declared file
where cmake skipped, silently). GL-0050: logic is written once.

This gate holds three things:

1. THE CONTRACT. `packages/core/nros-core/tests/codegen_range_cases.tsv` is the
   one table of cases. Its Python half runs here through `codegen_range.py`, its
   cmake half through `scripts/check/codegen-range-cases.cmake` under `cmake -P`
   (the module's own functions), and its Rust half is nros-cli-core's
   `the_shared_range_table_holds_for_the_guard` (cli-tests). The rows the
   contract needs are required by name, so the table cannot quietly shrink.
2. NO TEXT READER OF THE `.rs`. In every tracked or untracked-but-not-ignored
   file outside docs: no `pub const ... NROS_CODEGEN_VERSION` pattern in a
   non-Rust file (a Rust `pub const` naming the constant is a USE), no
   `const_u32_in`, and no `sed`/`grep`/`awk`/`git show`
   of `codegen_version.rs` -- except the allow-listed legacy reads, each with
   its reason.
3. ONE SOURCE. `codegen_version.rs` assigns the constants from the range file,
   never a literal, so there is no second place to bump.

Self-test plants each violation on the normal path.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / "scripts" / "lib"))
import codegen_range  # noqa: E402
import git_grep  # noqa: E402

ISSUE = "issue 3148"
GUIDELINE = "GL-0050"
TABLE = REPO / "packages/core/nros-core/tests/codegen_range_cases.tsv"
CMAKE_DRIVER = REPO / "scripts/check/codegen-range-cases.cmake"
CMAKE_MODULE = REPO / "cmake/NanoRosCodegenRange.cmake"
VERSION_RS = "packages/core/nros-core/src/codegen_version.rs"
SELF = "scripts/check-codegen-range-readers.py"

REQUIRED_ROWS = {
    "in-range", "lower-end", "upper-end", "below", "above", "absent", "empty",
    "one-number", "three-numbers", "non-digit", "min-greater-than-max", "crlf",
    "trailing-whitespace", "cli-cannot-answer",
}

# A text reader of the `.rs`, by shape.
DECL = re.compile(r"pub const\b[^\n]*NROS_CODEGEN_VERSION")
LITERAL = re.compile(r"^pub const NROS_CODEGEN_VERSION(?:_MIN)?\s*:\s*u32\s*=\s*[0-9]", re.M)
TOOL_ON_RS = re.compile(r"\b(?:sed|grep|awk|git show)\b[^\n]*codegen_version\.rs")
CONST_U32_IN = re.compile(r"\bconst_u32_in\b")

# (file, the stripped line) -> why it may read the `.rs` as text.
ALLOWED = {
    (".github/workflows/release-nightly.yml",
     'elif text="$(git show "$SHA:$core/codegen_version.rs")"; then'):
        "a nightly cut before the range file existed has only the .rs; it is "
        "read through codegen_range.py --legacy-rs, and the log says so",
}
# Whole files that are not readers: the declaration itself, the one reader's
# labelled legacy path, and this gate (its self-test plants readers).
EXEMPT_FILES = {
    VERSION_RS: "the declaration, which reads the range file itself",
    "scripts/lib/codegen_range.py": "the one Python/shell reader; its legacy_rs_range "
                                    "is the labelled path for pre-range-file commits",
    SELF: "this gate; its self-test plants readers",
}


def is_doc(path: str) -> bool:
    return path.startswith(("docs/", "changelog.d/")) or path.endswith(".md")


def scan(files: dict[str, str]) -> list[str]:
    """Problems in `files` (path -> text)."""
    out = []
    for path, text in sorted(files.items()):
        if is_doc(path):
            continue
        if path == VERSION_RS:
            for m in LITERAL.finditer(text):
                line = text[: m.start()].count("\n") + 1
                out.append(f"{path}:{line}: a constant is a literal; it must come from "
                           "codegen_version.range (`CODEGEN_RANGE`), or the range has two "
                           "sources")
            continue
        if path in EXEMPT_FILES:
            continue
        for n, line in enumerate(text.splitlines(), 1):
            if (path, line.strip()) in ALLOWED:
                continue
            # In Rust, `pub const X: u32 = ...::NROS_CODEGEN_VERSION` USES the
            # constant; only a non-Rust file matching the declaration parses it.
            decl = None if path.endswith(".rs") else DECL
            for rx, what in ((decl, "matches the `.rs` declaration"),
                             (CONST_U32_IN, "calls the retired `const_u32_in`"),
                             (TOOL_ON_RS, "reads codegen_version.rs with a text tool")):
                if rx is not None and rx.search(line):
                    out.append(f"{path}:{n}: {what}: `{line.strip()[:110]}`. Read "
                               "codegen_version.range instead (scripts/lib/codegen_range.py, "
                               "nros_codegen_range_read, abi_guard::accepted_range_in_tree)")
                    break
    return out


def load_table(text: str) -> list[tuple[str, str | None, int | None, str]]:
    rows = []
    for n, line in enumerate(text.splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) != 4:
            raise SystemExit(f"{TABLE.relative_to(REPO)}:{n}: want 4 tab-separated columns")
        name, content, emitted, expect = cols
        if content == "<absent>":
            body = None
        elif content == "<empty>":
            body = ""
        else:
            body = (content.replace("\\n", "\n").replace("\\r", "\r")
                    .replace("\\t", "\t").replace("\\s", " ")
                    .replace("\\x3b", ";"))
        rows.append((name, body, None if emitted == "<none>" else int(emitted), expect))
    return rows


def python_half(rows, scratch: Path) -> list[str]:
    out = []
    for name, body, emitted, expect in rows:
        f = scratch / f"{name}.range"
        if f.exists():
            f.unlink()
        if body is not None:
            f.write_bytes(body.encode())
        status, rng = codegen_range.read_range(f)
        got = codegen_range.verdict(status, rng, emitted)
        if got != expect:
            out.append(f"python: row `{name}`: expected {expect}, got {got}")
    return out


def cmake_half(scratch: Path) -> list[str]:
    cmake = shutil.which("cmake")
    if not cmake:
        return ["cmake is not on PATH: the cmake half of the table has no verdict "
                "(this gate does not pass without it)"]
    r = subprocess.run([cmake, f"-DTABLE={TABLE}", f"-DSCRATCH={scratch}",
                        f"-DMODULE={CMAKE_MODULE}", "-P", str(CMAKE_DRIVER)],
                       capture_output=True, text=True)
    if r.returncode != 0 or "cmake agrees with all" not in r.stdout + r.stderr:
        return [f"cmake: {(r.stdout + r.stderr).strip()}"]
    return []


def self_test() -> list[str]:
    fails = []
    planted = {
        "scripts/x.py": 'm = re.search(r"pub const NROS_CODEGEN_VERSION: u32 = (\\d+)", t)\n',
        "scripts/y.py": 'm = re.search(rf"pub const {name}:\\s*u32", t)  # NROS_CODEGEN_VERSION\n',
        "tests/z.sh": "max=\"$(sed -n 's/x/p' packages/core/nros-core/src/codegen_version.rs)\"\n",
        "packages/cli/a.rs": "let v = abi_guard::const_u32_in(&body, \"X\");\n",
        ".github/workflows/w.yml": 'src="$(git show "$SHA:packages/core/nros-core/src/codegen_version.rs")"\n',
        VERSION_RS: "pub const NROS_CODEGEN_VERSION: u32 = 21;\n",
    }
    for path, text in planted.items():
        if not scan({path: text}):
            fails.append(f"self-test: a planted reader in {path} was not caught")
    clean = {
        "docs/design/x.md": "pub const NROS_CODEGEN_VERSION: u32 = 1;\n",
        VERSION_RS: "pub const NROS_CODEGEN_VERSION: u32 = CODEGEN_RANGE.1;\n",
        ".github/workflows/release-nightly.yml":
            '          elif text="$(git show "$SHA:$core/codegen_version.rs")"; then\n',
        "scripts/ok.py": "rng = codegen_range.read_range(path)\n",
        "packages/cli/use.rs": "pub const E: u32 = nros_core::codegen_version::NROS_CODEGEN_VERSION;\n",
    }
    if scan(clean):
        fails.append(f"self-test: clean input was flagged: {scan(clean)}")
    # The Python reader against a few rows of its own, independent of the table.
    pr = codegen_range.parse_range
    for text, want in (("18 21\n", (18, 21)), ("21 18", None), ("18;21", None),
                       ("18 21 22", None), ("", None), ("18\r\n21\r\n", (18, 21))):
        if pr(text) != want:
            fails.append(f"self-test: parse_range({text!r}) is {pr(text)!r}, want {want!r}")
    legacy = ("// NROS_CODEGEN_VERSION_MIN prose first\n"
              "pub const NROS_CODEGEN_VERSION: u32 = 21;\n"
              "pub const NROS_CODEGEN_VERSION_MIN: u32 = 18;\n")
    if codegen_range.legacy_rs_range(legacy) != (18, 21):
        fails.append("self-test: the legacy .rs reader no longer reads an old tree")
    return fails


def candidate_files() -> dict[str, str]:
    """Tracked and untracked-not-ignored files that could hold a reader."""
    paths = set(git_grep.lines(
        ["--untracked", "-l", "-E",
         r"NROS_CODEGEN_VERSION|const_u32_in|codegen_version\.rs"], REPO))
    out = {}
    for p in paths:
        f = REPO / p
        if f.is_file():
            out[p] = f.read_text(encoding="utf-8", errors="replace")
    return out


def main() -> int:
    fails = self_test()
    if fails:
        print(f"check-codegen-range-readers: SELF-TEST FAILED ({ISSUE}):", file=sys.stderr)
        for f in fails:
            print(f"  - {f}", file=sys.stderr)
        return 1

    problems = []
    status, rng = codegen_range.tree_range(REPO)
    if rng is None:
        problems.append(f"{codegen_range.RANGE_FILE} is {status}; it must hold `<min> <max>`")

    rows = load_table(TABLE.read_text(encoding="utf-8"))
    missing = REQUIRED_ROWS - {r[0] for r in rows}
    if missing:
        problems.append(f"the case table lost required rows: {', '.join(sorted(missing))}")
    names = [r[0] for r in rows]
    dups = sorted({n for n in names if names.count(n) > 1})
    if dups:
        problems.append(f"the case table repeats row names: {', '.join(dups)}")

    tmp_parent = os.environ.get("TMPDIR") or None
    with tempfile.TemporaryDirectory(prefix="codegen-range-", dir=tmp_parent) as t:
        problems += python_half(rows, Path(t))
        problems += cmake_half(Path(t))

    problems += scan(candidate_files())

    if problems:
        print(f"check-codegen-range-readers FAILED ({ISSUE}, {GUIDELINE}):", file=sys.stderr)
        for p in problems:
            print(f"  - {p}", file=sys.stderr)
        return 1
    print(f"check-codegen-range-readers: OK (range {rng[0]}..{rng[1]}; {len(rows)} table rows "
          "agree in Python and cmake; no text reader of codegen_version.rs)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
