#!/usr/bin/env python3
"""Issue 3019 — a cmake configure that located a source tree re-configures
when what the locate ladder read moves.

`cmake/NanoRosLocate.cmake` asks the ladder once per configure
(`nros locate --all --format cmake`). The CLI also states the files the answers
depend on (`NROS_LOCATE_INPUTS`: a project's system.toml, each store row
directory, each submodule checkout and its git HEAD), and ONE helper,
`_nros_locate_watch_row`, adds a row's own list (`NROS_LOCATE_WATCH_<ROW>`) to
CMAKE_CONFIGURE_DEPENDS when a `nros_locate_var` / `nros_locate_source` caller
asks for that row. Issue 3029: only the rows a configure uses; registering
every row put each submodule root in the index on every configure's edge.
This gate holds that shape:

  1. nothing outside NanoRosLocate.cmake asks the source ladder from cmake
     (`<nros> locate --all` or `<nros> locate <source>`), so no caller can
     bypass the helper and keep an answer without its inputs;
  2. `_nros_locate_load` hands the CLI's output to the helper;
  3. self-test: a real cmake + ninja configure of a project that includes the
     module, with a stand-in CLI whose answer and inputs the test controls.
     A no-change build must not re-configure; moving each stated input of
     the row it asks must; moving an input of a row it never asks must NOT
     (issue 3029); and a stated input that does not exist is not registered,
     so a missing file cannot make every build re-configure.

  4. self-test, issue 2533: an override of a tree pinned for INTEROP
     (`interop = "<why>"` on its row) prints ONE `nano-ros: <name> source
     <path> via <rung> (overrides the interop pin <pin>: <why>)` line per
     configure, whether the ladder answered it (the CLI's judged
     `NROS_LOCATE_INTEROP_NOTE_<ROW>`) or a `-D<VAR>` the ladder never saw
     did; a `-D` naming a pinned tree, by any spelling, and a row with no
     `interop` print nothing.

What the CLI states for each rung is the Rust side's test
(`locate::watch_inputs`); what no file states (an environment variable, a
checkout's uncommitted edits) is `nros build`'s re-ask
(`locate_answers_current`).

  python3 scripts/check/check-locate-configure-inputs.py
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MODULE = "cmake/NanoRosLocate.cmake"
# `<nros> locate` followed by --all or a source NAME. `locate configured`,
# `locate artifact` and `locate tool` are other questions with their own stamps.
ASK = re.compile(r'"\$\{[A-Za-z0-9_]+\}"\s+locate\s+(?!configured\b|artifact\b|tool\b)\S')


def tracked_cmake() -> list[str]:
    out = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "--", "*.cmake", "*CMakeLists.txt"],
        check=True, capture_output=True, text=True).stdout
    return [p for p in out.splitlines() if p]


def scan(files: dict[str, str]) -> list[str]:
    """Errors for a {path: text} set (the self-test feeds it fixtures)."""
    errs = []
    for path, text in files.items():
        if path == MODULE:
            continue
        for n, line in enumerate(text.splitlines(), 1):
            if ASK.search(line):
                errs.append(f"{path}:{n}: asks the source ladder outside {MODULE}; "
                            "call nros_locate_var() / nros_locate_source() so its "
                            "inputs are registered")
    module = files.get(MODULE, "")
    body = module.split("function(_nros_locate_load)", 1)[-1].split("endfunction()", 1)[0]
    if "_nros_locate_register_inputs(" not in body:
        errs.append(f"{MODULE}: _nros_locate_load no longer calls "
                    "_nros_locate_register_inputs, so no located answer has its inputs")
    for fn in ("nros_locate_source", "nros_locate_var"):
        part = module.split(f"function({fn} ", 1)[-1].split("endfunction()", 1)[0]
        if f"function({fn} " in module and "_nros_locate_watch_row(" not in part:
            errs.append(f"{MODULE}: {fn} no longer registers the row it answers "
                        "(_nros_locate_watch_row), so its answer has no inputs")
    return errs


def static_self_test() -> None:
    good = {MODULE: "function(_nros_locate_load)\n  _nros_locate_register_inputs(a b)\nendfunction()\n"
                    "function(nros_locate_var _v)\n  _nros_locate_watch_row(k)\nendfunction()\n"}
    assert scan(good) == [], scan(good)
    bad = dict(good, **{"cmake/x.cmake": 'execute_process(COMMAND "${_nros}" locate --all)\n'})
    assert len(scan(bad)) == 1, scan(bad)
    named = dict(good, **{"cmake/y.cmake": 'execute_process(COMMAND "${n}" locate freertos-kernel)\n'})
    assert len(scan(named)) == 1, scan(named)
    other = dict(good, **{"cmake/z.cmake": 'execute_process(COMMAND "${_nros}" locate configured --project p)\n'})
    assert scan(other) == [], scan(other)
    lost = {MODULE: "function(_nros_locate_load)\nendfunction()\n"}
    assert len(scan(lost)) == 1, scan(lost)
    unwatched = {MODULE: "function(_nros_locate_load)\n  _nros_locate_register_inputs(a b)\nendfunction()\n"
                         "function(nros_locate_var _v)\nendfunction()\n"}
    assert len(scan(unwatched)) == 1, scan(unwatched)


def run(cmd: list[str], cwd: Path, env: dict[str, str]) -> str:
    p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True)
    if p.returncode != 0:
        raise SystemExit(f"self-test: {' '.join(cmd)} failed ({p.returncode}):\n{p.stdout}\n{p.stderr}")
    return p.stdout + p.stderr


def cmake_self_test() -> None:
    for tool in ("cmake", "ninja"):
        if not shutil.which(tool):
            raise SystemExit(f"check-locate-configure-inputs: self-test needs `{tool}` on PATH")
    with tempfile.TemporaryDirectory() as t:
        t = Path(t)
        tree_a, tree_b = t / "tree-a", t / "tree-b"
        tree_a.mkdir()
        tree_b.mkdir()
        head = t / "HEAD"            # stands for a submodule's git HEAD
        store = t / "store-row"      # stands for <store>/sources/<name>
        head.write_text("a\n")
        store.mkdir()
        other = t / "other-head"     # a row this configure never asks (issue 3029)
        other.write_text("a\n")
        answer = t / "answer"        # which tree the stand-in CLI locates
        answer.write_text(str(tree_a))
        fake = t / "nros"
        fake.write_text(
            "#!/bin/sh\n"
            f'echo "set(NROS_LOCATE_FREERTOS_KERNEL \\"$(cat {answer})\\")"\n'
            f'echo "set(NROS_LOCATE_ENV_FREERTOS_DIR \\"$(cat {answer})\\")"\n'
            'echo "set(NROS_LOCATE_ENV_ROW_FREERTOS_DIR \\"FREERTOS_KERNEL\\")"\n'
            f'echo "set(NROS_LOCATE_PX4_RS \\"{t}\\")"\n'
            f'echo "set(NROS_LOCATE_INPUTS \\"{head};{store};{t}/absent;{other}\\")"\n'
            f'echo "set(NROS_LOCATE_WATCH_FREERTOS_KERNEL \\"{head};{store};{t}/absent\\")"\n'
            f'echo "set(NROS_LOCATE_WATCH_PX4_RS \\"{other}\\")"\n'
            'echo "set(NROS_LOCATE_PROJECT \\"\\")"\n')
        fake.chmod(0o755)
        src, bld = t / "src", t / "build"
        src.mkdir()
        (src / "CMakeLists.txt").write_text(
            "cmake_minimum_required(VERSION 3.22)\n"
            "project(locate_inputs_probe NONE)\n"
            f'include("{ROOT / MODULE}")\n'
            "nros_locate_var(FREERTOS_DIR)\n"
            'file(WRITE "${CMAKE_BINARY_DIR}/located.txt" "${FREERTOS_DIR}")\n')
        env = dict(os.environ, NROS_CLI=str(fake))
        env.pop("FREERTOS_DIR", None)
        run(["cmake", "-S", str(src), "-B", str(bld), "-G", "Ninja"], t, env)
        located = lambda: (bld / "located.txt").read_text()
        assert located() == str(tree_a), located()
        stamp_file = bld / "nros-locate.stamp"
        assert stamp_file.is_file(), "the configure wrote no nros-locate.stamp for `nros build` to re-check"
        stamp = stamp_file.read_text()
        assert f"nros={fake}" in stamp and "\n---\n" in stamp, stamp

        def build() -> bool:
            out = run(["cmake", "--build", str(bld)], t, env)
            return "Re-running CMake" in out

        assert not build(), "a no-change build re-configured"
        assert not build(), "a second no-change build re-configured (a missing input registered?)"
        time.sleep(1.1)  # mtime granularity
        other.write_text("b\n")
        assert not build(), ("moving an input of a row this configure never asked "
                             "re-configured it (issue 3029)")
        for name, move in (("submodule HEAD", lambda: head.write_text("b\n")),
                           ("store row dir", lambda: (store / "11.2.0+c3657012").mkdir())):
            time.sleep(1.1)  # mtime granularity
            answer.write_text(str(tree_b))
            move()
            assert build(), f"moving the {name} did not re-configure"
            assert located() == str(tree_b), f"after the {name} moved, still located {located()}"
            tree_a, tree_b = tree_b, tree_a


ANNOUNCE = "overrides the interop pin"


def interop_self_test() -> None:
    """Issue 2533: the cmake half of the interop announcement."""
    with tempfile.TemporaryDirectory() as t:
        t = Path(t)
        pinned, other, freertos = t / "co" / "cyclonedds", t / "mine", t / "my-freertos"
        for d in (pinned, other, freertos):
            d.mkdir(parents=True)
        note = t / "note"            # the ladder's judged note, or empty
        why = "an image must speak the Cyclone DDS that ROS 2 ships"
        fake = t / "nros"
        fake.write_text(
            "#!/bin/sh\n"
            f'echo "set(NROS_LOCATE_CYCLONEDDS_SRC \\"{pinned}\\")"\n'
            f'echo "set(NROS_LOCATE_ENV_CYCLONEDDS_SOURCE_DIR \\"{pinned}\\")"\n'
            'echo "set(NROS_LOCATE_ENV_ROW_CYCLONEDDS_SOURCE_DIR \\"CYCLONEDDS_SRC\\")"\n'
            f'echo "set(NROS_LOCATE_INTEROP_CYCLONEDDS_SRC \\"{why}\\")"\n'
            'echo "set(NROS_LOCATE_INTEROP_NAME_CYCLONEDDS_SRC \\"cyclonedds-src\\")"\n'
            'echo "set(NROS_LOCATE_INTEROP_PIN_CYCLONEDDS_SRC \\"0.10.5-nros1 (05b3c9ed)\\")"\n'
            f'echo "set(NROS_LOCATE_INTEROP_PINNED_CYCLONEDDS_SRC \\"{pinned}\\")"\n'
            'echo "set(NROS_LOCATE_INTEROP_ENV_CYCLONEDDS_SOURCE_DIR \\"CYCLONEDDS_SRC\\")"\n'
            f'[ -s {note} ] && echo "set(NROS_LOCATE_INTEROP_NOTE_CYCLONEDDS_SRC \\"$(cat {note})\\")"\n'
            f'echo "set(NROS_LOCATE_FREERTOS_KERNEL \\"{t}\\")"\n'
            f'echo "set(NROS_LOCATE_ENV_FREERTOS_DIR \\"{t}\\")"\n'
            'echo "set(NROS_LOCATE_ENV_ROW_FREERTOS_DIR \\"FREERTOS_KERNEL\\")"\n'
            'echo "set(NROS_LOCATE_PROJECT \\"\\")"\n'
            "exit 0\n")
        fake.chmod(0o755)
        src = t / "src"
        src.mkdir()
        (src / "CMakeLists.txt").write_text(
            "cmake_minimum_required(VERSION 3.22)\n"
            "project(locate_interop_probe NONE)\n"
            f'include("{ROOT / MODULE}")\n'
            # Asked twice: still one line.
            "nros_locate_var(CYCLONEDDS_SOURCE_DIR)\n"
            "nros_locate_var(CYCLONEDDS_SOURCE_DIR)\n"
            "if(PROBE_SOURCE)\n"
            "  nros_locate_source(_c cyclonedds-src)\n"
            "  nros_locate_source(_c cyclonedds-src)\n"
            "endif()\n"
            "nros_locate_var(FREERTOS_DIR)\n")
        env = dict(os.environ, NROS_CLI=str(fake))
        for v in ("CYCLONEDDS_SOURCE_DIR", "FREERTOS_DIR"):
            env.pop(v, None)
        n = 0

        def configure(*defs: str) -> list[str]:
            nonlocal n
            n += 1
            out = run(["cmake", "-S", str(src), "-B", str(t / f"b{n}"), "-G", "Ninja", *defs], t, env)
            return [l for l in out.splitlines() if ANNOUNCE in l]

        expect = (f"-- nano-ros: cyclonedds-src source {other.resolve()} via arg "
                  f"(overrides the interop pin 0.10.5-nros1 (05b3c9ed): {why})")
        lines = configure(f"-DCYCLONEDDS_SOURCE_DIR={other}")
        assert lines == [expect], f"a -D over the interop pin: {lines}"
        dotted = pinned.parent / ".." / pinned.parent.name / pinned.name
        lines = configure(f"-DCYCLONEDDS_SOURCE_DIR={dotted}")
        assert lines == [], f"a -D naming the pinned tree announced: {lines}"
        lines = configure(f"-DFREERTOS_DIR={freertos}")
        assert lines == [], f"a row with no interop announced: {lines}"
        assert configure() == [], "the ladder's pinned answer announced"
        assert configure("-DPROBE_SOURCE=ON") == [], "the ladder's pinned answer announced"
        ladder = f"cyclonedds-src source {other} via env ({ANNOUNCE} 0.10.5-nros1 (05b3c9ed): {why})"
        note.write_text(ladder)
        lines = configure()
        assert lines == [f"-- nano-ros: {ladder}"], f"nros_locate_var, the ladder's override: {lines}"
        # nros_locate_source alone (the variable names the pinned tree, so
        # nros_locate_var says nothing).
        lines = configure("-DPROBE_SOURCE=ON", f"-DCYCLONEDDS_SOURCE_DIR={pinned}")
        assert lines == [f"-- nano-ros: {ladder}"], f"nros_locate_source, the ladder's override: {lines}"


def main() -> int:
    static_self_test()
    try:
        cmake_self_test()
        interop_self_test()
    except AssertionError as e:
        print(f"check-locate-configure-inputs self-test: FAILED — {e}", file=sys.stderr)
        return 1
    print("check-locate-configure-inputs self-test: OK (6 scan cases, cmake re-configure on 2 input kinds "
          "and none on an unasked row, 7 interop-override cases)")
    files = {p: (ROOT / p).read_text(errors="replace") for p in tracked_cmake()}
    errs = scan(files)
    if errs:
        print("check-locate-configure-inputs: FAILED", file=sys.stderr)
        for e in errs:
            print(f"  {e}", file=sys.stderr)
        return 1
    print(f"check-locate-configure-inputs: OK ({len(files)} cmake file(s); the ladder is asked only through {MODULE})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
