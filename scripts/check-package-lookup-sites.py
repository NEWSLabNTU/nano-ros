#!/usr/bin/env python3
"""#6333 (RFC-0152 D2) -- one search list and one walk find a package.

Every build road asks where an interface package is of one producer,
`cargo_nano_ros::interface_paths`, and every lookup for packages goes through
one walk, `nros_pkg_index::package_dirs`. A road that searched for itself is
how `src/<group>/<pkg>` was found by `nros build` and not by CMake, and how the
west generator took an underlay's copy of a package beside the overlay's.

Two rules, over tracked sources:

  1. CMake (`cmake/`, `zephyr/`, `integrations/`, the root CMakeLists.txt)
     neither reads `$ENV{AMENT_PREFIX_PATH}`, nor globs for `package.xml`, nor
     spells a package `src/${pkg}` or a workspace as the parent of `src`.
     cmake/NanoRosInterfacePackages.cmake answers: `nros_interface_package()`,
     `nros_workspace_package_dir()`, `nros_workspace_of()`.
  2. No Rust function outside tests both lists a directory and names
     `package.xml`, the shape of a second walk, unless ALLOWED says why it is
     not one. An entry that no longer matches fails too.

  python3 scripts/check-package-lookup-sites.py [--list | --self-test]
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CMAKE_PRODUCER = "cmake/NanoRosInterfacePackages.cmake"

# (file, function): why it is not a second walk.
ALLOWED: dict[tuple[str, str], str] = {
    ("packages/tooling/nros-pkg-index/src/lib.rs", "package_dirs_with"): "the walk",
    ("packages/cli/cargo-nano-ros/src/interface_paths.rs", "packages_in"):
        "the producer: an installed `share/` is flat, so it is listed, not walked",
    ("packages/cli/cargo-nano-ros/src/lib.rs", "bundled_interface_packages"):
        "lists nano-ros's own bundled directory",
    ("packages/cli/nros-cli-core/src/cmd/ws.rs", "sibling_interface_packages"):
        "a standalone package's neighbours, which are never walked below",
    ("packages/cli/nros-cli-core/src/cmd/ws.rs", "refresh_generated"):
        "lists the crates already generated; the packages come from the index",
    ("packages/cli/rosidl-bindgen/src/ament.rs", "from_directory"):
        "adds share directories an install stripped of `package.xml`",
    ("packages/cli/nros-cli-core/src/cmd/check_workspace.rs", "check_workspace"):
        "lints the root's children that are NOT packages, after the index",
    ("packages/cli/nros-cli-core/src/cmd/migrate_bringup.rs", "plan_with"):
        "lists the files of one leaf it rewrites",
    ("packages/cli/nros-cli-core/src/orchestration/sched_task_resolver.rs", "metadata_doc_paths"):
        "lists build directories; `package.xml` only marks a workspace root",
    ("packages/cli/rosidl-codegen/src/ament_stamp.rs", "package_inputs"):
        "reads the files of one package",
    ("packages/cli/rosidl-codegen/src/declared_interfaces.rs", "install_fingerprint"):
        "reads the files of one installed package",
    ("packages/cli/rosidl-codegen/src/interface_files.rs", "walk"):
        "reads the files of one package and stops at a nested one",
}

FN = re.compile(
    r"^( *)(?:pub(?:\([^)]*\))? )?(?:const |async |unsafe )*fn (\w+)[^;]*?\{\n(.*?)^\1\}",
    re.M | re.S)
TESTS = re.compile(r"^#\[cfg\(test\)\]\s*\n(?:pub(?:\(crate\))? )?mod \w+ \{", re.M)
CMAKE_BAD = [
    (re.compile(r"ENV\{AMENT_PREFIX_PATH\}"), "reads AMENT_PREFIX_PATH"),
    (re.compile(r"/src/\$\{"), "joins a package onto `src/`, which misses one in a group folder"),
    (re.compile(r'STREQUAL\s+"src"'), "takes a package's parent for the workspace's `src/`"),
    (re.compile(r"file\s*\(\s*GLOB(?:_RECURSE)?\b[^)]*\*[^)]*package\.xml"), "globs for package.xml"),
]


def rust_sites(text: str) -> list[tuple[str, int]]:
    """Each function that lists a directory and names package.xml."""
    out, at = [], 0
    tests = [(m.start(), end_of_block(text, m.end())) for m in TESTS.finditer(text)]
    while m := FN.search(text, at):
        at = m.end()
        if any(a <= m.start() < b for a, b in tests):
            continue
        body = re.sub(r"//.*", "", m.group(3))
        if re.search(r"\bread_dir\s*\(|\bread_dir\)|\bWalkDir\b", body) and "package.xml" in body:
            out.append((m.group(2), text[: m.start(2)].count("\n") + 1))
    return out


def end_of_block(text: str, at: int) -> int:
    end = text.find("\n}", at)
    return len(text) if end < 0 else end


def cmake_sites(text: str) -> list[tuple[int, str]]:
    # Blank comments, keeping the line numbers.
    code = re.sub(r"(?m)(^|\s)#.*$", lambda m: m.group(1), text)
    return sorted((code[: m.start()].count("\n") + 1, why)
                  for rx, why in CMAKE_BAD for m in rx.finditer(code))


def tracked(*specs: str) -> list[str]:
    out = subprocess.check_output(["git", "ls-files", "-z", "--", *specs], cwd=ROOT, text=True)
    return [f for f in out.split("\0") if f and (ROOT / f).is_file()]


def scan() -> list[str]:
    bad: list[str] = []
    for f in tracked("cmake/*.cmake", "zephyr/*.cmake", "zephyr/*CMakeLists.txt",
                     "integrations/*.cmake", "integrations/*CMakeLists.txt", "CMakeLists.txt"):
        if f == CMAKE_PRODUCER:
            continue
        for line, why in cmake_sites((ROOT / f).read_text()):
            bad.append(f"{f}:{line}: {why}; ask {CMAKE_PRODUCER} (nros_interface_package, "
                       "nros_workspace_package_dir, nros_workspace_of)")
    seen = set()
    for f in tracked("packages/cli/*.rs", "packages/core/*.rs", "packages/tooling/*.rs"):
        if "/tests/" in f or f.endswith("/build.rs"):
            continue
        for name, line in rust_sites((ROOT / f).read_text()):
            seen.add((f, name))
            if (f, name) not in ALLOWED:
                bad.append(f"{f}:{line}: `{name}` lists a directory and looks for package.xml; "
                           "use nros_pkg_index::package_dirs (every package under a root) or "
                           "src_holds_package (is this a workspace)")
    bad += [f"{f}: `{n}` is in ALLOWED and no longer matches; drop the entry"
            for f, n in ALLOWED if (f, n) not in seen]
    return bad


def self_test() -> None:
    walk = 'fn find(d: &Path) {\n    for e in fs::read_dir(d) {\n        e.join("package.xml");\n    }\n}\n'
    assert rust_sites(walk) == [("find", 1)]
    assert rust_sites("#[cfg(test)]\nmod tests {\n    " + walk.replace("\n", "\n    ") + "\n}\n" + walk) \
        == [("find", 10)], "code after a test module is still read"
    assert not rust_sites(walk.replace("package.xml", "system.toml"))
    assert not rust_sites(walk.replace('e.join("package.xml");', "// package.xml"))
    assert cmake_sites('set(x)\nforeach(p $ENV{AMENT_PREFIX_PATH})\n') == [(2, "reads AMENT_PREFIX_PATH")]
    assert cmake_sites('file(GLOB _p CONFIGURE_DEPENDS\n  "${r}/*/package.xml")') == [(1, "globs for package.xml")]
    assert cmake_sites('set(d "${ws}/src/${pkg}")')[0][0] == 1
    assert cmake_sites('if(_n STREQUAL "src")')[0][0] == 1
    assert not cmake_sites('set(d "${ws}/src/main.c")')
    assert not cmake_sites('# $ENV{AMENT_PREFIX_PATH}\nfile(GLOB _p "${r}/*.msg")\n')


def main() -> int:
    self_test()
    if "--self-test" in sys.argv:
        print("check-package-lookup-sites: self-test OK")
        return 0
    if "--list" in sys.argv:
        for (f, n), why in ALLOWED.items():
            print(f"{f} {n}: {why}")
        return 0
    if bad := scan():
        print("check-package-lookup-sites: a lookup that does not use the one search list or walk:",
              file=sys.stderr)
        for b in bad:
            print(f"  {b}", file=sys.stderr)
        return 1
    print(f"check-package-lookup-sites: OK ({len(ALLOWED)} reasoned exceptions)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
