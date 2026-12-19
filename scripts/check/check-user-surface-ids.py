#!/usr/bin/env python3
"""check-user-surface-ids — the user surface speaks in actions, never internal ids.

phase-525 W1 (RFC-0116 D2). An adopter reads `nros --help`, a refusal from a
verb, and the getting-started chapters. None of those may name a phase, an
issue, a pull request or an RFC: the reader has no tree to look the id up in,
so an id where a sentence or a command belongs is a dead end. The phase or
issue that built a verb belongs in a `//` comment above its help string; a
refusal names the next command; a chapter states the fact the issue holds, or
moves the citation to the Internals book or a `## Design background` section.

Subjects, all checked on every run:

* the refusal and message strings of `packages/cli/nros-cli-core/src/cmd/`:
  every Rust string literal outside comments and `#[cfg(test)]` modules (the
  `bail!`/`eyre!`/`anyhow!` texts, `println!`/`eprintln!` lines, and anything
  a refusal is built from);
* every page of the user book (`book/page-map.toml`, RFC-0123 D3), with the
  `## Design background` allowance for RFC ids. Nothing is exempt for its
  audience: contributor material belongs in the Internals book
  `check-book-no-just` uses (`scripts/lib/book_contributor.py`, one rule for
  both gates). HTML comments do not render and are not read;
* the changelog fragments (`changelog.d/*.md`, which become the release
  page), the release history they render into (`CHANGELOG.md`), and every
  example README (`examples/README.md` and `examples/**/README*`, what a user
  copies from): for internal project names (`INTERNAL_NAME`), and for ids through a
  per-file counted ratchet in `.config/user-text-ids-ratchet.json` (issue 2719);
* the RENDERED help: `nros --help`, `nros help --all`, and `--help` of every
  verb and nested verb, hidden ones included (clap turns `///` doc comments
  into help text, so this is the only reading that sees what renders);
* the WARNINGS a package's or an example's build script prints (issue 2305):
  a string literal in `build.rs` (or its `build_*.rs` / `build/*.rs` modules) that starts with
  `cargo:warning=` / `cargo::warning=`, or is the text handed to a `warn(…)` /
  `.note(…)` helper (directly or through `format!`). A warning is what an
  ordinary, successful `cargo build` of a user's image prints. A build
  script's PANIC text (a literal handed to `panic!`, `unreachable!`,
  `.expect(`, or an `assert!`'s message, directly or through `format!`) is
  read too, under the same zero rule: ruling A of issue 2443 covers a
  build that stops. A warning whose text is assembled away from its print (a `Vec` of warnings
  printed later) is not seen: a known gap, stated rather than claimed;
* every string literal of the CLI LIBRARY: `nros-cli-core/src` outside
  `cmd/`, and `cargo-nano-ros/src` (issue 2443). Its refusals stop a user's
  build, and its generated files land in the user's tree. Comments, doc
  comments and test-only code (a `#[cfg(test)]` module, inline or a file of
  its own) are not read. Baseline zero, like every other subject: this
  started as a per-file counted ratchet and, once issue 2443's sweep emptied
  it, became a hard rule, so a new id fails with its file and line rather
  than waiting on a count nobody watches;
* the messages of the colcon plugin (issue 2443),
  `packages/cli/colcon-cargo-ros2/colcon_nano_ros/`: every Python string
  literal (f-string parts included) that is not a docstring. A user's
  `colcon build` prints its refusals; its docstrings and `#` comments keep
  their ids;
* the OUTPUT OF USER-RUN SHELL SCRIPTS (issue 2443): `USER_RUN_SCRIPTS`
  (install.sh, bootstrap.sh, `activate.*`, the scripts a user's build runs
  from the release SDK root), every script the user book tells a reader to
  run, and what any of them sources. Read: `echo`/`printf` text (fish's too),
  a print helper (a function whose printer passes its arguments on), a
  `cat <<EOF` body unless redirected to a file, and a variable's assigned
  value when a printer prints it. Gaps, stated: text built by a command other
  than a printer, a heredoc written to a file, a printer inside a quoted
  `$(…)` (read as its outer string), and scripts those run rather than source;
* the RUNTIME LOG AND PANIC TEXT of every package and every example (issue
  2443): `packages/` and `examples/` (an example is code a user copies out
  and runs), outside vendored, test (an example's own `tests/` too), bench and
  build trees, bindgen's `generated.rs`, build scripts (read above) and the
  CLI library and `cmd/` (read whole above): a Rust string literal handed to
  a log, print or panic macro (`log::`/`defmt::`/bare `trace!`..`error!`,
  nros_log's `log_*!`/`nros_*_throttle!`, `cpp_diag!`, `println!`/
  `eprintln!`, `panic!`/`unreachable!`/`todo!`/`unimplemented!`, `.expect(`,
  the message of an `assert*!`) or to a board print helper (the `Board`
  trait's `println` as `B::println(format_args!(…))`, `print_line`,
  `hprintln!`, `nros_nuttx_println!`), directly or through `format!`/
  `format_args!`; a C/C++ string literal inside a `printf`/`fprintf`/
  `snprintf`/`puts`/`printk`/`syslog`/`assert`, a Zephyr `LOG_*`, PX4,
  zenoh-pico `_Z_*`, rclcpp/rclc or nros log macro, a backend's own log
  helper, or a board console helper (`uart_puts`, `semihosting_write0`,
  `nros_board_log`, `nros_board_freertos_console_write`,
  `board_stderr_line`, …; `C_LOG_CALLS` lists them). The literal's innermost
  enclosing call decides, so a table entry, a compared key or an assert's
  condition is data and is not read; Rust `#[cfg(test)]` and
  `#[cfg(all(test, …))]` items are not read. Gaps, stated: calls the lists
  above do not name, and text that reaches a print through a step in
  between (a variable, a table, a function, a field, a C++ stream: read by
  the "reaches a print later" subject below);
* COMPILE-TIME TEXT (issue 2443): what the compiler shows a user building
  nano-ros or an app against it, in `packages/`, `zephyr/` and `cmake/`
  (tracked `.in` templates read as the file they generate) outside vendored,
  test, bench, example and fixture trees, bindgen's `generated.rs` and Rust
  `#[cfg(test)]` code. C/C++: the text of an `#error` / `#warning` /
  `#pragma message` directive, quoted or not, and the strings of a
  `static_assert` / `_Static_assert`, `_Pragma`, `[[deprecated(…)]]`,
  `[[nodiscard(…)]]`, a `*_DEPRECATED*(…)` wrapper macro, and an
  `__attribute__((deprecated|unavailable|error|warning(…)))`. Rust: the
  strings of `compile_error!` (inside `macro_rules!` and `quote!` too),
  `#[deprecated]`, `#[must_use = …]`, `#[diagnostic::on_unimplemented]`, the
  message of an `assert!` in a `const` item or `const { … }` block, and, in a
  `proc-macro = true` crate, `syn::Error::new` / `new_spanned` / `custom` and
  `proc-macro-error`'s `abort!` / `emit_error!`. Baseline zero. Gaps, stated:
  a message built away from the construct (a `String` made earlier and handed
  to `Error::new`), a proc macro's `panic!`, and a `const fn`'s assert reached
  only through a const context elsewhere;
* TEXT ASSEMBLED AWAY FROM ITS PRINT (issue 2443): an error's text, which a
  caller prints later as a CLI refusal, a build-script panic or a log line.
  In every Rust crate under `packages/` (vendored, test, bench, build and
  example trees skipped; the CLI library is read whole above): every literal
  in the body of an
  `impl Display for` or `impl Error for`; the strings of thiserror's
  `#[error(…)]`; and a literal handed to `Err(…)`, `bail!`/`eyre!`/
  `anyhow!`/`ensure!`, `.context`/`.with_context`/`.wrap_err`, `.ok_or`/
  `.ok_or_else`, `.map_err` or the arena oracle's `.text(…)` builder,
  directly, through `format!`/`format_args!`/`concat!`, or through an error
  enum's variant. A `Debug` impl is developer-facing and not read. Baseline
  zero. Gaps, stated: C text built into a buffer by anything but `snprintf`
  (which the runtime subject reads); text formatted into a variable first, a
  literal a function returns for its caller to print, message tables and
  generated-file headers are the next subject's;
* TEXT THAT REACHES A PRINT LATER (issues 2547 and 2551): in the runtime
  subject's files plus the build scripts, a literal no subject above reads
  that (a) feeds a `let` binding, or a buffer written with `push_str`/
  `write!`/`+=`, that the same function then prints, logs, panics with,
  returns as an error or returns; (b) sits in a message table -- a
  `const`/`static` named `*_MSG`/`*_HINT`/`*_TEXT`/`*_REFUSAL`/`*_TABLE`/
  `*_TEMPLATE`, an item marked `// user-surface: table`, a C `#define
  NROS_*REFUSE*`/`*_MSG`/`*_TEXT`; (c) is the comment header of a generated
  file (`generated`, `do not edit`, `written by`); (d) is an argument of a
  C/C++ macro that hands it to a printer or a `static_assert`; (e) is what a
  text-returning function returns, or writes into a `&mut String`/
  `fmt::Write` it is handed, when a caller prints that (one level); (f) is a
  field of a message struct (`*Refusal`/`*Diagnostic`/`*Message`/`*Hint`/
  `*Note`, or a type with `impl Display`/`Error`); (g) is pushed into a
  collection a `for` loop prints; (h) sits in a `&str` table a use in its
  file prints; (i) is streamed to `std::cerr`/`cout`/`clog`; or (j) is a
  `///`/`//!` doc line a literal emits (generated rustdoc). Baseline zero.
  Gaps, stated in its section below; `--list-tables` lists the id-bearing
  `&str` tables no reading reads;
* the PUBLIC API'S DOCUMENTATION (issue 2581): what `cargo doc`, an IDE
  hover or a header shows an app author. In every crate under `packages/`
  except `cli/`, `tooling/` and `testing/` (vendored, test, bench, example
  and build trees skipped): the `///` lines of a `pub` item and every `//!`
  line; and the comment text of every installed header under `include/`,
  cbindgen's included. Baseline zero since issue 2730: it began as a per-file
  counted ratchet while issue 2581's sweep cleared the backlog;
* the output of `nros board list`, `nros board show <board>` for every board
  the list names, and `nros doctor --report`, which in addition may hold no
  tier number (`tier 1`, `tier 2`, `tier 3` — phase-522 W5);
* the output of `nros rmw list`, both forms, and `nros rmw show <rmw>` for
  every RMW the JSON list names (phase-569 W1: each discovery verb's output
  is user surface, RFC-0133 D5);
* the output of `nros knob list`, both forms, and `nros knob show <knob>` for
  every knob the JSON list names (phase-569 W2);
* the output of `nros interface list` and `nros toolchain list`, both forms
  (phase-569 W5c).

The rendered subjects need the in-tree CLI; with none built they are reported
NOT VERIFIED through the skip ledger (issue 1043's middle outcome), never a
quiet pass. The source and book subjects need nothing.

Forbidden tokens: `phase-NNN`, `Phase NNN`, `issue NNNN`, `#NNNN`, `RFC-NNNN`.
Baseline zero, no allowlist, but for the changelog-and-README ratchet. `--self-test` runs both directions of every rule
and runs first on every check.
"""

from __future__ import annotations

import argparse
import ast
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import system_toml  # noqa: E402  issue 2587, the one system.toml reader
import book_contributor  # noqa: E402
import book_pages  # noqa: E402
import check_skip  # noqa: E402
import comments  # noqa: E402

NAME = "check-user-surface-ids"
CMD_DIR = "packages/cli/nros-cli-core/src/cmd"
# The user book, as the page map assigns it (RFC-0123 D3, phase-532 W3).
BOOK_SCOPE = "the user book"
# RFC-0123 D3: a page may end with one `## Design background` section listing
# RFC links. RFC ids are allowed there and nowhere else; phase, issue and PR
# ids are never allowed.
DESIGN_BACKGROUND = re.compile(r"^##\s+Design background\s*$")
RFC_ONLY = re.compile(r"^RFC-?\d{4}$")

ID = re.compile(
    r"\b[Pp]hase[- ]\d{2,4}\b"
    r"|\b[Ii]ssues?[- ]#?\d{3,4}\b"
    r"|(?<![\w&/#])#\d{3,4}\b"
    r"|\bRFC-?\d{4}\b"
)
TIER = re.compile(r"\b[Tt]ier[- ]?[123]\b")
# Internal project names a user cannot look up. A published package or
# board name that contains one (`s32k344-safety-island`) is a name, not
# prose, so a hyphen or word character before or after it lets it pass.
INTERNAL_NAME = re.compile(r"(?<![\w-])[Ss]afety[ -][Ii]sland(?![\w-])")
HTML_COMMENT = re.compile(r"<!--.*?-->", re.S)
# A markdown link's TARGET does not render; its text does.
LINK_TARGET = re.compile(r"\]\([^)\s]*\)")


def ids(text: str, tiers: bool = False) -> list[str]:
    found = [m.group(0) for m in ID.finditer(text)]
    found += [m.group(0) for m in INTERNAL_NAME.finditer(text)]
    if tiers:
        found += [m.group(0) for m in TIER.finditer(text)]
    return found


# --- Rust string literals -------------------------------------------------


# A raw string's opening, `r"`, `r#"`, `br##"`, ... (compiled once: the lexer
# below asks at every `b` and `r`).
RAW_STRING_OPEN = re.compile(r"b?r(#*)\"")
# Every position the lexer acts on: a newline, a comment or attribute start, a
# quote, a brace, a `;`, and a `b`/`r` that opens a raw or byte string. Every
# other character only advances it by one, so it jumps straight to the next of
# these instead of looping over each byte in Python.
LEXER_STOP = re.compile(r'[\n/#"\'{};]|b?r#*"|b"')


def rust_strings(src: str, spans: bool = False) -> list:
    """Every string literal in `src` with its 1-based line, skipping comments,
    char literals and `#[cfg(test)]` modules. Not a parser: enough of the
    lexer to tell a string from a comment, which is all this gate asks."""
    out: list[tuple[int, str]] = []
    i, n, line = 0, len(src), 1
    test_depth = None  # brace depth at which a cfg(test) module closes
    depth = 0
    pending_test = False
    while i < n:
        c = src[i]
        if c not in "\n/#\"'{};br":
            m = LEXER_STOP.search(src, i)
            i = m.start() if m else n
            continue
        if c == "\n":
            line += 1
            i += 1
            continue
        # Each test below needs its first character, so it is asked only at
        # that character: one comparison instead of a `startswith` and a regex
        # match at every position of every file (~20 s of this gate's CPU).
        if c == "/" and src.startswith("//", i):
            j = src.find("\n", i)
            i = n if j < 0 else j
            continue
        if c == "/" and src.startswith("/*", i):
            j = src.find("*/", i + 2)
            j = n if j < 0 else j + 2
            line += src.count("\n", i, j)
            i = j
            continue
        if c == "#" and src.startswith("#[cfg(test)]", i):
            pending_test = True
            i += len("#[cfg(test)]")
            continue
        m = RAW_STRING_OPEN.match(src, i) if c in "br" else None
        if m and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")):
            close = '"' + m.group(1)
            j = src.find(close, m.end())
            j = n if j < 0 else j
            if test_depth is None:
                out.append((line, m.end(), j) if spans else (line, src[m.end() : j]))
            line += src.count("\n", i, j)
            i = j + len(close)
            continue
        if c == '"' or (c == "b" and src.startswith('b"', i)):
            start = i + (2 if c == "b" else 1)
            j = start
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            if test_depth is None:
                # A `\` line continuation joins the two lines in the value.
                value = re.sub(r"\\\n\s*", "", src[start:j])
                out.append((line, start, j) if spans else (line, value))
            line += src.count("\n", i, j)
            i = j + 1
            continue
        if c == "'":
            if src.startswith("\\", i + 1):
                j = src.find("'", i + 2)
                i = n if j < 0 else j + 1
                continue
            if i + 2 < n and src[i + 2] == "'":
                i += 3
                continue
            i += 1  # a lifetime
            continue
        if c == "{":
            depth += 1
            if pending_test and test_depth is None:
                test_depth = depth
            pending_test = False
        elif c == "}":
            if test_depth is not None and depth == test_depth:
                test_depth = None
            depth -= 1
        elif c == ";":
            pending_test = False  # `#[cfg(test)] use …;` / `mod tests;`
        i += 1
    return out


