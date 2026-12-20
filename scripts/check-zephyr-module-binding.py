#!/usr/bin/env python3
"""Every `west build` that CONFIGURES a nano-ros image must name THIS checkout's
`nros` module — issue 1379.

THE RULE
--------

A Zephyr image gets the `nros` module from west's project list. A workspace
provisioned before phase-449 W1 binds that list to whichever checkout ran
`just zephyr setup`, and since phase-440 W4 the default workspace is
`$NROS_HOME/workspaces/zephyr/<version>` — ONE directory shared by every
checkout on the host. A build launched from checkout B therefore compiles
checkout A's `zephyr/`, platform sources and public headers next to B's entry
code, and nothing says so. Measured in the build dir issue 1379 was filed from:
every cache entry the invoking build set named the invoking checkout, and
`NROS_REPO_DIR` — the one derived from the MODULE — named another clone.

So a configuring `west build` has to pass `-DZEPHYR_EXTRA_MODULES=<checkout>`,
and it has to take that value from `scripts/lib/zephyr-module.sh` rather than
spelling it again.

WHY A GATE
----------

phase-449 W1 fixed this for three builders. There were seven, and the one issue
1379 reports (`just zephyr build-one`) was not among the three. That is exactly
CLAUDE.md's "fix the CLASS, not the reported site" — a rule with no gate gets
re-broken by the next call site, and this one's failure mode is a WRONG IMAGE
that still links, not a build error anybody would notice.

WHAT COUNTS
-----------

* A `west build` that names a SOURCE DIRECTORY configures. It must carry the
  module.
* A `west build -t <target>` re-enters an existing build directory (`-t run`,
  `-t menuconfig`). It configures nothing and needs nothing.
* `EXEMPT` lists the invocations that genuinely do not consume the module, each
  with the reason. An exemption is a claim about the application being built,
  so it names the file and the marker text, never a bare path.

A NOTE FOR WHOEVER EXTENDS THIS
-------------------------------

Two defects were found in this gate before it merged, and they are the same
defect: an AUTHORED PREDICATE whose reach is not the rule it enforces (issue
0196's shape, which CLAUDE.md indexes and which the 2026-07-28 audit found in
four gates at once). Neither was visible from reading the predicate, and both
printed a confident OK.

  * The file set was an `os.walk` that pruned directories named `build` — so
    it never saw `scripts/build/`, which holds the tree's busiest west builder.
    Reach NARROWER than the rule. Fixed by going through the git index
    (`scripts/lib/tracked.py`), which `check-no-tracked-file-find` requires
    anyway.
  * The array exemption matched any `${x[@]}` anywhere in the command, so it
    fired on the command NAME `"${west_cmd[@]}"` and stopped noticing a
    missing flag in `just zephyr build-one` — the recipe issue 1379 was
    reported from. Reach WIDER than the rule.

So: when you widen or narrow anything here, write the mutant into `selftest()`
FIRST and watch it fail. Every row in there is a real miss, not an imagined
one, and the two above are rows 9-13.

Run: python3 scripts/check-zephyr-module-binding.py [--list] [--selftest]
"""

from __future__ import annotations

import functools
import os
import re
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "lib"))
from tracked import tracked  # noqa: E402  (after the sys.path insert, by design)
from check_just_sources import just_sources  # noqa: E402  phase-472 W2
import comments  # noqa: E402  phase-472 W3

HELPER = os.path.join("scripts", "lib", "zephyr-module.sh")

# Where an invocation can live. Prose (docs/, book/) is deliberately out: a
# command in a document is an illustration, and gating it would make the gate a
# style checker for English.
SEARCH_DIRS = ("just", "scripts", "tests", "ci")
SEARCH_SUFFIXES = (".just", ".sh", ".bash")
# phase-472 W2 — reach beyond the four dirs. The justfile GRAPH
# (`check_just_sources.just_sources`) brings the extensionless root `justfile`;
# CI steps (`.github/**/*.yml`, composite actions included) run west too; and
# a Python driver spells the call as an argv LIST, which the shell regexes
# below cannot see — `colcon_nano_ros/task/nros/build.py` ran a configuring
# `west build` for as long as this gate existed.
EXTRA_DIRS = (".github", "packages")
EXTRA_SUFFIXES = (".yml", ".yaml", ".py", ".rs")

