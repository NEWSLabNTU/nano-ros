"""One lexer for the Rust and CMake text that check scripts read.

GitHub #7130. Five scripts each hand-wrote a Rust string-literal scanner, and
each got a different subset of the traps right: nested block comments, raw
strings with hashes, a lifetime that looks like a char literal, an identifier
that ends in `r` or `b` before a quote. Several sliced `text[i:]` per position,
which made a scan quadratic in the file size. This module is the one answer;
a scanner reads spans or blanked text from here and never lexes on its own.

Pure: it takes text and returns spans or text. It lists no files and runs no
git; a caller passes what it read.

Every function runs in one pass over the text: a compiled pattern jumps to the
next token start, and no position slices the rest of the buffer.

Rust
    rust_spans(text)            every comment and literal, in order
    rust_blank(text, ...)       the same text with comments and/or literal
                                contents replaced by spaces (newlines kept),
                                so offsets and line numbers carry over
    rust_literals(text, ...)    (line, body) of every string literal
    rust_cfg_test_ranges(text)  the `#[cfg(test)]` items, brace-matched

CMake
    cmake_spans(text)           comments, bracket comments, quoted and bracket
                                arguments
    cmake_blank(text, ...)      comments and/or argument contents blanked
"""

from __future__ import annotations

import bisect
import re
from typing import Iterator, NamedTuple


class Span(NamedTuple):
    """One comment or literal.

    `start..end` is the whole token, delimiters and prefix included;
    `body_start..body_end` is its contents. `line` is the 1-based line of
    `start`.

    Rust kinds: `line_comment`, `line_doc` (`///`, `//!`), `block_comment`,
    `block_doc` (`/** */`, `/*! */`), `string` (`"…"`, `b"…"`, `c"…"`),
    `raw_string` (`r#"…"#`, `br…`, `cr…`), `char` (`'x'`, `b'x'`).

    CMake kinds: `comment`, `bracket_comment`, `quoted`, `bracket_arg`.
    """

    kind: str
    start: int
    end: int
    body_start: int
    body_end: int
    line: int


COMMENT_KINDS = frozenset({"line_comment", "line_doc", "block_comment", "block_doc",
                           "comment", "bracket_comment"})


class _Lines:
    """Offset -> 1-based line, by bisecting the newline offsets once."""

    def __init__(self, text: str):
        self._nl = [m.start() for m in re.finditer("\n", text)]

    def __call__(self, offset: int) -> int:
        return bisect.bisect_left(self._nl, offset) + 1


# --- Rust ---------------------------------------------------------------------

# The next place a comment or literal can start. An identifier character
# before a prefix (`bar"`, `for'`) means the prefix is the end of a name, not
# a literal's, so the prefixed forms carry a lookbehind; a bare `"` or `'`
# always starts one.
_RUST_START = re.compile(
    r"""(?P<lc>//)
      | (?P<bc>/\*)
      | (?<![\w])(?P<raw>[bc]?r)(?P<hashes>\#*)"
      | (?:(?<![\w])(?P<sp>[bc]))?"
      | (?:(?<![\w])(?P<cp>b))?'
    """,
    re.X,
)
_RUST_STR_BODY = re.compile(r'(?:[^"\\]+|\\.)*', re.S)
_RUST_CHAR_BODY = re.compile(
    r"(?:\\(?:u\{[0-9a-fA-F]{1,6}\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'", re.S)
_BLOCK_EDGE = re.compile(r"/\*|\*/")


