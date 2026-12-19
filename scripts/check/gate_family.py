#!/usr/bin/env python3
"""gate_family: several gates that read the same files, run as ONE process.

GitHub #7184. The fast line ran each small gate as its own `just` + Python
process, and most of their time was that start-up: `just` alone costs about
0.5 s of CPU per call here (it evaluates the module's backtick variables every
time), against 0.03-0.8 s for the gate itself. A family keeps every old gate
as a RULE with its own verdict and its own nextest id,
`<tier>::check::<family>#<old gate>`, and pays the start-up once.

A family is a module `scripts/check/families/<family>.py` exposing `RULES`, a
list of `Rule`. A rule's `run()` returns `(ok, output)`; a rule ported from a
gate script is `script_rule(<old gate>, <script>)`, which runs that script's
`main()` in this process with its output captured. The script's own self-test
runs inside its `main()`, so a broken case turns only that rule red.

Invocation (the family's recipe is `[group('units')]`):

  NROS_GATE_LIST_UNITS=1   print the rule ids, one per line (the harness's
                           unit listing; `--list` does the same)
  NROS_GATE_FAMILY_OUT=D   run every rule and write one verdict file per rule
                           into D: `ok|fail|skip<TAB>wall_ms<TAB>cpu_ms` on
                           line 1, the rule's output after it (a skip's ledger
                           lines first). Exit 0 once every file
                           is written, whatever the rules said; the harness
                           (packages/testing/nros-gates/tests/gates.rs) turns
                           each file into that rule's test verdict, and a rule
                           with no file is a failure by name.
  NROS_GATE_UNIT=<rule>    run that rule alone (one test re-run by hand)
  neither                  run every rule, print each, exit 1 if any failed
                           (`just check <family>` by hand)
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import os
import resource
import sys
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

ROOT = Path(__file__).resolve().parents[2]
FAMILIES = ROOT / "scripts" / "check" / "families"
NAME = "gate_family"


@dataclass(frozen=True)
class Rule:
    id: str
    run: Callable[[], tuple[bool, str]]
    # The checkout-relative gate scripts the rule runs. `check-gate-selftests`
    # reads them: a script a family runs is still a gate script, and owes a
    # self-test on its normal path like one a recipe runs.
    scripts: tuple[str, ...] = ()


def _cpu_ms() -> int:
    s, c = resource.getrusage(resource.RUSAGE_SELF), resource.getrusage(resource.RUSAGE_CHILDREN)
    return int((s.ru_utime + s.ru_stime + c.ru_utime + c.ru_stime) * 1000)


def script_rule(rule_id: str, script: str, *args: str) -> Rule:
    """A rule that is an existing gate script, run in this process: its
    `main()` with `sys.argv = [script, *args]`, stdout and stderr captured,
    and its exit status (a return value or `SystemExit`) as the verdict."""

    def run() -> tuple[bool, str]:
        path = ROOT / script
        spec = importlib.util.spec_from_file_location(
            "nros_rule_" + rule_id.replace("-", "_"), path)
        mod = importlib.util.module_from_spec(spec)
        buf = io.StringIO()
        argv, cwd = sys.argv, os.getcwd()
        rc: object = 0
        sys.argv = [str(path), *args]
        try:
            os.chdir(ROOT)
            with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(buf):
                try:
                    spec.loader.exec_module(mod)
                    # `main()` or `main(argv)`, as the scripts spell it.
                    import inspect
                    takes_argv = bool(inspect.signature(mod.main).parameters)
                    rc = mod.main(sys.argv) if takes_argv else mod.main()
                except SystemExit as e:
                    rc = e.code
        except Exception as e:  # a crash is this rule's red, not the family's
            import traceback
            buf.write(f"{NAME}: rule `{rule_id}` ({script}) raised {e!r}\n")
            buf.write(traceback.format_exc())
            rc = 1
        finally:
            sys.argv = argv
            os.chdir(cwd)
        ok = rc in (0, None)
        if not ok and isinstance(rc, str):  # `sys.exit("message")`
            buf.write(rc + "\n")
        return ok, buf.getvalue()

    return Rule(rule_id, run, (script,))


def command_rule(rule_id: str, *argv: str) -> Rule:
    """A rule that is a command, a shell gate script say, run as a child of
    this process from the checkout root: its exit status is the verdict and
    its output, both streams, is the rule's. It still saves the gate's own
    `just` start-up, which is most of a small gate's cost."""

    def run() -> tuple[bool, str]:
        import subprocess

        try:
            p = subprocess.run(list(argv), cwd=ROOT, stdout=subprocess.PIPE,
                               stderr=subprocess.STDOUT, text=True)
        except OSError as e:
            return False, f"{NAME}: rule `{rule_id}` could not run {argv[0]}: {e}\n"
        return p.returncode == 0, p.stdout

    return Rule(rule_id, run, tuple(a for a in argv if _is_script(a)))


