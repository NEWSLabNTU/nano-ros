#!/usr/bin/env python3
"""check-record-jitter-through-helper: a callback record's release jitter is
read only through the one helper (GitHub #6786, GL-0055).

A timer's release jitter has two rules that every reader must apply together:
an unstated jitter is unknown, never 0, and a tick-released record carries the
kernel tick on top of its stated jitter. Before #6786 each reader built its own
release from the record (`jitter_us.unwrap_or(0)`, `Premised::new(r.jitter_us,
..)`), so the chain path left out the tick rta charged, and read an unknown
jitter as 0. Now `rta::stated_jitter_us` reads the record, and
`rta::release_jitter_us` / `rta::timer_release` and rt-passes'
`fixed_point::timer_model` build every release from it.

This refuses, in the non-test Rust under `packages/core/nros-orchestration-ir/src`
and `packages/tooling/nros-rt-*/src`:

  - `jitter_us.unwrap_or(0)` and `jitter_us).unwrap_or(0)`
  - `Premised::new(<x>.jitter_us`

outside the helpers' own bodies, allowlisted by FUNCTION (ALLOW), never by line.
Test code is excluded: `tests.rs`, `tests/`, `proofs.rs` and any item under
`#[cfg(test)]`. Comments are not read. An ALLOW entry whose function is gone
fails the gate, so the allowlist cannot go stale. The self-test runs first, on
every run.
"""

import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SCOPES = ("packages/core/nros-orchestration-ir/src", "packages/tooling")
SCOPE_RX = re.compile(
    r"^(packages/core/nros-orchestration-ir/src/|packages/tooling/nros-rt-[^/]+/src/)")
PATTERNS = (
    ("an unknown jitter read as 0",
     re.compile(r"\bjitter_us\s*\)?\s*\.\s*unwrap_or\(\s*0\s*\)")),
    ("a release built from a record's bare jitter",
     re.compile(r"\bPremised::new\(\s*(?:[A-Za-z_]\w*\s*\.\s*)+jitter_us\b")),
)
# (file, function): the helpers that ARE the one reader.
ALLOW = (
    ("packages/core/nros-orchestration-ir/src/rta.rs", "stated_jitter_us"),
    ("packages/tooling/nros-rt-passes/src/fixed_point.rs", "timer_model"),
)