def rust_spans(text: str) -> list[Span]:
    """Every comment and literal of `text`, in order, never overlapping.

    Handles nested block comments, raw strings with any number of hashes
    (`r##"a "# b"##` is one literal), the `b`/`c` prefixes, a lifetime (`'a`,
    `'static`) that is no char literal, and an identifier that ends in `r` or
    `b` before a quote (`bar"x"` is the name `bar` and the string `"x"`). An
    unterminated token runs to the end of the text.
    """
    line = _Lines(text)
    out: list[Span] = []
    n, i = len(text), 0
    while True:
        m = _RUST_START.search(text, i)
        if m is None:
            return out
        s = m.start()
        if m.group("lc"):
            e = text.find("\n", s)
            e = n if e < 0 else e
            doc = text.startswith(("///", "//!"), s) and not text.startswith("////", s)
            out.append(Span("line_doc" if doc else "line_comment", s, e, s + 2, e, line(s)))
            i = e
        elif m.group("bc"):
            depth, j = 1, s + 2
            while depth:
                edge = _BLOCK_EDGE.search(text, j)
                if edge is None:
                    j = n
                    break
                depth += 1 if edge.group() == "/*" else -1
                j = edge.end()
            body_end = j - 2 if depth == 0 else j
            doc = (text.startswith(("/**", "/*!"), s) and not text.startswith(("/***", "/**/"), s))
            out.append(Span("block_doc" if doc else "block_comment", s, j, s + 2,
                            max(body_end, s + 2), line(s)))
            i = j
        elif m.group("raw") is not None:
            close = '"' + m.group("hashes")
            b = m.end()
            e = text.find(close, b)
            end = n if e < 0 else e + len(close)
            out.append(Span("raw_string", s, end, b, n if e < 0 else e, line(s)))
            i = end
        elif text[m.end() - 1] == '"':
            b = m.end()
            e = _RUST_STR_BODY.match(text, b).end()
            end = min(e + 1, n)
            out.append(Span("string", s, end, b, e, line(s)))
            i = end
        else:  # a quote: a char literal, or a lifetime / label
            c = _RUST_CHAR_BODY.match(text, m.end())
            if c is None:
                i = m.end()
                continue
            out.append(Span("char", s, c.end(), m.end(), c.end() - 1, line(s)))
            i = c.end()


def _blank_into(buf: list[str], a: int, b: int) -> None:
    for k in range(a, b):
        if buf[k] != "\n":
            buf[k] = " "


def rust_blank(text: str, *, comments: bool = True, literals: bool = True) -> str:
    """`text`, the same length and with the same newlines, with comments
    (whole, delimiters included) and/or literal contents replaced by spaces.

    A literal keeps its opening and closing quote and blanks the rest, the
    prefix and a raw string's hashes included: `r#"x"#` reads `"   "` with its
    prefix blanked too, so a pattern over the result never sees a lone `#"`.
    """
    buf = list(text)
    for sp in rust_spans(text):
        if sp.kind in COMMENT_KINDS:
            if comments:
                _blank_into(buf, sp.start, sp.end)
        elif literals:
            if sp.kind == "char":
                _blank_into(buf, sp.start, sp.body_start - 1)
                _blank_into(buf, sp.body_start, sp.body_end)
            else:
                # Prefix and hashes before the opening quote, then the body,
                # then the hashes after the closing quote.
                _blank_into(buf, sp.start, sp.body_start - 1)
                _blank_into(buf, sp.body_start, sp.body_end)
                _blank_into(buf, min(sp.body_end + 1, sp.end), sp.end)
    return "".join(buf)


CFG_TEST = re.compile(r"#\[cfg\((?:test|all\(\s*test\b[^\]]*)\)\]")
_ATTR = re.compile(r"\s*#\[")


def _item_end(clean: str, i: int) -> int:
    """End of the item starting at `i` in blanked text: its `;` or the `}`
    that closes its first `{`. Leading attributes are skipped."""
    n = len(clean)
    while True:
        m = _ATTR.match(clean, i)
        if not m:
            break
        j, depth = m.end(), 1
        while j < n and depth:
            depth += {"[": 1, "]": -1}.get(clean[j], 0)
            j += 1
        i = j
    depth = 0
    while i < n:
        c = clean[i]
        if c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
            if depth == 0:
                return i + 1
        elif c == ";" and depth == 0:
            return i + 1
        i += 1
    return n


def rust_cfg_test_ranges(text: str, *, clean: str | None = None) -> list[tuple[int, int]]:
    """`(start, end)` of every `#[cfg(test)]` / `#[cfg(all(test, …))]` item,
    attribute included, outermost only and in order. Read on the blanked text,
    so a brace or an attribute inside a comment or string moves nothing.
    A caller that already holds `rust_blank(text)` passes it as `clean`, so
    the file is lexed once."""
    if clean is None:
        clean = rust_blank(text)
    out: list[tuple[int, int]] = []
    for m in CFG_TEST.finditer(clean):
        if out and m.start() < out[-1][1]:
            continue
        out.append((m.start(), _item_end(clean, m.end())))
    return out