def source_hits() -> list[str]:
    files = subprocess.run(
        ["git", "ls-files", f"{CMD_DIR}/*.rs", f"{CMD_DIR}/**/*.rs"],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout.split()
    bad = []
    for rel in sorted(set(files)):
        if Path(rel).name == "tests.rs" or "/tests/" in rel:
            continue
        for ln, s in rust_strings((ROOT / rel).read_text()):
            for tok in ids(s):
                bad.append(f"{rel}:{ln}: {tok!r} in {s.strip()[:90]!r}")
    return bad


# --- the CLI library ---------------------------------------------------------

# Issue 2443, user ruling 2026-11-12 (option A): a refusal names what, where
# and how to fix, never an id. These crates held ids when the subject was
# added; it ran as a per-file ratchet until the sweep reached zero, and is
# baseline zero since (no counted baseline file: one that reaches zero and
# stays a ratchet can regress unwatched).
CLI_LIBRARY = ["packages/cli/nros-cli-core/src", "packages/cli/cargo-nano-ros/src"]
TEST_MOD_DECL = re.compile(r"#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;")


def test_module_files(files: list[str]) -> set[str]:
    """Files compiled only under `cfg(test)`: declared `#[cfg(test)] mod x;`
    in their parent, and everything below such a module's directory."""
    roots = []
    for rel in files:
        src = (ROOT / rel).read_text()
        p = Path(rel)
        base = p.parent if p.name in ("mod.rs", "lib.rs", "main.rs") else p.parent / p.stem
        for m in TEST_MOD_DECL.finditer(src):
            roots.append(base / m.group(1))
    # The same three tests on the posix strings `git ls-files` gives: a module
    # name holds no dot, so `r.with_suffix(".rs")` is `r` + ".rs", and `r` is
    # among `p.parents` exactly when `rel` starts with `r` + "/". Asked as
    # `Path` objects they were ~90,000 `parents` scans, ~5.6 s of this gate.
    names = {r.as_posix() + ".rs" for r in roots} | {r.as_posix() + "/mod.rs" for r in roots}
    prefixes = tuple(r.as_posix() + "/" for r in roots)
    return {rel for rel in files if rel in names or (prefixes and rel.startswith(prefixes))}


def cli_library_sites() -> dict[str, list[str]]:
    files = []
    for d in CLI_LIBRARY:
        files += subprocess.run(
            ["git", "ls-files", f"{d}/*.rs", f"{d}/**/*.rs"],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stdout.split()
    files = sorted(set(files))
    tests = test_module_files(files)
    found: dict[str, list[str]] = {}
    for rel in files:
        if rel.startswith(CMD_DIR + "/") or rel in tests:
            continue
        if Path(rel).name == "tests.rs" or "/tests/" in rel:
            continue
        for ln, s in rust_strings((ROOT / rel).read_text()):
            for tok in ids(s):
                found.setdefault(rel, []).append(
                    f"{rel}:{ln}: {tok!r} in {' '.join(s.split())[:90]!r}"
                )
    return found


def library_sites() -> dict[str, list[str]]:
    found = cli_library_sites()
    for rel, sites in build_script_panic_sites().items():
        found.setdefault(rel, []).extend(sites)
    return found


def library_hits() -> list[str]:
    """Every id in a CLI-library string or a build-script panic text, by file:line."""
    return [site for sites in library_sites().values() for site in sites]


# --- build-script warnings --------------------------------------------------

# An example's build script runs in the user's build of that example, so
# examples are read too.
BUILD_SCRIPT_GLOBS = [
    f"{d}/**/{g}" for d in ("packages", "examples") for g in ("build.rs", "build_*.rs", "build/*.rs")
]
SKIP_TREES = re.compile(r"/(third-party|tests?|testing|generated)/")
WARNING_PREFIX = re.compile(r"^cargo::?warning=")
# A literal handed to a warning helper: `warn(`, `.note(`, optionally through
# `&format!(` / `format!(`, with only whitespace between.
WARNING_CALL = re.compile(r"(?:\bwarn|\.note)\(\s*&?\s*(?:format!\(\s*)?$")


# A literal handed to a panic: `panic!(`, `unreachable!(`, `.expect(`, or an
# `assert!`'s message after its condition, optionally through `format!(`.
PANIC_CALL = re.compile(
    r"(?:\b(?:panic|unreachable|todo)!\(|\.expect\(|\bassert(?:_eq|_ne)?!\([^;]*?,)"
    r"\s*&?\s*(?:format!\(\s*)?$",
    re.S,
)


def build_script_files() -> list[str]:
    files = subprocess.run(
        ["git", "ls-files", *BUILD_SCRIPT_GLOBS], cwd=ROOT, capture_output=True, text=True,
        check=True,
    ).stdout.split()
    return [rel for rel in sorted(set(files)) if not SKIP_TREES.search("/" + rel)]


def panic_literals(src: str) -> list[tuple[int, str]]:
    out = []
    for ln, start, end in rust_strings(src, spans=True):
        before = src[max(0, start - 120) : start].rstrip('r#"b')
        if PANIC_CALL.search(before):
            out.append((ln, src[start:end]))
    return out


def build_script_panic_sites() -> dict[str, list[str]]:
    found: dict[str, list[str]] = {}
    for rel in build_script_files():
        for ln, text in panic_literals((ROOT / rel).read_text()):
            for tok in ids(text):
                found.setdefault(rel, []).append(
                    f"{rel}:{ln}: {tok!r} in {' '.join(text.split())[:90]!r}"
                )
    return found


def build_script_warning_hits() -> list[str]:
    files = subprocess.run(
        ["git", "ls-files", *BUILD_SCRIPT_GLOBS], cwd=ROOT, capture_output=True, text=True,
        check=True,
    ).stdout.split()
    bad = []
    for rel in sorted(set(files)):
        if SKIP_TREES.search("/" + rel):
            continue
        src = (ROOT / rel).read_text()
        for ln, start, end in rust_strings(src, spans=True):
            text = src[start:end]
            before = src[max(0, start - 80) : start].rstrip('r#"b')
            if not (WARNING_PREFIX.match(text) or WARNING_CALL.search(before)):
                continue
            for tok in ids(text):
                bad.append(f"{rel}:{ln}: {tok!r} in {' '.join(text.split())[:90]!r}")
    return bad


# --- the colcon plugin ------------------------------------------------------

COLCON_DIR = "packages/cli/colcon-cargo-ros2/colcon_nano_ros"


def python_message_strings(src: str) -> list[tuple[int, str]]:
    """Every string literal of `src` that is not a docstring, with its line.

    An f-string's literal parts are read one by one. A docstring is the first
    statement of a module, class or function, when that statement is a bare
    string; `#` comments are not literals at all.
    """
    tree = ast.parse(src)
    docs = set()
    for node in ast.walk(tree):
        if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
            first = node.body[0] if node.body else None
            if isinstance(first, ast.Expr) and isinstance(first.value, ast.Constant):
                docs.add(id(first.value))
    found = [
        node
        for node in ast.walk(tree)
        if isinstance(node, ast.Constant) and isinstance(node.value, str) and id(node) not in docs
    ]
    found.sort(key=lambda node: (node.lineno, node.col_offset))
    return [(node.lineno, node.value) for node in found]


def colcon_hits() -> list[str]:
    files = subprocess.run(
        ["git", "ls-files", f"{COLCON_DIR}/*.py", f"{COLCON_DIR}/**/*.py"],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout.split()
    bad = []
    for rel in sorted(set(files)):
        for ln, s in python_message_strings((ROOT / rel).read_text()):
            for tok in ids(s):
                bad.append(f"{rel}:{ln}: {tok!r} in {' '.join(s.split())[:90]!r}")
    return bad


# --- user-run shell scripts -------------------------------------------------

# Issue 2443, ruling A: what a script the USER runs prints names what, where
# and how to fix, never an id. CI and maintainer tooling (`scripts/check-*`,
# `scripts/probe/`, `just` recipes) is not this subject. The set is this list,
# the scripts they source, and the scripts the user book tells a reader to run:
USER_RUN_SCRIPTS = {
    # The `curl … | sh` installer the book's install chapter shows; the
    # release asset also ships it as `share/nros/install.sh`.
    "scripts/install.sh": "the release installer",
    # The from-source front door; install.sh's own refusals name it.
    "scripts/bootstrap.sh": "the from-source installer",
    # Sourced into the user's shell, every shell once bootstrap wires the rc.
    "activate.sh": "shell activation",
    "activate.fish": "shell activation",
    # Shipped in the release SDK root (`scripts/stage-sdk-root.sh`) and run by
    # a user's own build: the NuttX board overlays provision the kernel with
    # the first, `NanoRosCorrosion.cmake` asserts with the second.
    "scripts/nuttx/build-nuttx.sh": "run by a user's NuttX build",
    "scripts/check-shared-cargo-dir-used.sh": "run by a user's cmake build",
}
# Any other `activate.*` at the root is activation too.
ACTIVATE_GLOB = "activate.*"
SH_PRINTERS = {"echo", "printf"}
FISH_PRINTERS = {"echo", "printf", "set_color"}
# Words that open a command without being its name.
SH_LEADS = {"then", "do", "else", "elif", "if", "while", "until", "!", "time", "{", "}",
            "command", "builtin", "and", "or", "not", "begin", "exec"}
SH_ASSIGN = re.compile(r"[A-Za-z_]\w*=")
SH_HEREDOC = re.compile(r"<<-?\s*(['\"]?)([A-Za-z_]\w*)\1")
# A redirect that keeps a heredoc on the terminal: `>&2`, `>/dev/stderr`.
TO_TERMINAL = re.compile(r"^(?:&[12]|/dev/std(?:out|err))$")
SH_FUNC = re.compile(r"^(\s*)(?:function\s+)?([A-Za-z_][\w-]*)\s*\(\s*\)\s*\{?(.*)$")
FISH_FUNC = re.compile(r"^(\s*)function\s+([\w-]+)")
# A helper's printer passes its ARGUMENTS on: `$*`, `$@`, `$1`, `${1…}`, `$argv`.
ARG_REF = re.compile(r"\$(?:\*|@|\{?[1-9]|argv\b|\{[*@])")
VAR_REF = re.compile(r"\$\{?([A-Za-z_]\w*)")
SOURCED = re.compile(r"""^(?:source|\.)\s+["']?([^"'\s;|&]+)""")
BOOK_SCRIPT = re.compile(r"(?<![\w.-])((?:scripts/[\w./-]+|activate)\.(?:sh|fish))\b")
INLINE_CODE = re.compile(r"`([^`]+)`")


class ShellCommand:
    # A plain class: other gates load this file by path (`check-book-audience`),
    # where a dataclass cannot resolve its module.
    def __init__(self, name: str, pieces: list, heredocs: list) -> None:
        self.name = name
        self.pieces = pieces  # (start, end) of its own text, nested commands excluded
        self.heredocs = heredocs  # (start, end) of the bodies of its `<<` heredocs

    def text(self, src: str) -> str:
        return "".join(src[a:b] for a, b in self.pieces)


def shell_words(text: str) -> list[str]:
    """`text` split at unquoted whitespace (quotes kept in the words)."""
    words, cur, i, n, q = [], "", 0, len(text), ""
    while i < n:
        c = text[i]
        if q:
            if c == "\\" and q == '"':
                cur += text[i : i + 2]
                i += 2
                continue
            if c == q:
                q = ""
        elif c in "'\"":
            q = c
        elif c == "\\":
            cur += text[i : i + 2]
            i += 2
            continue
        elif c.isspace():
            if cur:
                words.append(cur)
            cur = ""
            i += 1
            continue
        cur += c
        i += 1
    return words + ([cur] if cur else [])


def shell_commands(src: str, fish: bool = False) -> list[ShellCommand]:
    """The simple commands of a shell (or fish) script, comments already
    blanked. Commands end at an unquoted newline (not `\\`-continued), `;`,
    `&`, `|`, `(`, `)` and a backtick; a `$(…)` or `(…)` nests, so the text
    around it stays its outer command's. Quotes: `'…'` (fish and `$'…'` with
    escapes), `"…"` with escapes, a `$(…)` inside it skipped as a unit. A
    heredoc body belongs to the command whose line opened it. Not a parser:
    `case` patterns read as commands, and a printer inside a quoted `$(…)` is
    read as part of its outer string."""
    n = len(src)
    out: list[ShellCommand] = []
    stack: list[ShellCommand] = []
    cur = ShellCommand("", [], [])
    seg = 0
    pending: list[tuple[ShellCommand, str, bool]] = []

    def skip_subst(j: int) -> int:  # j just past `$(`; return past its `)`
        depth = 1
        while j < n and depth:
            c = src[j]
            if c == "\\":
                j += 2
                continue
            if c in "'\"":
                j = skip_quote(j)
                continue
            depth += {"(": 1, ")": -1}.get(c, 0)
            j += 1
        return j

    def skip_quote(j: int) -> int:  # j at the opening quote; return past its close
        q = src[j]
        esc = q == '"' or fish or (j > 0 and src[j - 1] == "$")
        k = j + 1
        while k < n and src[k] != q:
            if esc and src[k] == "\\":
                k += 2
                continue
            if q == '"' and src.startswith("$(", k):
                k = skip_subst(k + 2)
                continue
            k += 1
        return min(k + 1, n)

    def finish(end: int) -> None:
        nonlocal cur
        cur.pieces.append((seg, end))
        out.append(cur)

    i = 0
    while i < n:
        c = src[i]
        if c == "\\":
            i += 2
            continue
        if c in "'\"":
            i = skip_quote(i)
            continue
        if c == "`":
            j = src.find("`", i + 1)
            i = n if j < 0 else j + 1
            continue
        if c == "<" and not fish:
            m = SH_HEREDOC.match(src, i)
            if m and not src.startswith("<<<", i):
                pending.append((cur, m.group(2), src.startswith("<<-", i)))
                i = m.end()
                continue
        if c == "\n":
            finish(i)
            i += 1
            for cmd, term, dash in pending:
                start = i
                while i < n:
                    j = src.find("\n", i)
                    j = n if j < 0 else j
                    line = src[i:j]
                    if (line.lstrip("\t") if dash else line) == term:
                        cmd.heredocs.append((start, i))
                        i = j + 1
                        break
                    i = j + 1
                else:
                    cmd.heredocs.append((start, n))
            pending.clear()
            cur, seg = ShellCommand("", [], []), i
            continue
        if c == "&" and (src[i - 1 : i] in ("<", ">") or src[i + 1 : i + 2] == ">"):
            i += 1  # `>&2`, `&>`: a redirect, not a separator
            continue
        if c in ";&|":
            finish(i)
            cur, seg = ShellCommand("", [], []), i + 1
        elif c == "(":
            cur.pieces.append((seg, i + 1))
            stack.append(cur)
            cur, seg = ShellCommand("", [], []), i + 1
        elif c == ")":
            finish(i)
            cur = stack.pop() if stack else ShellCommand("", [], [])
            seg = i
        i += 1
    finish(n)
    for cmd in out:
        words = shell_words(cmd.text(src))
        k = 0
        while k < len(words) and (words[k] in SH_LEADS or SH_ASSIGN.match(words[k])
                                  or words[k].endswith("()") or words[k] == "function"):
            k += 1
        cmd.name = words[k] if k < len(words) else ""
    return [cmd for cmd in out if cmd.text(src).strip() or cmd.heredocs]


def shell_print_helpers(src: str, fish: bool, printers: set[str]) -> set[str]:
    """Functions of `src` whose body prints their arguments (`die() { echo
    "x: $*" >&2; exit 1; }`), and those that pass theirs to one."""
    funcs: dict[str, str] = {}
    lines = src.splitlines()
    for k, line in enumerate(lines):
        m = (FISH_FUNC if fish else SH_FUNC).match(line)
        if not m:
            continue
        indent, name = m.group(1), m.group(2)
        rest = "" if fish else m.group(3)
        if rest.rstrip().rstrip(";").endswith("}"):
            funcs[name] = rest  # a one-line body
            continue
        close = "end" if fish else "}"
        body = []
        for later in lines[k + 1:]:
            if later.startswith(indent) and later.strip() in (close, close + ";"):
                break
            body.append(later)
        funcs[name] = "\n".join(body)
    found: set[str] = set()
    while True:
        known = printers | found
        new = {
            name for name, body in funcs.items() if name not in found
            and any(c.name in known and ARG_REF.search(c.text(body))
                    for c in shell_commands(body, fish))
        }
        if not new:
            return found
        found |= new


def shell_printed(src: str, fish: bool, printers: set[str]) -> tuple[str, list[tuple[int, int]]]:
    """The spans of `src` a user sees: the text of every printer command
    (`echo`, `printf`, a print helper, fish's `set_color`), whatever it is
    redirected to; the body of a `cat <<EOF` heredoc unless it is redirected
    to a file; and the value of a variable assigned in the script that a
    printer prints (`snippet="…"` … `printf '%s\\n' "$snippet"`). Returns
    `src` with its comments blanked, which the spans index."""
    src = comments.strip_comments(src, "sh")
    cmds = shell_commands(src, fish)
    spans: list[tuple[int, int]] = []
    names: set[str] = set()
    for c in cmds:
        if c.name in printers:
            spans += c.pieces
            names |= set(VAR_REF.findall(c.text(src)))
        if c.heredocs and c.name in printers | {"cat"}:
            targets = re.findall(r"(?<![<\d&])\d?>>?\s*(\S+)", c.text(src))
            if all(TO_TERMINAL.match(t.strip("\"'")) for t in targets):
                spans += c.heredocs
    for c in cmds:
        words = c.text(src).split(None, 1)
        if fish and c.name == "set":
            rest = [w for w in c.text(src).split() if not w.startswith("-")][1:]
            if rest and rest[0] in names:
                spans += c.pieces
        elif words and (m := re.match(r"(?:(?:local|export|readonly|declare)\s+(?:-\w+\s+)*)?"
                                      r"([A-Za-z_]\w*)=", c.text(src).lstrip())):
            if m.group(1) in names:
                spans += c.pieces
    return src, spans


def resolve_sourced(rel: str, word: str) -> str | None:
    """A `source`/`.` argument as a tracked path, or None (a variable alone,
    a file outside the tree)."""
    m = re.match(r"^(?:\$\{?\w+\}?)?(/?[\w./-]+\.(?:sh|fish))$", word)
    if not m:
        return None
    tail = m.group(1)
    for cand in (tail.lstrip("/"), str(Path(rel).parent / tail.lstrip("/"))):
        if (ROOT / cand).is_file():
            return str(Path(cand))
    return None


def book_run_scripts() -> dict[str, str]:
    """Scripts the user book tells a reader to run: a path in a fenced block,
    or in an inline code span that is a command (more than the bare path)."""
    found: dict[str, str] = {}
    for rel in book_pages.tracked_user_pages():
        text = HTML_COMMENT.sub(lambda m: "\n" * m.group(0).count("\n"), (ROOT / rel).read_text())
        for ln in book_contributor.walk(text.splitlines()):
            spans = [ln.text] if ln.in_fence else [
                s for s in INLINE_CODE.findall(ln.text) if not BOOK_SCRIPT.fullmatch(s.strip())
            ]
            for s in spans:
                for m in BOOK_SCRIPT.finditer(s):
                    if (ROOT / m.group(1)).is_file():
                        found.setdefault(m.group(1), f"{rel}:{ln.number}")
    return found


def user_run_scripts() -> dict[str, str]:
    """{path: why}: the listed scripts, the root's `activate.*`, the book's,
    and every tracked script any of them sources, transitively."""
    found = dict(USER_RUN_SCRIPTS)
    for p in sorted(ROOT.glob(ACTIVATE_GLOB)):
        found.setdefault(p.name, "shell activation")
    for rel, where in book_run_scripts().items():
        found.setdefault(rel, f"the book runs it ({where})")
    queue = list(found)
    while queue:
        rel = queue.pop(0)
        if not (ROOT / rel).is_file():
            continue
        src = comments.strip_comments((ROOT / rel).read_text(), "sh")
        for c in shell_commands(src, rel.endswith(".fish")):
            m = SOURCED.match(c.text(src).strip())
            dep = m and resolve_sourced(rel, m.group(1))
            if dep and dep not in found:
                found[dep] = f"sourced by {rel}"
                queue.append(dep)
    return found


def shell_lines(src: str, spans: list[tuple[int, int]]) -> list[tuple[int, str]]:
    """Every id in `spans` of `src`, once each, as (line, id)."""
    seen = {}
    for a, b in spans:
        for m in ID.finditer(src, a, b):
            seen[m.start()] = m.group(0)
    return [(src.count("\n", 0, k) + 1, tok) for k, tok in sorted(seen.items())]


def shell_hits() -> list[str]:
    scripts = user_run_scripts()
    helpers: set[str] = set()
    texts = {}
    for rel in scripts:
        if (ROOT / rel).is_file():
            texts[rel] = (ROOT / rel).read_text()
            fish = rel.endswith(".fish")
            helpers |= shell_print_helpers(
                comments.strip_comments(texts[rel], "sh"), fish,
                FISH_PRINTERS if fish else SH_PRINTERS,
            )
    bad = []
    for rel, src in sorted(texts.items()):
        fish = rel.endswith(".fish")
        printers = (FISH_PRINTERS if fish else SH_PRINTERS) | helpers
        lines = src.splitlines()
        for ln, tok in shell_lines(*shell_printed(src, fish, printers)):
            bad.append(f"{rel}:{ln}: {tok!r} in {lines[ln - 1].strip()[:90]!r}")
    return bad


# --- runtime log and panic text ---------------------------------------------

# Issue 2443, ruling A: what an image, a tool or an example prints at run
# time -- a log line, a panic or assert message -- names what, where and how
# to fix, never an id. Every package and every example: an example is code a
# user copies out and runs, so its printed text reaches them as surely as a
# library's.
RUNTIME_DIRS = ["packages", "examples"]
RUNTIME_EXTS = (".rs", ".c", ".h", ".cpp", ".hpp", ".cc")
# Not runtime text: vendored and test trees (an example's own `tests/`
# included), bindgen output, and build scripts (their panics and warnings are
# read above).
RUNTIME_SKIP = re.compile(
    r"/(third-party|vendor|vendored|tests?|testing|benches|build)/"
    r"|/generated\.rs$|/build(_[^/]*)?\.rs$|/tests\.rs$"
)
# The CLI library and `cmd/` are read whole above (every literal), so the
# runtime subject leaves them out rather than report a line twice.
RUNTIME_SKIP_PREFIXES = tuple(d + "/" for d in [*CLI_LIBRARY, CMD_DIR])
# The library subjects below (assembled text) keep examples out: an example's
# `Err(…)` is the teaching code's own, printed only through the calls above.
LIBRARY_SKIP = re.compile(
    r"/(third-party|vendor|vendored|tests?|testing|benches|examples|build)/"
    r"|/generated\.rs$|/build(_[^/]*)?\.rs$|/tests\.rs$"
)
# The calls whose string arguments are printed, matched against the call's
# last path segment (`log::warn!`, `defmt::panic!`, `nros_log::log_error!`).
# The board print helpers are named too: the `Board` trait's `println`
# (`B::println(format_args!(…))`, `Mps2An385::println(…)`, `<B as Board>::println`),
# a board's own `print_line`, cortex-m-semihosting's `hprintln!` and the
# NuttX board's `nros_nuttx_println!`.
RUST_LOG_CALLS = re.compile(
    r"(?:trace|debug|info|warn|error|log|nros_trace|log_(?:debug|info|warn|error|fatal)"
    r"|nros_(?:trace|debug|info|warn|error)_throttle(?:_at)?|cpp_diag|cpp_info"
    r"|e?println|e?print|hprintln|nros_nuttx_println|panic|unreachable|todo|unimplemented)!"
    r"|\.expect|println|print_line"
)
# An assert's message is the argument after its condition (after both
# operands for `_eq`/`_ne`); the condition's own literals are data.
RUST_ASSERT_CALLS = re.compile(r"(?:debug_)?assert(_eq|_ne)?!")
RUST_WRAPPERS = re.compile(r"(?:format|format_args|concat)!")
C_LOG_CALLS = re.compile(
    r"v?f?printf|snprintf|f?puts|printk|syslog|assert|LOG_(?:ERR|WRN|INF|DBG)"
    r"|PX4_(?:ERR|WARN|INFO|DEBUG|PANIC)|_Z_(?:ERROR|WARN|INFO|DEBUG)"
    r"|NROS_(?:LOG_SINK|DEBUG|INFO|WARN|ERROR|FATAL)|RCLCPP_(?:DEBUG|INFO|WARN|ERROR|FATAL)\w*"
    r"|RCLCPP_TRY_LOG|RCLC_LOG_\w+|RCLC_CHECK_LOG|RCUTILS_LOG_\w+|RCL_SET_ERROR_MSG"
    r"|ZPICO_HOSTED_PRINTK|xrce_log_error|graph_log|nros_threadx_stderr|nros_freertos_append"
    # The board crates' console helpers (`packages/boards/*/c`, and the
    # examples that copy them) and the Cyclone DDS backend's trace macro.
    r"|uart_puts|semiho(?:st|sting)_write0|nros_board_log(?:_write_stderr)?"
    r"|nros_board_freertos_console_write|board_stderr_line|sh_print_size|log_app_returned"
    r"|heap_peak_report|NROS_CYC_TRACE"
)
CALL_NAME = re.compile(r"([A-Za-z_][\w:]*!?|\.\s*[A-Za-z_]\w*)\s*$")
# The places the lexer stops: a comment, a string (raw and byte forms in
# Rust), a char literal or lifetime. Everything between is code.
RUST_TOKENS = re.compile(r'//|/\*|b?r#*"|b?"|\'')
C_TOKENS = re.compile(r'//|/\*|"|\'')
RAW_START = re.compile(r'b?r(#*)"')
# `#[cfg(test)]`, or `#[cfg(all(test, …))]`: compiled for tests only.
CFG_TEST = re.compile(r"#\[cfg\((?:test|all\(\s*test\b[^\]]*\))\)\]")


def code_and_literals(src: str, rust: bool) -> tuple[str, list[tuple[int, int, int]]]:
    """`src` with comments and literal contents blanked (offsets and newlines
    kept), and every string literal as (line, start, end) of its contents.

    The C reading: `//` and `/* */` comments, `\\` escapes, char literals (so
    `'"'` and `'('` are neither a string nor a paren). Adjacent C literals
    ("a" "b") stay separate spans: each is read on its own, and each sits in
    the same call, so the concatenation needs no joining to be judged. Rust
    adds raw and byte strings and tells a lifetime from a char literal, as
    `rust_strings` does, and drops the literals of a `#[cfg(test)]` or
    `#[cfg(all(test, …))]` item.
    Not a parser; a macro body is read like code.
    """
    code = list(src)
    spans: list[tuple[int, int]] = []

    def blank(a: int, b: int) -> None:
        code[a:b] = [ch if ch == "\n" else " " for ch in src[a:b]]

    tokens = RUST_TOKENS if rust else C_TOKENS
    i, n = 0, len(src)
    while True:
        m = tokens.search(src, i)
        if not m:
            break
        i, tok = m.start(), m.group(0)
        if tok == "//":
            j = src.find("\n", i)
            j = n if j < 0 else j
            blank(i, j)
            i = j
        elif tok == "/*":
            j = src.find("*/", i + 2)
            j = n if j < 0 else j + 2
            blank(i, j)
            i = j
        elif tok == "'":
            if src.startswith("\\", i + 1):
                j = src.find("'", i + 2)
                j = n if j < 0 else j + 1
            elif i + 2 < n and src[i + 2] == "'":
                j = i + 3
            else:
                i += 1  # a Rust lifetime
                continue
            blank(i, j)
            i = j
        elif "r" in tok:
            if i and (src[i - 1].isalnum() or src[i - 1] == "_"):
                i += tok.index("r") + 1  # `…r"` ends an identifier: a plain string
                continue
            close = '"' + RAW_START.match(tok).group(1)
            j = src.find(close, m.end())
            j = n if j < 0 else j
            spans.append((m.end(), j))
            blank(m.end(), j)
            i = j + len(close)
        else:  # `"` or `b"`
            j = m.end()
            # A C string ends at its line (a `\`-newline is an escape and
            # is stepped over), so an apostrophe or a stray quote in an
            # unquoted `#error` cannot swallow the file.
            while j < n and src[j] != '"' and (rust or src[j] != "\n"):
                j += 2 if src[j] == "\\" else 1
            spans.append((m.end(), j))
            blank(m.end(), j)
            i = j + 1
    masked = "".join(code)
    if rust:
        # A `#[cfg(test)]` item ends at its `;` or at the `}` matching its
        # first `{`, whichever comes first (`rust_strings`' rule).
        dead = []
        for t in CFG_TEST.finditer(masked):
            depth = 0
            for b in re.finditer(r"[{};]", masked[t.end():]):
                ch = b.group(0)
                if ch == ";":
                    if depth == 0:
                        break
                    continue
                depth += 1 if ch == "{" else -1
                if depth == 0:
                    dead.append((t.start(), t.end() + b.end()))
                    break
        spans = [s for s in spans if not any(lo <= s[0] < hi for lo, hi in dead)]
    lines = [src.count("\n", 0, spans[0][0]) + 1] if spans else []
    for k in range(1, len(spans)):
        lines.append(lines[-1] + src.count("\n", spans[k - 1][0], spans[k][0]))
    return masked, [(ln, a, b) for ln, (a, b) in zip(lines, spans)]


def enclosing_calls(code: str, at: int, levels: int = 2) -> list[tuple[str, int]]:
    """The calls around offset `at` of blanked `code`, innermost first, as
    (name, argument index). Walks back to each unmatched `(`; stops at an
    unmatched `{` or `[`, or a `;` (a block or a table holds data, not a
    call's text)."""
    out: list[tuple[str, int]] = []
    depth = commas = 0
    k, lo = at - 1, max(0, at - 4000)
    while k >= lo and len(out) < levels:
        ch = code[k]
        if ch in ")]}":
            depth += 1
        elif ch in "([{":
            if depth:
                depth -= 1
            elif ch != "(":
                break
            else:
                m = CALL_NAME.search(code, max(0, k - 80), k)
                out.append((re.sub(r"\s+", "", m.group(1)) if m else "", commas))
                commas = 0
        elif ch == "," and not depth:
            commas += 1
        elif ch == ";" and not depth:
            break
        k -= 1
    return out


def is_printed(calls: list[tuple[str, int]], rust: bool) -> bool:
    """Whether a literal inside `calls` is text a log, print, panic or assert
    call prints."""
    if not calls:
        return False
    name, arg = calls[0]
    if rust and RUST_WRAPPERS.fullmatch(name.rsplit("::", 1)[-1]) and len(calls) > 1:
        name, arg = calls[1]  # `.expect(&format!(…))`, `assert!(c, concat!(…))`
    name = name.rsplit("::", 1)[-1]
    if not rust:
        return bool(C_LOG_CALLS.fullmatch(name))
    m = RUST_ASSERT_CALLS.fullmatch(name)
    if m:
        return arg >= (2 if m.group(1) else 1)
    return bool(RUST_LOG_CALLS.fullmatch(name))


def runtime_literals(
    src: str, rust: bool, want: re.Pattern | None = None
) -> list[tuple[int, str]]:
    """Every string literal of `src` that a log, print, panic or assert call
    prints, with its line; with `want`, only the literals it matches (the
    gate asks for id-bearing ones, which skips the walk back for the rest).
    Rust literals in test-only items are not read."""
    code, spans = df_lex(src, rust)
    return [
        (ln, src[a:b]) for ln, a, b in spans
        if (want is None or want.search(src, a, b))
        and is_printed(enclosing_calls(code, a - 1), rust)
    ]


def runtime_files() -> list[str]:
    files = subprocess.run(
        ["git", "ls-files", "--", *RUNTIME_DIRS], cwd=ROOT, capture_output=True, text=True,
        check=True,
    ).stdout.split()
    files = [
        rel for rel in files
        if rel.endswith(RUNTIME_EXTS) and not RUNTIME_SKIP.search("/" + rel)
        and not rel.startswith(RUNTIME_SKIP_PREFIXES) and (ROOT / rel).is_file()
    ]
    tests = test_module_files([rel for rel in files if rel.endswith(".rs")])
    return [rel for rel in files if rel not in tests]


def runtime_hits() -> list[str]:
    bad = []
    for rel in runtime_files():
        src = (ROOT / rel).read_text(errors="replace")
        if not ID.search(src):
            continue  # most files hold no id at all, so the lexer never runs
        for ln, text in runtime_literals(src, rel.endswith(".rs"), ID):
            for tok in ids(text):
                bad.append(f"{rel}:{ln}: {tok!r} in {' '.join(text.split())[:90]!r}")
    return bad


# --- compile-time text ------------------------------------------------------

# Issue 2443, ruling A: what the COMPILER shows a user building nano-ros or an
# app against it -- an `#error`, a `static_assert` message, a deprecation
# note, a proc-macro's refusal -- names what, where and how to fix, never an
# id. The id stays in a `//` comment above the construct.
# Literals and comments are told apart by `code_and_literals`, the lexer the
# runtime-log subject above uses.
CT_DIRS = ["packages", "zephyr", "cmake"]
CT_C_EXTS = (".h", ".hh", ".hpp", ".hxx", ".c", ".cc", ".cpp", ".cxx", ".inc")
# Not compiled into a user's build: vendored and test trees, examples,
# bindgen output, test-only Rust files.
CT_SKIP = re.compile(
    r"/(third-party|vendor|vendored|tests?|testing|benches|examples|fixtures)/"
    r"|/generated\.rs$|/tests\.rs$"
)
# C/C++: a diagnostic directive (`#error`, `#warning`, `#pragma message`),
# read as the whole logical line, quoted or not ...
CT_C_DIRECTIVE = re.compile(r"^[ \t]*#[ \t]*(?:error|warning|pragma[ \t]+message)\b(?:\\\n|[^\n])*", re.M)
# ... and a call-shaped construct whose string arguments the compiler prints.
CT_C_CALLS = re.compile(
    r"\b(?:static_assert|_Static_assert|_Pragma|nodiscard"
    r"|(?:__)?(?:deprecated|unavailable)(?:__)?"
    r"|\w*_DEPRECATED(?:_\w*)?)\s*\("
)
# `error(…)` / `warning(…)` only inside an `__attribute__((…))`.
CT_C_ATTR = re.compile(r"\b__attribute__\s*\(\(")
CT_C_ATTR_MSG = re.compile(r"\b(?:__)?(?:error|warning)(?:__)?\s*\(")
# Rust: `compile_error!`, and the attributes whose strings rustc prints.
CT_RS_MACRO = re.compile(r"\bcompile_error!\s*[(\[{]")
CT_RS_ATTR = re.compile(
    r"#!?\[\s*(?:deprecated|must_use|diagnostic::on_unimplemented)\b"
)
# A const-evaluated assert: `const _: () = assert!(…);`, `const X: () = {…};`,
# or a `const { … }` block. Only an assert's MESSAGE is read.
CT_RS_CONST = re.compile(r"\bconst\s+(?:_|[A-Za-z_]\w*)\s*:\s*\(\s*\)\s*=|\bconst\s*\{")
CT_RS_ASSERT = re.compile(r"\b(?:assert|const_assert)!\s*\(")
# A proc-macro crate's refusals (only in a crate with `proc-macro = true`).
CT_RS_PM = re.compile(
    r"\b(?:syn::|darling::)?Error::(?:new|new_spanned|custom)\s*\("
    r"|\b(?:abort|abort_call_site|emit_error|emit_call_site_error|emit_warning"
    r"|emit_call_site_warning)!\s*[(\[{]"
)
CT_OPEN = {"(": ")", "[": "]", "{": "}"}


def ct_close(code: str, at: int) -> int:
    """The offset just past the bracket matching the opener at `at`."""
    depth = 0
    for k in range(at, len(code)):
        ch = code[k]
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
            if depth == 0:
                return k + 1
    return len(code)


def ct_first_comma(code: str, a: int, b: int) -> int:
    """The first top-level comma inside the call whose `(` is at `a`."""
    depth = 0
    for k in range(a, b):
        ch = code[k]
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
        elif ch == "," and depth == 1:
            return k
    return b


def compile_time_literals(src: str, rust: bool, proc_macro: bool = False) -> list[tuple[int, str]]:
    """Every piece of compile-time text in `src` with its line: a string a
    compiler diagnostic prints, or (C/C++) a diagnostic directive's text."""
    code, spans = df_lex(src, rust)
    regions: list[tuple[int, int]] = []

    def call(m: re.Match) -> tuple[int, int]:
        return m.start(), ct_close(code, m.end() - 1)

    out: list[tuple[int, str]] = []
    if rust:
        for m in CT_RS_MACRO.finditer(code):
            regions.append(call(m))
        for m in CT_RS_ATTR.finditer(code):
            regions.append((m.start(), ct_close(code, code.index("[", m.start()))))
        if proc_macro:
            for m in CT_RS_PM.finditer(code):
                regions.append(call(m))
        for m in CT_RS_CONST.finditer(code):
            if code[m.end() - 1] == "{":
                lo, hi = m.start(), ct_close(code, m.end() - 1)
            else:
                semi = re.compile(r";").search(code, m.end())
                lo, hi = m.start(), (semi.end() if semi else len(code))
                # `= { … };` -- the item ends after its block.
                k = m.end()
                while k < len(code) and code[k].isspace():
                    k += 1
                if k < len(code) and code[k] == "{":
                    hi = ct_close(code, k)
            for a in CT_RS_ASSERT.finditer(code, lo, hi):
                end = ct_close(code, a.end() - 1)
                regions.append((ct_first_comma(code, a.end() - 1, end), end))
    else:
        # Text of a directive: the source with comments blanked but literal
        # contents kept, so a quoted and an unquoted message read alike.
        text = list(code)
        for _, a, b in spans:
            text[a:b] = src[a:b]
        text = "".join(text)
        # Matched on `text`: a quoted message's `\`-newline continuation is
        # blanked in `code`, which would end the directive at its first line.
        for m in CT_C_DIRECTIVE.finditer(text):
            out.append((src.count("\n", 0, m.start()) + 1, text[m.start():m.end()]))
        for m in CT_C_CALLS.finditer(code):
            regions.append(call(m))
        for m in CT_C_ATTR.finditer(code):
            lo, hi = m.start(), ct_close(code, m.end() - 1)
            for e in CT_C_ATTR_MSG.finditer(code, lo, hi):
                regions.append(call(e))
    for ln, a, b in spans:
        if any(lo <= a < hi for lo, hi in regions):
            out.append((ln, src[a:b]))
    return sorted(out)


def ct_lang(rel: str) -> bool | None:
    """True for Rust, False for C/C++, None for neither (a tracked template
    `x.h.in` / `ffi_lib_rs.in` reads as the file it generates)."""
    name = rel[:-3] if rel.endswith(".in") else rel
    if name.endswith(".rs") or name.endswith("_rs"):
        return True
    if name.endswith(CT_C_EXTS):
        return False
    return None


def compile_time_files() -> list[tuple[str, bool, bool]]:
    files = subprocess.run(
        ["git", "ls-files", "--", *CT_DIRS], cwd=ROOT, capture_output=True, text=True,
        check=True,
    ).stdout.split()
    files = [
        rel for rel in files
        if ct_lang(rel) is not None and not CT_SKIP.search("/" + rel) and (ROOT / rel).is_file()
    ]
    # A Rust file compiled for tests only (`#[cfg(test)] mod x;`) is not read.
    tests = test_module_files([rel for rel in files if rel.endswith(".rs")])
    # Proc-macro crates: their `syn::Error`s are a user's compile errors.
    pm_roots = []
    for toml in subprocess.run(
        ["git", "ls-files", "--", *(f"{d}/**/Cargo.toml" for d in CT_DIRS)], cwd=ROOT,
        capture_output=True, text=True, check=True,
    ).stdout.split():
        if re.search(r"^\s*proc-macro\s*=\s*true", (ROOT / toml).read_text(), re.M):
            pm_roots.append(str(Path(toml).parent) + "/")
    return [
        (rel, bool(ct_lang(rel)), any(rel.startswith(r) for r in pm_roots))
        for rel in files if rel not in tests
    ]


def compile_time_hits() -> list[str]:
    bad = []
    for rel, rust, pm in compile_time_files():
        src = (ROOT / rel).read_text(errors="replace")
        if not ID.search(src):
            continue  # most files hold no id at all, so the lexer never runs
        for ln, text in compile_time_literals(src, rust, pm):
            for tok in ids(text):
                bad.append(f"{rel}:{ln}: {tok!r} in {' '.join(text.split())[:90]!r}")
    return bad


# --- text assembled away from its print -------------------------------------

# Issue 2443, ruling A: an error's text is printed far from where it is
# written -- a `Display` impl renders it when the caller logs or returns it,
# an `Err(…)` carries it up to a CLI refusal or a build-script panic. That
# text names what, where and how to fix, never an id. Read through
# `code_and_literals`, the lexer of the subjects above.
# Every crate under `packages/` (`LIBRARY_SKIP`: no example trees), except
# the CLI library, whose every literal its hard rule above reads already.
ASM_DIRS = ["packages"]
ASM_SKIP_PREFIXES = tuple(d + "/" for d in CLI_LIBRARY)
# (a) the body of an `impl Display for` / `impl Error for` (`fmt::`,
# `core::`, `std::` paths included). `Debug` is developer-facing (`{:?}`),
# so a `Debug` impl is not read.
ASM_IMPL = re.compile(r"\bimpl\b[^{;]*?\b(?:Display|Error)\s+for\b")
# (b) thiserror's `#[error("…")]` attribute.
ASM_ERROR_ATTR = re.compile(r"#\[\s*error\s*\(")
# (c) a literal handed to an error constructor or a named message builder,
# directly, through `format!`/`format_args!`/`concat!`, or through an error
# enum's variant (`Err(PlanError::Target(format!(…)))`). `.text` is the
# arena oracle's `Refusal` builder in `nros-node`.
ASM_CALLS = re.compile(
    r"Err|bail!|eyre!|anyhow!|ensure!|\.context|\.with_context|\.wrap_err(?:_with)?"
    r"|\.ok_or(?:_else)?|\.map_err|\.text"
)
ASM_VARIANT = re.compile(r"[A-Z]\w*")


def asm_carried(calls: list[tuple[str, int]]) -> bool:
    """Whether a literal inside `calls` is text an error constructor or a
    message builder carries."""
    names = [c[0].rsplit("::", 1)[-1] for c in calls]
    while names and RUST_WRAPPERS.fullmatch(names[0]):
        names = names[1:]
    if not names:
        return False
    if ASM_CALLS.fullmatch(names[0]):
        return True
    # A variant wrapping the text: `Err(PlanError::Target(…))`.
    return (
        ASM_VARIANT.fullmatch(names[0]) is not None and names[0] not in ("Ok", "Some")
        and len(names) > 1 and ASM_CALLS.fullmatch(names[1]) is not None
    )


def assembled_literals(src: str) -> list[tuple[int, str]]:
    """Every Rust string literal of `src` that is text assembled away from its
    print, with its line. Comments and `#[cfg(test)]` items are not read."""
    code, spans = df_lex(src, True)
    regions: list[tuple[int, int]] = []
    for m in ASM_IMPL.finditer(code):
        b = code.find("{", m.end())
        if b >= 0:
            regions.append((b, ct_close(code, b)))
    for m in ASM_ERROR_ATTR.finditer(code):
        regions.append((m.start(), ct_close(code, m.end() - 1)))
    return [
        (ln, src[a:b]) for ln, a, b in spans
        if any(lo <= a < hi for lo, hi in regions)
        or asm_carried(enclosing_calls(code, a - 1, 4))
    ]


def assembled_files() -> list[str]:
    files = subprocess.run(
        ["git", "ls-files", "--", *(f"{d}/*.rs" for d in ASM_DIRS)], cwd=ROOT,
        capture_output=True, text=True, check=True,
    ).stdout.split()
    files = [
        rel for rel in files
        if not LIBRARY_SKIP.search("/" + rel) and not rel.startswith(ASM_SKIP_PREFIXES)
        and (ROOT / rel).is_file()
    ]
    tests = test_module_files(files)
    return [rel for rel in files if rel not in tests]


def assembled_hits() -> list[str]:
    bad = []
    for rel in assembled_files():
        src = (ROOT / rel).read_text(errors="replace")
        if not ID.search(src):
            continue  # most files hold no id at all, so the lexer never runs
        for ln, text in assembled_literals(src):
            for tok in ids(text):
                bad.append(f"{rel}:{ln}: {tok!r} in {' '.join(text.split())[:90]!r}")
    return bad


# --- text that reaches a print later ----------------------------------------

# Issue 2547 (the gaps issue 2443 closed with), ruling A: a message formatted
# into a variable, kept in a message table, wrapped in a message macro or
# written as a generated file's header reaches the user through a step the
# subjects above do not follow. Same files as the runtime subject (every
# package and example, the same skips) plus the build scripts, read through
# `code_and_literals`. A literal another subject already reads (a print, a
# panic, an error constructor, compile-time text) is left to that subject, so
# no line is reported twice. Ten readings: (a)-(d) below, from issue 2547,
# and (e)-(j), from issue 2551, stated where their patterns are defined:
#
# (a) DATAFLOW-LITE, Rust, per function. A literal in the value of `let x = …`
#     or written into `x` later (`x.push_str(…)`, `x.push(…)`,
#     `x.insert_str(…)`, `write!(x, …)`/`writeln!(&mut x, …)`, `x += …`,
#     `x = …`) is read when `x`, after its `let` and in the same function
#     body, is an argument of a call some subject reads (a print, log or panic,
#     `Err(…)`, `bail!`, `.context`, a `syn::Error::new`, `compile_error!`, a
#     build script's `warn(…)`/`.note(…)`), sits in a `return` or the body's
#     tail expression, or feeds another binding that does (transitively). An
#     inline capture `{x}` in a literal counts as a use at that literal. A
#     function with no return type returns no text, and a tail that is a
#     `for`/`while`/`loop` is no value (issue 2551 tightened both). Reading
#     (g) adds one more sink here: the header of a `for` loop that prints.
# (b) MESSAGE TABLES, by convention. A Rust `const`/`static` whose name ends
#     in `_MSG`, `_HINT`, `_TEXT`, `_REFUSAL`, `_TABLE` or `_TEMPLATE` (a
#     trailing `S` too), the item after a `// user-surface: table` comment
#     (Rust or C: the next `const`/`static`/`let` to its `;`, a `fn`/`impl`
#     to its closing `}`, a `#define` to the end of its logical line), and in
#     C/C++ a `#define` named `NROS_*REFUSE*`, `*_MSG`, `*_TEXT`, `*_HINT` or
#     `*_REFUSAL` (its whole logical line) or a C variable of a table name.
#     Every literal of the item is read, keys included. A table of anything
#     but messages carries neither a table name nor the marker.
# (c) GENERATED-FILE HEADERS. The leading comment lines of a literal (`//`,
#     `/*` with its block, `*`, `#` then a space or `!`, `-- `), read as the
#     emitted file holds them (`\n` escapes and Rust backslash-newline
#     continuations resolved), when they say `generated`, `do not edit` or
#     `written by`; and the leading comment lines of the literals right after
#     it, until a literal that opens with no comment (the rest of the header
#     block). The header lands in the user's tree; the file's body below it
#     is not read.
# (d) C/C++ MESSAGE MACROS. A `#define NAME(params)` whose body hands a
#     parameter to a call the runtime or compile-time subject reads (a printf,
#     a log macro, `static_assert`, …) is a printer: a literal passed in that
#     parameter's place, in any file read, is read.
#
# Baseline zero, like every subject above: the sweeps that added its readings
# (issues 2547 and 2551) emptied each in the same change, so neither needed
# the counted ratchet it was planned to start as. Gaps, stated (measured
# 2026-11-14: none of them holds an id in user text today):
# * flow deeper than one level (a helper's helper), a call to a name defined
#   twice in its crate, trait or generic dispatch, and calls from outside
#   these files (the CLI library calling a package's helper);
# * a buffer handed on by a callee to another helper, an `io::Write` buffer,
#   and a `Formatter` written by a helper outside an `impl Display`;
# * a field set by assignment (`r.hint = …`) or a builder method
#   (`.hint(…)`), and a field of a type neither suffixed nor `Display`;
# * a collection drained by an iterator chain (`.for_each(|l| println!…)`)
#   rather than a `for` loop or a printed `join`;
# * a table printed from another file or through a helper without the
#   marker (`--list-tables` lists the candidates), and a C table other than
#   `const char *NAME[]`;
# * C text built into a buffer by anything but `snprintf`, and a C++ stream
#   into an `std::ostream&` parameter or a `stringstream` printed later;
# * in generated text, plain `//` comments and code lines (not rustdoc), an
#   emitted `#[doc = "…"]`, and a `macro_rules!` that puts a literal argument
#   into a `#[doc]` (`nros-rmw`'s `qos_profiles!` provenance); the tracked
#   `packages/interfaces/generated/humble` tree is generated output, not a
#   literal, and drifts from its emitter unwatched.
DF_FN = re.compile(r"\bfn\s+\w+[^;{]*\{")
DF_LET = re.compile(r"\blet\s+(?:mut\s+)?([a-z_]\w*)\s*(?::[^=;]*)?=(?![=>])")
DF_TABLE_RS = re.compile(
    r"\b(?:const|static)\s+(?:mut\s+)?[A-Z_][A-Z0-9_]*_(?:MSG|HINT|TEXT|REFUSAL|TABLE|TEMPLATE)S?\s*:"
)
DF_TABLE_C = re.compile(
    r"\b[A-Za-z_]\w*_(?:MSG|HINT|TEXT|REFUSAL|TABLE|TEMPLATE)S?\s*(?:\[[^\]\n]*\]\s*)*="
)
DF_DEFINE_MSG = re.compile(
    r"^[ \t]*#[ \t]*define[ \t]+(?:NROS_\w*REFUSE\w*|\w+_(?:MSG|TEXT|HINT|REFUSAL)S?)\b"
    r"(?:\\\n|[^\n])*",
    re.M,
)
DF_DEFINE_FN = re.compile(r"^[ \t]*#[ \t]*define[ \t]+(\w+)\(([^)]*)\)((?:\\\n|[^\n])*)", re.M)
DF_MARKER = re.compile(r"(?://|/\*)\s*user-surface:\s*table\b")
DF_RETURN = re.compile(r"\breturn\b")
DF_FOR = re.compile(r"\bfor\s+([^;{}]+?)\s+in\b")
DF_HEADER_LEAD = re.compile(r"^\s*(?://|/\*|\*(?: |/|$)|#(?: |!|$)|-- )")
DF_HEADER_SAYS = re.compile(r"generated\b|do not edit|\bwritten by\b", re.I)
# Sinks the subjects above do not name by call: a proc macro's error and a
# build script's warning helpers.
DF_EXTRA_SINKS = re.compile(
    r"(?:\w+::)*Error::(?:new|new_spanned|custom)|(?:abort|emit_error|compile_error)!"
    r"|warn|\.note"
)


def df_statement_end(code: str, at: int, end: int) -> int:
    """The offset of the `;` (or the unmatched closer) ending the statement
    that runs from `at`, within `end`."""
    depth = 0
    for k in range(at, end):
        ch = code[k]
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            if depth == 0:
                return k
            depth -= 1
        elif ch == ";" and depth == 0:
            return k
    return end


def df_sink(calls: list[tuple[str, int]], rust: bool) -> bool:
    """Whether the innermost calls around a use are something a user sees."""
    if not calls:
        return False
    if is_printed(calls, rust) or (rust and asm_carried(calls)):
        return True
    names = [c[0] for c in calls]
    while names and RUST_WRAPPERS.fullmatch(names[0].rsplit("::", 1)[-1]):
        names = names[1:]
    return bool(names) and DF_EXTRA_SINKS.fullmatch(names[0]) is not None


def df_returns(code: str, lo: int, hi: int) -> list[tuple[int, int]]:
    """The body `{lo..hi}`'s tail expression (after its last top-level `;`)
    and every `return` statement in it, as (start, end) regions. A tail that
    is a `for`/`while`/`loop` statement yields `()`, not a value."""
    last, depth = lo + 1, 0
    for k in range(lo + 1, hi - 1):
        ch = code[k]
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
        elif ch == ";" and depth == 0:
            last = k + 1
    tail = [] if re.match(r"\s*(?:for|while|loop)\b", code[last:hi]) else [(last, hi - 1)]
    return tail + [
        (m.end(), df_statement_end(code, m.end(), hi)) for m in DF_RETURN.finditer(code, lo, hi)
    ]


def df_uses(code: str, name: str, lo: int, hi: int) -> list[int]:
    """Where `name` is read as a value in `code[lo:hi]` (not called, not a
    macro, not a field label or type ascription)."""
    n = re.escape(name)
    return [m.start() for m in re.compile(rf"(?<![\w.]){n}\b(?!\s*(?:\(|!|:(?!:)))").finditer(code, lo, hi)]


def df_captures(src: str, spans: list[tuple[int, int, int]], name: str, lo: int, hi: int) -> list[int]:
    """Literals in `lo..hi` that capture `name` inline (`"{name}"`), by start."""
    cap = re.compile(rf"\{{{re.escape(name)}[:}}]")
    return [a for _, a, b in spans if lo < a < hi and cap.search(src, a, b)]


def df_loops(src: str, code: str, spans: list[tuple[int, int, int]], lo: int, hi: int) -> list[tuple[int, int]]:
    """Reading (g): the headers (`in …` up to the body's `{`) of the `for`
    loops in `lo..hi` whose body hands a loop variable to a sink (a print,
    a log, a panic, an error constructor), directly or as an inline capture.
    A value iterated in such a header reaches the user element by element."""
    out = []
    for m in DF_FOR.finditer(code, lo, hi):
        pat = m.group(1)
        if any(ch in pat for ch in "{};=") or len(pat) > 120:
            continue
        depth, k = 0, m.end()
        while k < hi:
            ch = code[k]
            if ch in "([":
                depth += 1
            elif ch in ")]":
                depth -= 1
            elif ch == ";":
                k = hi
                break
            elif ch == "{" and depth == 0:
                break
            k += 1
        if k >= hi:
            continue
        end = ct_close(code, k)
        names = [v for v in re.findall(r"\b[a-z_]\w*\b", pat) if v not in ("mut", "ref", "_")]
        printing = any(
            df_sink(enclosing_calls(code, p, 4), True)
            for v in names for p in df_uses(code, v, k, end) + df_captures(src, spans, v, k, end)
        )
        if printing:
            out.append((m.end(), k))
    return out


def df_dataflow(
    src: str, code: str, spans: list[tuple[int, int, int]], all_binds: bool = False,
    loops_on: bool = True,
) -> dict:
    """Reading (a), with (g) folded in, over Rust `src` (`code` and `spans`
    as `code_and_literals` gives them). Returns {"read": starts of the
    literals it finds, "bodies": every fn body, "loops": printing `for`
    headers, "reached": (body lo, body hi, name, `let` start, value and
    write regions) of every binding that reaches a sink} -- with
    `all_binds`, every such binding, else only those that hold a literal."""
    out: set[int] = set()
    reached_binds: list[tuple[int, int, str, int, list[tuple[int, int]]]] = []
    bodies, valued = [], set()
    for m in DF_FN.finditer(code):
        b = m.end() - 1
        bodies.append((b, ct_close(code, b)))
        if "->" in code[m.start():b]:
            valued.add(b)
    loops = [r for lo, hi in bodies for r in df_loops(src, code, spans, lo, hi)] if loops_on else []
    for lo, hi in bodies:
        # Bindings of this body, not of a function nested in it.
        inner = [(a, b) for a, b in bodies if lo < a and b <= hi]

        def own(p: int, inner=inner) -> bool:
            return not any(a < p < b for a, b in inner)

        binds: list[tuple[str, int, list[tuple[int, int]]]] = []
        for m in DF_LET.finditer(code, lo, hi):
            if own(m.start()):
                binds.append((m.group(1), m.start(), [(m.end(), df_statement_end(code, m.end(), hi))]))
        if not binds:
            continue
        body = code[:hi]
        uses: dict[str, list[int]] = {}
        for name in {b[0] for b in binds}:
            n = re.escape(name)
            feeds = []
            for m in re.compile(rf"(?<![\w.]){n}\s*\.\s*(?:push_str|push|insert_str|extend)\s*\(").finditer(body, lo):
                feeds.append((m.start(), ct_close(code, m.end() - 1)))
            for m in re.compile(rf"\bwritel?n?!\s*\(\s*(?:&\s*mut\s+)?{n}\s*,").finditer(body, lo):
                feeds.append((m.start(), ct_close(code, code.index("(", m.start()))))
            for m in re.compile(rf"(?<![\w.]){n}\s*(?:\+=|=(?![=>]))").finditer(body, lo):
                if not re.search(r"\blet\s+(?:mut\s+)?$", code[max(lo, m.start() - 12):m.start()]):
                    feeds.append((m.end(), df_statement_end(code, m.end(), hi)))
            for bn, bs, regs in binds:
                if bn == name:
                    regs += [f for f in feeds if f[0] > bs and own(f[0])]
            uses[name] = df_uses(code, name, lo, hi) + df_captures(src, spans, name, lo, hi)
        # A function with no return type returns `()`: its tail and its
        # `return`s carry no text.
        returns = df_returns(code, lo, hi) if lo in valued else []
        memo: dict[int, bool] = {}

        def reached(k: int, seen: frozenset, binds=binds, uses=uses, returns=returns, memo=memo) -> bool:
            if k in memo:
                return memo[k]
            name, _, regs = binds[k]
            ok = False
            for p in uses[name]:
                if p <= regs[0][1] or any(a <= p < b for a, b in regs):
                    continue  # the binding's own value, or a write into it
                if (
                    df_sink(enclosing_calls(code, p, 4), True)
                    or any(a <= p < b for a, b in returns)
                    or any(a <= p < b for a, b in loops)
                ):
                    ok = True
                    break
                if any(
                    j != k and j not in seen and any(a <= p < b for a, b in r2)
                    and reached(j, seen | {k})
                    for j, (_, _, r2) in enumerate(binds)
                ):
                    ok = True
                    break
            if not seen:
                memo[k] = ok
            return ok

        for k, (name, start, regs) in enumerate(binds):
            holds = any(r0 <= a < r1 for _, a, _ in spans for r0, r1 in regs)
            if (holds or all_binds) and reached(k, frozenset()):
                out |= {a for _, a, _ in spans if any(r0 <= a < r1 for r0, r1 in regs)}
                reached_binds.append((lo, hi, name, start, regs))
    return {"read": out, "bodies": bodies, "loops": loops, "reached": reached_binds}


def df_item_end(code: str, at: int) -> int:
    """The end of the item starting at `at`: its `;` at depth 0, or for a
    `fn`/`impl`/`mod`/`enum`/`struct` the `}` closing its body; a C/C++
    `#define` ends with its logical line."""
    d = re.compile(r"\s*#[ \t]*define\b(?:\\\n|[^\n])*").match(code, at)
    if d:
        return d.end()
    head = re.match(r"(?:\s|#\[[^\]]*\]|pub(?:\([^)]*\))?)*(\w+)", code[at:at + 400])
    if head and head.group(1) in ("fn", "impl", "mod", "enum", "struct", "trait"):
        b = code.find("{", at)
        return ct_close(code, b) if b >= 0 else len(code)
    return df_statement_end(code, at, len(code))


def df_tables(src: str, code: str, rust: bool) -> list[tuple[int, int]]:
    """Regions reading (b) reads: message tables by name, marked items, and
    C/C++ message `#define`s."""
    regions = [(m.end(), df_item_end(code, m.end())) for m in DF_MARKER.finditer(src)]
    if rust:
        for m in DF_TABLE_RS.finditer(code):
            regions.append((m.start(), df_statement_end(code, m.end(), len(code))))
    else:
        for m in DF_DEFINE_MSG.finditer(code):
            regions.append((m.start(), m.end()))
        for m in DF_TABLE_C.finditer(code):
            if not code[m.end():m.end() + 1] == "=":
                regions.append((m.start(), df_statement_end(code, m.end(), len(code))))
    return regions


def df_c_macros(src: str) -> dict[str, set[int]]:
    """Reading (d): `#define NAME(params)` whose body hands a parameter to a
    call another subject reads, as {NAME: the argument indexes printed}; an
    index of -1 stands for every argument from the `...` on."""
    code, _ = df_lex(src, False)
    out: dict[str, set[int]] = {}
    for m in DF_DEFINE_FN.finditer(code):
        name, params, body = m.group(1), [p.strip() for p in m.group(2).split(",")], m.group(3)
        body_code = body.replace("\\\n", " \n")
        printed: set[int] = set()
        for i, p in enumerate(params):
            ref = "__VA_ARGS__" if p == "..." else p
            if not re.fullmatch(r"\w+|__VA_ARGS__", ref or "-"):
                continue
            for u in re.finditer(rf"\b{re.escape(ref)}\b", body_code):
                calls = enclosing_calls(body_code, u.start(), 3)
                ct = any(CT_C_CALLS.match(c[0] + "(") for c in calls)
                if is_printed(calls, False) or ct:
                    printed.add(-1 if p == "..." else i)
                    if p == "...":
                        printed.add(i)
        if printed:
            out[name] = printed
    return out


def df_header_text(text: str) -> str:
    """The leading comment lines of a literal's text (escapes `\\n` and
    Rust's `\\`-newline continuations read as the file will hold them)."""
    text = re.sub(r"\\\n\s*", "", text).replace("\\n", "\n")
    out, block = [], False
    for line in text.lstrip("\n").split("\n"):
        if block or DF_HEADER_LEAD.match(line) or (out and not line.strip()):
            out.append(line)
            if "/*" in line and "*/" not in line.split("/*", 1)[1]:
                block = True
            elif "*/" in line:
                block = False
            continue
        break
    return "\n".join(out)


def df_headers(src: str, spans: list[tuple[int, int, int]]) -> dict[int, str]:
    """Reading (c): a generated file's header block, as {literal start: the
    header text it holds}. A header literal's own leading comment lines must
    say `generated` or `do not edit`; the comment-led literals right after it
    continue the block."""
    out: dict[int, str] = {}
    inside = False
    for _, a, b in spans:
        head = df_header_text(src[a:b])
        if head and DF_HEADER_SAYS.search(head):
            inside = True
        elif not head:
            inside = False
        if inside:
            out[a] = head
    return out


# --- issue 2551: text that crosses a function, a field, a loop or a stream --

# (e) one level of flow across functions. A function whose return type is
# text (`str`, `String`, `Cow`, `fmt::Arguments`, `impl Display`, or one of
# those inside `Option`/`Result`) and whose tail or `return` holds a literal
# as its value -- bare, or only through `format!`/`concat!`/`String::from`/
# `Some`/`Ok`/`Cow`/`.unwrap_or` -- or that writes a literal into a parameter
# of type `&mut String` / `&mut impl fmt::Write` / `&mut dyn fmt::Write` /
# `&mut W` with `W: fmt::Write`. A literal compared, matched on or bound to a
# `let` inside the tail is not its value. A CALL of such a function marks
# those literals read when the call's result reaches a sink (a print, log,
# panic, error constructor, a binding that does, a printing `for` header, an
# `impl Display`/`Error` body, or the caller's own text-typed return), or
# when the buffer it is handed is a binding that reaches one. The callee is
# resolved by name: the one definition in the caller's file, else the one in
# its crate, else the one in the whole subject; a name defined twice there is
# not resolved (two impls' `as_str` are not told apart). A method is matched
# only by a method call (`.name(`), a free function only by a plain call.
DF_FN_SIG = re.compile(r"\bfn\s+(\w+)\s*(<[^;{]*?>)?\s*\(")
DF_TEXT_RET = re.compile(r"\b(?:str|String|Cow|Arguments|Display)\b")
DF_RET_WRAP = re.compile(
    r"(?:\w+::)*(?:format|format_args|concat)!|(?:String|Cow|Box)::(?:from|Borrowed|Owned)"
    r"|Some|Ok|Borrowed|Owned|\.unwrap_or|\.into|\.to_owned|\.to_string"
)
DF_FMT_WRITE = r"(?:(?:core|std)\s*::\s*)?fmt\s*::\s*Write\b"
DF_BUF = re.compile(rf"&\s*mut\s+(?:String\b|(?:impl|dyn)\s+{DF_FMT_WRITE}|([A-Z]\w*)\s*$)")
# (f) a struct field. A literal that is a field's value in a struct literal
# (`Refusal { hint: "…", .. }`, `E::Bad { why: format!(…) }`), directly or
# only through the wrappers above, when a segment of the struct's path ends
# in `Refusal`, `Diagnostic`, `Message`, `Hint` or `Note`, or names a type
# with an `impl Display`/`impl Error` anywhere in the subject.
DF_FIELD_TYPE = re.compile(r"\w*(?:Refusal|Diagnostic|Message|Hint|Note)")
DF_DISPLAY_FOR = re.compile(
    r"\bimpl\b(?:\s*<[^{;]*?>)?\s+(?:[\w:]*::)?(?:Display|Error)\s+for\s+(?:[\w]+::)*([A-Za-z_]\w*)"
)
DF_FIELD_LABEL = re.compile(r"\s*(?:r#)?[a-z_]\w*\s*:\s*&?\s*")
DF_TYPE_BEFORE = re.compile(r"(?<![\w:])((?:[A-Za-z_]\w*\s*::\s*)*[A-Z]\w*)\s*$")
DF_NOT_STRUCT = re.compile(r"\b(?:struct|enum|union|impl|trait|for|fn|mod|where|match|if|while)\s+[^{]*$")
# (h) a table by use. A Rust `const`/`static` whose type is an array or
# slice of `&str` (or of tuples holding one) is read whole when, in the
# same file, a use of its name reaches a sink: inside a print or error
# call, in a binding that reaches one, or in a printing `for` header. In C,
# a `const char *NAME[]` whose `NAME[…]` sits inside a print call. A table
# printed from another file still needs the `// user-surface: table`
# marker; `--list-tables` lists the id-bearing `&str` tables no reading
# reads, for a person to judge.
DF_CONST_RS = re.compile(r"\b(?:const|static)\s+(?:mut\s+)?([A-Z_][A-Z0-9_]*)\s*:\s*([^={}]*?)=")
DF_CONST_C = re.compile(r"\bconst\s+char\s*\*\s*(?:const\s+)?(\w+)\s*\[[^\]\n]*\]\s*=")
# (i) a C++ stream. A literal right after `<<` in a chain whose head is
# `std::cerr`, `std::cout` or `std::clog` (or the bare names), or inside the
# arguments of an `RCLCPP_*_STREAM*` macro.
DF_STREAM_HEAD = re.compile(r"\s*(?:std\s*::\s*)?(?:cerr|cout|clog)\b")
DF_STREAM_MACRO = re.compile(r"RCLCPP_\w*STREAM\w*")
# (j) generated rustdoc. A Rust literal whose text, as the emitted file holds
# it (`\n` escapes and backslash-newline continuations resolved), has
# `///` or `//!` doc-comment lines: a build script, a build-helper crate or
# a code generator writing them above the items it emits. Those lines are
# the rustdoc a user reads for the generated items (`cargo doc`, an IDE
# hover); only they are read, not the code or plain `//` lines around them.
DF_DOC_LINE = re.compile(r"^\s*//[/!](?!/)")

_DF_LEX: dict[tuple[bool, str], tuple[str, list[tuple[int, int, int]]]] = {}


def df_lex(src: str, rust: bool) -> tuple[str, list[tuple[int, int, int]]]:
    """`code_and_literals`, memoised: every reading here lexes a file once,
    whichever subjects reach it. Its callers only read the result. (Four
    readings called the lexer directly and lexed ~1,500 files 4,100 times.)"""
    key = (rust, src)
    if key not in _DF_LEX:
        _DF_LEX[key] = code_and_literals(src, rust)
    return _DF_LEX[key]


def df_split_args(code: str, q: int, r: int) -> list[tuple[int, int]]:
    """The top-level arguments of the call whose `(` is at `q` and whose
    `)` ends just before `r`, as (start, end)."""
    args, depth, start = [], 0, q + 1
    for k in range(q + 1, r - 1):
        ch = code[k]
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
        elif ch == "," and depth == 0:
            args.append((start, k))
            start = k + 1
    if code[start:r - 1].strip():
        args.append((start, r - 1))
    return args


def df_wrapped(calls: list[tuple[str, int]]) -> bool:
    """Whether every call around a value only wraps it into text."""
    return all(DF_RET_WRAP.fullmatch(name) for name, _ in calls)


def df_returned_at(code: str, at: int, end: int, lo: int) -> bool:
    """Whether the value spanning `at..end` of `code` (a literal with its
    quotes, or a call) is the value its return region yields, not a pattern,
    an operand of a comparison, a `let`'s value or a non-text call's
    argument."""
    before = code[lo:at].rstrip()
    if before.endswith(("=", "<", ">", "|")) and not before.endswith("=>"):
        return False
    after = code[end:end + 4].lstrip()
    if after.startswith(("=>", "==", "!=", "|", "<", ">", "..")):
        return False
    return df_wrapped(enclosing_calls(code, at, 6))


def df_bodies(code: str) -> list[tuple[int, int]]:
    out = []
    for m in DF_FN.finditer(code):
        b = m.end() - 1
        out.append((b, ct_close(code, b)))
    return out


def df_functions(
    src: str, code: str, spans: list[tuple[int, int, int]], want: re.Pattern | None = None
) -> list[dict]:
    """Every Rust function of `src` with a body: its name, body, whether it
    is a method and returns text, and the literals reading (e) can carry out
    of it (`ret`: returned as its value; `param`: {parameter index: literals
    written into that buffer parameter}), only those `want` matches."""
    out = []
    bodies = df_bodies(code)
    for m in DF_FN_SIG.finditer(code):
        po = m.end() - 1
        pc = ct_close(code, po)
        b = code.find("{", pc)
        semi = code.find(";", pc)
        if b < 0 or 0 <= semi < b:
            continue  # a declaration without a body
        head = code[pc:b]
        ret = head.split("->", 1)[1] if "->" in head else ""
        ret = re.split(r"\bwhere\b", ret)[0]
        bounds = (m.group(2) or "") + " " + head
        hi = ct_close(code, b)
        inner = [(x, y) for x, y in bodies if b < x and y <= hi]
        params = []
        for a0, a1 in df_split_args(code, po, pc):
            pm = re.match(r"\s*(?:mut\s+)?([a-z_]\w*)\s*:(?!:)\s*(.*)$", code[a0:a1], re.S)
            params.append((pm.group(1), pm.group(2).strip()) if pm else (code[a0:a1].strip(), ""))
        fn = {
            "name": m.group(1), "lo": b, "hi": hi, "ret_text": bool(DF_TEXT_RET.search(ret)),
            "method": bool(params) and "self" in params[0][0], "ret": set(), "param": {},
        }
        lits = [
            (a, e) for _, a, e in spans
            if b < a < hi and not any(x < a < y for x, y in inner)
            and (want is None or want.search(src, a, e))
        ]
        if lits and fn["ret_text"]:
            regions = df_returns(code, b, hi)
            fn["ret"] = {
                a for a, e in lits
                if any(r0 <= a < r1 for r0, r1 in regions) and df_returned_at(code, a - 1, e + 1, b)
            }
        for i, (pn, pt) in enumerate(params):
            bm = DF_BUF.search(pt)
            if not lits or not bm or not re.fullmatch(r"[a-z_]\w*", pn):
                continue
            if bm.group(1) and not re.search(
                rf"\b{bm.group(1)}\s*:[^,>{{]*{DF_FMT_WRITE}", bounds
            ):
                continue
            n = re.escape(pn)
            feeds = []
            for f in re.compile(rf"(?<![\w.]){n}\s*\.\s*(?:push_str|push|insert_str)\s*\(").finditer(code, b, hi):
                feeds.append((f.start(), ct_close(code, f.end() - 1)))
            for f in re.compile(rf"\bwritel?n?!\s*\(\s*(?:&\s*mut\s+)?\*?{n}\s*,").finditer(code, b, hi):
                feeds.append((f.start(), ct_close(code, code.index("(", f.start()))))
            for f in re.compile(rf"(?<![\w.])\*?{n}\s*\+=").finditer(code, b, hi):
                feeds.append((f.end(), df_statement_end(code, f.end(), hi)))
            got = {a for a, _ in lits if any(r0 <= a < r1 for r0, r1 in feeds)}
            if got:
                fn["param"][i] = got
        out.append(fn)
    return out


def df_display_regions(code: str) -> list[tuple[int, int]]:
    """The bodies of `impl Display for` / `impl Error for` blocks."""
    out = []
    for m in ASM_IMPL.finditer(code):
        b = code.find("{", m.end())
        if b >= 0:
            out.append((b, ct_close(code, b)))
    return out


def df_crate_of(rel: str, tomls: set[str]) -> str:
    for parent in Path(rel).parents:
        if str(parent / "Cargo.toml") in tomls:
            return str(parent)
    return ""


def df_interproc(texts: dict[str, str], want: re.Pattern | None = None,
                 tomls: set[str] | None = None) -> dict[str, set[int]]:
    """Reading (e) over the Rust files of `texts` ({path: source}): the
    literals a call carries to a sink, as {callee's path: literal starts}."""
    rs = {rel: src for rel, src in texts.items() if rel.endswith(".rs")}
    index: dict[tuple[str, str], dict] = {}
    for rel, src in rs.items():
        if want is not None and not want.search(src):
            continue
        code, spans = df_lex(src, True)
        for fn in df_functions(src, code, spans, want):
            if fn["ret"] or fn["param"]:
                # A name defined twice in one file is ambiguous: dropped below.
                index[(rel, fn["name"])] = None if (rel, fn["name"]) in index else fn
    if not index:
        return {}
    names = sorted({name for _, name in index})
    alt = "|".join(map(re.escape, names))
    def_re = re.compile(rf"\bfn\s+({alt})\b")
    call_re = re.compile(rf"(?<![\w])({alt})\s*(?:::\s*<[^()]*?>\s*)?\(")
    tomls = tomls or set()
    defs: dict[str, list[str]] = {}
    for rel, src in rs.items():
        for m in def_re.finditer(src):
            defs.setdefault(m.group(1), []).append(rel)

    def resolve(name: str, rel: str) -> tuple[str, dict] | None:
        where = defs.get(name, [])
        for pick in (
            [r for r in where if r == rel],
            [r for r in where if df_crate_of(r, tomls) == df_crate_of(rel, tomls)],
            where,
        ):
            if pick:
                if len(pick) > 1:
                    return None
                fn = index.get((pick[0], name))
                return (pick[0], fn) if fn else None
        return None

    out: dict[str, set[int]] = {}
    for rel, src in rs.items():
        if not call_re.search(src):
            continue
        code, spans = df_lex(src, True)
        calls = [
            m for m in call_re.finditer(code)
            if not re.search(r"\bfn\s+$", code[max(0, m.start() - 12):m.start()])
        ]
        if not calls:
            continue
        info = None
        callers = None
        disp = df_display_regions(code)
        for m in calls:
            target = resolve(m.group(1), rel)
            if target is None:
                continue
            trel, fn = target
            p, q = m.start(), m.end() - 1
            r = ct_close(code, q)
            if code[:p].rstrip().endswith(".") != fn["method"]:
                continue
            if info is None:
                info = df_dataflow(src, code, spans, all_binds=True)
                callers = df_functions(src, code, spans)
            in_disp = any(lo <= p < hi for lo, hi in disp)
            if fn["ret"]:
                hit = (
                    in_disp or df_sink(enclosing_calls(code, p, 4), True)
                    or any(a <= p < b for a, b in info["loops"])
                    or any(a <= p < b for _, _, _, _, regs in info["reached"] for a, b in regs)
                )
                if not hit:
                    for c in callers:
                        if c["ret_text"] and c["lo"] < p < c["hi"] and any(
                            a <= p < b for a, b in df_returns(code, c["lo"], c["hi"])
                        ) and df_returned_at(code, p, r, c["lo"]):
                            hit = True
                if hit:
                    out.setdefault(trel, set()).update(fn["ret"])
            args = df_split_args(code, q, r)
            for idx, lits in fn["param"].items():
                ai = idx - (1 if fn["method"] else 0)
                if not 0 <= ai < len(args):
                    continue
                am = re.fullmatch(r"\s*(?:&\s*mut\s+)?\*?\s*([a-z_]\w*)\s*", code[args[ai][0]:args[ai][1]])
                if am and (in_disp or any(
                    name == am.group(1) and lo <= p < hi and start < p
                    for lo, hi, name, start, _ in info["reached"]
                )):
                    out.setdefault(trel, set()).update(lits)
    return out


def df_display_types(texts) -> set[str]:
    """Names of the types with an `impl Display` / `impl Error` in `texts`."""
    out: set[str] = set()
    for src in texts:
        if "impl" in src and ("Display" in src or "Error" in src):
            out |= set(DF_DISPLAY_FOR.findall(src))
    return out


def df_field(code: str, at: int, display: set[str]) -> bool:
    """Reading (f): whether the literal whose opening quote is at `at` is a
    field value of a struct literal of a message type."""
    depth, k, value = 0, at - 1, at
    lo = max(0, at - 4000)
    while k >= lo:
        ch = code[k]
        if ch in ")]}":
            depth += 1
        elif ch in "([{":
            if depth:
                depth -= 1
            elif ch == "(":
                m = CALL_NAME.search(code, max(0, k - 80), k)
                name = re.sub(r"\s+", "", m.group(1)) if m else ""
                if not DF_RET_WRAP.fullmatch(name):
                    return False
                value = m.start() if m else k
            elif ch == "[":
                return False
            else:
                break
        elif ch == ";" and not depth:
            return False
        k -= 1
    else:
        return False
    start, d = k + 1, 0
    for j in range(k + 1, value):
        c = code[j]
        if c in "([{":
            d += 1
        elif c in ")]}":
            d -= 1
        elif c == "," and d == 0:
            start = j + 1
    if not DF_FIELD_LABEL.fullmatch(code[start:value]):
        return False
    head = code[max(0, k - 200):k]
    t = DF_TYPE_BEFORE.search(head)
    if not t or DF_NOT_STRUCT.search(head[:t.start()].rsplit("\n", 1)[-1] + " "):
        return False
    segs = [s.strip() for s in t.group(1).split("::")]
    return any(DF_FIELD_TYPE.fullmatch(s) or s in display for s in segs)


def df_test_regions(code: str) -> list[tuple[int, int]]:
    """`#[cfg(test)]` items of blanked Rust `code` (`code_and_literals`' rule)."""
    dead = []
    for t in CFG_TEST.finditer(code):
        depth = 0
        for b in re.finditer(r"[{};]", code[t.end():]):
            ch = b.group(0)
            if ch == ";":
                if depth == 0:
                    break
                continue
            depth += 1 if ch == "{" else -1
            if depth == 0:
                dead.append((t.start(), t.end() + b.end()))
                break
    return dead


def df_str_tables(code: str) -> list[tuple[str, int, int]]:
    """Rust `const`/`static` arrays or slices of `&str` (tuples too), as
    (name, start, end)."""
    out = []
    for m in DF_CONST_RS.finditer(code):
        ty = m.group(2)
        if "[" in ty and re.search(r"&\s*(?:'\w+\s+)?str\b", ty):
            out.append((m.group(1), m.start(), df_statement_end(code, m.end(), len(code))))
    return out


def df_tables_by_use(src: str, code: str, spans, rust: bool, info: dict | None) -> list[tuple[int, int]]:
    """Reading (h): regions of the tables a use in the same file prints."""
    out = []
    if rust:
        dead = df_test_regions(code)
        disp = df_display_regions(code)
        for name, lo, hi in df_str_tables(code):
            for p in df_uses(code, name, 0, len(code)):
                if lo <= p < hi or any(a <= p < b for a, b in dead):
                    continue
                if (
                    df_sink(enclosing_calls(code, p, 4), True)
                    or any(a <= p < b for a, b in disp)
                    or (info and any(a <= p < b for a, b in info["loops"]))
                    or (info and any(a <= p < b for _, _, _, _, regs in info["reached"] for a, b in regs))
                ):
                    out.append((lo, hi))
                    break
    else:
        for m in DF_CONST_C.finditer(code):
            hi = df_statement_end(code, m.end(), len(code))
            for u in re.finditer(rf"\b{re.escape(m.group(1))}\s*\[", code):
                if not m.start() <= u.start() < hi and is_printed(enclosing_calls(code, u.start(), 3), False):
                    out.append((m.start(), hi))
                    break
    return out


def df_stream(code: str, a: int) -> bool:
    """Reading (i): whether the C++ literal whose contents start at `a` is
    written to `std::cerr`/`cout`/`clog` or an `RCLCPP_*_STREAM` macro."""
    calls = enclosing_calls(code, a - 1, 1)
    if calls and DF_STREAM_MACRO.fullmatch(calls[0][0].rsplit("::", 1)[-1]):
        return True
    if not code[:a - 1].rstrip().endswith("<<"):
        return False
    depth, k = 0, a - 2
    while k >= 0:
        ch = code[k]
        if ch in ")]}":
            depth += 1
        elif ch in "([{":
            if not depth:
                break
            depth -= 1
        elif ch in ";," and not depth:
            break
        k -= 1
    return bool(DF_STREAM_HEAD.match(code[k + 1:a - 1]))


def df_doc_text(text: str) -> str:
    """Reading (j): the `///` / `//!` lines of a literal's emitted text."""
    text = re.sub(r"\\\n\s*", "", text).replace("\\n", "\n")
    return "\n".join(line for line in text.split("\n") if DF_DOC_LINE.match(line))


def df_context(texts: dict[str, str], want: re.Pattern | None = None, tomls: set[str] | None = None) -> dict:
    """What the readings need from beyond one file: the types with an
    `impl Display`/`Error` (f) and the literals calls carry out of each file (e)."""
    return {
        "display": df_display_types(texts.values()),
        "interproc": df_interproc(texts, want, tomls),
    }


def deferred_tagged(
    src: str, rust: bool, macros: dict[str, set[int]] | None = None, want: re.Pattern | None = None,
    ctx: dict | None = None, rel: str = "<src>.rs", measure: bool = False,
) -> list[tuple[int, str, str]]:
    """Every literal of `src` the readings read and no other subject does, as
    (line, text read, reading); with `want`, only those it matches. `ctx` is
    `df_context` over the subject (computed from `src` alone when absent),
    `rel` this file's key in it. With `measure`, (g) is told apart from (a)."""
    code, spans = df_lex(src, rust)
    cand = [(ln, a, b) for ln, a, b in spans if want is None or want.search(src, a, b)]
    if not cand:
        return []
    if ctx is None:
        ctx = df_context({rel: src}) if rust else {"display": set(), "interproc": {}}
    claimed = {(ln, t) for ln, t in runtime_literals(src, rust)}
    claimed |= {(ln, t) for ln, t in compile_time_literals(src, rust, proc_macro=True)}
    if rust:
        claimed |= {(ln, t) for ln, t in assembled_literals(src)}
    headers = df_headers(src, spans)
    regions = df_tables(src, code, rust)
    info = df_dataflow(src, code, spans, all_binds=True) if rust else None
    read = info["read"] if info else set()
    plain = df_dataflow(src, code, spans, loops_on=False)["read"] if (rust and measure) else read
    used = df_tables_by_use(src, code, spans, rust, info)
    carried = ctx["interproc"].get(rel, set())
    out = []
    for ln, a, b in cand:
        if (ln, src[a:b]) in claimed:
            continue
        text, tag = src[a:b], ""
        if a in read:
            tag = "a" if (not measure or a in plain) else "g"
        elif any(lo <= a < hi for lo, hi in regions):
            tag = "b"
        elif a in headers:
            tag, text = "c", headers[a]
        elif not rust and macros:
            calls = enclosing_calls(code, a - 1, 1)
            if calls and calls[0][0] in macros:
                idx = macros[calls[0][0]]
                if calls[0][1] in idx or (-1 in idx and calls[0][1] >= min(i for i in idx if i >= 0)):
                    tag = "d"
        if not tag and a in carried:
            tag = "e"
        if not tag and rust and df_field(code, a - 1, ctx["display"]):
            tag = "f"
        if not tag and any(lo <= a < hi for lo, hi in used):
            tag = "h"
        if not tag and not rust and df_stream(code, a):
            tag = "i"
        if not tag and rust:
            doc = df_doc_text(text)
            if doc:
                tag, text = "j", doc
        if tag:
            out.append((ln, text, tag))
    return out


def deferred_literals(
    src: str, rust: bool, macros: dict[str, set[int]] | None = None, want: re.Pattern | None = None,
    ctx: dict | None = None,
) -> list[tuple[int, str]]:
    """`deferred_tagged` without the reading names."""
    return [(ln, text) for ln, text, _ in deferred_tagged(src, rust, macros, want, ctx)]


def deferred_files() -> list[str]:
    return sorted(set(runtime_files()) | set(build_script_files()))


def deferred_sites(measure: bool = False) -> dict[str, list[str]]:
    files = deferred_files()
    macros: dict[str, set[int]] = {}
    texts = {}
    for rel in files:
        texts[rel] = (ROOT / rel).read_text(errors="replace")
        if not rel.endswith(".rs") and "#" in texts[rel] and "define" in texts[rel]:
            macros.update(df_c_macros(texts[rel]))
    # Reading (d)'s printer macros come from every C/C++ file read, so a
    # wrapper a header defines is known in every file that calls it; reading
    # (e) resolves a call against every Rust file read, and (f) knows every
    # type with an `impl Display`/`Error`.
    tomls = set(subprocess.run(
        ["git", "ls-files", "--", "*Cargo.toml"], cwd=ROOT, capture_output=True, text=True,
        check=True,
    ).stdout.split())
    ctx = df_context(texts, ID, tomls)
    found: dict[str, list[str]] = {}
    for rel in files:
        src = texts[rel]
        if not ID.search(src):
            continue  # most files hold no id at all, so the lexer never runs
        for ln, text, tag in deferred_tagged(src, rel.endswith(".rs"), macros, ID, ctx, rel, measure):
            for tok in ids(text):
                found.setdefault(rel, []).append(
                    (f"[{tag}] " if measure else "")
                    + f"{rel}:{ln}: {tok!r} in {' '.join(text.split())[:90]!r}"
                )
    return found


def list_tables() -> list[str]:
    """The `&str` tables holding an id that no reading reads, for a person
    to judge (data, or a message table that needs the marker)."""
    out = []
    for rel in deferred_files():
        if not rel.endswith(".rs"):
            continue
        src = (ROOT / rel).read_text(errors="replace")
        if not ID.search(src):
            continue
        code, spans = df_lex(src, True)
        read = {ln for ln, _ in deferred_literals(src, True, want=ID)}
        for name, lo, hi in df_str_tables(code):
            lits = [(ln, src[a:b]) for ln, a, b in spans if lo <= a < hi and ID.search(src, a, b)]
            if lits and not any(ln in read for ln, _ in lits):
                out.append(f"{rel}:{lits[0][0]}: {name} ({len(lits)} id-bearing row literal(s))")
    return out


def deferred_hits() -> list[str]:
    return [site for sites in deferred_sites().values() for site in sites]


# --- the book ---------------------------------------------------------------


def book_page_hits(rel: str, text: str) -> list[str]:
    # Blank out HTML comments (they do not render), keeping line numbers.
    text = HTML_COMMENT.sub(lambda m: "\n" * m.group(0).count("\n"), text)
    bad = []
    in_background = False
    for ln in book_contributor.walk(text.splitlines()):
        if not ln.in_fence and ln.text.startswith("#"):
            in_background = bool(DESIGN_BACKGROUND.match(ln.text))
        if ln.exempt:
            continue
        for tok in ids(LINK_TARGET.sub("]", ln.text)):
            if in_background and RFC_ONLY.match(tok):
                continue
            bad.append(f"{rel}:{ln.number}: {tok!r} in {ln.text.strip()[:90]!r}")
    return bad


# Changelog fragments and example READMEs are user text (see USER_TEXT_SCOPE
# below). Their ids are held by a ratchet; an internal project name is
# refused outright.
NAME_ONLY_SCOPE = "changelog fragments and example READMEs (internal names)"


def name_only_hits() -> list[str]:
    return [f"{rel}:{number}: {m.group(0)!r} in {line.strip()[:90]!r}"
            for rel, number, line in user_text_lines()
            for m in INTERNAL_NAME.finditer(line)]


def book_hits() -> list[str]:
    files = book_pages.tracked_user_pages()
    bad = []
    for rel in files:
        bad += book_page_hits(rel, (ROOT / rel).read_text())
    return bad


# --- the rendered surface ---------------------------------------------------

# clap prints commands under "Commands:" or under a `help_heading` group
# ("Build:", "Run on a target:"); arguments and options are not verbs.
GROUP_HEADER = re.compile(r"^([A-Z][\w ,/-]*):\s*$")
NOT_VERBS = {"Options", "Arguments", "Quick start"}
COMMAND_ROW = re.compile(r"^  ([a-z][a-z0-9-]*)(?:,\s*[a-z0-9-]+)*(?:\s|$)")


def subcommands(help_text: str) -> list[str]:
    out, inside, usage_seen = [], False, False
    for line in help_text.splitlines():
        if line.startswith("Usage:"):
            usage_seen = True
            continue
        if not usage_seen:
            continue
        m = GROUP_HEADER.match(line)
        if m:
            inside = m.group(1) not in NOT_VERBS
            continue
        if inside:
            if line and not line.startswith(" "):
                inside = False
                continue
            m = COMMAND_ROW.match(line)
            if m and m.group(1) != "help" and m.group(1) not in out:
                out.append(m.group(1))
    return out


def run(cli: str, args: list[str], cwd: Path | None = None) -> str:
    env = dict(os.environ, NO_COLOR="1", COLUMNS="200", CLICOLOR="0")
    r = subprocess.run(
        [cli, *args], cwd=cwd or ROOT, env=env, capture_output=True, text=True, timeout=120
    )
    return r.stdout + r.stderr


def rendered_hits(cli: str) -> list[str]:
    bad = []

    def check(label: str, text: str, tiers: bool = False) -> None:
        for ln, line in enumerate(text.splitlines(), 1):
            for tok in ids(line, tiers):
                bad.append(f"`{label}` line {ln}: {tok!r} in {line.strip()[:90]!r}")

    check("nros --help", run(cli, ["--help"]))
    top = run(cli, ["help", "--all"])
    check("nros help --all", top)
    seen: set[tuple[str, ...]] = set()
    queue = [(v,) for v in dict.fromkeys(subcommands(run(cli, ["--help"])) + subcommands(top))]
    while queue:
        path = queue.pop(0)
        if path in seen or len(path) > 4:
            continue
        seen.add(path)
        text = run(cli, [*path, "--help"])
        check("nros " + " ".join(path) + " --help", text)
        queue += [(*path, s) for s in subcommands(text)]

    listing = run(cli, ["board", "list"])
    check("nros board list", listing, tiers=True)
    boards, body = [], False
    for line in listing.splitlines():
        if line.startswith("---"):
            body = True  # rows start below the header's rule
            continue
        m = re.match(r"^([a-z0-9][a-z0-9_.-]*)\s", line)
        if body and m and m.group(1) not in boards:
            boards.append(m.group(1))
    for b in boards:
        check(f"nros board show {b}", run(cli, ["board", "show", b]), tiers=True)

    check("nros rmw list", run(cli, ["rmw", "list"]))
    rmw_json = run(cli, ["rmw", "list", "--json"])
    check("nros rmw list --json", rmw_json)
    try:
        rmws = [i["name"] for i in json.loads(rmw_json)["items"]]
    except (ValueError, KeyError, TypeError):
        bad.append(f"`nros rmw list --json` is not the list schema: {rmw_json[:90]!r}")
        rmws = []
    for r in rmws:
        check(f"nros rmw show {r}", run(cli, ["rmw", "show", r]))
        check(f"nros rmw show {r} --json", run(cli, ["rmw", "show", r, "--json"]))

    check("nros knob list", run(cli, ["knob", "list"]))
    knob_json = run(cli, ["knob", "list", "--json"])
    check("nros knob list --json", knob_json)
    try:
        knobs = [i["name"] for i in json.loads(knob_json)["items"]]
    except (ValueError, KeyError, TypeError):
        bad.append(f"`nros knob list --json` is not the list schema: {knob_json[:90]!r}")
        knobs = []
    for k in knobs:
        check(f"nros knob show {k}", run(cli, ["knob", "show", k]))

    # phase-569 W5c: the verbs that gained `--json`. Their items are the
    # user's own (interface types, store entries), so what is checked is the
    # frame around them, both forms.
    # `toolchain list` is pointed at an empty store: the host's real one can
    # hold hundreds of GB, which it sizes, and its entries are not ours.
    store = tempfile.TemporaryDirectory(prefix="nros-store-")  # removed on return
    empty_store = store.name
    for verb in (["interface", "list"], ["toolchain", "list", "--root", empty_store]):
        label = "nros " + " ".join(verb[:2])
        check(label, run(cli, verb))
        doc = run(cli, [*verb, "--json"])
        check(label + " --json", doc)
        try:
            json.loads(doc)["items"]
        except (ValueError, KeyError, TypeError):
            bad.append(f"`{label} --json` is not the list schema: {doc[:90]!r}")

    # `doctor --report` prints a row per image, so it is asked about a bringup
    # with one image per board the tracked examples deploy to — derived from
    # the tree, so a new board is covered the day an example names it.
    with tempfile.TemporaryDirectory() as tmp:
        cfg = Path(tmp) / "system.toml"
        cfg.write_text(report_bringup())
        check("nros doctor --report", run(cli, ["doctor", "--report", "--config", str(cfg)]),
              tiers=True)
    return bad


def report_bringup() -> str:
    files = subprocess.run(
        ["git", "ls-files", "*system.toml"], cwd=ROOT, capture_output=True, text=True, check=True
    ).stdout.split()
    boards = set()
    for rel in files:
        for m in re.finditer(r'^board\s*=\s*"([^"]+)"', system_toml.text(ROOT / rel), re.M):
            boards.add(m.group(1))
    text = '[system]\nname = "surface_probe"\nrmw = "zenoh"\ndomain_id = 0\n'
    for i, b in enumerate(sorted(boards)):
        text += f'\n[image.i{i}]\nboard = "{b}"\n'
    return text


# --- self-test --------------------------------------------------------------


# --- the public API's documentation (issue 2581) ------------------------------

# What `cargo doc` and an IDE hover show an app author: the `///` doc of a
# `pub` item and a module's `//!` doc, in every crate an app links (not the
# CLI, tooling or test crates, whose docs never reach one), and the comments
# of every installed header (`include/`), cbindgen's output included.
# Baseline zero like the rest (issue 2730): it ran as a per-file counted
# ratchet while issue 2581's sweep and issue 2554's regeneration cleared the
# backlog, and the ratchet went once every row reached zero (issue 2443's path).
API_DOC_SKIP = re.compile(r"^packages/(cli|tooling|testing)/")
PUB_ITEM = re.compile(r"pub(?:\s|$)")  # `pub fn`, `pub extern "C"`; not `pub(crate)`


def rust_api_doc_lines(src: str) -> list[tuple[int, str]]:
    """The `//!` lines, and the `///` lines whose item is `pub`. Attributes
    (one or many lines) and blank lines between a doc and its item are
    skipped. Gaps, stated: `/** */` docs, and a `pub` item inside an inline
    `#[cfg(test)]` module."""
    out, block, depth = [], [], 0
    for ln, line in enumerate(src.split("\n"), 1):
        s = line.strip()
        if depth:
            depth += s.count("[") - s.count("]")
            continue
        if s.startswith("//!"):
            out.append((ln, s))
            continue
        if s.startswith("///"):
            block.append((ln, s))
            continue
        if not block:
            continue
        if s.startswith("#["):
            depth = max(0, s.count("[") - s.count("]"))
            continue
        if s == "" or s.startswith("//"):
            continue
        if PUB_ITEM.match(s):
            out.extend(block)
        block = []
    return out


def header_comment_lines(src: str, lang: str) -> list[tuple[int, str]]:
    """Each line's comment text (code and string literals blanked)."""
    mask = comments.code_mask(src, lang, strings=False)
    text = "".join(ch if ch == "\n" or not code else " " for ch, code in zip(src, mask))
    return [(ln, s.strip()) for ln, s in enumerate(text.split("\n"), 1) if s.strip()]


def api_doc_files() -> list[str]:
    files = subprocess.run(
        ["git", "ls-files", "packages/**/*.rs", "packages/**/include/**"],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout.split()
    files = [f for f in files if not API_DOC_SKIP.match(f) and not LIBRARY_SKIP.search("/" + f)]
    tests = test_module_files([f for f in files if f.endswith(".rs")])
    return [
        f for f in files
        if f not in tests and (f.endswith(".rs") or (
            "/include/" in f and f.endswith((".h", ".hpp", ".hh", ".hxx"))))
    ]


def api_doc_sites() -> dict[str, list[str]]:
    sites = {}
    for rel in api_doc_files():
        src = (ROOT / rel).read_text(errors="replace")
        lines = (rust_api_doc_lines(src) if rel.endswith(".rs")
                 else header_comment_lines(src, "c" if rel.endswith(".h") else "cpp"))
        hits = [f"{rel}:{ln}: {tok!r} in {s[:90]!r}" for ln, s in lines for tok in ids(s)]
        if hits:
            sites[rel] = hits
    return sites


def ratchet_problems(sites: dict[str, list[str]], ratchet: Path, where: str,
                     update: bool = False) -> list[str]:
    """A per-file counted ratchet: a file may hold at most its recorded count,
    and a count that fell must be written back so it cannot rise again."""
    import json

    shown = ratchet.relative_to(ROOT) if ratchet.is_relative_to(ROOT) else ratchet
    counts = {rel: len(h) for rel, h in sorted(sites.items())}
    if update:
        ratchet.write_text(json.dumps(counts, indent=1, sort_keys=True) + "\n")
        print(f"{NAME}: wrote {shown} "
              f"({sum(counts.values())} id(s) in {len(counts)} file(s))")
        return []
    base = json.loads(ratchet.read_text()) if ratchet.exists() else {}
    bad, fell = [], []
    for rel, hits in sorted(sites.items()):
        allowed = base.get(rel, 0)
        if len(hits) > allowed:
            bad.append(f"{rel}: {len(hits)} id(s) in {where}, ratchet allows {allowed}:")
            bad.extend(f"    {h}" for h in hits)
    for rel, allowed in sorted(base.items()):
        if counts.get(rel, 0) < allowed:
            fell.append(f"{rel}: {counts.get(rel, 0)} < {allowed}")
    if fell:
        bad.append(
            f"the {where} ratchet ({shown}) fell; lower it with "
            "`python3 scripts/check/check-user-surface-ids.py --update-ratchet`: "
            + "; ".join(fell)
        )
    return bad


def api_doc_hits() -> list[str]:
    """Every id in a public API doc or an installed header's comments, by file:line."""
    return [site for sites in api_doc_sites().values() for site in sites]


# Issue 2719: changelog fragments become the release page, and an example's
# README is what a user copies from, so both are user text. Their phase,
# issue and RFC ids are held by a per-file counted ratchet while a sweep
# takes them to zero.
USER_TEXT_SCOPE = "changelog fragments and example READMEs (ratchet)"
# The pattern reaches as far as the rule: `examples/README.md` itself and the
# rendered `CHANGELOG.md` went unread while `examples/.+/README` needed a
# directory below `examples/` (issue 2719).
USER_TEXT_FILE = re.compile(r"^changelog\.d/[^/]+\.md$|^CHANGELOG\.md$|^examples/(.+/)?README[^/]*$")
USER_TEXT_RATCHET = ROOT / ".config" / "user-text-ids-ratchet.json"


def user_text_lines() -> list[tuple[str, int, str]]:
    """Every rendered line of a changelog fragment or example README: HTML
    comments and link targets do not render, so they are blanked."""
    files = subprocess.run(
        ["git", "ls-files", "changelog.d", "CHANGELOG.md", "examples"],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout.split()
    out = []
    for rel in files:
        if not USER_TEXT_FILE.match(rel):
            continue
        text = HTML_COMMENT.sub(lambda m: "\n" * m.group(0).count("\n"), (ROOT / rel).read_text())
        for number, line in enumerate(text.splitlines(), 1):
            out.append((rel, number, LINK_TARGET.sub("]", line)))
    return out


def user_text_sites() -> dict[str, list[str]]:
    sites: dict[str, list[str]] = {}
    for rel, number, line in user_text_lines():
        for m in ID.finditer(line):
            sites.setdefault(rel, []).append(f"{rel}:{number}: {m.group(0)!r} in {line.strip()[:90]!r}")
    return sites


def user_text_hits(update: bool = False) -> list[str]:
    return ratchet_problems(user_text_sites(), USER_TEXT_RATCHET,
                            "changelog fragments and example READMEs", update)


def self_test() -> None:
    # The user-text scope reaches every file its rule names, the top-level
    # ones included, and nothing beside them.
    for rel in ["changelog.d/+x.fix.md", "CHANGELOG.md", "examples/README.md",
                "examples/linux/rust/talker/README.md"]:
        assert USER_TEXT_FILE.match(rel), f"self-test: user-text scope misses {rel}"
    for rel in ["changelog.d/sub/x.md", "docs/CHANGELOG.md", "examples/linux/rust/talker/src/x.md"]:
        assert not USER_TEXT_FILE.match(rel), f"self-test: user-text scope reads {rel}"
    # The per-file ratchet: a rise fails, a fall asks to be written back, an
    # equal count passes, and a file the ratchet does not list is held at 0.
    with tempfile.TemporaryDirectory() as tmp:
        r = Path(tmp) / "r.json"
        r.write_text('{"a.md": 1}\n')
        assert not ratchet_problems({"a.md": ["x"]}, r, "t"), "self-test: an equal count failed"
        assert ratchet_problems({"a.md": ["x", "y"]}, r, "t"), "self-test: a rise passed"
        assert ratchet_problems({}, r, "t"), "self-test: a fall was not reported"
        assert ratchet_problems({"a.md": ["x"], "b.md": ["z"]}, r, "t"), "self-test: a new file passed"
    must = ["see phase-525 W1", "Phase 401", "issue 1043", "(#2169)", "RFC-0116", "issues #0628"]
    for s in must:
        assert ids(s), f"self-test: {s!r} not caught"
    for s in ["C# 1234", "0x1234", "nros_check_skip", "/#1234", "&#1234;", "phase 2 of boot",
              "tier 1"]:
        assert not ids(s), f"self-test: {s!r} wrongly caught"
    assert ids("tier 2 board", tiers=True), "self-test: tier not caught"
    # Issue 2581: a `pub` item's `///` and a module's `//!` are read, through
    # attributes and blank lines; a private or `pub(crate)` item's are not.
    doc = (
        "//! Module (phase-100).\n"
        "/// Public, issue 1234.\n#[cfg(any(\n  feature = \"a\",\n))]\n\n#[inline]\npub fn a() {}\n"
        "/// Private, RFC-0001.\nfn b() {}\n"
        "/// Crate-wide, #4321.\npub(crate) fn c() {}\n"
        "/// Extern, RFC-0002.\npub unsafe extern \"C\" fn d() {}\n"
        "// phase-300, a plain comment\npub struct E;\n"
    )
    found = [t for _, s in rust_api_doc_lines(doc) for t in ids(s)]
    assert found == ["phase-100", "issue 1234", "RFC-0002"], f"self-test: api docs {found}"
    hdr = '/** See RFC-0003. */\nint f(void); // issue 2222\nconst char *s = "phase-400";\n/*\n * #1111\n */\n'
    found = [t for _, s in header_comment_lines(hdr, "c") for t in ids(s)]
    assert found == ["RFC-0003", "issue 2222", "#1111"], f"self-test: header comments {found}"
    src = (
        '// phase-100 in a comment\n'
        'fn a() { bail!("see issue 1234"); let c = \'"\'; let l: &\'a str = r#"RFC-0001"#; }\n'
        '/* #1234 */\n'
        '#[cfg(test)]\nmod tests { fn t() { let _ = "phase-200"; } }\n'
        'fn b() { eprintln!("ok \\\n   #4321"); }\n'
    )
    got = [s for _, s in rust_strings(src)]
    found = [t for s in got for t in ids(s)]
    assert found == ["issue 1234", "RFC-0001", "#4321"], f"self-test: rust strings {found}"
    page = (
        "# Title\n\nSee issue 1043.\n<!-- phase-1 RFC-0001 -->\n\n"
        "## Contributor notes\n\nphase-525 is fine here.\n\n## Use\n\n" + "x\n" * 9 + "RFC-0116 [doc](../phase-100.md)\n"
    )
    hits = book_page_hits("p.md", page)
    # RFC-0123 D3: a "Contributor" heading no longer exempts its body.
    assert len(hits) == 3 and "p.md:3:" in hits[0] and "p.md:8:" in hits[1] and "RFC-0116" in hits[2], \
        f"self-test: {hits}"
    # RFC-0123 D3: `## Design background` licenses RFC ids, and nothing else.
    bg = "# T\n\n## Design background\n\n- [x](a.md) RFC-0123\n- see issue 1043\n\n## After\n\nRFC-0001\n"
    hits = book_page_hits("b.md", bg)
    assert len(hits) == 2 and "issue 1043" in hits[0] and "b.md:10:" in hits[1], f"self-test: background {hits}"
    # Issue 2305 -- a build-script warning is read; a panic and written source are not.
    bs = (
        'fn a() { println!("cargo::warning=x: drop it (issue 1352)"); }\n'
        'fn b() { warn(&format!("x: low (phase-474 I1) {}", 1)); }\n'
        'fn c() { d.note("x: assumed (RFC-0100 D6)"); }\n'
        'fn d() { panic!("x: refused (issue 1896)"); }\n'
        'fn e() { w.write_all(b"// Generated (phase-479 W5)"); }\n'
    )
    got = []
    for ln, start, end in rust_strings(bs, spans=True):
        text = bs[start:end]
        before = bs[max(0, start - 80) : start].rstrip('r#"b')
        if WARNING_PREFIX.match(text) or WARNING_CALL.search(before):
            got += [(ln, t) for t in ids(text)]
    assert got == [(1, "issue 1352"), (2, "phase-474"), (3, "RFC-0100")], f"self-test: build {got}"
    # Issue 2443 -- a public diagnostic code (phase-552, ruling C) is not an id.
    assert ids("NROS-0412: the board states no locator") == [], "self-test: NROS code"
    # Issue 2443 -- a build-script panic text is read; a plain literal is not.
    rs = (
        'fn main() {\n'
        '    panic!("bad (issue 1896)");\n'
        '    let v = x.expect(&format!("no {} (phase-474)", y));\n'
        '    assert!(n < 3, "too many (RFC-0100)");\n'
        '    let s = "data (issue 1234)";\n'
        '}\n'
    )
    got = [(ln, t) for ln, text in panic_literals(rs) for t in ids(text)]
    assert got == [(2, "issue 1896"), (3, "phase-474"), (4, "RFC-0100")], f"self-test: panic {got}"
    # Issue 2443 -- a test-only module file is recognised, a plain one is not.
    decl = "#[cfg(test)]\nmod golden;\n#[cfg(test)]\npub(crate) mod tests_c;\nmod lower;\n"
    assert [m.group(1) for m in TEST_MOD_DECL.finditer(decl)] == ["golden", "tests_c"], "self-test: cfg(test) mod"
    # Issue 2443 -- a colcon refusal is read; a docstring and a comment are not.
    py = (
        '"""Module doc, RFC-0087 D2."""\n'
        'def f(t):\n'
        '    """Function doc, phase-445."""\n'
        '    # issue 2443 in a comment\n'
        '    raise ValueError(f"bad {t} (issue 1234)" + " see RFC-0098")\n'
    )
    got = [(ln, t) for ln, s in python_message_strings(py) for t in ids(s)]
    assert got == [(5, "issue 1234"), (5, "RFC-0098")], f"self-test: colcon {got}"
    # Issue 2443 -- a user-run script's printed text is read; a comment, an
    # assignment nothing prints and a heredoc into a file are not.
    sh = (
        '#!/usr/bin/env bash # issue 1000\n'
        '# phase-100 in a comment\n'
        'die() { echo "x: $*" >&2; exit 1; }\n'
        'echo "bad (issue 1234)" >&2  # issue 1001 trailing\n'
        'plan="not printed (RFC-0001)"\n'
        'note="# kept (Phase 218.C)\nsource x"\n'
        'printf \'%s\\n\' "$note"\n'
        'cat >"$out/f" <<EOF\nwritten (issue 2000)\nEOF\n'
        'cat <<\'EOF\'\nusage (RFC-0090)\nEOF\n'
        'if [ -z "$x" ]; then die "no x (phase-431 W1)"; fi\n'
        'echo "a # (issue 1235)"\n'
    )
    helpers = shell_print_helpers(comments.strip_comments(sh, "sh"), False, SH_PRINTERS)
    assert helpers == {"die"}, f"self-test: shell helpers {helpers}"
    got = shell_lines(*shell_printed(sh, False, SH_PRINTERS | helpers))
    assert got == [(4, "issue 1234"), (6, "Phase 218"), (13, "RFC-0090"), (15, "phase-431"),
                   (16, "issue 1235")], f"self-test: shell {got}"
    fish = (
        '# issue 1563 in a comment\n'
        'if set -q X\n    echo "error: retired (RFC-0103 D6)" >&2\nend\n'
        'set -l unused "data (issue 1111)"\n'
    )
    got = shell_lines(*shell_printed(fish, True, FISH_PRINTERS))
    assert got == [(3, "RFC-0103")], f"self-test: fish {got}"
    # Issue 2443 -- runtime log and panic text is read; a comment, a data
    # string, an assert's condition and a test module are not.
    rs = (
        '// issue 1000 in a comment\n'
        'const TABLE: &[&str] = &["RFC-0001 data"];\n'
        'fn f() {\n'
        '    log::warn!("dropped (issue 1234)");\n'
        '    nros_log::log_error!(logger, "{}: full (phase-412)", n);\n'
        '    let v = x.expect(&format!("no clock (issue 0709) {}", y));\n'
        '    assert_eq!(a, "issue 1111", "mismatch (RFC-0088)");\n'
        '    let s = "data (issue 1234)"; let c = \'"\'; let l: &\'a str = "x";\n'
        '    compile_error!("not a runtime print (issue 2222)");\n'
        '}\n'
        '#[cfg(test)]\nmod tests { fn t() { panic!("phase-200"); } }\n'
        '#[cfg(all(\n    test,\n    feature = "x"\n))]\nmod t2 { fn t() { panic!("phase-201"); } }\n'
    )
    got = [(ln, t) for ln, text in runtime_literals(rs, True) for t in ids(text)]
    assert got == [(4, "issue 1234"), (5, "phase-412"), (6, "issue 0709"), (7, "RFC-0088")], \
        f"self-test: runtime rust {got}"
    c = (
        '/* printf("phase-100") in a comment */\n'
        'static const char *names[] = { "issue 1000" };\n'
        'void f(void) {\n'
        '    char q = \'"\'; // printf("issue 1001")\n'
        '    fprintf(stderr, "heap low: %d B "\n'
        '            "(issue 0803)\\n", n);\n'
        '    LOG_ERR("no slot \\"%s\\" (RFC-0074)", name);\n'
        '    strcmp(key, "phase-519");\n'
        '}\n'
    )
    got = [(ln, t) for ln, text in runtime_literals(c, False) for t in ids(text)]
    assert got == [(6, "issue 0803"), (7, "RFC-0074")], f"self-test: runtime c {got}"
    # The board print helpers: the `Board` trait's `println`, `hprintln!`, a
    # board's C console helpers; a method named `print` on a value is not one.
    rs = (
        'fn f() {\n'
        '    B::println(format_args!("boot (phase-436 B2) {}", n));\n'
        '    <B as Board>::println(format_args!("x (issue 0636)"));\n'
        '    hprintln!("y (RFC-0109)");\n'
        '    report.print("data (issue 1111)");\n'
        '}\n'
    )
    got = [(ln, t) for ln, text in runtime_literals(rs, True) for t in ids(text)]
    assert got == [(2, "phase-436"), (3, "issue 0636"), (4, "RFC-0109")], \
        f"self-test: runtime board rust {got}"
    c = (
        'void f(void) {\n'
        '    uart_puts("no link (issue 0769)\\n");\n'
        '    nros_board_freertos_console_write("slicing ON (issue 2017)\\n");\n'
        '    semihosting_write0("x (phase-372)");\n'
        '}\n'
    )
    got = [(ln, t) for ln, text in runtime_literals(c, False) for t in ids(text)]
    assert got == [(2, "issue 0769"), (3, "issue 2017"), (4, "phase-372")], \
        f"self-test: runtime board c {got}"
    # Every package and example is read; vendored trees, an example's own
    # tests, build trees and the CLI library (read whole above) are not.
    for rel, read in [
        ("examples/qemu/rust/talker/src/main.rs", True),
        ("packages/boards/nros-board-x/c/entry.c", True),
        ("examples/qemu/rust/talker/tests/smoke.rs", False),
        ("packages/x/third-party/y.c", False),
        ("packages/cli/nros-cli-core/src/lib.rs", False),
    ]:
        got = not RUNTIME_SKIP.search("/" + rel) and not rel.startswith(RUNTIME_SKIP_PREFIXES)
        assert got == read, f"self-test: runtime file {rel} read={got}"
    # Issue 2443 -- compile-time text is read; a comment, an `#if` condition,
    # a plain string and an assert's condition are not.
    c = (
        '// #error "phase-100" in a comment\n'
        '#if NROS_X < 1 /* issue 1000 */\n'
        '#error "NROS_X must be >= 1 (issue 1015)"\n'
        '#  warning can\'t \\\n    see phase-200\n'
        '#endif\n'
        'static const char *k = "RFC-0001 data";\n'
        'static_assert(sizeof(int) == 4,\n              "int (issue #0229)");\n'
        '__attribute__((deprecated("renamed (phase-515 C8)"))) void f(void);\n'
        '__attribute__((section("RFC-0002"))) int g;\n'
        'NROS_CPP_DEPRECATED_MSG("old (phase 536)") void h();\n'
    )
    got = [(ln, t) for ln, text in compile_time_literals(c, False) for t in ids(text)]
    assert got == [(3, "issue 1015"), (4, "phase-200"), (9, "issue #0229"), (10, "phase-515"),
                   (12, "phase 536")], f"self-test: compile-time C {got}"
    rs = (
        '// compile_error!("issue 1000")\n'
        'macro_rules! m { () => { compile_error!("bad (issue 1234)"); } }\n'
        '#[deprecated(since = "0.6.0", note = "renamed (phase-515 R8)")]\n'
        'pub type A = B;\n'
        '#[must_use = "use it (RFC-0003)"]\n'
        'const _: () = assert!(X <= 4, "too big (issue 0810)");\n'
        'const _: () = { assert!(f("issue 1111"), concat!("a ", "(phase-446)")); };\n'
        'fn g() { const { assert!(Y, "no (RFC-0088)") }; let s = "data (issue 2222)";'
        ' let e = Error::new(span, "no (issue 1234)"); }\n'
        '#[cfg(test)]\nmod t { #[deprecated(note = "phase-999")] fn x() {} }\n'
    )
    got = [(ln, t) for ln, text in compile_time_literals(rs, True) for t in ids(text)]
    assert got == [(2, "issue 1234"), (3, "phase-515"), (5, "RFC-0003"), (6, "issue 0810"),
                   (7, "phase-446"), (8, "RFC-0088")], f"self-test: compile-time rust {got}"
    pm = 'fn f() -> syn::Error { syn::Error::new_spanned(x, format!("bad {} (issue 1043)", y)) }\n'
    got = [t for _, text in compile_time_literals(pm, True, proc_macro=True) for t in ids(text)]
    assert got == ["issue 1043"], f"self-test: compile-time proc-macro {got}"
    # Issue 2443 -- text assembled away from its print is read: a `Display`
    # body, `#[error]`, an `Err(…)`, the `.text(…)` builder; a `Debug` body, a
    # data `format!`, a comment and a test module are not.
    rs = (
        '// Err("issue 1000") in a comment\n'
        'impl fmt::Display for E {\n'
        '    fn fmt(&self, f: &mut fmt::Formatter<\'_>) -> fmt::Result {\n'
        '        write!(f, "too big (issue 1234)")\n'
        '    }\n'
        '}\n'
        'impl fmt::Debug for E { fn fmt(&self, f: &mut F) -> R { write!(f, "E (phase-100)") } }\n'
        '#[derive(thiserror::Error)]\n'
        'enum G { #[error("renamed (phase-390)")] Old }\n'
        'fn f() -> Result<(), String> {\n'
        '    let key = format!("data (RFC-0001) {}", 1);\n'
        '    let r = R::new().text("nros arena oracle (phase-412): ");\n'
        '    x.ok_or(format!("no port (RFC-0118 D6) {}", y))?;\n'
        '    Err(PlanError::Target("one only (RFC-0118 D1)".into()))\n'
        '}\n'
        '#[cfg(test)]\nmod tests { fn t() -> Result<(), String> { Err("phase-200".into()) } }\n'
    )
    got = [(ln, t) for ln, text in assembled_literals(rs) for t in ids(text)]
    assert got == [(4, "issue 1234"), (9, "phase-390"), (12, "phase-412"), (13, "RFC-0118"),
                   (14, "RFC-0118")], f"self-test: assembled {got}"
    # Issue 2547 (a) -- a binding that reaches a print, an error or the
    # return is read; one used as data, an unused one and a literal another
    # subject reads (printed directly) are not.
    rs = (
        'fn a() -> Result<(), String> {\n'
        '    let why = format!("bad (issue 1234) {}", 1);\n'
        '    let key = format!("data (RFC-0001)");\n'
        '    map.get(&key);\n'
        '    let mut out = String::new();\n'
        '    out.push_str("line (phase-412)\\n");\n'
        '    let _ = write!(out, "more (issue 0709)");\n'
        '    println!("{out} direct (issue 1235)");\n'
        '    Err(why)\n'
        '}\n'
        'fn b() -> String {\n'
        '    let s = String::from("tail (RFC-0088)");\n'
        '    s\n'
        '}\n'
        'fn c() {\n'
        '    let unused = "nothing (issue 1111)";\n'
        '    let t = "x (issue 2222)"; let u = format!("{t}!"); log::warn!("{}", u);\n'
        '}\n'
        '#[cfg(test)]\nmod tests { fn t() { let m = format!("phase-200"); panic!("{m}"); } }\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(rs, True) for t in ids(text)]
    assert got == [(2, "issue 1234"), (6, "phase-412"), (7, "issue 0709"), (12, "RFC-0088"),
                   (17, "issue 2222")], f"self-test: deferred dataflow {got}"
    # (b) -- a table by name or by marker is read, every literal of it; a
    # table of data, and the item after the marked one, are not.
    rs = (
        'const RETIRED_HINT: &str = "use x (issue 1234)";\n'
        'pub static BOARD_TABLES: &[(&str, &str)] = &[("a", "b (RFC-0002)")];\n'
        'const NAMES: &[&str] = &["phase-100 data"];\n'
        '// user-surface: table\n'
        'const RETIRED_KEYS: &[(&str, &str)] = &[("k", "gone (phase-514)")];\n'
        'const AFTER: &str = "not read (RFC-0009)";\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(rs, True) for t in ids(text)]
    assert got == [(1, "issue 1234"), (2, "RFC-0002"), (5, "phase-514")], \
        f"self-test: deferred tables rust {got}"
    c = (
        '#define NROS_X_REFUSE_Y "no (RFC-0089)"\n'
        '#define OTHER "data (issue 1000)"\n'
        '/* user-surface: table */\n'
        '#define NROS_ABORT_Z \\\n  "aborts (RFC-0018)"\n'
        'static const char *ERR_MSG = "bad (issue 0042)";\n'
        'static const char *KEY = "key (phase-101)";\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(c, False) for t in ids(text)]
    assert got == [(1, "RFC-0089"), (5, "RFC-0018"), (6, "issue 0042")], \
        f"self-test: deferred tables c {got}"
    # (c) -- a generated file's comment header is read, through the literals
    # that continue it; its body and a plain comment literal are not.
    rs = (
        'fn h(p: &Path) {\n'
        '    std::fs::write(p, "// Generated by x (phase-403). Do not edit.\\n");\n'
        '    std::fs::write(p, "// continues (issue 1111)\\nbody (RFC-0004)\\n");\n'
        '    std::fs::write(p, "body (RFC-0002)\\n// later (RFC-0003)");\n'
        '    std::fs::write(p, "// plain comment (issue 2222)");\n'
        '}\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(rs, True) for t in ids(text)]
    assert got == [(2, "phase-403"), (3, "issue 1111")], f"self-test: deferred headers {got}"
    # (d) -- a literal handed to a macro that prints it or asserts with it is
    # read; one handed to any other macro is not.
    c = (
        '#define MY_ASSERT(c, m) static_assert(c, m)\n'
        '#define MY_LOG(...) printf(__VA_ARGS__)\n'
        'MY_ASSERT(x == 1, "moved (RFC-0089)");\n'
        'MY_LOG("x (issue 1234) %d", n);\n'
        'OTHER_CALL("data (phase-100)");\n'
        'MY_ASSERT(f("key (issue 1000)"), "ok");\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(c, False, df_c_macros(c)) for t in ids(text)]
    assert got == [(3, "RFC-0089"), (4, "issue 1234")], f"self-test: deferred macros {got}"
    # Issue 2551 (e) -- a function's returned text, or text it writes into a
    # buffer it is handed, is read when the caller prints the result or the
    # buffer; a key, a comparison, an unprinted buffer, a free function
    # called as a method and an ambiguous name are not.
    rs = (
        'fn hint() -> &\'static str { "run nros doctor (issue 1234)" }\n'
        'fn remedy(k: u8) -> String { match k { 0 => "a (phase-412)".into(), _ => format!("b (RFC-0088) {k}") } }\n'
        'fn key() -> &\'static str { "data (issue 2222)" }\n'
        'fn same(x: &str) -> bool { x == "cmp (issue 1111)" }\n'
        'fn fill(out: &mut String) { out.push_str("buf (phase-500)"); }\n'
        'fn fill2(out: &mut String) { out.push_str("buf2 (phase-501)"); }\n'
        'impl X { fn note(&self) -> String { "m (issue 0636)".to_string() } }\n'
        'fn tip() -> &\'static str { "t (RFC-0005)" }\n'
        'fn caller(x: X) -> String {\n'
        '    eprintln!("{}", hint());\n'
        '    let r = remedy(1); log::warn!("{r}");\n'
        '    map.get(key());\n'
        '    let mut s = String::new(); fill(&mut s); println!("{s}");\n'
        '    let mut t = String::new(); fill2(&mut t); store(t);\n'
        '    let _ = y.tip();\n'
        '    x.note()\n'
        '}\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(rs, True) for t in ids(text)]
    assert got == [(1, "issue 1234"), (2, "phase-412"), (2, "RFC-0088"), (5, "phase-500"),
                   (7, "issue 0636")], f"self-test: deferred across functions {got}"
    two = {
        "a/src/lib.rs": 'pub fn why() -> String { format!("x (issue 1500)") }\n',
        "b/src/main.rs": 'fn main() { println!("{}", a::why()); println!("{}", c::why2()); }\n',
        "c/src/x.rs": 'fn why2() -> String { format!("y (issue 1501)") }\n',
        "c/src/y.rs": 'fn why2() -> String { format!("z (issue 1043)") }\n',
    }
    ctx = df_context(two)
    got = {rel: [t for _, text, _ in deferred_tagged(src, True, ctx=ctx, rel=rel) for t in ids(text)]
           for rel, src in two.items()}
    assert got == {"a/src/lib.rs": ["issue 1500"], "b/src/main.rs": [], "c/src/x.rs": [],
                   "c/src/y.rs": []}, f"self-test: deferred across files {got}"
    # (f) -- a field of a message type (by suffix, or with an `impl
    # Display`) is read; a field of any other struct is not.
    rs = (
        'struct Plain { name: &\'static str }\n'
        'struct Shown { why: String }\n'
        'impl fmt::Display for Shown { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { f.write_str(&self.why) } }\n'
        'fn f(a: bool) {\n'
        '    let r = Refusal { code: 1, hint: "run x (issue 1234)" };\n'
        '    let p = Plain { name: "data (phase-100)" };\n'
        '    let s = Shown { why: format!("bad (RFC-0001) {}", 1) };\n'
        '    let e = E::Note { text: String::from("n (issue 0042)") };\n'
        '    let q = Plain { name: lookup("key (issue 0043)") };\n'
        '}\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(rs, True) for t in ids(text)]
    assert got == [(5, "issue 1234"), (7, "RFC-0001"), (8, "issue 0042")], f"self-test: deferred fields {got}"
    # (g) -- lines pushed into a collection a `for` loop prints are read; a
    # collection iterated into anything else is not.
    rs = (
        'fn g() {\n'
        '    let mut lines = Vec::new();\n'
        '    lines.push(format!("a (issue 1234)"));\n'
        '    lines.push("b (phase-412)".to_string());\n'
        '    for l in &lines { eprintln!("  {l}"); }\n'
        '    let mut keys = Vec::new();\n'
        '    keys.push("k (RFC-0001)");\n'
        '    for k in &keys { map.insert(k, 1); }\n'
        '}\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(rs, True) for t in ids(text)]
    assert got == [(3, "issue 1234"), (4, "phase-412")], f"self-test: deferred loops {got}"
    # (h) -- a `&str` table a use in the file prints is read; a table only
    # looked up in, and a test's use, are not.
    rs = (
        'const BOARDS: &[(&str, &str)] = &[("a", "gone (issue 1234)")];\n'
        'const KEYS: &[&str] = &["data (phase-100)"];\n'
        'static NOTES: [&str; 1] = ["n (RFC-0002)"];\n'
        'const SEEN: &[&str] = &["t (issue 0042)"];\n'
        'fn h(i: usize) {\n'
        '    for (name, why) in BOARDS { println!("{name}: {why}"); }\n'
        '    if KEYS.contains(&x) {}\n'
        '    let n = NOTES[i]; log::warn!("{n}");\n'
        '}\n'
        '#[cfg(test)]\nmod tests { fn t() { println!("{}", SEEN[0]); } }\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(rs, True) for t in ids(text)]
    assert got == [(1, "issue 1234"), (3, "RFC-0002")], f"self-test: deferred tables by use {got}"
    c = (
        'static const char *const names[] = { "a (issue 1000)" };\n'
        'static const char *keys[] = { "phase-100" };\n'
        'void f(int i) { printf("%s\\n", names[i]); if (strcmp(s, keys[i]) == 0) {} }\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(c, False) for t in ids(text)]
    assert got == [(1, "issue 1000")], f"self-test: deferred tables by use c {got}"
    # (i) -- a literal streamed to `std::cerr`/`cout`/`clog` is read; one
    # streamed into anything else is not. (An `RCLCPP_*_STREAM` argument is
    # the runtime subject's.)
    cpp = (
        'void f() {\n'
        '    std::cerr << "bad (issue 1234)" << n << " more (phase-412)\\n";\n'
        '    std::cout << x.name() << "ok (RFC-0001)" << std::endl;\n'
        '    ss << "data (phase-100)";\n'
        '    clog << g(1, 2) << "c (issue 0042)";\n'
        '}\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(cpp, False) for t in ids(text)]
    assert got == [(2, "issue 1234"), (2, "phase-412"), (3, "RFC-0001"), (5, "issue 0042")], \
        f"self-test: deferred streams {got}"
    assert df_stream(*(lambda s: (code_and_literals(s, False)[0], s.index('"x') + 1))(
        'RCLCPP_WARN_STREAM(lg, v << "x");')), "self-test: stream macro"
    # (j) -- `///` and `//!` lines a literal emits are read; its code and
    # plain `//` lines, and a literal with no doc line, are not.
    rs = (
        'fn main() {\n'
        '    let s = format!("/// Max slots (set via X, default 4). phase-391 W5.\\n\\\n'
        '                     pub const X: usize = {x};\\n\\\n'
        '                     // plain (issue 1111)\\n");\n'
        '    std::fs::write(p, "//! crate doc (RFC-0002)\\n");\n'
        '    let t = "not a doc (issue 2222)";\n'
        '}\n'
    )
    got = [(ln, t) for ln, text in deferred_literals(rs, True) for t in ids(text)]
    assert got == [(2, "phase-391"), (5, "RFC-0002")], f"self-test: deferred rustdoc {got}"
    assert subcommands("Usage: x\n\nCommands:\n  new   make\n  help  h\n\nOptions:\n") == ["new"]
    assert subcommands(
        "Quick start:\n  nros new\n\nUsage: nros\n\nBuild:\n  build  b\n  sync   s\n\n"
        "Options:\n  -h, --help\n"
    ) == ["build", "sync"]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--cli", help="the nros binary to render (default: the in-tree build)")
    ap.add_argument("--measure", action="store_true",
                    help="print the 'reaches a print later' hits tagged by reading, then stop")
    ap.add_argument("--update-ratchet", action="store_true",
                    help="rewrite the changelog-and-README ratchet from the tree, then stop")
    ap.add_argument("--list-tables", action="store_true",
                    help="list the id-bearing &str tables no reading reads, then stop")
    args = ap.parse_args()
    self_test()
    if args.self_test:
        print(f"{NAME}: self-test OK")
        return 0
    if args.measure:
        for sites in deferred_sites(measure=True).values():
            print("\n".join(sites))
        return 0
    if args.list_tables:
        print("\n".join(list_tables()))
        return 0
    if args.update_ratchet:
        user_text_hits(update=True)
        return 0

    bad = (
        source_hits() + library_hits() + book_hits() + build_script_warning_hits()
        + colcon_hits() + shell_hits() + runtime_hits() + compile_time_hits() + assembled_hits()
        + deferred_hits() + api_doc_hits() + user_text_hits() + name_only_hits()
    )
    cli = args.cli
    if cli is None:
        from source_locate import nros_cli_bin

        cli = nros_cli_bin(checkout_only=True)
    rendered = "rendered help, board list/show, rmw list/show, knob list/show, interface and toolchain list, and doctor --report"
    if cli:
        bad += rendered_hits(cli)
    if bad:
        print(f"{NAME}: internal ids on the user surface ({len(bad)} line(s)):", file=sys.stderr)
        for b in bad:
            print(f"  {b}", file=sys.stderr)
        print(
            "\nThe reader has no tree to look an id up in. Help says what the verb\n"
            "does (move the id to a comment above the string: `//`, or `#` in shell); a refusal names\n"
            "the next command; a chapter states the fact, moves contributor material\n"
            "to the Internals book, or lists an RFC under `## Design background`.\n"
            "If the only remedy is \"read issue N\", state the\n"
            "fact and file the refusal as a front-door issue. There is no allowlist.",
            file=sys.stderr,
        )
        return 1
    if not cli:
        return check_skip.unverified(
            NAME, f"no in-tree nros CLI (`just setup-cli`); {rendered} not read"
        )
    print(
        f"{NAME}: OK (cmd/ strings, CLI library, build-script panics, build-script warnings, colcon "
        f"messages, user-run shell scripts, runtime log and panic text, compile-time text, "
        f"assembled error text, text that reaches a print later, public API docs, "
        f"{BOOK_SCOPE}, {USER_TEXT_SCOPE}, {NAME_ONLY_SCOPE}, "
        f"{rendered})"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