# The west invocation, in every spelling this tree uses: `west build`,
# `"${west_cmd[@]}" build`, `… -m west build`.
WEST_BUILD = re.compile(r"(?:\bwest\b|west_cmd\[@\]\}\"?)\s+build\b")

# ...and the spelling this gate could not see until issue 1458: west invoked
# with its WHOLE argv in an array — `env "${tc_env[@]}" west "${args[@]}"`,
# which is `scripts/build/west-fixtures.sh`, the builder of all five west
# fixtures and therefore of tier 2's entire west cover.
#
# `build` is not on the line at all, so `WEST_BUILD` never matched and the file
# was never harvested: the gate printed OK over a builder that named no module,
# for as long as the rule has existed. Reach NARROWER than the rule — the third
# instance of issue 0196's shape in this one gate, and the docstring above
# predicted it in as many words.
#
# An argv-array invocation cannot be read from the line, so it is treated as a
# configuring build and must earn the assembled-flags exemption like any other:
# the FILE has to name the flag and call the helper on one line. That is
# strictly what `zephyr-fixture-run-one.sh` already demonstrates.
WEST_ARGV = re.compile(r"(?:\bwest\b|west_cmd\[@\]\}\"?)\s+\"?\$\{(\w+)\[@\]\}")
WEST_INVOCATION = re.compile(
    f"(?:{WEST_BUILD.pattern})|(?:{WEST_ARGV.pattern})"
)

# A west invocation only counts in COMMAND POSITION. The tree mentions
# `west build` ~30 times in comments, `echo`-ed remedies and help text, and a
# gate that cannot tell prose from a command is a gate about prose: it would
# demand a `-D` flag inside a sentence, and every author would learn to reword
# the sentence. The prefix must therefore end at a shell command boundary.
# A BACKTICK is deliberately not a boundary here. Legacy `` `cmd` `` command
# substitution would qualify, and nothing in this tree spells west that way,
# while markdown-style backticks around `west build` in prose are everywhere —
# including inside the block comment at the head of
# `scripts/build/zephyr-fixture-run-one.sh`, which is neither `#`-prefixed nor
# printed and so is invisible to the other two filters.
# `env VAR=… [VAR=…] west …` is command position too. The prefix ends in a
# QUOTE there (`env "${tc_env[@]}" `), so none of the boundaries below reached
# it and `scripts/build/west-fixtures.sh` fell out of the harvest on this test
# as well as on `WEST_ARGV` — two independent reasons the busiest west builder
# in the tree was invisible, either of which alone kept it so.
COMMAND_POSITION = re.compile(
    r"(?:^\s*|[;&|(){}]\s*|\brun:\s*|\b(?:then|do|else|if|elif|while|until|time)\s+|"
    r"\$\(\s*|!\s*|-m\s+|\benv\s+(?:\S+\s+)*)$"
)
# `echo`/`printf`/`log_*` before the match means the invocation is TEXT being
# printed — a remedy the script is telling a human to run, in another tree.
PRINTING = re.compile(r"\b(?:echo|printf|cat|log_info|log_warn|log_error|die)\b")
# An ellipsis is how this tree writes "and the rest of the flags": documentation
# by construction, and never a command anyone runs.
ELLIPSIS = "..."

# The sanctioned ways to supply the module. All of them route through the
# helper; a hand-written `-DZEPHYR_EXTRA_MODULES=<something>` is a second
# spelling and fails, which is the point of having one.
SANCTIONED = ("nros_module_arg", "nros_zephyr_module_cmake_arg", "nros_zephyr_module_root")

# `-t <target>` — a rebuild inside an existing build dir, never a configure.
TARGET_RUN = re.compile(r"(?:^|\s)-t\s+\S")