def rust_literals(text: str, *, skip_cfg_test: bool = False,
                  kinds: frozenset[str] = frozenset({"string", "raw_string"})
                  ) -> Iterator[tuple[int, str]]:
    """`(line, body)` of every string literal outside comments, raw bodies
    as written (escapes are not decoded). With `skip_cfg_test`, a literal
    inside a `#[cfg(test)]` item is left out."""
    tests = rust_cfg_test_ranges(text) if skip_cfg_test else []
    starts = [a for a, _ in tests]
    for sp in rust_spans(text):
        if sp.kind not in kinds:
            continue
        k = bisect.bisect_right(starts, sp.start) - 1
        if k >= 0 and sp.start < tests[k][1]:
            continue
        yield sp.line, text[sp.body_start:sp.body_end]


# --- CMake --------------------------------------------------------------------

# A bracket comment `#[==[`, a line comment `#`, a quoted argument `"`, or a
# bracket argument `[==[` (an argument START: after whitespace, `(` or the
# text's start, as CMake's grammar puts it; `$<X:[[` inside an unquoted
# argument is no bracket).
_CMAKE_START = re.compile(
    r"""(?P<bcom>\#\[(?P<beq>=*)\[)
      | (?P<com>\#)
      | (?P<q>")
      | (?:(?<![^\s(])(?P<barg>\[(?P<aeq>=*)\[))
    """,
    re.X,
)
_CMAKE_QUOTED_BODY = re.compile(r'(?:[^"\\]+|\\.)*', re.S)


def cmake_spans(text: str) -> list[Span]:
    """Every comment and argument literal of a CMake file, in order."""
    line = _Lines(text)
    out: list[Span] = []
    n, i = len(text), 0
    while True:
        m = _CMAKE_START.search(text, i)
        if m is None:
            return out
        s = m.start()
        if m.group("bcom") is not None or m.group("barg") is not None:
            eq = m.group("beq") if m.group("bcom") is not None else m.group("aeq")
            close = "]" + eq + "]"
            e = text.find(close, m.end())
            end = n if e < 0 else e + len(close)
            kind = "bracket_comment" if m.group("bcom") is not None else "bracket_arg"
            out.append(Span(kind, s, end, m.end(), n if e < 0 else e, line(s)))
            i = end
        elif m.group("com"):
            e = text.find("\n", s)
            e = n if e < 0 else e
            out.append(Span("comment", s, e, s + 1, e, line(s)))
            i = e
        else:
            b = m.end()
            e = _CMAKE_QUOTED_BODY.match(text, b).end()
            end = min(e + 1, n)
            out.append(Span("quoted", s, end, b, e, line(s)))
            i = end


def cmake_blank(text: str, *, comments: bool = True, literals: bool = False) -> str:
    """`text` with comments (whole) and/or argument contents blanked, same
    length, newlines kept. A quoted argument keeps its quotes."""
    buf = list(text)
    for sp in cmake_spans(text):
        if sp.kind in COMMENT_KINDS:
            if comments:
                _blank_into(buf, sp.start, sp.end)
        elif literals:
            _blank_into(buf, sp.body_start, sp.body_end)
    return "".join(buf)


# --- Self-test ----------------------------------------------------------------

def _kinds(spans: list[Span], text: str) -> list[tuple[str, str]]:
    return [(s.kind, text[s.body_start:s.body_end]) for s in spans]


