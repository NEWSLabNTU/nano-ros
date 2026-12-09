#!/usr/bin/env python3
"""Issue 3159 -- zenoh-pico never hands a Zephyr `uart_fifo_fill` more than 255 bytes.

Zephyr's `uart_stm32` (3.7) counts the bytes one `fifo_fill` writes in a
`uint8_t` and loops while TXE stays set, with interrupts locked. A length over
255 wraps that counter, so the call never returns wherever TXE re-asserts at
once: Renode's USART, or any UART whose FIFO drains faster than the loop. Real
silicon hides it. Issue 3159 measured it: once the runtime's writers became
undeclared puts carrying the whole key expression (issue 2956), a 367-byte frame
reached zenoh-pico's TX ISR, which handed the driver the whole ring claim, and
the Nucleo Renode twin locked up in the ISR after its second publish.

THE RULE. In the zenoh-pico source nano-ros builds, every `uart_fifo_fill(`
call takes its length -- the third argument -- from `_z_serial_fill_len(...)`,
and `_Z_ZEPHYR_SERIAL_FIFO_FILL_MAX`, the cap that helper applies, is defined
as a number no larger than 255. The whole `src/` tree is scanned, not one file,
so a second call site added anywhere is held to the same rule. A scan that
finds NO call fails: the rule would then hold of nothing, which is a moved
call, not a fixed one.

The source is LOCATED (RFC-0103 D5), as `c-array-guard-probe` locates it; where
it is absent (the push lane checks out no submodule) the gate records NOT
VERIFIED in the skip ledger rather than passing.

Buildless. Self-tests on every run.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import check_skip  # noqa: E402
from source_locate import located_or_dest  # noqa: E402

GATE = "zephyr-uart-fill-cap"
HELPER = "_z_serial_fill_len"
CAP_MACRO = "_Z_ZEPHYR_SERIAL_FIFO_FILL_MAX"
LIMIT = 255

_COMMENT = re.compile(r"/\*.*?\*/|//[^\n]*", re.S)
_CAP_DEF = re.compile(r"^\s*#\s*define\s+" + CAP_MACRO + r"\s+(\d+)[uU]?\b", re.M)


def _strip_comments(text: str) -> str:
    # Keep line numbers: replace each comment with as many newlines as it held.
    return _COMMENT.sub(lambda m: "\n" * m.group(0).count("\n"), text)


def _args(text: str, open_paren: int) -> list[str] | None:
    """The top-level comma-separated arguments of the call whose `(` is at
    `open_paren`, or None if the parentheses never close."""
    depth, start, out = 0, open_paren + 1, []
    for i in range(open_paren, len(text)):
        c = text[i]
        if c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
            if depth == 0:
                out.append(text[start:i].strip())
                return out
        elif c == "," and depth == 1:
            out.append(text[start:i].strip())
            start = i + 1
    return None


def scan(text: str, name: str) -> tuple[int, list[str], int | None]:
    """(calls found, violations, cap value or None) for one C source."""
    code = _strip_comments(text)
    calls, bad = 0, []
    for m in re.finditer(r"\buart_fifo_fill\s*\(", code):
        calls += 1
        line = code.count("\n", 0, m.start()) + 1
        args = _args(code, m.end() - 1)
        if args is None or len(args) != 3:
            bad.append(f"{name}:{line}: uart_fifo_fill call does not parse as three arguments")
            continue
        if not re.match(r"^" + HELPER + r"\s*\(", args[2]):
            bad.append(
                f"{name}:{line}: uart_fifo_fill length is `{args[2]}`, not `{HELPER}(...)` "
                f"(a length over {LIMIT} never returns on uart_stm32 -- issue 3159)"
            )
    cap = _CAP_DEF.search(code)
    return calls, bad, (int(cap.group(1)) if cap else None)


def check_tree(src: Path) -> list[str]:
    total, problems, caps = 0, [], []
    # walk-ok: the located zenoh-pico may be a store copy with no git index, and the walk is scoped to its src/
    for path in sorted(src.rglob("*.c")):  # walk-ok: see above
        text = path.read_text(errors="replace")
        calls, bad, cap = scan(text, str(path.relative_to(src.parent)))
        total += calls
        problems += bad
        if cap is not None:
            caps.append((path, cap))
    if total == 0:
        problems.append(f"no uart_fifo_fill call under {src}: the rule holds of nothing (moved?)")
    elif not caps:
        problems.append(f"{CAP_MACRO} is defined nowhere under {src}")
    for path, cap in caps:
        if cap > LIMIT:
            problems.append(f"{path}: {CAP_MACRO} is {cap}, over {LIMIT}")
    return problems


def self_test() -> None:
    good = (
        f"#define {CAP_MACRO} 255u\n"
        "/* uart_fifo_fill(dev, data, n) in a comment is not a call */\n"
        f"int w = uart_fifo_fill(dev, data, {HELPER}(n));\n"
    )
    cases = [
        (good, 1, 0, 255),
        ("int w = uart_fifo_fill(dev, data, (int)n);\n", 1, 1, None),
        (f"int w = uart_fifo_fill(dev, f(a, b), {HELPER}(min(n, m)));\n", 1, 0, None),
        (f"#define {CAP_MACRO} 256\n", 0, 0, 256),
        ("x = uart_fifo_fill(dev, data);\n", 1, 1, None),
    ]
    for i, (text, want_calls, want_bad, want_cap) in enumerate(cases):
        calls, bad, cap = scan(text, "t.c")
        if (calls, len(bad), cap) != (want_calls, want_bad, want_cap):
            sys.exit(
                f"check-{GATE}: SELFTEST FAIL -- case {i} gave "
                f"({calls}, {len(bad)}, {cap}), want ({want_calls}, {want_bad}, {want_cap})"
            )


def main() -> int:
    self_test()
    src = located_or_dest("zenoh-pico") / "src"
    if not src.is_dir():
        return check_skip.unverified(
            GATE,
            f"zenoh-pico source not present at {src} "
            "(provision it; `nros locate zenoh-pico` names where it is expected)",
        )
    problems = check_tree(src)
    if problems:
        for p in problems:
            print(f"check-{GATE}: {p}", file=sys.stderr)
        return 1
    print(f"check-{GATE}: OK -- every uart_fifo_fill length goes through {HELPER} (cap <= {LIMIT})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
