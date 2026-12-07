#!/usr/bin/env python3
"""Every producer of `nros_config_generated.h` states the codegen version range.

phase-413 W2. RFC-0090 makes every generated C/C++ header open with

    #include <rclc/detail/nros_config_generated.h>
    #ifndef NROS_CODEGEN_VERSION
    #error "nros: the generated config header did not define NROS_CODEGEN_VERSION..."

so the guard is fail-closed by design: a config header that does not define the
macros stops the build. That is right, and it means every producer of that
header has to define them or the guard fires on artifacts nobody changed.

Phase-429 W1 taught THREE producers and missed a fourth. The one it missed is
`packages/api/nros-c/include/nros/nros_config_generated_nuttx.h` (now
`nros_config_generated_buildless.h`, reached only by buildless header checks —
issue 1569), a hand-maintained twin reached then only on NuttX (`nros_config_generated.h`'s single
non-`#error` arm), so the include RESOLVED, the macros were absent, and the
guard fired on every generated message header. The nightly `nuttx` cell went
red on 2026-09-05 and stayed red.

That file has a documented history of exactly this drift — its own comments
record #167, #464 and 0954, each "a per-build size moved and this
hand-maintained twin did not". This was the fourth, and the first that is a
hard compile error rather than a silent under-size.

THE RULE, WIDER THAN THE SITE THAT BROKE (issue-0196)

Fixing only the NuttX header would leave producer number five to repeat it. A
producer is identified by what makes it one: it defines
`NROS_EXECUTOR_STORAGE_SIZE`, the macro the executor's opaque storage is sized
from. Every such file must also define `NROS_CODEGEN_VERSION` and
`NROS_CODEGEN_VERSION_MIN`.

AND THE LITERAL ONES MUST AGREE WITH THE RUNTIME

Three producers substitute the values from `crate::codegen_version`, so they
cannot drift. The NuttX fallback writes LITERALS, because it is not generated
by anything. Those are checked against
`packages/core/nros-core/src/codegen_version.range` (issue 3148) for EXACT equality — exact,
not an upper bound like every size macro in that file, because the range
belongs to the runtime and a fallback that widened it would accept a tree the
runtime rejects.

AND EACH IS DEFINED ONCE

A header that defines a macro twice compiles against the LAST definition,
while a scan that asks "what does this file define?" naturally stops at the
FIRST. The NuttX fallback carried the pair twice — two same-day fixes for one
break each added it, in different hunks, so both landed — and a bump that
edited only the first copy passed this gate while every NuttX image compiled
against the second. So a header or template producer that defines either
macro more than once FAILS, and every literal definition, not just the first,
is compared against the runtime. A `.rs` producer is exempt from the count and
only that: `nros-build-helpers/src/cpp.rs` holds two inline emitters (the C++
and the C header), one definition each, and both are format holes.

Run:  python3 scripts/check-config-header-producers.py [--self-test]
"""

import os
import re
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "lib"))
import per_item  # noqa: E402  phase-472 W6 — every definition, not the first
import git_grep  # noqa: E402  issue 1816 — a failed search is not "no match"
import codegen_range  # noqa: E402  issue 3148 -- the range file, never the .rs

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

MARKER = "NROS_EXECUTOR_STORAGE_SIZE"
RUST_CONSTS = codegen_range.RANGE_FILE


def runtime_range(text):
    """(NROS_CODEGEN_VERSION, NROS_CODEGEN_VERSION_MIN) from the text of
    `codegen_version.range`, the file the Rust constants are compiled from
    (issue 3148). Empty when it is malformed."""
    rng = codegen_range.parse_range(text)
    if rng is None:
        return {}
    return {"NROS_CODEGEN_VERSION_MIN": rng[0], "NROS_CODEGEN_VERSION": rng[1]}


def defined_macros(text, name):
    """Every token a `#define <name> <token>` gives, in file order.

    Returns the RAW tokens so a template placeholder (`@CODEGEN_VERSION@`) and a
    Rust format hole (`{codegen_version}`) are both visible as "defined but not
    a literal" — those producers substitute from the SSoT and cannot drift.
    ALL of them, not the first: the compiler keeps the last, so a scan that
    stops at the first answers a question about a line nothing compiles.
    """
    return [d.value for d in per_item.c_defines(text) if d.name == name and d.value]


def defined_macro(text, name):
    """The first token, or None — kept for the self-test's single-define cases."""
    toks = defined_macros(text, name)
    return toks[0] if toks else None


def file_problems(rel, text, rng):
    """(problems, literal_count) for one producer. Pure, so the self-test drives it."""
    problems = []
    literal_checked = 0
    for name in ("NROS_CODEGEN_VERSION", "NROS_CODEGEN_VERSION_MIN"):
        toks = defined_macros(text, name)
        if not toks:
            problems.append(
                f"  {rel}: defines {MARKER} but not {name}.\n"
                f"      Every generated header `#include`s the config header and\n"
                f"      `#error`s when this macro is absent (RFC-0090), so this\n"
                f"      producer breaks the build of every message it reaches."
            )
            continue
        if len(toks) > 1 and not rel.endswith(".rs"):
            problems.append(
                f"  {rel}: defines {name} {len(toks)} times ({', '.join(toks)}).\n"
                f"      The compiler keeps the LAST definition; a reader, a reviewer\n"
                f"      and a gate all find the FIRST. A bump that edits one copy\n"
                f"      passes review and compiles against the other. Define it once."
            )
        for tok in toks:
            if re.fullmatch(r"\d+", tok):
                literal_checked += 1
                if int(tok) != rng[name]:
                    problems.append(
                        f"  {rel}: {name} is {tok}, the runtime says {rng[name]}.\n"
                        f"      EXACT, not an upper bound like the size macros: the range\n"
                        f"      belongs to the runtime, and widening it here accepts a\n"
                        f"      tree the runtime rejects."
                    )
    return problems, literal_checked


