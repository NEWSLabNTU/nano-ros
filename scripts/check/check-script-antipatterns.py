#!/usr/bin/env python3
"""check-script-antipatterns: the slow shapes in the repository's own Python.

GitHub #7129. The fast line is mostly Python reading text, and most of its
slow minutes came from a few shapes, each costing a multiple of the file size
or the file count:

  slice-match     `re.match(p, s[i:])` / `pat.search(s[i:])` in a loop: a copy
                  of the rest of the buffer at every position, so a scan is
                  quadratic. One such scanner cost 77 s of a 700 s fast line.
  spawn-per-file  `subprocess.run(...)` (or os.system/popen) in a loop over
                  files: a process per file, where one call over the list, or
                  a cached answer (`scripts/lib/nros_cli_json.py`), would do.
  regex-in-while  `re.compile(...)` or `re.<fn>("<literal>", ...)` inside a
                  `while i < n` / `while i < len(s)` loop, a per-position
                  scanner: the pattern is looked up again at every character.
                  (A per-line loop is not flagged: the regex cache makes that
                  lookup cheap next to the line.)

Walks are NOT here, because two gates already own them, each with its own
marker:
- `check-no-tracked-file-find` covers `find`, recursive `grep`/`rg`, `os.walk`,
  `rglob`, `glob('**')` and `recursive=True` over tracked files
  (`# walk-ok: <reason>`);
- `check-repo-root-walk-scope` covers walks rooted at the checkout root, for
  correctness.
A third gate answering the same question with a third allowlist is what this
table exists to avoid. (`rg` is in neither, rightly: it honours `.gitignore`
and skips hidden directories by default, so it does not descend into build
output or `.claude/worktrees`, which is what makes `grep -r` slow.)

Each rule is a row of `scripts/lib/lint_rules.py`'s table, with controls that
run before every scan. Existing offenders are listed in
`.config/script-antipatterns-baseline.toml`, one row per (rule, file,
function), each with a reason. The list only shrinks: a new offender is
refused, and so is a row that allows more than is left.

Files: tracked `*.py` under `scripts/` and `tests/`, from `git ls-files`.

    check-script-antipatterns.py               the gate
    check-script-antipatterns.py --self-test   the controls only
    check-script-antipatterns.py --list        every finding, baseline ignored
"""

from __future__ import annotations

import ast
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
from lint_rules import Finding, Rule, apply_baseline, load_baseline, scan, self_test  # noqa: E402

BASELINE = ".config/script-antipatterns-baseline.toml"
PATHSPECS = ("scripts/*.py", "scripts/**/*.py", "tests/*.py", "tests/**/*.py")

SPAWN = {("subprocess", f) for f in ("run", "call", "check_call", "check_output", "Popen")} \
    | {("os", "system"), ("os", "popen")}
RE_FNS = {"match", "search", "fullmatch", "findall", "finditer", "sub", "subn", "split"}
# A loop "over files": its target or iterable names one. A heuristic, stated:
# a loop over files under another name is missed, and the controls pin it.
FILEISH = re.compile(r"\b(files?|paths?|rels?|fname|fnames|leaf|leaves|manifests?|"
                     r"tracked|sources?|pages?|toml|ls-files)\b")


