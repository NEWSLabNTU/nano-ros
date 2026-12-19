"""A rule table for static gates over the repository's own scripts.

GitHub #7129. A gate here is a table of rules plus a ratchet baseline. Each
rule carries:
- what it is (`id`, `language`);
- how it finds an offender (`detect`);
- what to do instead (`fix`);
- controls: texts it must flag and texts it must not.

So a rule that can no longer fail fails its own self-test, and a gate that
adds a rule adds a row, not a scanner. Rule families that share a pass over
the same files (GitHub #7184) reuse this module.

Pure: callers pass `(path, text)` pairs; this lists no files.

The baseline is TOML, one row per `(rule, path, scope)`:

    [[allow]]
    rule = "spawn-per-file"
    path = "scripts/x.py"
    scope = "main"          # the enclosing function, `<module>` at top level
    count = 2
    reason = "..."

`scope` rather than a line number, so a row survives an edit above it. The
baseline only shrinks:
- a NEW offender, or more of them than a row allows, is refused;
- a row whose offenders are gone, or fewer than it allows, is STALE and
  refused too, so its count goes down in the same change that fixed the code.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Callable, Iterable, Mapping

try:
    import tomllib
except ImportError:  # Python < 3.11
    import tomli as tomllib  # type: ignore[no-redef]


@dataclass(frozen=True)
class Finding:
    rule: str
    path: str
    line: int
    scope: str
    detail: str


@dataclass(frozen=True)
class Rule:
    """One row of a gate's table.

    `detect(path, text)` returns the findings in one file. `positive` and
    `negative` are `(path, text)` controls: each positive must yield at least
    one finding of this rule, and each negative none."""

    id: str
    language: str
    detect: Callable[[str, str], list[Finding]]
    fix: str
    positive: tuple[tuple[str, str], ...]
    negative: tuple[tuple[str, str], ...]


def self_test(rules: Iterable[Rule]) -> list[str]:
    """Run every rule's controls; returns the failures (empty when sound)."""
    bad = []
    for r in rules:
        if not r.positive or not r.negative:
            bad.append(f"{r.id}: a rule needs at least one positive and one negative control")
        for path, text in r.positive:
            if not [f for f in r.detect(path, text) if f.rule == r.id]:
                bad.append(f"{r.id}: missed its positive control {path}:\n{text}")
        for path, text in r.negative:
            hits = [f for f in r.detect(path, text) if f.rule == r.id]
            if hits:
                bad.append(f"{r.id}: flagged its negative control {path}: {hits}")
    return bad


def scan(rules: Iterable[Rule], files: Iterable[tuple[str, str]]) -> list[Finding]:
    """Every rule over every `(path, text)` whose language the rule reads.
    `files` yields `(path, text)`; `language_of(path)` picks the rules."""
    rules = list(rules)
    out: list[Finding] = []
    for path, text in files:
        lang = language_of(path)
        for r in rules:
            if r.language == lang:
                out += r.detect(path, text)
    return sorted(out, key=lambda f: (f.path, f.line, f.rule))


def language_of(path: str) -> str | None:
    if path.endswith(".py"):
        return "python"
    if path.endswith((".sh", ".bash", ".just")) or path.rsplit("/", 1)[-1] == "justfile":
        return "shell"
    return None


@dataclass(frozen=True)
class Row:
    rule: str
    path: str
    scope: str
    count: int
    reason: str


def load_baseline(text: str) -> list[Row]:
    doc = tomllib.loads(text)
    rows = []
    for a in doc.get("allow", []):
        missing = {"rule", "path", "scope", "count", "reason"} - set(a)
        if missing or not str(a.get("reason", "")).strip():
            raise ValueError(f"a baseline row needs rule, path, scope, count and a reason: {a}")
        rows.append(Row(a["rule"], a["path"], a["scope"], int(a["count"]), a["reason"]))
    return rows


