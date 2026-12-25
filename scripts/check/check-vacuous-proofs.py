#!/usr/bin/env python3
"""A proof that cannot fail is not a proof — the verification twin of GL-0026.

GitHub #7800. The audit for the shared theorem inventory found Kani harnesses
and Verus proofs that pass without stating anything: `ensures true`, an
`ensures` clause that restates its own `requires`, `x == x`, and Kani harnesses
that compute a formula inline and assert it equals itself without calling a
line of the code they are named after. Each one counts as a verified property
in the lane's result and in every inventory built from it.

## Rules

Verus, every `proof fn` in a `.rs` file under `packages/`:

* `ensures-true` — the `ensures` clause is `true`.
* `nothing-stated` — no `ensures` clause and no `assert(` in the body.
* `ensures-restates-requires` — every `ensures` item is also a `requires` item.
* `self-equal` — an `ensures` item or `assert(...)` is `A == B` (or `===`)
  with `A` and `B` the same text.

Kani, every `#[kani::proof]` harness:

* `self-equal` — `assert_eq!(a, b)` or `assert!(a == b)` with the same text on
  both sides, after substituting each `let x = <expr>;` bound once.
* `calls-nothing` — the body calls no function or method beyond `kani::*`,
  the assert macros, and tuple-struct or enum constructors (a capitalised
  name). It asserts a formula about its own inputs, not about the code.

Reads source text with comments stripped. A clause the rules cannot split (a
macro-built `ensures`) is not judged.

## Exemptions

`scripts/check/vacuous-proofs-allow.txt`: `<path>::<fn>  <rule>  <reason>`,
one per line. A reason is required, and an entry that no longer matches a
finding is itself an error, so the list cannot outlive what it excuses.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import comments  # noqa: E402  the one comment stripper
import git_grep  # noqa: E402  a git grep whose failure is not "no match"

NAME = "vacuous-proofs"
ALLOW = ROOT / "scripts" / "check" / "vacuous-proofs-allow.txt"

PROOF_FN = re.compile(r"\bproof\s+fn\s+(\w+)\s*(?:<[^>]*>)?\s*\(")
KANI_ATTR = re.compile(r"#\[kani::proof\]")
FN = re.compile(r"\bfn\s+(\w+)\s*(?:<[^>]*>)?\s*\(")
CALL = re.compile(r"(?<![\w!])((?:[A-Za-z_]\w*::)*[A-Za-z_]\w*)\s*(?:::<[^>]*>)?\s*\(")
METHOD = re.compile(r"\.\s*([a-z_]\w*)\s*(?:::<[^>]*>)?\s*\(")
NOT_CALLS = {"if", "while", "for", "match", "return", "loop", "in", "as", "let", "fn"}


def _close(text: str, i: int, op: str, cl: str) -> int:
    """Index just past the bracket matching the `op` at `i`."""
    depth = 0
    for j in range(i, len(text)):
        if text[j] == op:
            depth += 1
        elif text[j] == cl:
            depth -= 1
            if depth == 0:
                return j + 1
    return len(text)


def _split_top(text: str, sep: str) -> list[str]:
    """Split on `sep` outside brackets."""
    out, depth, start, i = [], 0, 0, 0
    while i < len(text):
        c = text[i]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        elif depth == 0 and text.startswith(sep, i):
            out.append(text[start:i])
            i += len(sep)
            start = i
            continue
        i += 1
    out.append(text[start:])
    return [x for x in out]


def _norm(s: str) -> str:
    s = re.sub(r"\s+", " ", s).strip().rstrip(",").strip()
    while s.startswith("(") and _close(s, 0, "(", ")") == len(s):
        s = s[1:-1].strip()
    return s


def _items(clause: str) -> list[str]:
    """A clause's items: top-level commas, then top-level `&&`."""
    out = []
    for part in _split_top(clause, ","):
        for conj in _split_top(part, "&&"):
            n = _norm(conj)
            if n:
                out.append(n)
    return out


def _eq_sides(expr: str) -> list[str]:
    """Split on a top-level `==` / `===` that is not part of `==>`, `<==`,
    `<==>`, `!=`, `<=` or `>=`."""
    out, depth, start, i = [], 0, 0, 0
    while i < len(expr):
        c = expr[i]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        elif depth == 0 and expr.startswith("==", i):
            run = 3 if expr.startswith("===", i) else 2
            before = expr[i - 1] if i > 0 else ""
            after = expr[i + run] if i + run < len(expr) else ""
            if before not in "=!<>" and after not in "=>":
                out.append(expr[start:i])
                i += run
                start = i
                continue
            i += run
            continue
        i += 1
    out.append(expr[start:])
    return out


def _self_equal(expr: str) -> bool:
    # The consequent of an implication is what is claimed.
    for arrow in ("==>",):
        parts = _split_top(expr, arrow)
        if len(parts) == 2:
            return _self_equal(parts[1])
    sides = _eq_sides(expr)
    return len(sides) == 2 and bool(_norm(sides[0])) and _norm(sides[0]) == _norm(sides[1])