def _is_script(arg: str) -> bool:
    return arg.startswith("scripts/") and arg.endswith((".sh", ".py"))


def family_names() -> list[str]:
    """Every family module, by name: `scripts/check/families/<name>.py`."""
    return sorted(p.stem for p in FAMILIES.glob("*.py") if not p.name.startswith("_"))


def rules_in(path: Path) -> list[Rule]:
    """The `RULES` table of the family module at `path`, unchecked."""
    spec = importlib.util.spec_from_file_location(
        "nros_family_" + path.stem.replace("-", "_"), path)
    mod = importlib.util.module_from_spec(spec)
    here = str(Path(__file__).resolve().parent)
    if here not in sys.path:
        sys.path.insert(0, here)
    spec.loader.exec_module(mod)
    return list(mod.RULES)


def load(family: str) -> list[Rule]:
    path = FAMILIES / f"{family}.py"
    if not path.is_file():
        raise SystemExit(f"{NAME}: no family `{family}` ({path.relative_to(ROOT)} does not exist)")
    rules = rules_in(path)
    bad = shape_problems(family, rules)
    if bad:
        raise SystemExit(f"{NAME}: family `{family}`:\n  " + "\n  ".join(bad))
    return rules


def shape_problems(family: str, rules: list[Rule]) -> list[str]:
    """Every rule id is distinct, and none is also a recipe of its own: a rule
    is the old gate's ONE spelling, so the gate it came from must be gone."""
    bad, seen = [], set()
    for r in rules:
        if r.id in seen:
            bad.append(f"rule `{r.id}` is listed twice")
        seen.add(r.id)
        if "#" in r.id or "/" in r.id or not r.id:
            bad.append(f"rule id `{r.id}` is not a gate name")
    if not rules:
        bad.append("no rules")
    recipes = recipe_names()
    for r in rules:
        if r.id in recipes:
            bad.append(f"rule `{r.id}` is still a recipe in just/check; the rule replaces it")
    if family not in recipes:
        bad.append(f"no recipe `{family}` in just/check runs this family")
    return bad


def recipe_names() -> set[str]:
    names = set()
    for f in [ROOT / "just" / "check.just", *sorted((ROOT / "just" / "check").glob("*.just"))]:
        for line in f.read_text().splitlines():
            if line[:1].isalpha() and ":" in line and not line.startswith(("set ", "import ", "mod ")):
                head = line.split(":", 1)[0].split()
                if head and ":=" not in line:
                    names.add(head[0])
    return names


def run_rule(rule: Rule) -> tuple[bool, str, int, int]:
    wall0, cpu0 = time.perf_counter(), _cpu_ms()
    ok, out = rule.run()
    return ok, out, int((time.perf_counter() - wall0) * 1000), _cpu_ms() - cpu0


def write_verdicts(rules: list[Rule], out: Path) -> None:
    """One verdict file per rule. A rule that recorded a skip
    (`nros_check_skip` / `check_skip.unverified`, which write to
    NROS_GATE_SKIP_LEDGER) gets `skip` with the ledger's lines, so the skip
    is that rule's and reaches the harness's skip path, never a pass: each
    rule runs with a ledger of its own."""
    out.mkdir(parents=True, exist_ok=True)
    saved = os.environ.get("NROS_GATE_SKIP_LEDGER")
    try:
        for r in rules:
            ledger = out / f".{r.id}.skips"
            ledger.unlink(missing_ok=True)
            os.environ["NROS_GATE_SKIP_LEDGER"] = str(ledger)
            ok, text, wall, cpu = run_rule(r)
            skips = ledger.read_text() if ledger.is_file() else ""
            ledger.unlink(missing_ok=True)
            verdict = "skip" if skips.strip() else ("ok" if ok else "fail")
            tmp = out / f".{r.id}.tmp"
            tmp.write_text(f"{verdict}\t{wall}\t{cpu}\n{skips}{text}")
            os.replace(tmp, out / r.id)
    finally:
        if saved is None:
            os.environ.pop("NROS_GATE_SKIP_LEDGER", None)
        else:
            os.environ["NROS_GATE_SKIP_LEDGER"] = saved