def render_baseline(findings: Iterable[Finding], reasons: Mapping[tuple[str, str, str], str],
                    header: str) -> str:
    """A baseline holding exactly `findings`, one row per (rule, path, scope),
    with `reasons[key]` (required for every key)."""
    counts: dict[tuple[str, str, str], int] = {}
    for f in findings:
        k = (f.rule, f.path, f.scope)
        counts[k] = counts.get(k, 0) + 1
    out = [header.rstrip("\n"), ""]
    for (rule, path, scope), n in sorted(counts.items()):
        out += ["[[allow]]", f'rule = "{rule}"', f'path = "{path}"', f'scope = "{scope}"',
                f"count = {n}", f"reason = {_toml_str(reasons[(rule, path, scope)])}", ""]
    return "\n".join(out)


def _toml_str(s: str) -> str:
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def apply_baseline(findings: Iterable[Finding], rows: Iterable[Row]
                   ) -> tuple[list[Finding], list[tuple[Row, int]]]:
    """`(new, stale)`: the findings no row covers (or past a row's count), and
    the rows that allow more than is there now, with the count found."""
    groups: dict[tuple[str, str, str], list[Finding]] = {}
    for f in findings:
        groups.setdefault((f.rule, f.path, f.scope), []).append(f)
    allowed = {(r.rule, r.path, r.scope): r for r in rows}
    new: list[Finding] = []
    for k, fs in groups.items():
        r = allowed.get(k)
        n = r.count if r else 0
        if len(fs) > n:
            new += fs[n:] if r else fs
    stale = [(r, len(groups.get((r.rule, r.path, r.scope), [])))
             for r in allowed.values()
             if len(groups.get((r.rule, r.path, r.scope), [])) < r.count]
    return sorted(new, key=lambda f: (f.path, f.line)), stale


def _self_test_module() -> None:
    def detect(path: str, text: str) -> list[Finding]:
        return [Finding("x", path, n, "<module>", "X") for n, l in enumerate(text.splitlines(), 1)
                if "X" in l]

    r = Rule("x", "python", detect, "do not", (("a.py", "X"),), (("a.py", "y"),))
    assert self_test([r]) == []
    broken = Rule("x", "python", lambda p, t: [], "do not", (("a.py", "X"),), (("a.py", "y"),))
    assert self_test([broken]), "a rule that finds nothing passed its positive control"
    f = scan([r], [("a.py", "X\nX\n"), ("b.sh", "X"), ("c.py", "y")])
    assert [(x.path, x.line) for x in f] == [("a.py", 1), ("a.py", 2)], f
    rows = load_baseline('[[allow]]\nrule="x"\npath="a.py"\nscope="<module>"\ncount=2\nreason="r"\n')
    assert apply_baseline(f, rows) == ([], [])
    new, stale = apply_baseline(f[:1], rows)
    assert new == [] and stale == [(rows[0], 1)], "a row allowing more than is there is stale"
    new, _ = apply_baseline(f + [Finding("x", "a.py", 9, "<module>", "X")], rows)
    assert len(new) == 1 and new[0].line == 9, "one past the count is new"
    new, stale = apply_baseline([Finding("x", "z.py", 1, "f", "X")], [])
    assert len(new) == 1 and stale == [], "an unlisted offender is new"
    try:
        load_baseline('[[allow]]\nrule="x"\npath="a"\nscope="s"\ncount=1\nreason=" "\n')
    except ValueError:
        pass
    else:
        raise AssertionError("a row with no reason was accepted")
    text = render_baseline(f, {("x", "a.py", "<module>"): 'why "quoted"'}, "# h")
    assert load_baseline(text)[0].count == 2 and load_baseline(text)[0].reason == 'why "quoted"'


if __name__ == "__main__":
    import sys

    if sys.argv[1:] != ["--self-test"]:
        sys.exit("usage: lint_rules.py --self-test")
    _self_test_module()
    print("lint_rules: self-test OK")