def _body_brace(text: str, start: int) -> int:
    """The body's `{`: the first one outside parentheses and brackets, since
    an `ensures ({ let x = ..; .. })` block sits inside them."""
    depth = 0
    for j in range(start, len(text)):
        c = text[j]
        if c in "([":
            depth += 1
        elif c in ")]":
            depth -= 1
        elif c == "{" and depth == 0:
            return j
    return -1


def _line(text: str, pos: int) -> int:
    return text.count("\n", 0, pos) + 1


def verus_findings(text: str) -> list[tuple[int, str, str]]:
    out = []
    for m in PROOF_FN.finditer(text):
        args_end = _close(text, m.end() - 1, "(", ")")
        brace = _body_brace(text, args_end)
        if brace < 0:
            continue
        sig = text[args_end:brace]
        body = text[brace : _close(text, brace, "{", "}")]
        clauses = {}
        for kw in ("requires", "ensures", "recommends", "decreases"):
            k = re.search(rf"\b{kw}\b", sig)
            if k:
                clauses[kw] = k
        order = sorted(clauses.items(), key=lambda kv: kv[1].start())
        text_of = {}
        for idx, (kw, k) in enumerate(order):
            end = order[idx + 1][1].start() if idx + 1 < len(order) else len(sig)
            text_of[kw] = sig[k.end() : end]
        name, line = m.group(1), _line(text, m.start())
        ens = _items(text_of.get("ensures", ""))
        req = _items(text_of.get("requires", ""))
        asserts = [body[a.end() - 1 : _close(body, a.end() - 1, "(", ")")] for a in re.finditer(r"\bassert\s*\(", body)]
        if ens == ["true"]:
            out.append((line, name, "ensures-true"))
        elif not ens and not asserts:
            out.append((line, name, "nothing-stated"))
        elif ens and req and all(e in req for e in ens):
            out.append((line, name, "ensures-restates-requires"))
        if any(_self_equal(e) for e in ens) or any(_self_equal(a[1:-1]) for a in asserts):
            out.append((line, name, "self-equal"))
    return out


def _substitute(body: str) -> str:
    binds = re.findall(r"\blet\s+(\w+)\s*(?::[^=;]+)?=\s*([^;]+);", body)
    counts = {}
    for n, _ in binds:
        counts[n] = counts.get(n, 0) + 1
    out = body
    for n, e in binds:
        # Only a binding of pure arithmetic on names: one that reads a field
        # or calls something captures state that may change before the assert
        # (`let before = g.cap; g.op(); assert_eq!(g.cap, before)`).
        if counts[n] == 1 and not re.search(r"[.(\[]", e):
            out = re.sub(rf"(?<![\w.]){n}\b(?!\s*=[^=])", f"({e.strip()})", out)
    return out


def kani_findings(text: str) -> list[tuple[int, str, str]]:
    out = []
    for a in KANI_ATTR.finditer(text):
        m = FN.search(text, a.end())
        if m is None:
            continue
        brace = text.find("{", _close(text, m.end() - 1, "(", ")"))
        body = text[brace + 1 : _close(text, brace, "{", "}") - 1]
        name, line = m.group(1), _line(text, m.start())
        sub = _substitute(body)
        hit = False
        for mac in re.finditer(r"\bassert_eq!\s*\(", sub):
            args = _split_top(sub[mac.end() : _close(sub, mac.end() - 1, "(", ")") - 1], ",")
            if len(args) >= 2 and _norm(args[0]) == _norm(args[1]):
                hit = True
        for mac in re.finditer(r"\bassert!\s*\(", sub):
            args = _split_top(sub[mac.end() : _close(sub, mac.end() - 1, "(", ")") - 1], ",")
            if args and _self_equal(args[0]):
                hit = True
        if hit:
            out.append((line, name, "self-equal"))
        calls = [
            c
            for c in CALL.findall(body)
            if c not in NOT_CALLS
            and not c.startswith("kani::")
            and not c.split("::")[-1][:1].isupper()
        ]
        calls += [c for c in METHOD.findall(body)]
        if not calls:
            out.append((line, name, "calls-nothing"))
    return out


def scan(text: str) -> list[tuple[int, str, str]]:
    code = comments.strip_comments(text, "rust")
    return sorted(set(verus_findings(code) + kani_findings(code)))


