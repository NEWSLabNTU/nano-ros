#!/usr/bin/env python3
"""Refuse an un-normalized `..` path fed to a ninja-visible dependency list.

Issue 3088. Ninja canonicalises every path it reads, so `<dir>/cmake/../x`
and `<dir>/x` are ONE file to it. CMake does not: the two spellings are two
strings, and when both reach the generated `build.ninja` as outputs of its
rules -- two `CMAKE_CONFIGURE_DEPENDS` entries become two outputs of the
"missing CMake input" phony edge -- ninja refuses to load the build:

    ninja: error: build.ninja:N: <x> is defined as an output multiple times

That is raised at LOAD, before any rule runs, so ninja can never re-run cmake
to repair it (issue 0882's class). Issue 3088's instance: the runtime
interface table went in as `cmake/../packages/...`, a normalized spelling of
the same file went in elsewhere, and every Zephyr Cyclone image with monitor
rows stopped loading.

The rule: a path that reaches `CMAKE_CONFIGURE_DEPENDS`, or the `OUTPUT` /
`DEPENDS` of an `add_custom_command`, carries no `/../` segment -- normalize
it first (`cmake_path(SET <var> NORMALIZE <path>)`). Checked statically over
every tracked `*.cmake` and `CMakeLists.txt`:

* a literal argument containing `/../`, or
* `${VAR}` where VAR is assigned, in the same file, a string containing
  `/../` by `set()` (a `cmake_path(SET VAR NORMALIZE ...)` or
  `get_filename_component(VAR ... ABSOLUTE|REALPATH)` of VAR clears it).

`--self-test` runs the rule over in-memory files, including the shape issue
3088 shipped, and fails unless every refusal and every acceptance holds.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# `set(VAR "...")` / `set(VAR ...)`: the first value only, which is where a
# path is spelled.
SET_RE = re.compile(r'^\s*set\(\s*([A-Za-z_][A-Za-z0-9_]*)\s+("?)([^\s")]+)', re.M)
NORMALIZE_RE = re.compile(
    r'(?:cmake_path\(\s*SET\s+([A-Za-z_][A-Za-z0-9_]*)\s+NORMALIZE\b'
    r'|get_filename_component\(\s*([A-Za-z_][A-Za-z0-9_]*)\s+[^)]*\b(?:ABSOLUTE|REALPATH)\s*\))',
    re.M,
)
DOTDOT = "/../"


def calls(text: str, name_re: str):
    """Yield (start_offset, argument_text) for each call whose name matches."""
    for m in re.finditer(r"(?<![A-Za-z0-9_])(" + name_re + r")\s*\(", text, re.I):
        depth, i = 1, m.end()
        while i < len(text) and depth:
            c = text[i]
            if c == "(":
                depth += 1
            elif c == ")":
                depth -= 1
            i += 1
        yield m.start(), text[m.end() : i - 1]


def strip_comments(text: str) -> str:
    out = []
    for line in text.splitlines():
        # A `#` outside a string starts a comment; dependency paths here never
        # carry one, so a simple cut is enough.
        cut, in_str = len(line), False
        for k, ch in enumerate(line):
            if ch == '"':
                in_str = not in_str
            elif ch == "#" and not in_str:
                cut = k
                break
        out.append(line[:cut])
    return "\n".join(out)


def dep_args(call_name: str, args: str) -> list[str]:
    """The arguments of a call that name ninja-visible dependency paths."""
    toks = re.findall(r'"[^"]*"|[^\s]+', args)
    if call_name.lower() in ("set_property", "set_directory_properties"):
        if "CMAKE_CONFIGURE_DEPENDS" not in toks:
            return []
        return toks[toks.index("CMAKE_CONFIGURE_DEPENDS") + 1 :]
    # add_custom_command: the OUTPUT and DEPENDS sections.
    picked, take = [], False
    keywords = {
        "OUTPUT", "DEPENDS", "COMMAND", "MAIN_DEPENDENCY", "BYPRODUCTS",
        "IMPLICIT_DEPENDS", "WORKING_DIRECTORY", "COMMENT", "DEPFILE",
        "JOB_POOL", "VERBATIM", "APPEND", "USES_TERMINAL", "COMMAND_EXPAND_LISTS",
        "TARGET", "PRE_BUILD", "PRE_LINK", "POST_BUILD", "CODEGEN",
        "DEPENDS_EXPLICIT_ONLY", "JOB_SERVER_AWARE",
    }
    for t in toks:
        if t in keywords:
            take = t in ("OUTPUT", "DEPENDS", "MAIN_DEPENDENCY")
            continue
        if take:
            picked.append(t)
    return picked


def scan(path: str, text: str) -> list[str]:
    text = strip_comments(text)
    dotted = {m.group(1) for m in SET_RE.finditer(text) if DOTDOT in m.group(3)}
    dotted -= {m.group(1) or m.group(2) for m in NORMALIZE_RE.finditer(text)}
    found = []
    for name_re in (r"set_property", r"add_custom_command"):
        for start, args in calls(text, name_re):
            line = text.count("\n", 0, start) + 1
            for tok in dep_args(name_re, args):
                bare = tok.strip('"')
                why = None
                if DOTDOT in bare:
                    why = f"literal `{bare}`"
                else:
                    for var in re.findall(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}", bare):
                        if var in dotted:
                            why = f"`${{{var}}}`, set to a `/../` path in this file"
                if why:
                    found.append(f"{path}:{line}: {why}")
    return found


def tracked_cmake() -> list[str]:
    out = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "-z", "*.cmake", "*CMakeLists.txt"],
        check=True,
        capture_output=True,
    ).stdout.decode()
    return [p for p in out.split("\0") if p and not p.startswith("third-party/")]


def self_test() -> int:
    bad_issue_3088 = (
        'set(_table "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../packages/x/t.json")\n'
        "set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS \"${_table}\")\n"
    )
    bad_literal = (
        'set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS\n'
        '    "${CMAKE_CURRENT_LIST_DIR}/../nros-sdk-index.toml")\n'
    )
    bad_output = (
        "add_custom_command(\n"
        '    OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/../gen/a.c"\n'
        "    COMMAND gen\n"
        '    DEPENDS "${x}")\n'
    )
    bad_depends = (
        'set(_in "${CMAKE_CURRENT_LIST_DIR}/../idl/a.idl")\n'
        "add_custom_command(OUTPUT a.c COMMAND idlc DEPENDS ${_in})\n"
    )
    good_normalized = (
        'cmake_path(SET _table NORMALIZE "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../packages/x/t.json")\n'
        "set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS \"${_table}\")\n"
    )
    good_gfc = (
        'get_filename_component(_m "${CMAKE_CURRENT_SOURCE_DIR}/../m.txt" ABSOLUTE)\n'
        "set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS \"${_m}\")\n"
    )
    good_command_arg = (
        'add_custom_command(OUTPUT a.c COMMAND gen "${CMAKE_CURRENT_LIST_DIR}/../tool.py" DEPENDS b.c)\n'
    )
    good_other_property = (
        'set(_inc "${CMAKE_CURRENT_LIST_DIR}/../include")\n'
        "set_property(TARGET t APPEND PROPERTY INCLUDE_DIRECTORIES \"${_inc}\")\n"
    )
    good_comment = '# set_property(DIRECTORY PROPERTY CMAKE_CONFIGURE_DEPENDS "a/../b")\n'
    fails = []
    for name, text in (
        ("issue 3088's shape (a variable)", bad_issue_3088),
        ("a literal configure dependency", bad_literal),
        ("a custom command OUTPUT", bad_output),
        ("a custom command DEPENDS through a variable", bad_depends),
    ):
        if not scan("t.cmake", text):
            fails.append(f"not refused: {name}")
    for name, text in (
        ("a normalized variable", good_normalized),
        ("a get_filename_component ABSOLUTE variable", good_gfc),
        ("a `..` in a COMMAND argument", good_command_arg),
        ("a `..` in another property", good_other_property),
        ("a commented-out call", good_comment),
    ):
        got = scan("t.cmake", text)
        if got:
            fails.append(f"refused, should pass: {name}: {got}")
    if fails:
        for f in fails:
            print(f"check-cmake-normalized-dep-paths: self-test FAIL -- {f}", file=sys.stderr)
        return 1
    print("check-cmake-normalized-dep-paths: self-test OK (4 shapes refused, 5 accepted)")
    return 0


def main() -> int:
    if self_test():
        return 1
    if sys.argv[1:] == ["--self-test"]:
        return 0
    found = []
    files = tracked_cmake()
    for p in files:
        try:
            text = (ROOT / p).read_text(encoding="utf8", errors="replace")
        except OSError:
            continue
        found += scan(p, text)
    if found:
        print(
            "check-cmake-normalized-dep-paths: FAILED -- a path with a `/../` segment "
            "reaches a ninja-visible dependency list. Ninja canonicalises it, so beside "
            "another spelling of the same file the build refuses to load (\"defined as an "
            "output multiple times\"). Normalize it first: "
            "`cmake_path(SET <var> NORMALIZE <path>)`.",
            file=sys.stderr,
        )
        for f in found:
            print(f"  {f}", file=sys.stderr)
        return 1
    print(f"check-cmake-normalized-dep-paths: OK ({len(files)} cmake files, no `/../` dependency path)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