# An invocation whose flags are ASSEMBLED elsewhere in the same file —
# `scripts/build/zephyr-fixture-run-one.sh` builds its `-D` list with
# `replace_or_append_arg` and expands it as `"${west_extra[@]}"`, so the
# sanctioned token is a hundred lines from the `west build` line.
#
# This exemption has to be narrow in TWO directions at once, because its first
# version was wide in both and the wideness was invisible:
#
#   * it matched ANY `${x[@]}` in the command, including the command NAME.
#     `just/zephyr-dev.just` invokes west as `"${west_cmd[@]}" build …` (the
#     4.4 line runs west through a venv interpreter), so the exemption fired
#     on the command word and the flag's presence stopped mattering — for the
#     exact recipe issue 1379 was reported from. Deleting `"$nros_module_arg"`
#     from that line left the gate printing OK. So a qualifying expansion must
#     appear AFTER the `build` sub-command, where an ARGUMENT lives.
#   * it accepted any sanctioned token ANYWHERE in the file, including the one
#     on a `nros_module_arg=…` line whose value the mutated command no longer
#     used. So the file must also demonstrably assemble the FLAG: one line
#     naming `ZEPHYR_EXTRA_MODULES` and calling the helper.
#
# Either half alone closes that mutant; both are kept because they fail for
# different reasons and a later edit is unlikely to defeat both at once.
ARRAY_EXPANSION = re.compile(r"\$\{\w+\[@\]\}")
# A line that builds the module flag itself — `replace_or_append_arg
# "-DZEPHYR_EXTRA_MODULES" "$(nros_zephyr_module_root …)"`. The flag NAME and
# the helper on one line is the evidence; either alone is not.
FLAG_NAME = "ZEPHYR_EXTRA_MODULES"

# file -> (marker substring, reason), or a list of them for a file with more
# than one exempt build. The marker keeps the exemption pinned to the
# invocation it was written for: move the build and the exemption stops
# matching rather than silently covering a different one.
EXEMPT = {
    os.path.join("scripts", "probe", "twin", "smoke.sh"): (
        "-DNROS_IMAGE=twin",
        "twin probe track (phase-524 W4a): runs in a container with NO "
        "checkout, on the installed release, so there is no zephyr-module.sh "
        "to source; it names the installed SDK root, `$(nros dev sdk root)`, which "
        "is the nros module, the way the Zephyr chapter's own build line does.",
    ),
    os.path.join("just", "zephyr-dev.just"): [
        (
            "tests/zephyr-c-smoke",
            "the C-port smoke app is standalone: its CMakeLists pulls "
            "nros-platform-zephyr's two C files in by relative path and loads no "
            "nros module at all, so there is no module for a second checkout to "
            "supply (tests/zephyr-c-smoke/CMakeLists.txt).",
        ),
        (
            "tests/zephyr-tracing-custom-backend",
            "issue 2878's app is plain Zephyr: it tests the Zephyr TREE the "
            "patch set leaves (an out-of-tree tracing backend), links no "
            "nano-ros code and loads no nros module "
            "(tests/zephyr-tracing-custom-backend/CMakeLists.txt).",
        ),
    ],
}

# A floor, not a count. The harvest is the gate's evidence, so a refactor that
# silently stops finding west invocations must fail rather than report OK over
# an empty set — `check-west-leaf-vocabulary`'s "harvested only N" shape.
MIN_INVOCATIONS = 6


def iter_files(root: str):
    """Through the git INDEX, never a walk (issue 0721 / `check-no-tracked-file-find`).

    `scripts/` and `tests/` both hold build output on a provisioned host, and a
    walk pays for descending it before the filter that discards it ever runs.
    """
    seen = set()
    for path in tracked(*SEARCH_DIRS, repo=root):
        if path.name.endswith(SEARCH_SUFFIXES + (".py",)):
            seen.add(os.path.relpath(path, root))
    for path in tracked(*EXTRA_DIRS, repo=root):
        if path.name.endswith(EXTRA_SUFFIXES):
            seen.add(os.path.relpath(path, root))
    seen.update(os.path.relpath(p, root) for p in just_sources(root))
    yield from sorted(seen)


# Issue 1867 -- the CLI's own west handoff. `nros build` spells the call as a
# Rust argv (`Handoff::new("west", a)`), with `build` and every `-D` pushed
# onto `a` lines earlier, so neither the shell regexes nor the Python argv
# pattern can see it. It configured every Zephyr image `nros build` made with
# no module at all; against the store workspace (issue 1258) that is
# `undefined symbol NROS` at Kconfig. Reach narrower than the rule, the fourth
# time in this gate.
RUST_WEST = re.compile(r'\b(?:Handoff|Command)::new\(\s*"west"')
# The one Rust spelling of the flag: `builder::zephyr::module_arg`, the twin of
# `zephyr-module.sh cmake-arg`. A hand-written `-DZEPHYR_EXTRA_MODULES=` in
# Rust is a second spelling, exactly as it is in shell.
RUST_SANCTIONED = "module_arg("
RUST_FN = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s", re.M)
# `west --version` is a probe, not a build.
RUST_PROBE = re.compile(r'"--version"')
# A west call whose FIRST argument is a workspace sub-command is not a build:
# `nros setup board --init` runs `west init` / `west update` (issue 3085), and
# neither configures an image, so neither has a module to name. Keyed on the
# argument written on the call itself, never on the enclosing function, so a
# build in the same function is still harvested.
RUST_WORKSPACE_VERB = re.compile(
    r'^\w+::new\(\s*"west"\s*\)\s*\.args?\(\s*\[?\s*"(?:init|update)"'
)


