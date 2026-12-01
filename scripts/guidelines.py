#!/usr/bin/env python3
"""The guidelines series: one project rule per file (RFC-0147).

Reads `docs/guidelines/NNNN-slug.md`, checks each file against the schema
(RFC-0147 D2), and writes the generated audit checklist index (D4). The nets
the audit runs are read from here too (`scripts/audit-nets.py` imports
`load`), so the guideline file is their only source (D6).

    python3 scripts/guidelines.py --check-schema     # gate: guideline-schema
    python3 scripts/guidelines.py --gen-index        # rewrite the checklist
    python3 scripts/guidelines.py --check-index      # gate: guideline-index
    python3 scripts/guidelines.py --self-test

Each mode runs the self-test first, so no mode ships its negative controls
unexercised.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

import yaml

GUIDELINES = Path("docs/guidelines")
INDEX = Path("docs/development/codebase-audit-checklist.md")

CATEGORIES = {
    "A": "Build system / CMake",
    "B": "Rust / C / C++ code",
    "C": "API design & layering",
    "D": "Codegen / interfaces",
    "E": "Testing",
    "F": "CLI / developer UX",
    "G": "Repo hygiene & self-containment",
    "H": "Docs / DX",
    "I": "Cross-cutting antipatterns",
    "J": "Copy-out examples",
    "K": "Gate reach",
    "L": "Process: sessions, git and CI",
}
KEYS = {
    "guideline", "title", "category", "legacy", "status", "source", "gate",
    "nets", "incidents", "since",
}
REQUIRED_SECTIONS = ["Rule", "Why"]
ALLOWED_SECTIONS = {"Rule", "Why", "How to apply", "Incidents"}
RULE_MAX_WORDS = 100
FILE_NAME = re.compile(r"^(\d{4})-[a-z0-9][a-z0-9-]*\.md$")
LEGACY = re.compile(r"^[A-K][0-9]{1,2}$")
RFC_REF = re.compile(r"^rfc-(\d{4})$")


@dataclass
class Guideline:
    path: Path
    meta: dict
    sections: dict[str, str] = field(default_factory=dict)

    @property
    def id(self) -> str:
        return f"GL-{int(self.meta['guideline']):04d}"

    @property
    def gates(self) -> list[str]:
        g = self.meta.get("gate")
        return [] if g == "convention" else list(g or [])


def split(text: str) -> tuple[dict, str]:
    """Frontmatter and body; a file without frontmatter is an error."""
    if not text.startswith("---\n"):
        raise ValueError("no frontmatter (the file must start with `---`)")
    end = text.find("\n---\n", 4)
    if end < 0:
        raise ValueError("frontmatter is not closed with `---`")
    meta = yaml.safe_load(text[4:end]) or {}
    if not isinstance(meta, dict):
        raise ValueError("frontmatter is not a mapping")
    return meta, text[end + 5 :]


def sections(body: str) -> dict[str, str]:
    out: dict[str, str] = {}
    cur = None
    for line in body.splitlines():
        m = re.match(r"^## (.+?)\s*$", line)
        if m:
            cur = m.group(1)
            out[cur] = ""
            continue
        if cur is not None:
            out[cur] += line + "\n"
    return {k: v.strip() for k, v in out.items()}


def files(root: Path, archived: bool = False) -> list[Path]:
    d = root / GUIDELINES
    found = sorted(p for p in d.glob("*.md") if p.name != "README.md")
    if archived:
        found += sorted((d / "archived").glob("*.md"))
    return found


def load(root: Path, archived: bool = False) -> list[Guideline]:
    """Every guideline, parsed. Raises on a file that cannot be parsed."""
    out = []
    for p in files(root, archived):
        meta, body = split(p.read_text(encoding="utf-8"))
        out.append(Guideline(p.relative_to(root), meta, sections(body)))
    return out


def check_recipes(root: Path) -> set[str]:
    proc = subprocess.run(
        ["just", "--dump", "--dump-format", "json"],
        cwd=root, capture_output=True, text=True, check=True,
    )
    return set(json.loads(proc.stdout)["modules"]["check"]["recipes"])


def run_net(cmd: str, root: Path) -> list[str]:
    proc = subprocess.run(
        shlex.split(cmd), cwd=root, capture_output=True, text=True, check=False
    )
    if proc.returncode not in (0, 1):
        raise RuntimeError(f"net failed (rc={proc.returncode}): {cmd}\n{proc.stderr}")
    return [line for line in proc.stdout.splitlines() if line]


def problems_of(g: Guideline, root: Path, recipes: set[str], seen: dict) -> list[str]:
    p, m = [], g.meta
    where = str(g.path)
    unknown = set(m) - KEYS
    if unknown:
        p.append(f"{where}: unknown key(s) {sorted(unknown)}; allowed: {sorted(KEYS)}")
    for k in sorted(KEYS - {"legacy"} - set(m)):
        p.append(f"{where}: missing key `{k}`")
    fm = FILE_NAME.match(g.path.name)
    if not fm:
        p.append(f"{where}: file name must be NNNN-slug.md (lower-case slug)")
    num = m.get("guideline")
    if not isinstance(num, int):
        p.append(f"{where}: `guideline` must be a number")
    else:
        if fm and int(fm.group(1)) != num:
            p.append(f"{where}: `guideline: {num}` does not match the file name")
        if num in seen:
            p.append(f"{where}: number {num} is also {seen[num]}")
        seen[num] = where
    if m.get("category") not in CATEGORIES:
        p.append(f"{where}: `category` must be one of {''.join(CATEGORIES)}")
    if m.get("status") not in ("active", "retired"):
        p.append(f"{where}: `status` must be active or retired")
    if (m.get("status") == "retired") != (g.path.parent.name == "archived"):
        p.append(f"{where}: a retired guideline lives in archived/, an active one does not")
    for leg in m.get("legacy") or []:
        if not (isinstance(leg, str) and LEGACY.match(leg)):
            p.append(f"{where}: legacy id `{leg}` is not a checklist id (A1..K99)")
    gate = m.get("gate")
    if gate == "convention":
        pass
    elif isinstance(gate, list) and gate:
        for name in gate:
            if isinstance(name, str) and name.startswith("test:"):
                if not (root / name[5:]).is_file():
                    p.append(f"{where}: gate `{name}` names a test file that does not exist")
            elif name not in recipes:
                p.append(f"{where}: gate `{name}` is not a `just check` recipe")
    else:
        p.append(f"{where}: `gate` must be a non-empty list or `convention` (an empty list cannot be told from forgetting)")
    for net in m.get("nets") or []:
        if not (isinstance(net, str) and net.startswith("git grep ")):
            p.append(f"{where}: a net must be one `git grep ...` command: {net!r}")
            continue
        try:
            run_net(net, root)
        except RuntimeError as e:
            p.append(f"{where}: {e}")
    for src in m.get("source") or []:
        rm = RFC_REF.match(str(src))
        if not rm:
            p.append(f"{where}: source `{src}` must be rfc-NNNN")
            continue
        n = rm.group(1)
        if not list((root / "docs/design").glob(f"{n}-*.md")) + list(
            (root / "docs/design/archived").glob(f"{n}-*.md")
        ):
            p.append(f"{where}: source `{src}` names no RFC")
    for inc in m.get("incidents") or []:
        n = f"{int(inc):04d}" if str(inc).isdigit() else None
        if n is None or not (
            list((root / "docs/issues").glob(f"{n}-*.md"))
            + list((root / "docs/issues/archived").glob(f"{n}-*.md"))
        ):
            p.append(f"{where}: incident `{inc}` names no issue")
    for s in REQUIRED_SECTIONS:
        if not g.sections.get(s):
            p.append(f"{where}: missing or empty `## {s}`")
    extra = set(g.sections) - ALLOWED_SECTIONS
    if extra:
        p.append(f"{where}: unknown section(s) {sorted(extra)}; allowed: {sorted(ALLOWED_SECTIONS)}")
    words = len(g.sections.get("Rule", "").split())
    if words > RULE_MAX_WORDS:
        p.append(f"{where}: `## Rule` is {words} words, over {RULE_MAX_WORDS}; move detail to `## How to apply`")
    title = (root / g.path).read_text(encoding="utf-8") if (root / g.path).exists() else ""
    if isinstance(num, int) and f"# GL-{num:04d} — " not in title:
        p.append(f"{where}: needs the heading `# GL-{num:04d} — <title>`")
    return p


def check_schema(root: Path, recipes: set[str] | None = None) -> list[str]:
    try:
        gl = load(root, archived=True)
    except (ValueError, yaml.YAMLError) as e:
        return [f"cannot parse a guideline: {e}"]
    if recipes is None:
        recipes = check_recipes(root)
    seen: dict = {}
    out = []
    for g in gl:
        out += problems_of(g, root, recipes, seen)
    return out


def render_index(gl: list[Guideline]) -> str:
    active = [g for g in gl if g.meta.get("status") == "active"]
    lines = [
        "<!-- GENERATED by scripts/guidelines.py --gen-index from docs/guidelines/.",
        "     Do not edit: change the guideline file and regenerate",
        "     (`python3 scripts/guidelines.py --gen-index`). Gate: guideline-index. -->",
        "",
        "# Codebase audit checklist",
        "",
        "The index of the project's rules, one per file in",
        "[`docs/guidelines/`](../guidelines/) (RFC-0147), grouped by audit category.",
        "How to run an audit, the severity scale and the gate-reach method are in",
        "[docs/guidelines/README.md § Auditing](../guidelines/README.md#auditing).",
        "`python3 scripts/audit-nets.py` runs every guideline's nets.",
        "",
    ]
    has_legacy = any(g.meta.get("legacy") for g in active)
    for cat, title in CATEGORIES.items():
        rows = [g for g in active if g.meta.get("category") == cat]
        if not rows:
            continue
        lines += [f"## {cat}. {title}", ""]
        head = "| Guideline | Legacy | Rule | Gate | Nets |" if has_legacy else "| Guideline | Rule | Gate | Nets |"
        sep = "| --- | --- | --- | --- | --- |" if has_legacy else "| --- | --- | --- | --- |"
        lines += [head, sep]
        for g in sorted(rows, key=lambda x: x.meta["guideline"]):
            link = f"[{g.id}](../guidelines/{g.path.name})"
            gate = "convention" if g.meta.get("gate") == "convention" else ", ".join(
                f"`{x}`" for x in g.gates
            )
            nets = str(len(g.meta.get("nets") or []))
            title_cell = str(g.meta.get("title", "")).replace("|", "\\|")
            if has_legacy:
                leg = ", ".join(g.meta.get("legacy") or []) or "—"
                lines.append(f"| {link} | {leg} | {title_cell} | {gate} | {nets} |")
            else:
                lines.append(f"| {link} | {title_cell} | {gate} | {nets} |")
        lines.append("")
    return "\n".join(lines).rstrip() + "\n"


SAMPLE = """---
guideline: 7
title: "A sample rule"
category: E
legacy: [E2]
status: active
source: []
gate: convention
nets: ["git grep -n 'zzz-no-such-text-zzz' -- docs"]
incidents: []
since: 2026-12
---