def self_test() -> list[str]:
    cases = [
        ("ensures true", "proof fn p(x: int)\n    ensures true,\n{}", {"ensures-true"}),
        ("nothing stated", "proof fn p(x: int) {}", {"nothing-stated"}),
        ("assert only", "proof fn p(x: int) { assert(x + 0 == x); }", set()),
        ("restates", "proof fn p(x: int)\n requires x > 0,\n ensures x > 0,\n{}", {"ensures-restates-requires"}),
        ("real", "proof fn p(x: int)\n requires x > 0,\n ensures x + 1 > 1,\n{}", set()),
        ("self-equal ensures", "proof fn p(g: G)\n ensures g.pos == g.pos,\n{}", {"self-equal"}),
        ("self-equal conj", "proof fn p(c: int)\n ensures c + 1 == c + 1 && c >= 0,\n{}", {"self-equal"}),
        ("not self-equal", "proof fn p(c: int)\n ensures c + 1 == 1 + c,\n{}", set()),
        ("self-equal consequent", "proof fn p(c: int)\n ensures c > 0 ==> c + 1 == c + 1,\n{}", {"self-equal"}),
        ("implication not equal", "proof fn p(c: int)\n ensures c > 0 ==> c + 1 == 2,\n{}", set()),
        ("iff not self-equal", "proof fn p(a: bool, b: bool)\n ensures (a && b) <==> (b && a),\n{}", set()),
        ("comment ignored", "proof fn p(c: int)\n ensures c > 0, // ensures true\n{}", set()),
        (
            "kani tautology via let",
            "#[kani::proof]\nfn h() {\n let r: u64 = kani::any();\n let fires = r != 0;\n"
            " assert_eq!(fires, r != 0);\n}",
            {"self-equal", "calls-nothing"},
        ),
        (
            "kani calls nothing",
            "#[kani::proof]\nfn h() {\n let i: usize = kani::any();\n kani::assume(i < 64);\n"
            " let id = HandleId(i);\n assert_eq!(id.0 & 1, i & 1);\n}",
            {"calls-nothing"},
        ),
        (
            "kani calls production",
            "#[kani::proof]\nfn h() {\n let n: i64 = kani::any();\n let t = Time::from_nanos(n);\n"
            " assert!(t.nanosec < 1_000_000_000);\n}",
            set(),
        ),
        (
            "kani method call",
            "#[kani::proof]\nfn h() {\n let s: HandleSet = kani::any();\n assert!(s.is_empty() || s.len() > 0);\n}",
            set(),
        ),
        (
            "kani self-equal assert",
            "#[kani::proof]\nfn h() {\n let d = f(kani::any());\n assert!(d.x == d.x);\n}",
            {"self-equal"},
        ),
        (
            "kani before/after state",
            "#[kani::proof]\nfn h() {\n let mut g = G::new(kani::any());\n let before = g.cap;\n"
            " g.push(1);\n assert_eq!(g.cap, before);\n}",
            set(),
        ),
        (
            "verus block ensures",
            "proof fn p(n: usize)\n requires n > 0,\n ensures ({ let b = f(n); &&& b.ok }),\n{\n}",
            set(),
        ),
        (
            "kani not equal",
            "#[kani::proof]\nfn h() {\n let d = f(kani::any());\n assert!(d.x <= d.x + 1);\n}",
            set(),
        ),
    ]
    bad = []
    for what, src, want in cases:
        got = {r for _, _, r in scan(src)}
        if got != want:
            bad.append(f"{what}: got {sorted(got)}, want {sorted(want)}")
    return bad


def load_allow() -> dict[tuple[str, str], str]:
    out = {}
    if not ALLOW.is_file():
        return out
    for n, raw in enumerate(ALLOW.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.split("#", 1)[0].strip() if raw.lstrip().startswith("#") else raw.strip()
        if not line:
            continue
        parts = line.split(None, 2)
        if len(parts) < 3:
            raise SystemExit(f"{NAME}: {ALLOW.name}:{n}: want `<path>::<fn>  <rule>  <reason>`")
        out[(parts[0], parts[1])] = parts[2]
    return out


def main() -> int:
    broken = self_test()
    if broken:
        print(f"{NAME}: SELF-TEST FAILED\n  " + "\n  ".join(broken), file=sys.stderr)
        return 1
    # A failed search raises rather than reading as "no proofs" (issue 1816).
    files = git_grep.lines(["-l", "-E", r"proof\s+fn|#\[kani::proof\]", "--", "packages/*.rs"], ROOT)
    allow = load_allow()
    used = set()
    bad = []
    for f in files:
        path = ROOT / f
        if not path.is_file():
            continue
        for line, name, rule in scan(path.read_text(encoding="utf-8")):
            key = (f"{f}::{name}", rule)
            if key in allow:
                used.add(key)
                continue
            bad.append(f"  {f}:{line}: `{name}` [{rule}]")
    stale = [f"  {k[0]}  {k[1]}" for k in allow if k not in used]
    if bad or stale:
        if bad:
            print(f"{NAME}: proofs that cannot fail ({len(bad)}):", file=sys.stderr)
            print("\n".join(bad), file=sys.stderr)
            print(
                "State something the code could violate, call the code the proof is\n"
                "named after, or delete the proof. A real exemption goes in\n"
                f"scripts/check/{ALLOW.name} with its reason.",
                file=sys.stderr,
            )
        if stale:
            print(f"{NAME}: {ALLOW.name} entries that match no finding (delete them):", file=sys.stderr)
            print("\n".join(stale), file=sys.stderr)
        return 1
    print(f"{NAME}: OK ({len(files)} files; self-test: ok)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