def rust_commands(text: str):
    """Yield (line_number, enclosing_fn_text) for every non-test Rust west call.

    The evidence is the helper call in the ENCLOSING FUNCTION: the argv is
    assembled before the handoff, so the call line alone says nothing. Test
    modules are out: a unit test asserting a handoff's display is not a build.
    """
    cut = re.search(r"^\s*#\[cfg\(test\)\]\s*\n\s*mod\s", text, re.M)
    body = text[: cut.start()] if cut else text
    for m in RUST_WEST.finditer(body):
        call_end = body.find(";", m.end())
        stmt = body[m.start(): call_end if call_end != -1 else len(body)]
        if RUST_PROBE.search(stmt) or RUST_WORKSPACE_VERB.search(stmt):
            continue
        starts = [f.start() for f in RUST_FN.finditer(body, 0, m.start())]
        start = starts[-1] if starts else 0
        nxt = RUST_FN.search(body, m.end())
        end = nxt.start() if nxt else len(body)
        yield body[: m.start()].count("\n") + 1, body[start:end]


# A Python argv list: `["west", "build", …]`, over as many lines as it takes.
PY_WEST_BUILD = re.compile(r"""(['"])west\1\s*,\s*(['"])build\2""")


# GitHub #7129 -- searched FROM `m.end()`, not over a copy of the rest of the
# file per match. `^` with MULTILINE matches after a newline, as before; the
# one position it no longer matches is `m.end()` itself, the middle of a line.
_NEXT_DEF = re.compile(r"^\s*(?:async\s+)?def\s", re.M)

def python_commands(text: str):
    """Yield (line_number, command_text) for every `["west", "build", …]` argv.

    The command is the list literal PLUS the rest of its enclosing function:
    a Python driver assembles flags on later lines (`west_defs.append(…)`,
    `cmd.extend(["--", *west_defs])`), so the argv is not one line's text.
    """
    for m in PY_WEST_BUILD.finditer(text):
        nxt = _NEXT_DEF.search(text, m.end())
        end = nxt.start() if nxt else len(text)
        yield text[: m.start()].count("\n") + 1, text[m.start(): end]


def logical_commands(text: str):
    """Yield (line_number, joined_command) for every west build invocation.

    Continuation lines (`\\` at end) are joined, because the tree writes these
    across four or five lines and the `-D` flags live on the last of them.
    """
    lines = text.splitlines()
    for i, line in enumerate(lines):
        m = WEST_INVOCATION.search(line)
        if not m:
            continue
        if line.lstrip().startswith("#"):
            continue
        prefix = line[: m.start()]
        if PRINTING.search(prefix):
            continue
        if not COMMAND_POSITION.search(prefix):
            continue
        if ELLIPSIS in line:
            continue
        joined = line
        j = i
        while joined.rstrip().endswith("\\") and j + 1 < len(lines):
            j += 1
            joined = joined.rstrip()[:-1] + " " + lines[j]
        yield i + 1, joined


def offenders(root: str):
    """(offences, harvested) — offences are (path, lineno, command)."""
    bad, harvested = _offenders(root)
    return list(bad), list(harvested)


# The tree scan is a pure function of the tree, and every run asks it twice:
# the self-test's "a Rust handoff is in the harvest" check, then main. Once
# per root per process.
@functools.lru_cache(maxsize=None)
def _offenders(root: str):
    bad = []
    harvested = []
    for path in iter_files(root):
        full = os.path.join(root, path)
        try:
            text = open(full, encoding="utf-8").read()
        except (OSError, UnicodeDecodeError):
            continue
        if path.endswith(".py"):
            if os.path.abspath(full) == os.path.abspath(__file__):
                continue  # its own selftest fixtures and prose
            # Comments blanked (length kept, so line numbers hold); strings stay,
            # because in Python the command IS strings.
            text = comments.strip_comments(text, "python")
            cmds = python_commands(text)
        elif path.endswith(".rs"):
            cmds = rust_commands(comments.strip_comments(text, "rust"))
        else:
            cmds = logical_commands(text)
        for lineno, cmd in cmds:
            harvested.append((path, lineno, cmd))
            if not is_offence(cmd, path, text):
                continue
            bad.append((path, lineno, " ".join(cmd.split())))
    return tuple(bad), tuple(harvested)


