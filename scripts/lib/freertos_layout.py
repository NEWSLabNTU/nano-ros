"""Which FreeRTOS `config*` macros change a kernel type's LAYOUT -- issue 3034.

A `Static*_t` type in `FreeRTOS.h` is the caller-allocated mirror of a kernel
object (`StaticTask_t` of `TCB_t`, `StaticQueue_t` of `Queue_t`, ...), and its
size follows the `config*` macros its definition tests or sizes an array by.
When two translation units disagree on one of those, they disagree on the
size of the memory one of them hands the kernel (issue 1657's deadlock).

The set is DERIVED from the pinned `FreeRTOS.h`, never written down: every
`config*` identifier inside a `typedef struct ... } Static*_t;` definition,
with the macros of the `Static*_t` types it embeds folded in, so a kernel bump
moves the set with it.

Usage:
    python3 scripts/lib/freertos_layout.py <FreeRTOS.h>   # one macro per line
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

_TYPEDEF_OPEN = re.compile(r"^\s*typedef\s+(?:struct|union)\b")
_CLOSE_NAME = re.compile(r"\}\s*(Static\w+_t)\s*;")
_CONFIG = re.compile(r"\bconfig[A-Z0-9_][A-Za-z0-9_]*\b")
_STATIC = re.compile(r"\b(Static\w+_t)\b")


def static_types(text: str) -> dict[str, tuple[set[str], set[str]]]:
    """`Static*_t` name -> (config macros in its body, Static types it embeds)."""
    lines = text.splitlines()
    out: dict[str, tuple[set[str], set[str]]] = {}
    i = 0
    while i < len(lines):
        if not _TYPEDEF_OPEN.match(lines[i]):
            i += 1
            continue
        depth, opened, body, j = 0, False, [], i
        while j < len(lines):
            line = lines[j]
            body.append(line)
            depth += line.count("{") - line.count("}")
            opened = opened or "{" in line
            if opened and depth <= 0:
                break
            j += 1
        m = _CLOSE_NAME.search(lines[j]) if j < len(lines) else None
        if m:
            # Comments mention macros they do not test; drop them first.
            src = re.sub(r"/\*.*?\*/", " ", "\n".join(body), flags=re.S)
            src = re.sub(r"//[^\n]*", " ", src)
            embeds = set(_STATIC.findall(src)) - {m.group(1)}
            out[m.group(1)] = (set(_CONFIG.findall(src)), embeds)
        i = j + 1
    return out


def layout_macros(text: str) -> set[str]:
    """Every `config*` macro some `Static*_t` size depends on."""
    types = static_types(text)
    if not types:
        raise ValueError("no `typedef struct ... } Static*_t;` definition found")

    def closure(name: str, seen: set[str]) -> set[str]:
        if name in seen or name not in types:
            return set()
        seen.add(name)
        macros, embeds = types[name]
        acc = set(macros)
        for e in embeds:
            acc |= closure(e, seen)
        return acc

    out: set[str] = set()
    for name in types:
        out |= closure(name, set())
    return out


def self_test() -> None:
    sample = """
typedef struct xSTATIC_LIST_ITEM
{
    #if ( configUSE_LIST_DATA_INTEGRITY_CHECK_BYTES == 1 )
        TickType_t xDummy1;
    #endif
} StaticListItem_t;
typedef struct xSTATIC_TCB
{
    StaticListItem_t xDummy3[ 2 ];  /* configNOT_A_TEST is only prose */
    uint8_t ucDummy7[ configMAX_TASK_NAME_LEN ];
    #if ( configGENERATE_RUN_TIME_STATS == 1 )
        uint32_t ulDummy16;
    #endif
} StaticTask_t;
typedef struct NOT_STATIC { int configIGNORED; } Other_t;
"""
    got = layout_macros(sample)
    want = {"configUSE_LIST_DATA_INTEGRITY_CHECK_BYTES", "configMAX_TASK_NAME_LEN",
            "configGENERATE_RUN_TIME_STATS"}
    if got != want:
        raise SystemExit(f"freertos_layout self-test: got {sorted(got)}, want {sorted(want)}")
    try:
        layout_macros("int x;")
    except ValueError:
        pass
    else:
        raise SystemExit("freertos_layout self-test: a header with no Static*_t passed")


def main(argv: list[str]) -> int:
    self_test()
    if len(argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    for m in sorted(layout_macros(Path(argv[1]).read_text(errors="replace"))):
        print(m)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