# GL-0007 — A sample rule

## Rule

Do the thing.

## Why

Because.
"""


def self_test() -> None:
    # The self-test builds a throwaway repository; an inherited GIT_DIR (a
    # hook's environment) would make that `git init` rewrite the caller's
    # (issue 0986).
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "lib"))
    from git_hook_env import nros_clear_inherited_git_env

    nros_clear_inherited_git_env()
    with tempfile.TemporaryDirectory() as td:
        t = Path(td)
        (t / GUIDELINES / "archived").mkdir(parents=True)
        for sub in ("docs/design/archived", "docs/issues/archived"):
            (t / sub).mkdir(parents=True)
        subprocess.run(["git", "init", "-q"], cwd=t, check=True)
        (t / "docs" / "issues" / ("00" + "42-x.md")).write_text("x\n")  # a stand-in issue file
        recipes = {"no-vacuous-tests"}

        def probs(name: str, text: str) -> list[str]:
            for p in (t / GUIDELINES).glob("*.md"):
                p.unlink()
            (t / GUIDELINES / name).write_text(text)
            return check_schema(t, recipes)

        ok = probs("0007-sample.md", SAMPLE)
        if ok:
            raise SystemExit(f"guidelines self-test: a valid file was refused: {ok}")
        cases = {
            "empty gate list": SAMPLE.replace("gate: convention", "gate: []"),
            "unknown recipe": SAMPLE.replace("gate: convention", "gate: [no-such-gate]"),
            "number mismatch": SAMPLE.replace("guideline: 7", "guideline: 8"),
            "bad category": SAMPLE.replace("category: E", "category: Z"),
            "non-git-grep net": SAMPLE.replace("nets: [\"git grep", "nets: [\"rm -rf"),
            "missing Why": SAMPLE.replace("## Why\n\nBecause.\n", ""),
            "unknown section": SAMPLE + "\n## Notes\n\nx\n",
            "long rule": SAMPLE.replace("Do the thing.", "word " * (RULE_MAX_WORDS + 1)),
            "missing incident": SAMPLE.replace("incidents: []", "incidents: [9999]"),
            "missing rfc": SAMPLE.replace("source: []", "source: [rfc-9999]"),
            "bad legacy id": SAMPLE.replace("legacy: [E2]", "legacy: [Z9]"),
            "retired outside archived": SAMPLE.replace("status: active", "status: retired"),
            "missing heading": SAMPLE.replace("# GL-0007 — A sample rule", "# A sample rule"),
        }
        for what, text in cases.items():
            if not probs("0007-sample.md", text):
                raise SystemExit(f"guidelines self-test: `{what}` was not refused")
        good_recipe = SAMPLE.replace("gate: convention", "gate: [no-vacuous-tests]")
        if probs("0007-sample.md", good_recipe):
            raise SystemExit("guidelines self-test: a real recipe name was refused")
        if not probs("0007-sample.md", SAMPLE.replace("gate: convention", "gate: [\"test:no/such.rs\"]")):
            raise SystemExit("guidelines self-test: a missing test file was not refused")
        # The index carries a count of nets, never their text (one source, D6).
        g = load(t)
        idx = render_index(g)
        if "zzz-no-such-text-zzz" in idx or "| 1 |" not in idx:
            raise SystemExit("guidelines self-test: the index must count nets, not copy them")


def repo_root() -> str:
    return subprocess.run(
        ["git", "rev-parse", "--show-toplevel"], capture_output=True, text=True, check=True
    ).stdout.strip()


def main() -> int:
    ap = argparse.ArgumentParser(description="The guidelines series: schema, index, self-test.")
    g = ap.add_mutually_exclusive_group(required=True)
    g.add_argument("--check-schema", action="store_true")
    g.add_argument("--gen-index", action="store_true")
    g.add_argument("--check-index", action="store_true")
    g.add_argument("--self-test", action="store_true")
    args = ap.parse_args()
    self_test()
    if args.self_test:
        print("guidelines self-test: OK")
        return 0
    root = Path(repo_root())
    os.chdir(root)
    if args.check_schema:
        probs = check_schema(root)
        if probs:
            print(f"guideline-schema: {len(probs)} problem(s):", file=sys.stderr)
            for x in probs:
                print(f"  {x}", file=sys.stderr)
            print("  The schema: docs/guidelines/README.md (RFC-0147 D2).", file=sys.stderr)
            return 1
        print(f"guideline-schema: OK ({len(load(root, archived=True))} guideline(s))")
        return 0
    text = render_index(load(root))
    if args.gen_index:
        (root / INDEX).write_text(text, encoding="utf-8")
        print(f"wrote {INDEX}")
        return 0
    have = (root / INDEX).read_text(encoding="utf-8") if (root / INDEX).exists() else ""
    if have != text:
        print(
            f"guideline-index: {INDEX} is stale. Regenerate it: "
            "python3 scripts/guidelines.py --gen-index",
            file=sys.stderr,
        )
        return 1
    print(f"guideline-index: OK ({INDEX} is current)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