def producers(root):
    """Files that define the storage-size macro: the config-header producers."""
    out = git_grep.run(["-l", MARKER, "--", "*.h", "*.template", "*.rs", "*.jinja"], root).split()
    # `codegen_version.rs` and the gates themselves would match on a mention.
    return [f for f in out if not f.startswith("scripts/")]


def self_test():
    per_item.self_test()  # the shared helper's own controls (phase-472 W6)
    t = "#define NROS_CODEGEN_VERSION 3\n#define NROS_CODEGEN_VERSION_MIN 2\n"
    assert defined_macro(t, "NROS_CODEGEN_VERSION") == "3"
    assert defined_macro(t, "NROS_CODEGEN_VERSION_MIN") == "2"
    assert defined_macro(t, "NROS_NOPE") is None
    # A placeholder counts as DEFINED and is not compared as a literal.
    assert defined_macro("#define NROS_CODEGEN_VERSION @CODEGEN_VERSION@\n",
                         "NROS_CODEGEN_VERSION") == "@CODEGEN_VERSION@"
    assert defined_macro("#define NROS_CODEGEN_VERSION {codegen_version}\n",
                         "NROS_CODEGEN_VERSION") == "{codegen_version}"
    # The range file reads as `<min> <max>`, and a malformed one reads as
    # nothing, so the gate below refuses rather than comparing against it.
    r = runtime_range("4 7\n")
    assert r == {"NROS_CODEGEN_VERSION": 7, "NROS_CODEGEN_VERSION_MIN": 4}, r
    assert runtime_range("7 4\n") == {}, "min > max must read as malformed"
    # Duplicates: refused in a header even when the values agree, and a stale
    # SECOND copy is caught as a value mismatch — the copy the compiler uses.
    rng = {"NROS_CODEGEN_VERSION": 3, "NROS_CODEGEN_VERSION_MIN": 2}
    assert file_problems("x.h", t, rng) == ([], 2)
    dup_same = t + t
    probs, _ = file_problems("x.h", dup_same, rng)
    assert any("2 times" in p for p in probs), probs
    half_bump = t.replace(" 3\n", " 4\n", 1) + t  # first copy bumped, last not
    probs, _ = file_problems("x.h", half_bump, {**rng, "NROS_CODEGEN_VERSION": 4})
    assert any("is 3, the runtime says 4" in p for p in probs), probs
    # A `.rs` producer may hold one emitter per header; the count is not refused.
    rs_two = "#define NROS_CODEGEN_VERSION {v}\n#define NROS_CODEGEN_VERSION_MIN {m}\n" * 2
    assert file_problems("x.rs", rs_two, rng) == ([], 0)
    sys.stdout.write("check-config-header-producers self-test: OK\n")


def main():
    if "--self-test" in sys.argv:
        self_test()
        return 0
    self_test()

    try:
        with open(os.path.join(ROOT, RUST_CONSTS), encoding="utf8") as fh:
            rng = runtime_range(fh.read())
    except OSError:
        rng = {}
    if len(rng) != 2:
        sys.stderr.write(
            f"error: could not read both constants from {RUST_CONSTS}.\n"
            "This gate would then compare against nothing and pass vacuously.\n"
        )
        return 1

    files = producers(ROOT)
    if not files:
        sys.stderr.write(
            f"error: no file defines {MARKER}. Either the marker moved or the\n"
            "walk is broken; a gate over an empty set is not a pass.\n"
        )
        return 1

    problems = []
    literal_checked = 0
    for rel in files:
        try:
            with open(os.path.join(ROOT, rel), encoding="utf8") as fh:
                text = fh.read()
        except OSError:
            continue
        p, n = file_problems(rel, text, rng)
        problems += p
        literal_checked += n

    if problems:
        sys.stderr.write(
            "check-config-header-producers: %d problem(s)\n\n" % len(problems)
        )
        for p in problems:
            sys.stderr.write(p + "\n\n")
        sys.stderr.write(
            "  A producer is any file defining %s. Phase-429 W1 taught three of\n"
            "  them and missed the NuttX fallback, and the nightly `nuttx` cell was\n"
            "  red for two days on the resulting #error.\n" % MARKER
        )
        return 1

    print(
        f"check-config-header-producers: OK — {len(files)} producer(s) of "
        f"nros_config_generated.h, each states the codegen version range; "
        f"{literal_checked} literal value(s) match the runtime "
        f"({rng['NROS_CODEGEN_VERSION_MIN']}..={rng['NROS_CODEGEN_VERSION']})."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
