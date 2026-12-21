#!/usr/bin/env python3
"""RFC-0152 D1 (GitHub #6332): a package's interface files have ONE reader.

The list of files a package generates from is what the package declares (its
`rosidl_generate_interfaces(...)` call, or an installed package's
`rosidl_interfaces` resource), read by `rosidl_codegen::interface_files`; the
CMake and Zephyr generators ask the CLI for it
(`cmake/NanoRosInterfaceFiles.cmake`, `nros dev codegen interface-files`). A
second reader that finds the files itself answers a different question: it
reads a file the package does not list, as every CMake glob did before
#6332, or misses one a package lists from an odd folder.

Refused:

- CMake: any `file(GLOB ...)` / `file(GLOB_RECURSE ...)` whose pattern names
  an interface extension (`.msg`, `.srv`, `.action`, `.idl`) or the old
  helper's `*.${kind}`.
- Rust, in non-test code outside the reader: a directory listing
  (`read_dir`, `glob(`) within a few lines of a path joined with a `msg`,
  `srv` or `action` folder; and a file that reads a `CMakeLists.txt` and
  names `rosidl_generate_interfaces`, i.e. reads the call as text (ruling Q1:
  the list is read by running the package's CMake, never by parsing it).

This gate replaced `interface-glob-configure-depends` (phase-363), whose rule
was that such a glob must carry CONFIGURE_DEPENDS; D1 leaves no such glob to
carry it.

Runs its own selftest first (planted offenders on both sides, and clean
spellings that must pass), so a regex that stopped matching cannot report a
clean tree.
"""

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import comments  # noqa: E402

GLOB = re.compile(r"file\s*\(\s*GLOB(?:_RECURSE)?\b([^)]*)\)", re.IGNORECASE)
INTERFACE_PATTERN = re.compile(r"\*\.(?:(?:msg|srv|action|idl)\b|\$\{kind\})")

KIND_JOIN = re.compile(r"""\.join\(\s*"(?:msg|srv|action)"\s*\)""")
LISTING = re.compile(r"\bread_dir\b|\bglob\(")
# How far below a kind-folder join a listing still reads that folder.
WINDOW = 8

# The one reader, and its declared-list half.
READERS = {
    "packages/cli/rosidl-codegen/src/interface_files.rs",
    "packages/cli/rosidl-codegen/src/declared_interfaces.rs",
}


def cmake_offenders(rel: str, text: str) -> list[tuple[str, int, str]]:
    code = comments.strip_comments(text, "cmake")
    out = []
    for m in GLOB.finditer(code):
        if INTERFACE_PATTERN.search(m.group(1)):
            n = code.count("\n", 0, m.start()) + 1
            out.append((rel, n, " ".join(m.group(0).split())[:100]))
    return out


def rust_code_lines(text: str) -> list[tuple[int, str]]:
    """(line number, code) for the lines before the file's first
    `#[cfg(test)]`, comments dropped: tests build fixtures with these joins."""
    code = comments.strip_comments(text, "rust")
    lines = []
    for n, line in enumerate(code.splitlines(), 1):
        if line.strip().startswith("#[cfg(test)]"):
            break
        lines.append((n, line))
    return lines


CMAKELISTS_READ = re.compile(r"(?:read_to_string|fs::read)\([^;]*CMakeLists\.txt", re.S)


def rust_offenders(rel: str, text: str) -> list[tuple[str, int, str]]:
    lines = rust_code_lines(text)
    out = []
    code = "\n".join(line for _, line in lines)
    read = CMAKELISTS_READ.search(code)
    if read and "rosidl_generate_interfaces" in code:
        n = lines[code.count("\n", 0, read.start())][0]
        out.append((rel, n, "reads CMakeLists.txt as text for rosidl_generate_interfaces"))
    for i, (n, line) in enumerate(lines):
        if not KIND_JOIN.search(line):
            continue
        for _, below in lines[i : i + WINDOW]:
            if LISTING.search(below):
                out.append((rel, n, line.strip()[:100]))
                break
    return out


def selftest() -> None:
    bad_cmake = 'file(GLOB _m CONFIGURE_DEPENDS\n    "${D}/msg/*.msg")\n'
    assert cmake_offenders("x.cmake", bad_cmake), "a multi-line msg glob"
    assert cmake_offenders("x.cmake", 'file(GLOB_RECURSE _c "${d}/*.${kind}")'), "${kind}"
    assert cmake_offenders("x.cmake", 'file(GLOB _i "${d}/msg/*.idl")'), ".idl"
    assert not cmake_offenders("x.cmake", '# file(GLOB _m "${D}/msg/*.msg")\n'), "a comment"
    assert not cmake_offenders("x.cmake", 'file(GLOB _c "${d}/src/*.c")'), "a C glob"
    bad_rust = 'let d = pkg.join("msg");\nfor e in std::fs::read_dir(&d)? {}\n'
    assert rust_offenders("x.rs", bad_rust), "read_dir of a msg folder"
    out_dir = 'let d = out.join("msg");\nstd::fs::create_dir_all(&d)?;\n'
    assert not rust_offenders("x.rs", out_dir), "an output folder"
    in_test = '#[cfg(test)]\nmod tests {\n' + bad_rust + "}\n"
    assert not rust_offenders("x.rs", in_test), "a test fixture"
    parse = ('let t = std::fs::read_to_string(d.join("CMakeLists.txt"))?;\n'
             'if let Some(i) = t.find("rosidl_generate_interfaces(") {}\n')
    assert rust_offenders("x.rs", parse), "a text parse of the call"
    other = 'let t = std::fs::read_to_string(d.join("CMakeLists.txt"))?;\n'
    assert not rust_offenders("x.rs", other), "a CMakeLists read for something else"


def tracked(*patterns: str) -> list[str]:
    return subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "--", *patterns],
        capture_output=True, text=True, check=True,
    ).stdout.split()


def main() -> int:
    selftest()
    offenders: list[tuple[str, int, str]] = []
    cmake_files = 0
    for rel in tracked("*.cmake", "*CMakeLists.txt"):
        if rel.startswith("third-party/"):
            continue
        try:
            text = (ROOT / rel).read_text(encoding="utf-8")
        except (UnicodeDecodeError, FileNotFoundError):
            continue
        cmake_files += 1
        offenders += cmake_offenders(rel, text)
    rust_files = 0
    for rel in tracked("packages/*.rs"):
        if rel in READERS or "/tests/" in rel or rel.startswith("third-party/"):
            continue
        try:
            text = (ROOT / rel).read_text(encoding="utf-8")
        except (UnicodeDecodeError, FileNotFoundError):
            continue
        rust_files += 1
        offenders += rust_offenders(rel, text)
    if not cmake_files or not rust_files:
        print("[FAIL] check-interface-file-lists: no CMake or no Rust file was read; "
              "this gate reached nothing.")
        return 1
    if offenders:
        print("[FAIL] check-interface-file-lists: a second reader of a package's "
              "interface files (RFC-0152 D1):")
        for rel, n, what in offenders:
            print(f"  {rel}:{n}: {what}")
        print("  Ask the one list instead: `_nros_package_interface_files` in CMake, "
              "`rosidl_codegen::interface_files::generation_files` in Rust.")
        return 1
    print(f"[OK] check-interface-file-lists: no second reader in {cmake_files} CMake "
          f"and {rust_files} Rust files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