def carries_assembled_flags(cmd: str) -> bool:
    """Does this command expand an array in ARGUMENT position?

    Positionally, not by name: the array carrying the `-D` list is called
    `west_extra` here and would be called something else in the next file, so
    keying on the name would be a second authored list. What is structural is
    that the command NAME sits before the `build` sub-command and an ARGUMENT
    sits after it.
    """
    m = WEST_BUILD.search(cmd)
    if not m:
        return False
    return bool(ARRAY_EXPANSION.search(cmd[m.end():]))


def file_assembles_module_flag(file_text: str) -> bool:
    """One line naming the flag AND calling the helper — the flag is built here."""
    return any(
        FLAG_NAME in line and any(t in line for t in SANCTIONED)
        for line in file_text.splitlines()
    )


def argv_array_carries_module(array: str, file_text: str) -> bool:
    """Does the argv array this west call expands get the module flag PUT IN IT?

    The evidence the `-- "$flag"` shape gives on one line has to come from two
    here, so it is keyed on the ARRAY NAME the invocation actually expands: a
    line that assigns or appends to that name AND calls the helper.

    Not `file_assembles_module_flag` (FLAG_NAME + helper on one line), which is
    the right evidence when the caller spells the `-D` itself. A caller that
    goes through `nros_zephyr_module_cmake_arg` never writes the flag's NAME —
    that is the whole point of the helper — so demanding the literal here would
    demand exactly the second spelling this gate exists to prevent.

    Keyed on the name rather than on "some array somewhere" for issue 1379's
    reason: the helper called on a line whose value the command never uses is
    what let the first version of this gate pass the recipe it was written for.
    """
    assigns = re.compile(rf"\b{re.escape(array)}\+?=\(")
    return any(
        assigns.search(line) and any(t in line for t in SANCTIONED)
        for line in file_text.splitlines()
    )


def is_offence(cmd: str, path: str, file_text: str) -> bool:
    if path.endswith(".rs"):
        return RUST_SANCTIONED not in cmd
    if path.endswith(".py"):
        # No shell helper to call from Python: the evidence is the flag NAME in
        # the argv the function assembles (phase-472 W2).
        return FLAG_NAME not in cmd and not exempted(path, cmd)
    if TARGET_RUN.search(cmd):
        return False
    if any(token in cmd for token in SANCTIONED):
        return False
    argv = WEST_ARGV.search(cmd)
    if argv:
        # `west "${args[@]}"` — nothing about this call is readable from the
        # line, so the only safe reading is "it configures", and the file must
        # show the module flag entering that very array.
        return not argv_array_carries_module(argv.group(1), file_text)
    if carries_assembled_flags(cmd) and file_assembles_module_flag(file_text):
        return False
    return not exempted(path, cmd)


def exempted(path: str, cmd: str) -> bool:
    """Whether one of `path`'s EXEMPT markers is in `cmd`."""
    entry = EXEMPT.get(path)
    if entry is None:
        return False
    entries = entry if isinstance(entry, list) else [entry]
    return any(marker in cmd for marker, _reason in entries)