class _Visitor(ast.NodeVisitor):
    """One pass over a file: every rule's findings at once, with the loop and
    scope stacks kept as it descends (no parent map, which cost most of the
    time)."""

    def __init__(self, path: str):
        self.path = path
        self.scope: list[str] = []
        # The loops that run the current node once per iteration, innermost
        # last, reset at a function boundary.
        self.loops: list[ast.AST] = []
        self.found: list[Finding] = []

    def _here(self) -> str:
        return ".".join(self.scope) or "<module>"

    def _scoped(self, node, name):
        saved, self.loops = self.loops, []
        self.scope.append(name)
        self.generic_visit(node)
        self.scope.pop()
        self.loops = saved

    def visit_FunctionDef(self, node):
        self._scoped(node, node.name)

    visit_AsyncFunctionDef = visit_FunctionDef

    def visit_ClassDef(self, node):
        self._scoped(node, node.name)

    def visit_Lambda(self, node):
        saved, self.loops = self.loops, []
        self.generic_visit(node)
        self.loops = saved

    def visit_For(self, node):
        # The iterable runs once; the body runs per iteration.
        self.visit(node.target)
        self.visit(node.iter)
        self.loops.append(node)
        for n in node.body + node.orelse:
            self.visit(n)
        self.loops.pop()

    visit_AsyncFor = visit_For

    def visit_While(self, node):
        self.loops.append(node)
        self.generic_visit(node)
        self.loops.pop()

    def _comp(self, node):
        gens = node.generators
        # The first iterable runs once; everything else per element.
        self.visit(gens[0].iter)
        self.loops.append(node)
        for i, g in enumerate(gens):
            self.visit(g.target)
            if i:
                self.visit(g.iter)
            for c in g.ifs:
                self.visit(c)
        for f in ("elt", "key", "value"):
            if hasattr(node, f):
                self.visit(getattr(node, f))
        self.loops.pop()

    visit_ListComp = visit_SetComp = visit_GeneratorExp = visit_DictComp = _comp

    def visit_Call(self, node):
        self._check(node)
        self.generic_visit(node)

    def _check(self, n: ast.Call):
        if not self.loops:
            return
        d = _dotted(n.func)
        # slice-match
        if (isinstance(n.func, ast.Attribute) and n.func.attr in ("match", "search", "fullmatch")
                and any(_open_slice(a) for a in n.args)):
            self._add("slice-match", n, ast.unparse(n)[:80])
        # spawn-per-file: the innermost for-shaped loop over a non-literal
        # whose target or iterable names files.
        if d in SPAWN:
            loop = next((l for l in reversed(self.loops) if not isinstance(l, ast.While)), None)
            if loop is not None:
                gens = ([(loop.target, loop.iter)] if isinstance(loop, (ast.For, ast.AsyncFor))
                        else [(g.target, g.iter) for g in loop.generators])
                # A loop over a literal (`for src in (bad, good)`) has a fixed
                # size: a self-test's controls, never a file list.
                if not all(isinstance(it, (ast.Tuple, ast.List, ast.Set)) for _, it in gens):
                    over = " ".join(ast.unparse(tg) + " " + ast.unparse(it) for tg, it in gens)
                    if FILEISH.search(over):
                        self._add("spawn-per-file", n,
                                  f"{'.'.join(d)} in a loop over `{over[:50]}`")
        # regex-in-while: the innermost while, if it scans by position.
        if d and d[0] == "re":
            literal = n.args and isinstance(n.args[0], (ast.Constant, ast.JoinedStr))
            w = next((l for l in reversed(self.loops) if isinstance(l, ast.While)), None)
            if ((d[1] == "compile" or (d[1] in RE_FNS and literal)) and w is not None
                    and _POSITION_SCAN.search(ast.unparse(w.test))):
                self._add("regex-in-while", n, ast.unparse(n)[:80])

    def _add(self, rule, n, detail):
        self.found.append(Finding(rule, self.path, n.lineno, self._here(), detail))


_cache: dict[tuple[str, int], list[Finding]] = {}

# What a file must contain for any rule to match it; the parse is the cost.
_TRIGGER = re.compile(r"\.(?:match|search|fullmatch)\(|subprocess|os\.(?:system|popen)|\bre\.")


def _findings(path: str, text: str) -> list[Finding]:
    key = (path, hash(text))
    if key not in _cache:
        found: list[Finding] = []
        if _TRIGGER.search(text):
            try:
                v = _Visitor(path)
                v.visit(ast.parse(text))
                found = v.found
            except SyntaxError:
                pass
        _cache[key] = found
    return _cache[key]


def _dotted(func: ast.AST) -> tuple[str, str] | None:
    if isinstance(func, ast.Attribute) and isinstance(func.value, ast.Name):
        return func.value.id, func.attr
    return None


def _open_slice(node: ast.AST) -> bool:
    """`s[i:]` with a non-constant start: the copy that grows with the file."""
    return (isinstance(node, ast.Subscript) and isinstance(node.slice, ast.Slice)
            and node.slice.lower is not None and node.slice.upper is None
            and not isinstance(node.slice.lower, ast.Constant))


# A `while` that walks a buffer by position: `i < n`, `j < len(text)`. The
# regex cache makes a literal pattern in a per-LINE loop cheap; a per-position
# scanner pays the lookup at every character.
_POSITION_SCAN = re.compile(r"\b\w+\s*<\s*(?:len\(|n\b|end\b|size\b)")


def _only(rule: str):
    def detect(path: str, text: str) -> list[Finding]:
        return [f for f in _findings(path, text) if f.rule == rule]
    return detect


detect_slice_match = _only("slice-match")
detect_spawn_per_file = _only("spawn-per-file")
detect_regex_in_while = _only("regex-in-while")