def self_test() -> None:
    """Every trap a hand-written scanner gets silently wrong, each with a
    seeded case that the wrong answer would fail."""
    # Nested block comment: the inner `*/` does not close it, so the string
    # after the whole comment is code, and the one inside is not.
    t = 'a /* x /* "no" */ y */ "yes"'
    assert _kinds(rust_spans(t), t) == [("block_comment", ' x /* "no" */ y '),
                                        ("string", "yes")], rust_spans(t)
    # Raw string with hashes: `"#` inside `r##"…"##` does not close it.
    t = 'let s = r##"a "# b"##; let t = "c";'
    assert _kinds(rust_spans(t), t) == [("raw_string", 'a "# b'), ("string", "c")], rust_spans(t)
    # Lifetime vs char: `'a` opens nothing, `'a'` is a char, `'\''` a char.
    t = "fn f<'a>(x: &'a str) -> char { if x.is_empty() { '\\'' } else { 'a' } }"
    assert _kinds(rust_spans(t), t) == [("char", "\\'"), ("char", "a")], rust_spans(t)
    t = "struct S<'a> { s: &'a str }  // \"x\""
    assert [s.kind for s in rust_spans(t)] == ["line_comment"], rust_spans(t)
    # An identifier ending in `r`/`b` before a quote is a name, not a prefix.
    t = 'bar"x" var r"y" br"z" b"w" c"v" for\'q\''
    assert _kinds(rust_spans(t), t) == [("string", "x"), ("raw_string", "y"), ("raw_string", "z"),
                                        ("string", "w"), ("string", "v"), ("char", "q")], rust_spans(t)
    # Escapes: `\"` does not close, `\\` before the quote does.
    t = r'"a\"b" "c\\" d'
    assert _kinds(rust_spans(t), t) == [("string", r'a\"b'), ("string", "c\\\\")], rust_spans(t)
    # Doc comments are their own kinds; `////` and `/**/` are not docs.
    t = "/// d\n//! m\n//// x\n// y\n/** bd */ /**/ /*! m */ /*** z */"
    assert [s.kind for s in rust_spans(t)] == [
        "line_doc", "line_doc", "line_comment", "line_comment",
        "block_doc", "block_comment", "block_doc", "block_comment"], rust_spans(t)
    # Line numbers, including across multi-line literals.
    t = 'a\n"x\ny"\n// c\n'
    assert [s.line for s in rust_spans(t)] == [2, 4], rust_spans(t)
    # Unterminated tokens run to the end and do not loop.
    for t in ('"abc', "r#\"abc", "/* /* x */", "'", "b'"):
        rust_spans(t)
    # Blanking keeps length and newlines; a raw string leaves no lone `#"`.
    t = 'x(r#"a{"#, \'}\', "b\n}") // {\ny'
    b = rust_blank(t)
    assert len(b) == len(t) and b.count("\n") == t.count("\n"), (t, b)
    assert "{" not in b and "}" not in b and '#"' not in b and "r#" not in b, b
    assert b.startswith('x(  "  " ,'), b
    assert rust_blank(t, literals=False).count("{") == 1, "a comment-only blank kept the code-only view"
    # cfg(test) items, by brace matching on blanked text.
    t = 'fn a() {}\n#[cfg(test)]\nmod t { fn b() { let s = "}"; } }\nfn c() { "lit" }\n'
    (a, e), = rust_cfg_test_ranges(t)
    assert t[a:e].startswith("#[cfg(test)]") and t[a:e].endswith("} }"), t[a:e]
    assert list(rust_literals(t, skip_cfg_test=True)) == [(4, "lit")]
    assert [b for _, b in rust_literals(t)] == ["}", "lit"]
    # CMake: a `#` in a quoted argument is no comment, a bracket comment spans
    # lines, a bracket argument holds a `#`, and `$<X:[[` is no bracket.
    t = 'set(A "x#y") # c\n#[==[ multi\nline ]==] message([[keep # this]]) $<A:[[b]]>\n'
    assert _kinds(cmake_spans(t), t) == [("quoted", "x#y"), ("comment", " c"),
                                         ("bracket_comment", " multi\nline "),
                                         ("bracket_arg", "keep # this")], cmake_spans(t)
    b = cmake_blank(t)
    assert len(b) == len(t) and "# c" not in b and "multi" not in b and "keep # this" in b, b


if __name__ == "__main__":
    import sys

    if sys.argv[1:] != ["--self-test"]:
        sys.exit("usage: source_lex.py --self-test")
    self_test()
    print("source_lex: self-test OK")