def selftest(root: str, quiet: bool = False) -> int:
    """Mutants that must be caught. Each is the shape a real regression takes.

    Run on the NORMAL path (phase-395 / `check-gate-selftests`): a negative
    control nobody runs decays into a comment, and this gate's whole value is
    that it can tell a configuring `west build` from prose describing one — a
    distinction made by three regexes that a refactor can quietly widen into
    "everything passes".
    """
    fails = 0

    def expect(name, text, path, should_fail):
        nonlocal fails
        found = [
            (lineno, cmd)
            for lineno, cmd in logical_commands(text)
            if is_offence(cmd, path, text)
        ]
        got = bool(found)
        if got != should_fail:
            print(
                f"  SELFTEST FAIL: {name} — expected "
                f"{'an offence' if should_fail else 'no offence'}, got "
                f"{'an offence' if got else 'none'}",
                file=sys.stderr,
            )
            fails += 1
        elif not quiet:
            print(f"  ok: {name}")

    expect(
        "a bare configuring build is an offence",
        '    west build -b native_sim "$src" -- -DCONF_FILE="$conf"\n',
        "just/x.just",
        True,
    )
    expect(
        "the helper's variable satisfies it",
        '    west build -b native_sim "$src" -- "$nros_module_arg"\n',
        "just/x.just",
        False,
    )
    expect(
        "the flag on a CONTINUATION line still counts",
        '    west build -b native_sim \\\n        "$src" -- \\\n'
        '        "$nros_module_arg"\n',
        "just/x.just",
        False,
    )
    expect(
        "a hand-written value is a second spelling and fails",
        '    west build -b native_sim "$src" -- -DZEPHYR_EXTRA_MODULES="$root"\n',
        "just/x.just",
        True,
    )
    expect(
        "-t run needs no module",
        "    west build -d build-fvp-ws-entry -t run\n",
        "just/x.just",
        False,
    )
    expect(
        "`${west_cmd[@]}` is the same invocation",
        '    "${west_cmd[@]}" build -b "$board" -d "$bd" "$src" -- -DCONF_FILE=x\n',
        "just/x.just",
        True,
    )
    expect(
        "the smoke-app exemption only covers its own marker",
        "    west build -b native_sim/native/64 "
        "-d tests/zephyr-c-smoke/build tests/zephyr-c-smoke -- -DMAKE=x\n",
        os.path.join("just", "zephyr-dev.just"),
        False,
    )
    expect(
        "a file's second exemption covers its own marker (issue 2878)",
        "    west build -b native_sim/native/64 -p always "
        "-d x tests/zephyr-tracing-custom-backend -- -DMAKE=x\n",
        os.path.join("just", "zephyr-dev.just"),
        False,
    )
    expect(
        "...and does not cover a DIFFERENT build in the same file",
        '    west build -b native_sim "$src" -- -DCONF_FILE="$conf"\n',
        os.path.join("just", "zephyr-dev.just"),
        True,
    )

    expect(
        "flags assembled into an array pass when the file ASSEMBLES the flag",
        '    replace_or_append_arg "-DZEPHYR_EXTRA_MODULES" '
        '"$(nros_zephyr_module_root "$r")"\n'
        '    build_argv=(west build -b "$b" -d "$d" "$src" "${west_extra[@]}")\n',
        "scripts/x.sh",
        False,
    )
    expect(
        "...and fail when the file never names the helper",
        '    build_argv=(west build -b "$b" -d "$d" "$src" "${west_extra[@]}")\n',
        "scripts/x.sh",
        True,
    )
    expect(
        "...and fail when the helper is called but never wired to the FLAG",
        '    nros_module_arg="$(nros_zephyr_module_cmake_arg "$r")"\n'
        '    build_argv=(west build -b "$b" -d "$d" "$src" "${west_extra[@]}")\n',
        "scripts/x.sh",
        True,
    )
    # THE MUTANT THE FIRST VERSION MISSED, and the reason this row exists at
    # all: `"${west_cmd[@]}"` is the command NAME, so an exemption keyed on
    # "any array expansion anywhere" fired on it and the module flag's absence
    # stopped being detectable — in `just zephyr build-one`, the very recipe
    # issue 1379 was reported from. The file DOES call the helper on the line
    # above, which is what made the old second condition pass too.
    expect(
        "an array expansion in the COMMAND NAME does not earn the exemption",
        '    nros_module_arg="$(nros_zephyr_module_cmake_arg "$(pwd)")"\n'
        '    "${west_cmd[@]}" build -b "$board" -d "$bd" "$src" -- \\\n'
        '        -DCONF_FILE="$conf"\n',
        "just/x.just",
        True,
    )
    expect(
        "...and the same command WITH the flag still passes",
        '    nros_module_arg="$(nros_zephyr_module_cmake_arg "$(pwd)")"\n'
        '    "${west_cmd[@]}" build -b "$board" -d "$bd" "$src" -- \\\n'
        '        -DCONF_FILE="$conf" "$nros_module_arg"\n',
        "just/x.just",
        False,
    )
    # THE MUTANT THIS GATE MISSED FOR ITS WHOLE LIFE — issue 1458. Not an
    # imagined shape: it is `scripts/build/west-fixtures.sh` verbatim, the
    # builder of all five west fixtures, and the gate reported OK over it while
    # tier 2 failed every run for seventeen days on the module it never named.
    expect(
        "west invoked with its WHOLE argv in an array is still a build",
        '    args=(build -d "$bld" -b "$board" "$src")\n'
        '    args+=(-- "$extra")\n'
        '    env "${tc_env[@]}" west "${args[@]}" || true\n',
        "scripts/x.sh",
        True,
    )
    expect(
        "...and passes once the helper's output enters THAT array",
        '    args=(build -d "$bld" -b "$board" "$src")\n'
        '    args+=(-- "$extra")\n'
        '    args+=("$(nros_zephyr_module_cmake_arg "$repo_root")")\n'
        '    env "${tc_env[@]}" west "${args[@]}" || true\n',
        "scripts/x.sh",
        False,
    )
    expect(
        "...and fails when the helper feeds a DIFFERENT array",
        '    args=(build -d "$bld" -b "$board" "$src")\n'
        '    unused+=("$(nros_zephyr_module_cmake_arg "$repo_root")")\n'
        '    env "${tc_env[@]}" west "${args[@]}" || true\n',
        "scripts/x.sh",
        True,
    )
    expect(
        "an `env`-wrapped `west build` is in command position",
        '    env FOO=1 west build -b native_sim "$src" -- -DCONF_FILE=x\n',
        "scripts/x.sh",
        True,
    )
    expect(
        "an argv-array west call inside an echo is still prose",
        '    echo "  env \\"${tc_env[@]}\\" west \\"${args[@]}\\""\n',
        "scripts/x.sh",
        False,
    )

    expect(
        "a backticked mention in prose is not a command",
        "  application and the image's overlays and execs the same `west build` "
        "— the\n",
        "scripts/x.sh",
        False,
    )

    # phase-472 W2 — the reach: a Python argv list and a workflow `run:` step
    # are invocations, and the root `justfile` is in the population.
    def expect_py(name, text, path, should_fail):
        nonlocal fails
        got = any(is_offence(cmd, path, text) for _l, cmd in python_commands(text))
        if got != should_fail:
            print(f"  SELFTEST FAIL: {name}", file=sys.stderr)
            fails += 1
        elif not quiet:
            print(f"  ok: {name}")

    expect_py(
        "a Python argv `west build` without the module is an offence",
        'cmd = [\n    "west",\n    "build",\n    "-b",\n    board,\n    str(app),\n]\n',
        "scripts/x.py",
        True,
    )
    expect_py(
        "a Python argv that extends in the module flag is not",
        'def f():\n    cmd = [\n    "west", "build", str(app),\n]\n'
        '    defs = [f"-DZEPHYR_EXTRA_MODULES={root}"]\n    cmd.extend(["--", *defs])\n'
        'def g():\n    pass\n',
        "scripts/x.py",
        False,
    )
    expect_py(
        "the flag in the NEXT function does not cover this one",
        'def f():\n    cmd = ["west", "build", str(app)]\n'
        'def g():\n    x = "-DZEPHYR_EXTRA_MODULES=y"\n',
        "scripts/x.py",
        True,
    )
    # Issue 1867 -- the CLI's Rust argv handoff, in its real shape.
    def expect_rs(name, text, should_fail):
        nonlocal fails
        got = any(is_offence(cmd, "x.rs", text) for _l, cmd in rust_commands(text))
        if got != should_fail:
            print(f"  SELFTEST FAIL: {name}", file=sys.stderr)
            fails += 1
        elif not quiet:
            print(f"  ok: {name}")

    rs_west = (
        "fn plan() {\n    let mut a = vec![\"build\".to_string()];\n"
        "    a.push(\"--\".into());\n@MOD@"
        "    let h = Handoff::new(\"west\", a).in_dir(&root);\n}\n"
    )
    expect_rs(
        "a Rust `Handoff::new(\"west\", a)` without the module is an offence",
        rs_west.replace("@MOD@", ""),
        True,
    )
    expect_rs(
        "...and passes when its function pushes `module_arg(..)`",
        rs_west.replace("@MOD@", "    a.push(crate::builder::zephyr::module_arg(nr));\n"),
        False,
    )
    expect_rs(
        "...and a hand-written flag is a second spelling",
        rs_west.replace("@MOD@", '    a.push(format!("-DZEPHYR_EXTRA_MODULES={}", r));\n'),
        True,
    )
    expect_rs(
        "...and the helper in the NEXT function does not cover it",
        rs_west.replace("@MOD@", "") + "fn other() { module_arg(r); }\n",
        True,
    )
    expect_rs(
        "`Command::new(\"west\").arg(\"--version\")` is a probe, not a build",
        'pub fn is_west_available() -> bool {\n    Command::new("west")\n'
        '        .arg("--version")\n        .status();\n}\n',
        False,
    )
    expect_rs(
        "`west init` / `west update` create a workspace, not a build",
        'fn ws() {\n    Command::new("west")\n        .args(["init", "-l", "--mf", m])\n'
        '        .status();\n    Command::new("west").arg("update").status();\n}\n',
        False,
    )
    expect_rs(
        "...but a build beside them in the same function is still an offence",
        'fn ws() {\n    Command::new("west").arg("update").status();\n'
        '    Command::new("west").args(["build", "-b", b]).status();\n}\n',
        True,
    )
    expect_rs(
        "a handoff inside `#[cfg(test)] mod` is a unit test, not a build",
        '#[cfg(test)]\nmod tests {\n    fn t() { Handoff::new("west", ["build"]); }\n}\n',
        False,
    )
    if not any(p.endswith(".rs") for p, _l, _c in offenders(root)[1]):
        print("  SELFTEST FAIL: no Rust west handoff harvested from the tree", file=sys.stderr)
        fails += 1
    elif not quiet:
        print("  ok: the CLI's Rust west handoff is in the harvest")

    expect(
        "a workflow `run: west build <app>` is command position",
        "      - run: west build -b native_sim examples/zephyr/c/talker\n",
        ".github/workflows/x.yml",
        True,
    )
    if "justfile" not in list(iter_files(root)):
        print("  SELFTEST FAIL: the root justfile is not in the population", file=sys.stderr)
        fails += 1
    elif not quiet:
        print("  ok: the root justfile is in the population")

    if not os.path.isfile(os.path.join(root, HELPER)):
        print(f"  SELFTEST FAIL: {HELPER} is missing", file=sys.stderr)
        fails += 1
    elif not quiet:
        print(f"  ok: {HELPER} exists")

    if not quiet or fails:
        print(
            f"check-zephyr-module-binding selftest: {'FAILED' if fails else 'OK'}",
            file=sys.stderr if fails else sys.stdout,
        )
    return 1 if fails else 0


