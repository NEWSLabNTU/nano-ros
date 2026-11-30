#!/usr/bin/env python3
"""A FreeRTOS `config*` macro reaches the compiler through FreeRTOSConfig.h ONLY.

Issue 1657. `configUSE_TRACE_FACILITY` changes the layout of `TCB_t` /
`StaticTask_t` and `Queue_t` / `StaticQueue_t`. The cmake road passed it as
`target_compile_definitions(freertos_kernel PUBLIC configUSE_TRACE_FACILITY=1)`,
which reached the kernel and the cmake targets linking it — and not the C that
cargo compiles (zenoh-pico in `zpico-sys`), which reads the SAME
FreeRTOSConfig.h without the `-D`. Two views of one struct: zenoh-pico embedded
a 72-byte `StaticSemaphore_t` that the kernel initialised as 80, the overrun
rewrote the neighbouring mutex's type byte, and every cmake-built zenoh C/C++
FreeRTOS image deadlocked in session open. It stayed latent until issue 1598
turned on `configSUPPORT_STATIC_ALLOCATION` (kernel objects embedded in caller
memory), and stayed hidden for two days more because no merge-gating lane boots
one of those images.

The class is "a kernel config fact with more than one carrier": a build file can
only ever reach SOME of the compilers that include FreeRTOSConfig.h, so any
`config*` macro on a command line is a split waiting for a layout-sensitive
value. The rule is therefore about the carrier, not about this one macro.

Scope: every TRACKED build file — cmake, `CMakeLists.txt`, Rust build scripts and
board build helpers, `just` recipes, shell/python scripts, workflows.

The same fact has a SECOND carrier, which this also refuses (issue 3034): a
config header that DEFINES a layout-changing `config*` macro under a branch on
(or with a value from) a macro the headers themselves never define. That macro
arrives from a build file (`NROS_FREERTOS_BUDGET_SERVER`, through
`nros_freertos_config_define` on the cmake road and a board `build.rs` on the
cargo road), and like a `-Dconfig*` it reaches only some of the compilers
including FreeRTOSConfig.h. Phase-575 W5 wrote exactly that: a per-image input
turned on `configGENERATE_RUN_TIME_STATS`, which adds a word to `StaticTask_t`,
so the kernel and zenoh-pico would have disagreed on its size.

"Layout-changing" is DERIVED from the pinned `FreeRTOS.h`
(`scripts/lib/freertos_layout.py`): a macro some `Static*_t` definition tests
or sizes an array by. A macro that only changes behaviour (time slicing) or a
kernel-private value (the heap size) is still free to follow a per-image input.
What a text scan cannot read (a vendor port's own config, a header outside the
tree) is the link-time check's job: every FreeRTOS TU states the sizes it sees
(`nros_freertos_layout.h`), and a disagreement fails the image's link.

    check-freertos-config-single-carrier.py             # the gate (selftest first)
    check-freertos-config-single-carrier.py --branches  # the second carrier
    check-freertos-config-single-carrier.py --selftest  # controls only

The second carrier is its own recipe, `freertos-config-branch-carriers`, because
it reads the pinned kernel (`needs:freertos-kernel`), which the fast lane does
not provision; gate.yml runs it in the job that does.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import check_skip  # noqa: E402
import freertos_config  # noqa: E402
import freertos_layout  # noqa: E402
import source_locate  # noqa: E402

GATE = "check-freertos-config-single-carrier"

# A path is ALLOWED only with a reason that says why it cannot split a layout.
ALLOWED = {
    "scripts/check-sched-dim-arms-compile.sh": (
        "a -fsyntax-only probe of the SMP scheduling arms: ONE translation unit, "
        "no image, no second compiler to disagree with"
    ),
    "scripts/check-freertos-config-single-carrier.py": "this gate (its own controls)",
}

PATTERNS = [
    # -DconfigFOO / -DconfigFOO=1 on any command line or flags string
    re.compile(r"-Dconfig[A-Z][A-Z0-9_]*"),
    # cc-rs: build.define("configFOO", ...)
    re.compile(r"\.define\(\s*\"config[A-Z][A-Z0-9_]*\""),
    # cmake: target_compile_definitions / add_compile_definitions / add_definitions
    re.compile(
        r"(?:target_compile_definitions|add_compile_definitions|add_definitions)"
        r"\s*\([^)]*?\bconfig[A-Z][A-Z0-9_]*",
        re.S,
    ),
]


def _is_build_file(path: str) -> bool:
    if path.startswith(("third-party/", "docs/", "book/")):
        return False
    name = path.rsplit("/", 1)[-1]
    return (
        path.endswith((".cmake", ".just", ".sh", ".py", ".yml", ".yaml"))
        or name in ("CMakeLists.txt", "justfile", "build.rs")
        or (path.startswith("packages/boards/") and path.endswith(".rs"))
        or (path.startswith("packages/platform/") and path.endswith(".rs"))
        or (path.startswith("packages/rmw/") and "build" in path and path.endswith(".rs"))
    )


def scan_text(text: str) -> list[tuple[int, str]]:
    hits = []
    for pat in PATTERNS:
        for m in pat.finditer(text):
            line = text.count("\n", 0, m.start()) + 1
            hits.append((line, m.group(0).splitlines()[-1].strip()))
    return sorted(set(hits))


def tracked_build_files() -> list[str]:
    out = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "-z"],
        check=True,
        capture_output=True,
    ).stdout.decode()
    return [p for p in out.split("\0") if p and _is_build_file(p)]


def selftest() -> None:
    bad = [
        "target_compile_definitions(freertos_kernel PUBLIC configUSE_TRACE_FACILITY=1)",
        "target_compile_definitions(k\n    PUBLIC\n    configSUPPORT_STATIC_ALLOCATION=1)",
        'set(CMAKE_C_FLAGS "${CMAKE_C_FLAGS} -DconfigUSE_TRACE_FACILITY=1")',
        'build.define("configUSE_TRACE_FACILITY", "1");',
    ]
    good = [
        "target_compile_definitions(freertos_kernel PUBLIC NROS_TRACE=1)",
        "# configUSE_TRACE_FACILITY is stated in FreeRTOSConfig.h",
        'build.define("NROS_TRACE", "1");',
        "-D__int64_t_defined=1",
    ]
    for s in bad:
        if not scan_text(s):
            raise SystemExit(f"selftest: missed a carrier: {s!r}")
    for s in good:
        if scan_text(s):
            raise SystemExit(f"selftest: false positive: {s!r}")


# --- the second carrier: a config-header branch on a per-image input ---------

_DIRECTIVE = re.compile(r"^\s*#\s*(\w+)\b(.*)$")
_IDENT = re.compile(r"\b[A-Za-z_][A-Za-z0-9_]*\b")
_NOT_INPUTS = {"defined", "and", "or", "not", "sizeof"}


def config_headers() -> list[str]:
    """Tracked FreeRTOS config headers: every board's and the family's."""
    out = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "-z", "--",
         "*FreeRTOSConfig.h", "*nros_freertos_family_config.h"],
        check=True, capture_output=True,
    ).stdout.decode()
    return sorted(p for p in out.split("\0") if p and not p.startswith("third-party/"))


def inline(path: Path, family: Path, depth: int = 0) -> list[tuple[str, int, str]]:
    """(file, line, text) for `path` with its quoted includes inlined, looked up
    beside the including file and then in the family dir (issue 2687)."""
    if depth > 8 or not path.is_file():
        return []
    rows: list[tuple[str, int, str]] = []
    try:
        rel = str(path.relative_to(ROOT))
    except ValueError:
        rel = str(path)
    for n, line in enumerate(path.read_text(errors="replace").splitlines(), 1):
        m = re.match(r'\s*#\s*include\s+"([^"]+)"', line)
        if m:
            for d in (path.parent, family):
                if (d / m.group(1)).is_file():
                    rows.extend(inline(d / m.group(1), family, depth + 1))
                    break
            continue
        rows.append((rel, n, line))
    return rows


def _strip_comments(rows: list[tuple[str, int, str]]) -> list[tuple[str, int, str]]:
    out, in_block = [], False
    for f, n, line in rows:
        s, i = "", 0
        while i < len(line):
            if in_block:
                j = line.find("*/", i)
                if j < 0:
                    i = len(line)
                else:
                    in_block, i = False, j + 2
            elif line.startswith("/*", i):
                in_block, i = True, i + 2
            elif line.startswith("//", i):
                break
            else:
                s += line[i]
                i += 1
        out.append((f, n, s))
    return out


def _join_continuations(rows: list[tuple[str, int, str]]) -> list[tuple[str, int, str]]:
    out: list[tuple[str, int, str]] = []
    buf = None
    for f, n, line in rows:
        if buf is None:
            buf = (f, n, line)
        else:
            buf = (buf[0], buf[1], buf[2] + " " + line)
        if buf[2].rstrip().endswith("\\"):
            buf = (buf[0], buf[1], buf[2].rstrip()[:-1])
            continue
        out.append(buf)
        buf = None
    if buf is not None:
        out.append(buf)
    return out


def _inputs(expr: str, defined_here: set[str]) -> set[str]:
    """Identifiers in `expr` that are external inputs: not a `config*` macro
    (the first carrier rule covers those), not defined by these headers, not a
    compiler predefine (`__*`)."""
    return {
        i for i in _IDENT.findall(expr)
        if i not in _NOT_INPUTS and i not in defined_here
        and not i.startswith("config") and not i.startswith("__")
        and not i[0].isdigit()
    }


def branch_carriers(rows: list[tuple[str, int, str]], layout: set[str]) -> list[str]:
    """Each `#define <layout macro>` chosen by an external input: under an
    `#if` on one, or with one in its value."""
    rows = _join_continuations(_strip_comments(rows))
    defined_here = set()
    for _f, _n, line in rows:
        m = _DIRECTIVE.match(line)
        if m and m.group(1) == "define":
            name = re.match(r"\s*([A-Za-z_]\w*)", m.group(2))
            if name:
                defined_here.add(name.group(1))
    stack: list[set[str]] = []
    hits = []
    for f, n, line in rows:
        m = _DIRECTIVE.match(line)
        if not m:
            continue
        kw, rest = m.group(1), m.group(2)
        if kw in ("if", "ifdef", "ifndef"):
            stack.append(_inputs(rest, defined_here))
        elif kw == "elif" and stack:
            stack[-1] = stack[-1] | _inputs(rest, defined_here)
        elif kw == "endif" and stack:
            stack.pop()
        elif kw == "define":
            dm = re.match(r"\s*([A-Za-z_]\w*)(\([^)]*\))?\s*(.*)$", rest)
            if not dm or dm.group(1) not in layout:
                continue
            ext = set().union(*stack) if stack else set()
            ext |= _inputs(dm.group(3), defined_here)
            if ext:
                hits.append(
                    f"  {f}:{n}: `{dm.group(1)}` (a Static*_t size depends on it) is "
                    f"chosen by {', '.join(sorted(ext))}, which these headers never define"
                )
    return hits


def branch_selftest() -> None:
    layout = {"configGENERATE_RUN_TIME_STATS", "configUSE_TRACE_FACILITY"}
    def rows(text: str) -> list[tuple[str, int, str]]:
        return [("t.h", i, l) for i, l in enumerate(text.splitlines(), 1)]
    bad = [
        # issue 3034's own shape
        "#if defined(NROS_FREERTOS_BUDGET_SERVER) && NROS_FREERTOS_BUDGET_SERVER\n"
        "#define configGENERATE_RUN_TIME_STATS 1\n#endif",
        "#ifdef NROS_TRACE\n#else\n#define configUSE_TRACE_FACILITY 0\n#endif",
        "#define configUSE_TRACE_FACILITY (NROS_TRACE)",
        "#if X\n#if 1\n#define configUSE_TRACE_FACILITY \\\n  1\n#endif\n#endif",
    ]
    good = [
        "#ifndef configUSE_TRACE_FACILITY\n#define configUSE_TRACE_FACILITY 1\n#endif",
        "#ifdef NROS_TRACE\n#define configUSE_TICK_HOOK 1\n#endif",  # behaviour only
        "#define BOARD_SMP 1\n#if BOARD_SMP\n#define configUSE_TRACE_FACILITY 1\n#endif",
        "#if defined(__ARM_FP)\n#define configUSE_TRACE_FACILITY 1\n#endif",
        "/* #if NROS_X */\n#define configUSE_TRACE_FACILITY 1",
    ]
    for s in bad:
        if not branch_carriers(rows(s), layout):
            raise SystemExit(f"selftest: missed a branch carrier: {s!r}")
    for s in good:
        if branch_carriers(rows(s), layout):
            raise SystemExit(f"selftest: false branch carrier: {s!r}")


def check_branches() -> tuple[list[str], int] | None:
    """(problems, headers scanned), or None when no pinned kernel is here."""
    kernel = source_locate.source_dir("freertos-kernel")
    header = kernel / "include" / "FreeRTOS.h" if kernel else None
    if header is None or not header.is_file():
        return None
    layout = freertos_layout.layout_macros(header.read_text(errors="replace"))
    family = freertos_config.family_config_dir()
    problems = []
    headers = config_headers()
    for rel in headers:
        problems += branch_carriers(inline(ROOT / rel, family), layout)
    return sorted(set(problems)), len(headers)


def main(argv: list[str]) -> int:
    selftest()
    branch_selftest()
    freertos_layout.self_test()
    if "--selftest" in argv:
        print("check-freertos-config-single-carrier: selftest OK")
        return 0
    if "--branches" in argv:
        return main_branches()
    problems = []
    files = tracked_build_files()
    for path in files:
        if path in ALLOWED:
            continue
        try:
            text = (ROOT / path).read_text(errors="replace")
        except OSError:
            continue
        for line, what in scan_text(text):
            problems.append(f"  {path}:{line}: {what}")
    if problems:
        print(
            "check-freertos-config-single-carrier: a FreeRTOS `config*` macro is passed\n"
            "by a build file. State it in FreeRTOSConfig.h instead: a `-D` reaches only\n"
            "the compilers that one file drives, and a layout-changing value split that\n"
            "way deadlocked every cmake-built zenoh FreeRTOS image (issue 1657).\n"
            + "\n".join(problems),
            file=sys.stderr,
        )
        return 1
    print(f"check-freertos-config-single-carrier: OK ({len(files)} build files scanned)")
    return 0


def main_branches() -> int:
    branches = check_branches()
    if branches is None:
        return check_skip.unverified(
            GATE,
            "no pinned FreeRTOS kernel here (`nros locate freertos-kernel` found none), "
            "so the layout-changing macro set cannot be derived and the config headers' "
            "branches were not checked (`nros setup` provisions it)",
        )
    branch_problems, headers = branches
    if branch_problems:
        print(
            "check-freertos-config-single-carrier: a config header chooses a\n"
            "layout-changing FreeRTOS macro from a macro the headers never define,\n"
            "i.e. from a build file's -D (issue 3034). That input reaches only the\n"
            "compilers that one build file drives, so the kernel and zenoh-pico can\n"
            "disagree on a Static*_t size. State the macro unconditionally, or derive\n"
            "the branch from something the headers define.\n"
            + "\n".join(branch_problems),
            file=sys.stderr,
        )
        return 1
    print(f"check-freertos-config-single-carrier --branches: OK ({headers} config headers scanned)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