RULES = [
    Rule(
        "slice-match", "python", detect_slice_match,
        "match AT the position instead of on a copy: `pat.match(s, i)` / `pat.search(s, i)` "
        "(drop a leading `^` from the pattern: it matches only at the string's start, never at `i`)",
        positive=(("scripts/a.py", "def f(s):\n    i = 0\n    while i < len(s):\n"
                                   "        m = re.match(r'x', s[i:])\n        i += 1\n"),
                  ("scripts/a.py", "def f(s, P):\n    for i in range(len(s)):\n"
                                   "        P.search(s[i:])\n")),
        negative=(("scripts/a.py", "def f(s, P):\n    i = 0\n    while i < len(s):\n"
                                   "        P.match(s, i)\n        i += 1\n"),
                  ("scripts/a.py", "def f(s):\n    return re.match(r'x', s[3:])\n"),
                  ("scripts/a.py", "def f(s, i):\n    return re.match(r'x', s[i:])\n"),
                  ("scripts/a.py", "def f(s, P):\n    for i in range(9):\n        P.match(s[i:i + 9])\n")),
    ),
    Rule(
        "spawn-per-file", "python", detect_spawn_per_file,
        "one call over the whole list (`git ls-files`/`git grep` take many paths, so does "
        "most of the CLI), or ask once and cache (`scripts/lib/nros_cli_json.py`)",
        positive=(("scripts/a.py", "def f(files):\n    for f in files:\n"
                                   "        subprocess.run(['git', 'log', f])\n"),
                  ("scripts/a.py", "def f(paths):\n    return [subprocess.check_output(['x', p]) "
                                   "for p in paths]\n"),
                  ("scripts/a.py", "for rel in tracked():\n    os.system('wc ' + rel)\n")),
        negative=(("scripts/a.py", "def f(files):\n    subprocess.run(['git', 'log', *files])\n"),
                  ("scripts/a.py", "def f(boards):\n    for b in boards:\n"
                                   "        subprocess.run(['nros', 'board', 'show', b])\n"),
                  ("scripts/a.py", "def f(files):\n    for f in files:\n"
                                   "        def g():\n            subprocess.run(['x'])\n"),
                  ("scripts/a.py", "def f():\n    for path in subprocess.run(['git', 'ls-files'])"
                                   ".stdout.split():\n        print(path)\n"),
                  ("scripts/a.py", "def f():\n    return [f for f in subprocess.run(['git', 'ls-files'])"
                                   ".stdout.split() if f]\n"),
                  ("scripts/a.py", "def t(bad, good):\n    for src in (bad, good):\n"
                                   "        subprocess.run(['cc', src])\n")),
    ),
    Rule(
        "regex-in-while", "python", detect_regex_in_while,
        "compile once at module level and call the compiled pattern (`_X = re.compile(...)`, "
        "then `_X.match(s, i)`)",
        positive=(("scripts/a.py", "def f(s):\n    i = 0\n    while i < len(s):\n"
                                   "        if re.match(r'\\d', s[i]):\n            pass\n        i += 1\n"),
                  ("scripts/a.py", "def f(s, n):\n    i = 0\n    while i < n:\n"
                                   "        p = re.compile('x')\n        i += 1\n")),
        negative=(("scripts/a.py", "X = re.compile('x')\ndef f(s):\n    i = 0\n    while i < 9:\n"
                                   "        X.match(s, i)\n        i += 1\n"),
                  ("scripts/a.py", "def f(lines):\n    for l in lines:\n"
                                   "        re.match('x', l)\n"),
                  ("scripts/a.py", "def f(s, pat):\n    while s:\n        re.match(pat, s)\n"
                                   "        s = s[1:]\n"),
                  ("scripts/a.py", "def f(lines):\n    while lines:\n"
                                   "        re.match('x', lines.pop())\n")),
    ),
]


def tracked() -> list[str]:
    out = subprocess.run(["git", "-C", str(ROOT), "ls-files", "--", *PATHSPECS],
                         capture_output=True, text=True, check=True).stdout.split()
    return sorted(set(out))


def findings() -> list[Finding]:
    def files():
        for rel in tracked():
            try:
                yield rel, (ROOT / rel).read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                continue
    return scan(RULES, files())


def main(argv: list[str]) -> int:
    bad = self_test(RULES)
    if bad:
        print("check-script-antipatterns: a rule failed its own controls:", file=sys.stderr)
        for b in bad:
            print("  " + b, file=sys.stderr)
        return 1
    if argv == ["--self-test"]:
        print(f"check-script-antipatterns: self-test OK ({len(RULES)} rules)")
        return 0
    found = findings()
    if argv == ["--list"]:
        for f in found:
            print(f"{f.path}:{f.line}: [{f.rule}] {f.scope}: {f.detail}")
        return 0
    rows = load_baseline((ROOT / BASELINE).read_text(encoding="utf-8"))
    new, stale = apply_baseline(found, rows)
    fix = {r.id: r.fix for r in RULES}
    for f in new:
        print(f"check-script-antipatterns: {f.path}:{f.line}: [{f.rule}] in {f.scope}: "
              f"{f.detail}\n  fix: {fix[f.rule]}", file=sys.stderr)
    for r, n in stale:
        print(f"check-script-antipatterns: {BASELINE} allows {r.count} [{r.rule}] in "
              f"{r.path} ({r.scope}), and {n} are left: lower the row to {n}"
              f"{' (delete it)' if n == 0 else ''}. The list only shrinks.", file=sys.stderr)
    if new or stale:
        return 1
    print(f"check-script-antipatterns: OK ({len(found)} listed offender(s) in "
          f"{len(rows)} baseline row(s), {len(RULES)} rules)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