def blank_comments_and_literals(text):
    """`text` with comments and string/char literal contents replaced by spaces
    (newlines kept), so braces and patterns are read from code alone."""
    out = list(text)
    i, n = 0, len(text)

    def blank(a, b):
        for k in range(a, b):
            if out[k] != "\n":
                out[k] = " "

    while i < n:
        c = text[i]
        if text.startswith("//", i):
            j = text.find("\n", i)
            j = n if j < 0 else j
            blank(i, j)
            i = j
        elif text.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            blank(i, j)
            i = j
        elif c == "r" and re.match(r'r(#*)"', text[i:i + 260]) and (
                i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            hashes = re.match(r'r(#*)"', text[i:]).group(1)
            end = text.find('"' + hashes, i + 2 + len(hashes))
            j = n if end < 0 else end + 1 + len(hashes)
            blank(i + 1, j)
            i = j
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            blank(i + 1, j)
            i = j + 1
        elif c == "'":
            m = re.match(r"'(\\.[^']*|[^\\'])'", text[i:])
            if m:
                blank(i + 1, i + m.end() - 1)
                i += m.end()
            else:
                i += 1  # a lifetime
        else:
            i += 1
    return "".join(out)


def item_end(code, start):
    """The end of the item starting at `start`: past its matching `}`, or past
    its `;` when it has no body (`mod tests;`)."""
    brace = code.find("{", start)
    semi = code.find(";", start)
    if brace < 0 or (0 <= semi < brace):
        return n_or(semi, len(code)) + 1
    depth = 0
    for k in range(brace, len(code)):
        if code[k] == "{":
            depth += 1
        elif code[k] == "}":
            depth -= 1
            if depth == 0:
                return k + 1
    return len(code)


def n_or(v, d):
    return d if v < 0 else v


def blank_span(code, a, b):
    return code[:a] + "".join(ch if ch == "\n" else " " for ch in code[a:b]) + code[b:]


def scan(rel, text, allow=ALLOW):
    """([(line, what)], [missing allowlisted function]) for one file."""
    code = blank_comments_and_literals(text)
    for m in list(re.finditer(r"#\[cfg\(test\)\]", code)):
        code = blank_span(code, m.start(), item_end(code, m.end()))
    missing = []
    for path, fn in allow:
        if path != rel:
            continue
        m = re.search(r"\bfn\s+%s\b" % re.escape(fn), code)
        if not m:
            missing.append(fn)
            continue
        code = blank_span(code, m.start(), item_end(code, m.end()))
    hits = []
    for what, rx in PATTERNS:
        for m in rx.finditer(code):
            hits.append((code.count("\n", 0, m.start()) + 1, what))
    return sorted(hits), missing


def in_scope(rel):
    return (rel.endswith(".rs") and SCOPE_RX.match(rel)
            and not rel.endswith(("/tests.rs", "/proofs.rs")) and "/tests/" not in rel)


def tracked():
    out = subprocess.run(["git", "ls-files", "--", *SCOPES], cwd=ROOT,
                         capture_output=True, text=True, check=True).stdout.split()
    return [p for p in out if in_scope(p)]


def self_test():
    allow = (("a.rs", "helper"),)
    cases = [
        ("bad unwrap", "fn f(r: &R) -> u64 { r.jitter_us.unwrap_or(0) }\n", 1),
        ("bad paren", "fn f(r: &R) -> u64 { (r.jitter_us).unwrap_or(0) }\n", 1),
        ("bad premised", "fn f() { Premised::new(r.jitter_us, ev); }\n", 1),
        ("bad nested", "fn f() { Premised::new(h.message.jitter_us, ev); }\n", 1),
        ("a nonzero default", "fn f() { r.jitter_us.unwrap_or(10); }\n", 0),
        ("a period", "fn f() { Premised::new(r.period_us, ev); }\n", 0),
        ("a comment", "// r.jitter_us.unwrap_or(0)\nfn f() {}\n", 0),
        ("a string", 'fn f() { s("r.jitter_us.unwrap_or(0)"); }\n', 0),
        ("a test mod", "#[cfg(test)]\nmod tests {\n fn t() { r.jitter_us.unwrap_or(0); }\n}\n", 0),
        ("a test fn", "#[cfg(test)]\nfn t() { let c = '{'; r.jitter_us.unwrap_or(0); }\n"
                      "fn g() { r.jitter_us.unwrap_or(0) }\n", 1),
        ("the helper", "fn helper(r: &R) -> u64 {\n if x { r.jitter_us.unwrap_or(0) } else { 1 }\n}\n"
                       "fn other() { r.jitter_us.unwrap_or(0) }\n", 1),
    ]
    failures = 0
    for name, text, want in cases:
        hits, _ = scan("a.rs", text, allow)
        if len(hits) != want:
            print("check-record-jitter-through-helper self-test: %s: %d hit(s) %r, want %d"
                  % (name, len(hits), hits, want))
            failures += 1
    _, missing = scan("a.rs", "fn renamed() {}\n", allow)
    if missing != ["helper"]:
        print("check-record-jitter-through-helper self-test: a stale allowlist entry "
              "was not reported: %r" % missing)
        failures += 1
    if not in_scope("packages/tooling/nros-rt-passes/src/chains.rs") or in_scope(
            "packages/tooling/nros-rt-passes/src/chains/tests.rs") or in_scope(
            "packages/tooling/nros-sizing-descriptor/src/lib.rs"):
        print("check-record-jitter-through-helper self-test: the scope is wrong")
        failures += 1
    return failures


def main():
    if self_test():
        return 1
    files = tracked()
    bad, stale = [], []
    for rel in files:
        with open(os.path.join(ROOT, rel), encoding="utf-8") as fh:
            hits, missing = scan(rel, fh.read())
        bad += ["%s:%d: %s" % (rel, n, what) for n, what in hits]
        stale += ["%s: fn %s" % (rel, fn) for fn in missing]
    stale += ["%s: fn %s (file gone)" % (p, fn) for p, fn in ALLOW if p not in files]
    if bad or stale:
        if bad:
            print("check-record-jitter-through-helper: %d read(s) of a record's jitter "
                  "outside the helper:" % len(bad))
            for b in bad:
                print("  " + b)
            print("  Read it through `rta::stated_jitter_us`, `rta::release_jitter_us` or"
                  "\n  `rta::timer_release` (rt-passes: `fixed_point::timer_model`): an unstated"
                  "\n  jitter is unknown, never 0, and a timer's release carries the kernel tick"
                  "\n  (GitHub #6786, RFC-0154 D5).")
        if stale:
            print("check-record-jitter-through-helper: allowlisted helper(s) not found; "
                  "update ALLOW:")
            for s in stale:
                print("  " + s)
        return 1
    print("check-record-jitter-through-helper: OK (%d files; a record's jitter is read "
          "only in %s)" % (len(files), ", ".join(fn for _, fn in ALLOW)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
