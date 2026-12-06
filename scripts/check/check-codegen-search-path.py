#!/usr/bin/env python3
"""Issue 3146 -- a codegen call sees the workspace's interface roots AND the
user's exported `NROS_INTERFACE_SEARCH_PATH`, never one instead of the other.

A generated CMake root (and a `-D` the CLI passes) puts the workspace's roots
on the cmake VARIABLE ahead of `$ENV{NROS_INTERFACE_SEARCH_PATH}`. The CLI
reads only its environment, so `nros_codegen_env_prefix`
(`cmake/NanoRosCodegenCore.cmake`) forwards the value. It forwarded the
variable only when nothing was exported, so with an unrelated directory
exported, codegen never saw the workspace's own message packages; and the
ament witness recorded that exported value alone.

The answer now is ONE value, `nros_codegen_search_path`: the variable's
entries, then each exported entry it does not already hold, the order the
CLI's `configure::interface_search_path_for` uses. This gate configures a real
cmake project that includes the module and writes the generated root's
one-root block, with a stand-in `nros` that records the environment it was
run with, and asserts what the codegen call saw and what the witness
recorded:

  1. exported unrelated dir + generated block: `<src>:<exported>`, in both;
  2. nothing exported + generated block: `<src>`, as before;
  3. exported, no generated block (the variable unset): the exported value
     verbatim, as before;
  4. the exported value already names `<src>`: `<src>` once.

  python3 scripts/check/check-codegen-search-path.py
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MODULE = ROOT / "cmake" / "NanoRosCodegenCore.cmake"

# The one-root block every generated root writes
# (`cmake_root::interface_search_path_cmake`, pinned by its own test).
BLOCK = """# The workspace's own interface packages. Prepended, so an
# entry the caller already exported keeps its precedence.
get_filename_component(_nros_ws_src "{rel}" ABSOLUTE)
if(EXISTS "${{_nros_ws_src}}")
    if(DEFINED ENV{{NROS_INTERFACE_SEARCH_PATH}})
        set(NROS_INTERFACE_SEARCH_PATH
            "${{_nros_ws_src}};$ENV{{NROS_INTERFACE_SEARCH_PATH}}")
    else()
        set(NROS_INTERFACE_SEARCH_PATH "${{_nros_ws_src}}")
    endif()
endif()
"""


def run(cmd: list[str], cwd: Path, env: dict[str, str]) -> None:
    p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True)
    if p.returncode != 0:
        raise SystemExit(f"check-codegen-search-path: {' '.join(cmd)} failed ({p.returncode}):\n"
                         f"{p.stdout}\n{p.stderr}")


def self_test() -> int:
    for tool in ("cmake", "ninja"):
        if not shutil.which(tool):
            raise SystemExit(f"check-codegen-search-path: needs `{tool}` on PATH")
    with tempfile.TemporaryDirectory() as t:
        t = Path(t)
        src = t / "ws" / "src"
        (src / "a_msgs").mkdir(parents=True)
        seen = t / "seen"
        fake = t / "nros"
        fake.write_text(f'#!/bin/sh\nprintf %s "$NROS_INTERFACE_SEARCH_PATH" > "{seen}"\nexit 0\n')
        fake.chmod(0o755)
        n = 0

        def configure(block: bool, exported: str | None) -> tuple[str, str]:
            nonlocal n
            n += 1
            proj = t / f"p{n}"
            proj.mkdir()
            (proj / "CMakeLists.txt").write_text(
                "cmake_minimum_required(VERSION 3.22)\n"
                "project(codegen_search_probe NONE)\n"
                f'include("{MODULE}")\n'
                + (BLOCK.format(rel=os.path.relpath(src, proj)) if block else "")
                + f'nros_codegen_ament_stale(_s TOOL "{fake}" LANGUAGE c\n'
                '    ARGS_FILE "${CMAKE_BINARY_DIR}/x.json" OUTPUT_DIR "${CMAKE_BINARY_DIR}/out")\n')
            env = dict(os.environ)
            env.pop("NROS_INTERFACE_SEARCH_PATH", None)
            if exported is not None:
                env["NROS_INTERFACE_SEARCH_PATH"] = exported
            if seen.exists():
                seen.unlink()
            bld = t / f"b{n}"
            run(["cmake", "-S", str(proj), "-B", str(bld), "-G", "Ninja"], t, env)
            return seen.read_text(), (bld / "x.ament.search-path").read_text()

        s = str(src.resolve())
        cases = [
            ("exported unrelated dir + generated block", True, "/unrelated", f"{s}:/unrelated"),
            ("nothing exported + generated block", True, None, s),
            ("exported, no generated block", False, "/unrelated:/more", "/unrelated:/more"),
            ("the exported value already names src", True, s, s),
        ]
        failed = 0
        for name, block, exported, want in cases:
            got, witness = configure(block, exported)
            if got != want or witness != want:
                failed += 1
                print(f"check-codegen-search-path self-test: FAILED -- {name}: codegen saw "
                      f"{got!r}, the witness recorded {witness!r}, wanted {want!r}",
                      file=sys.stderr)
        if failed:
            return 1
        print(f"check-codegen-search-path: OK ({len(cases)} configures: codegen and the ament "
              "witness see the workspace's roots, then the exported value, once)")
        return 0


if __name__ == "__main__":
    sys.exit(self_test())