def main() -> int:
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

    verbose = "--selftest" in sys.argv
    # The negative control runs EVERY time, before anything is asserted.
    if selftest(root, not verbose):
        return 1
    if verbose:
        return 0

    bad, harvested = offenders(root)

    if "--list" in sys.argv:
        for path, lineno, cmd in harvested:
            print(f"{path}:{lineno}: {' '.join(cmd.split())[:140]}")
        return 0

    if len(harvested) < MIN_INVOCATIONS:
        print(
            f"check-zephyr-module-binding: harvested only {len(harvested)} "
            f"`west build` invocation(s), expected at least {MIN_INVOCATIONS}.\n"
            "  The harvest IS the evidence — a pattern that stopped matching "
            "reports OK over an empty set, which is the failure this floor "
            "exists to refuse. Run with --list and fix WEST_BUILD.",
            file=sys.stderr,
        )
        return 1

    if bad:
        print(
            f"check-zephyr-module-binding: {len(bad)} `west build` "
            "invocation(s) configure a nano-ros image without naming this "
            "checkout's nros module (issue 1379):\n",
            file=sys.stderr,
        )
        for path, lineno, cmd in bad:
            print(f"  {path}:{lineno}", file=sys.stderr)
            print(f"    {cmd[:160]}", file=sys.stderr)
        print(
            "\nWithout the module flag the image takes whatever `nros` module "
            "the west workspace is bound to. Since phase-440 W4 that workspace "
            "is shared by every checkout on the host, so the module can be "
            "ANOTHER clone's — half of one tree, half of another, linked "
            "silently. Issue 1379 measured exactly that.\n"
            "\nFix, in the invocation above:\n"
            f"  source {HELPER}\n"
            '  nros_module_arg="$(nros_zephyr_module_cmake_arg "$repo_root")"\n'
            '  west build … -- … "$nros_module_arg"\n'
            "\nIn Rust (the CLI's handoff, issue 1867), push "
            "`crate::builder::zephyr::module_arg(root)` after `--`.\n"
            "\nResolve it BEFORE any `cd` into the workspace. If the "
            "application genuinely loads no nros module, add it to EXEMPT in "
            "this script with the reason.",
            file=sys.stderr,
        )
        return 1

    print(
        f"check-zephyr-module-binding: OK — {len(harvested)} `west build` "
        f"invocation(s), every configuring one names this checkout's module."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