def self_test() -> None:
    import tempfile

    def skipping() -> tuple[bool, str]:
        Path(os.environ["NROS_GATE_SKIP_LEDGER"]).write_text("c: NOT VERIFIED -- shallow clone\n")
        return True, ""

    rules = [Rule("a", lambda: (True, "fine\n")), Rule("b", lambda: (False, "broken\n")),
             Rule("c", skipping)]
    with tempfile.TemporaryDirectory() as d:
        write_verdicts(rules, Path(d))
        a = (Path(d) / "a").read_text().splitlines()
        b = (Path(d) / "b").read_text().splitlines()
        assert a[0].startswith("ok\t") and a[1] == "fine", a
        assert b[0].startswith("fail\t") and b[1] == "broken", b
        assert len(a[0].split("\t")) == 3, a
        c = (Path(d) / "c").read_text().splitlines()
        assert c[0].startswith("skip\t") and "shallow clone" in c[1], c
        assert sorted(p.name for p in Path(d).iterdir()) == ["a", "b", "c"], "a temp file was left"
    assert command_rule("t", "true").run()[0] and not command_rule("f", "false").run()[0]
    assert command_rule("s", "bash", "scripts/x.sh", "--y").scripts == ("scripts/x.sh",)
    assert script_rule("p", "scripts/y.py").scripts == ("scripts/y.py",)
    ok, text = command_rule("e", "sh", "-c", "echo out; echo err >&2; exit 3").run()
    assert not ok and "out" in text and "err" in text, text
    dup = shape_problems("x", [rules[0], rules[0]])
    assert any("twice" in p for p in dup), dup
    # A script rule reads its exit status, a `sys.exit("…")` message included.
    with tempfile.TemporaryDirectory() as d:
        for name, body, want in [
            ("ok", "def main():\n    print('fine')\n    return 0\n", True),
            ("rc", "def main():\n    return 1\n", False),
            ("msg", "import sys\ndef main():\n    sys.exit('refused')\n", False),
            ("raise", "def main():\n    raise ValueError('x')\n", False),
        ]:
            p = Path(d) / f"{name}.py"
            p.write_text(body)
            ok, text = script_rule(name, str(p)).run()  # ROOT / an absolute path is that path
            assert ok is want, (name, ok, text)
            if name == "msg":
                assert "refused" in text, text


def main(argv: list[str]) -> int:
    if argv == ["--self-test"]:
        self_test()
        print(f"{NAME}: self-test OK")
        return 0
    if len(argv) not in (1, 2) or (len(argv) == 2 and argv[1] != "--list"):
        print(f"usage: {NAME}.py <family> [--list] | --self-test", file=sys.stderr)
        return 2
    family = argv[0]
    self_test()
    rules = load(family)
    if len(argv) == 2 or os.environ.get("NROS_GATE_LIST_UNITS"):
        print("\n".join(r.id for r in rules))
        return 0
    out = os.environ.get("NROS_GATE_FAMILY_OUT")
    if out:
        write_verdicts(rules, Path(out))
        print(f"{NAME}: {family}: {len(rules)} rule verdict(s) written")
        return 0
    unit = os.environ.get("NROS_GATE_UNIT")
    if unit:
        rules = [r for r in rules if r.id == unit]
        if not rules:
            print(f"{NAME}: {family} has no rule `{unit}`", file=sys.stderr)
            return 2
    failed = []
    for r in rules:
        ok, text, wall, cpu = run_rule(r)
        sys.stdout.write(f"--- {family}#{r.id}: {'ok' if ok else 'FAIL'} ({wall} ms)\n{text}")
        if not ok:
            failed.append(r.id)
    if failed:
        print(f"{NAME}: {family}: {len(failed)} rule(s) failed: {', '.join(failed)}", file=sys.stderr)
        return 1
    print(f"{NAME}: {family}: all {len(rules)} rule(s) OK")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
