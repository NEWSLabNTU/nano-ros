#!/usr/bin/env python3
"""The guidelines series: one project rule per file (RFC-0147).

Reads `docs/guidelines/NNNN-slug.md`, checks each file against the schema
(RFC-0147 D2), and writes the generated audit checklist index (D4). The nets
the audit runs are read from here too (`scripts/audit-nets.py` imports
`load`), so the guideline file is their only source (D6).

    python3 scripts/guidelines.py --check-schema     # gate: guideline-schema
    python3 scripts/guidelines.py --gen-index        # rewrite the checklist
    python3 scripts/guidelines.py --check-index      # gate: guideline-index
    python3 scripts/guidelines.py --check-gate-links # gate: guideline-gate-links
    python3 scripts/guidelines.py --update-gate-baseline  # shrink the baseline
    python3 scripts/guidelines.py --check-restated   # gate: guideline-restated
    python3 scripts/guidelines.py --report-restated  # every hit, baselined or not
    python3 scripts/guidelines.py --update-restated-baseline  # shrink the baseline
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
GATE_BASELINE = Path("config/guideline-gate-baseline.txt")
CHECK_JUST = [Path("just/check.just"), Path("just/check")]
RESTATED_BASELINE = Path("config/guideline-restated-baseline.txt")
# Restatement (RFC-0147 D7.4). Tuned on the converted corpus (phase-594 W7):
# 6-word shingles, code spans stripped, a hit at 3 shared shingles or 40% of
# the rule's. Looser settings let a quoted doc title through.
SHINGLE = 6
MIN_SHARED = 3
MIN_FRACTION = 0.4
RESTATED_SCAN = ["CLAUDE.md", "AGENTS.md", "docs", "book-internals", ".claude/skills"]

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
        if not incident_exists(inc, root):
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


def incident_exists(inc, root: Path) -> bool:
    """True when an `incidents:` entry names an issue that exists, in any state.

    phase-596 W11f: an incident is an OLD id (`1092`: its file, live or
    archived; once MIGRATED.jsonl maps it, the GitHub issue it became) or a
    GitHub issue (`"#N"` or `"issue #N"`; YAML needs the quotes), which
    exists when the issues mirror has it. An incident is history, so any
    status will do: `scripts/lib/issue_status` answering at all is the test.
    With no mirror a GitHub issue is NOT VERIFIED and accepted, never refused.
    """
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "lib"))
    import issue_status

    st = issue_status.issue_status(inc, str(root))
    if st == issue_status.UNVERIFIED:
        issue_status.report_unverified(inc)
        return True
    return st is not None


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


RECIPE_HEAD = re.compile(r"^@?([A-Za-z_][A-Za-z0-9_-]*)(?:\s[^:=\n]*)?:(?!=)")
# GitHub #7182: a recipe's guideline is an attribute, read like every other
# piece of gate metadata: `[metadata("guideline", "GL-NNNN[, GL-NNNN]")]` or
# `[metadata("guideline", "none", "<reason>")]`. The old `# guideline:` comment
# is refused, so the two spellings never both exist.
LINK_ATTR = re.compile(r'^\[metadata\("guideline",\s*"([^"]*)"(?:,\s*"((?:[^"\\]|\\.)*)")?\)\]\s*$')
LINK_OLD = re.compile(r"^#\s*guideline:")
LINK_IDS = re.compile(r"^GL-\d{4}(?:\s*,\s*GL-\d{4})*$")
LINK_NONE = re.compile(r"^none\s+--\s+\S")


def just_files(root: Path) -> list[Path]:
    out = []
    for c in CHECK_JUST:
        d = root / c
        out += sorted(d.glob("*.just")) if d.is_dir() else ([d] if d.is_file() else [])
    return out


def recipe_links(root: Path, recipes: set[str]) -> dict[str, list[str]]:
    """Each check recipe's guideline attributes, as text (`GL-0007`, or
    `none -- <reason>`), read from the attribute block above its header. An
    old `# guideline:` comment comes back as `#old` so the caller refuses it."""
    out: dict[str, list[str]] = {}
    for f in just_files(root):
        lines = f.read_text(encoding="utf-8").splitlines()
        for i, line in enumerate(lines):
            m = RECIPE_HEAD.match(line)
            if not m or m.group(1) not in recipes:
                continue
            found, j = [], i - 1
            while j >= 0 and lines[j].startswith(("#", "[")):
                lm = LINK_ATTR.match(lines[j])
                if lm:
                    found.append(f"none -- {lm.group(2)}" if lm.group(1) == "none" and lm.group(2)
                                 else lm.group(1))
                elif LINK_OLD.match(lines[j]):
                    found.append("#old")
                j -= 1
            out[m.group(1)] = found
    return out


def read_gate_baseline(root: Path) -> set[str]:
    p = root / GATE_BASELINE
    if not p.is_file():
        return set()
    return {
        x.strip() for x in p.read_text(encoding="utf-8").splitlines()
        if x.strip() and not x.startswith("#")
    }


GATE_BASELINE_HEAD = """# RFC-0147 D7.2: the check recipes that carried no guideline link on the
# day `guideline-gate-links` landed. This list may only shrink: link a recipe
# (or mark it `none -- <reason>`), then run
#   python3 scripts/guidelines.py --update-gate-baseline
"""


def gate_links(root: Path, recipes: set[str] | None = None,
               gl: list[Guideline] | None = None) -> tuple[list[str], list[str], dict]:
    """(problems, unlinked recipes, counts) for the gate-to-rule direction."""
    if recipes is None:
        recipes = check_recipes(root)
    if gl is None:
        gl = load(root)
    by_id = {g.id: g for g in gl}
    links = recipe_links(root, recipes)
    probs, unlinked = [], []
    counts = {"linked": 0, "none": 0, "unlinked": 0}
    named_by: dict[str, set[str]] = {}
    for g in gl:
        for r in g.gates:
            if r.startswith("test:"):
                continue
            if r not in recipes:
                probs.append(f"{g.path}: gate `{r}` is not a `just check` recipe")
            named_by.setdefault(r, set()).add(g.id)
    for r in sorted(recipes):
        lines = links.get(r, [])
        if not lines:
            counts["unlinked"] += 1
            unlinked.append(r)
            if r in named_by:
                probs.append(
                    f"recipe `{r}` has no guideline attribute, but {', '.join(sorted(named_by[r]))} "
                    f"name it as a gate; add `[metadata(\"guideline\", \"{', '.join(sorted(named_by[r]))}\")]`"
                )
            continue
        if len(lines) > 1:
            probs.append(f"recipe `{r}` has {len(lines)} guideline attributes; keep one")
        text = lines[0]
        if text == "#old":
            probs.append(
                f"recipe `{r}` uses the retired `# guideline:` comment; write it as "
                "`[metadata(\"guideline\", \"GL-NNNN\")]` or "
                "`[metadata(\"guideline\", \"none\", \"<reason>\")]`"
            )
            continue
        if LINK_NONE.match(text):
            counts["none"] += 1
            if r in named_by:
                probs.append(
                    f"recipe `{r}` says `none`, but {', '.join(sorted(named_by[r]))} name it as a gate"
                )
            continue
        if not LINK_IDS.match(text):
            probs.append(
                f"recipe `{r}`: guideline `{text}` is neither `GL-NNNN[, GL-NNNN]` "
                "nor `none` with a reason"
            )
            continue
        counts["linked"] += 1
        ids = {x.strip() for x in text.split(",")}
        for i in sorted(ids):
            if i not in by_id:
                probs.append(f"recipe `{r}` names {i}, which is not an active guideline")
            elif r not in by_id[i].gates:
                probs.append(f"recipe `{r}` names {i}, but {by_id[i].path} does not list it in `gate:`")
        for i in sorted(named_by.get(r, set()) - ids):
            probs.append(f"{by_id[i].path} lists `{r}` in `gate:`, but the recipe does not name {i}")
    base = read_gate_baseline(root)
    for r in unlinked:
        if r not in base and r not in named_by:
            probs.append(
                f"recipe `{r}` has no guideline; add `[metadata(\"guideline\", \"GL-NNNN\")]` "
                "(and list it in that guideline's `gate:`) or "
                "`[metadata(\"guideline\", \"none\", \"<reason>\")]`"
            )
    for r in sorted(base - set(unlinked)):
        probs.append(
            f"baseline entry `{r}` is linked now or no longer a recipe; remove it "
            "(python3 scripts/guidelines.py --update-gate-baseline)"
        )
    counts["baselined"] = len(base)
    return probs, unlinked, counts



def words_of(text: str) -> list[str]:
    """Normalized words: link targets, code spans, case and punctuation go."""
    t = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)
    t = re.sub(r"`[^`\n]*`", " ", t)
    return re.sub(r"[^a-z0-9]+", " ", t.lower()).split()


def shingles(words: list[str]) -> set[tuple]:
    return {tuple(words[i : i + SHINGLE]) for i in range(len(words) - SHINGLE + 1)}


def restated_files(root: Path) -> list[Path]:
    out = subprocess.run(
        ["git", "ls-files", "-z", "--", *RESTATED_SCAN],
        cwd=root, capture_output=True, text=True, check=True,
    ).stdout.split("\0")
    keep = []
    for p in out:
        if not p.endswith(".md") or "/archived/" in p:
            continue
        if p.startswith((str(GUIDELINES) + "/", "docs/issues/")):
            continue
        keep.append(Path(p))
    return keep


def paragraphs(text: str):
    para: list[str] = []
    start = 1
    for i, line in enumerate(text.splitlines(), 1):
        if line.strip():
            if not para:
                start = i
            para.append(line)
        elif para:
            yield start, "\n".join(para)
            para = []
    if para:
        yield start, "\n".join(para)


def restatements(root: Path, gl: list[Guideline] | None = None) -> list[tuple[str, str, int, int, int]]:
    """(GL id, path, line, shared, rule shingles) for each paragraph that
    restates a rule without linking it."""
    if gl is None:
        gl = load(root)
    rules = []
    for g in gl:
        sh = shingles(words_of(g.sections.get("Rule", "")))
        if sh:
            rules.append((g, sh))
    hits = []
    for f in restated_files(root):
        text = (root / f).read_text(encoding="utf-8", errors="replace")
        for line, para in paragraphs(text):
            ps = shingles(words_of(para))
            if not ps:
                continue
            for g, sh in rules:
                shared = len(sh & ps)
                if shared and (shared >= MIN_SHARED or shared >= MIN_FRACTION * len(sh)):
                    if g.id in para or g.path.name in para:
                        continue
                    hits.append((g.id, str(f), line, shared, len(sh)))
    return sorted(hits)


def read_restated_baseline(root: Path) -> set[str]:
    p = root / RESTATED_BASELINE
    if not p.is_file():
        return set()
    return {
        x.strip() for x in p.read_text(encoding="utf-8").splitlines()
        if x.strip() and not x.startswith("#")
    }


RESTATED_BASELINE_HEAD = """# RFC-0147 D7.4: paragraphs that restated a guideline's rule without linking it
# on the day `guideline-restated` landed, as `GL-NNNN <path>`. This list may only
# shrink: link the guideline (or cut the copy), then run
#   python3 scripts/guidelines.py --update-restated-baseline
"""


def restated_problems(root: Path, gl: list[Guideline] | None = None) -> tuple[list[str], set[str]]:
    hits = restatements(root, gl)
    keys = {f"{h[0]} {h[1]}" for h in hits}
    base = read_restated_baseline(root)
    probs = []
    for gid, path, line, shared, total in hits:
        if f"{gid} {path}" not in base:
            probs.append(
                f"{path}:{line} restates {gid}'s rule ({shared} of {total} shingles) without "
                f"linking it; link docs/guidelines/... or name {gid}, or cut the copy"
            )
    for k in sorted(base - keys):
        probs.append(
            f"baseline entry `{k}` no longer restates; remove it "
            "(python3 scripts/guidelines.py --update-restated-baseline)"
        )
    return probs, keys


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
            "malformed GitHub incident": SAMPLE.replace("incidents: []", "incidents: [\"#x12\"]"),
            "GitHub incident without its #": SAMPLE.replace("incidents: []", "incidents: [\"12a\"]"),
            "missing rfc": SAMPLE.replace("source: []", "source: [rfc-9999]"),
            "bad legacy id": SAMPLE.replace("legacy: [E2]", "legacy: [Z9]"),
            "retired outside archived": SAMPLE.replace("status: active", "status: retired"),
            "missing heading": SAMPLE.replace("# GL-0007 — A sample rule", "# A sample rule"),
        }
        for what, text in cases.items():
            if not probs("0007-sample.md", text):
                raise SystemExit(f"guidelines self-test: `{what}` was not refused")
        # Incidents (phase-596 W11f): an old id with a file, an old id
        # MIGRATED.jsonl maps (its file gone), and a GitHub issue in the
        # mirror, open or closed, all name an issue; a GitHub issue the mirror
        # lacks does not; with no mirror a GitHub one is NOT VERIFIED.
        import issue_status

        (t / issue_status.MIGRATED).write_text('{"old": "0043", "number": 900, "title": "a"}\n')
        mfile = t / "mirror.jsonl"
        mfile.write_text('{"mirror": 1}\n{"number": 900, "state": "OPEN"}\n'
                         '{"number": 901, "state": "CLOSED"}\n')
        saved_mirror = os.environ.get("NROS_ISSUES_MIRROR")

        def incident(spelling: str, mirror: bool = True) -> list[str]:
            os.environ["NROS_ISSUES_MIRROR"] = str(mfile if mirror else t / "absent.jsonl")
            issue_status._MIGRATED.clear()
            issue_status._MIRROR.clear()
            return probs("0007-sample.md", SAMPLE.replace("incidents: []", f"incidents: [{spelling}]"))

        try:
            for spelling in ("42", "43", '"#900"', '"issue #' + '901"'):
                if incident(spelling):
                    raise SystemExit(f"guidelines self-test: incident {spelling} was refused: "
                                     f"{incident(spelling)}")
            for spelling in ('"#999"', "banana"):
                if not incident(spelling):
                    raise SystemExit(f"guidelines self-test: incident {spelling} was not refused")
            issue_status._REPORTED.add("#900")  # keep the ledger out of a hermetic test
            if incident('"#900"', mirror=False):
                raise SystemExit("guidelines self-test: with no mirror a GitHub incident was refused")
        finally:
            if saved_mirror is None:
                os.environ.pop("NROS_ISSUES_MIRROR", None)
            else:
                os.environ["NROS_ISSUES_MIRROR"] = saved_mirror
            issue_status._MIGRATED.clear()
            issue_status._MIRROR.clear()
        good_recipe = SAMPLE.replace("gate: convention", "gate: [no-vacuous-tests]")
        if probs("0007-sample.md", good_recipe):
            raise SystemExit("guidelines self-test: a real recipe name was refused")
        if not probs("0007-sample.md", SAMPLE.replace("gate: convention", "gate: [\"test:no/such.rs\"]")):
            raise SystemExit("guidelines self-test: a missing test file was not refused")
        # Gate links (D7.2): both directions, and a baseline that only shrinks.
        (t / "just" / "check").mkdir(parents=True)
        jf = t / "just" / "check" / "x.just"
        linked = SAMPLE.replace("gate: convention", "gate: [no-vacuous-tests]")

        def links(just_text: str, guideline: str, base: str | None = None) -> list[str]:
            for p in (t / GUIDELINES).glob("*.md"):
                p.unlink()
            (t / GUIDELINES / "0007-sample.md").write_text(guideline)
            jf.write_text(just_text)
            bp = t / GATE_BASELINE
            if base is None:
                bp.unlink(missing_ok=True)
            else:
                bp.parent.mkdir(parents=True, exist_ok=True)
                bp.write_text(base)
            return gate_links(t, {"no-vacuous-tests", "other"})[0]

        ok_just = ("# what it checks\n[private]\n[metadata(\"guideline\", \"GL-0007\")]\n"
                   "no-vacuous-tests:\n    @true\n\n"
                   "[metadata(\"guideline\", \"none\", \"an aggregator\")]\nother:\n    @true\n")
        NONE_LINE = "[metadata(\"guideline\", \"none\", \"an aggregator\")]\n"
        if links(ok_just, linked):
            raise SystemExit(f"guidelines self-test: a two-sided link was refused: {links(ok_just, linked)}")
        link_cases = {
            "a guideline naming a missing recipe": (ok_just, linked.replace("[no-vacuous-tests]", "[no-vacuous-tests, gone]"), None),
            "a recipe naming a missing guideline": (ok_just.replace("GL-0007", "GL-0009"), linked, None),
            "a one-sided link (recipe only)": (ok_just, SAMPLE, None),
            "a one-sided link (guideline only)": (ok_just.replace("[metadata(\"guideline\", \"GL-0007\")]\n", ""), linked, None),
            "a malformed link": (ok_just.replace("GL-0007", "gl7"), linked, None),
            "a `none` with no reason": (ok_just.replace("\"none\", \"an aggregator\"", "\"none\""), linked, None),
            "the retired `# guideline:` comment": (ok_just.replace(NONE_LINE, "# guideline: none -- an aggregator\n"), linked, None),
            "an unlinked recipe outside the baseline": (ok_just.replace(NONE_LINE, ""), linked, None),
            "a stale baseline entry": (ok_just, linked, "other\n"),
        }
        for what, (j, g_text, base) in link_cases.items():
            if not links(j, g_text, base):
                raise SystemExit(f"guidelines self-test: {what} was not refused")
        if links(ok_just.replace(NONE_LINE, ""), linked, "other\n"):
            raise SystemExit("guidelines self-test: a baselined unlinked recipe was refused")
        for p in (t / GUIDELINES).glob("*.md"):
            p.unlink()
        (t / GUIDELINES / "0007-sample.md").write_text(SAMPLE)
        # Restatement (D7.4): a copied rule and a lightly reworded one are
        # refused; a paragraph that links or names the guideline passes.
        rule_text = ("A pull request that changes a public header regenerates the "
                     "bindings in the same commit and never edits the generated file by hand.")
        rg = SAMPLE.replace("Do the thing.", rule_text)
        for p in (t / GUIDELINES).glob("*.md"):
            p.unlink()
        (t / GUIDELINES / "0007-sample.md").write_text(rg)
        doc = t / "docs" / "notes.md"
        rgl = load(t)

        def restated(text: str, base: str | None = None) -> list[str]:
            doc.write_text(text)
            subprocess.run(["git", "add", "-A", "docs"], cwd=t, check=True)
            bp = t / RESTATED_BASELINE
            if base is None:
                bp.unlink(missing_ok=True)
            else:
                bp.parent.mkdir(parents=True, exist_ok=True)
                bp.write_text(base)
            return restated_problems(t, rgl)[0]

        reworded = ("Any pull request which changes a public header regenerates the "
                    "bindings in the same commit, and never edits a generated file by hand.")
        restated_cases = {
            "a copied rule": f"Intro.\n\n{rule_text}\n",
            "a lightly reworded rule": f"Intro.\n\n{reworded}\n",
            "a stale restated baseline entry": ("Unrelated.\n", "GL-0007 docs/notes.md\n"),
        }
        for what, case in restated_cases.items():
            text, base = case if isinstance(case, tuple) else (case, None)
            if not restated(text, base):
                raise SystemExit(f"guidelines self-test: {what} was not refused")
        for what, text in {
            "a paragraph linking the guideline": f"{rule_text} See [GL-0007](../docs/guidelines/0007-sample.md).\n",
            "a paragraph naming the guideline": f"{rule_text} (GL-0007)\n",
            "an unrelated paragraph": "The board boots and prints its banner.\n",
        }.items():
            if restated(text):
                raise SystemExit(f"guidelines self-test: {what} was refused")
        if restated(f"{rule_text}\n", "GL-0007 docs/notes.md\n"):
            raise SystemExit("guidelines self-test: a baselined restatement was refused")
        doc.unlink()
        subprocess.run(["git", "add", "-A", "docs"], cwd=t, check=True)
        for p in (t / GUIDELINES).glob("*.md"):
            p.unlink()
        (t / GUIDELINES / "0007-sample.md").write_text(SAMPLE)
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
    g.add_argument("--check-gate-links", action="store_true")
    g.add_argument("--update-gate-baseline", action="store_true")
    g.add_argument("--check-restated", action="store_true")
    g.add_argument("--report-restated", action="store_true")
    g.add_argument("--update-restated-baseline", action="store_true")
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
    if args.report_restated:
        for h in restatements(root):
            print(f"{h[0]} {h[1]}:{h[2]} {h[3]}/{h[4]}")
        return 0
    if args.check_restated or args.update_restated_baseline:
        probs, keys = restated_problems(root)
        if args.update_restated_baseline:
            base = read_restated_baseline(root)
            grown = keys - base
            if (root / RESTATED_BASELINE).exists() and grown:
                print(f"refusing to GROW {RESTATED_BASELINE}: link these instead: "
                      f"{', '.join(sorted(grown))}", file=sys.stderr)
                return 1
            (root / RESTATED_BASELINE).parent.mkdir(parents=True, exist_ok=True)
            (root / RESTATED_BASELINE).write_text(
                RESTATED_BASELINE_HEAD + "".join(f"{k}\n" for k in sorted(keys)), encoding="utf-8")
            print(f"wrote {RESTATED_BASELINE}: {len(keys)} entr(y/ies)")
            return 0
        if probs:
            print(f"guideline-restated: {len(probs)} problem(s):", file=sys.stderr)
            for x in probs:
                print(f"  {x}", file=sys.stderr)
            print("  The rule: GL-0053; the method: RFC-0147 D7.4.", file=sys.stderr)
            return 1
        print(f"guideline-restated: OK ({len(keys)} baselined restatement(s))")
        return 0
    if args.check_gate_links or args.update_gate_baseline:
        probs, unlinked, c = gate_links(root)
        if args.update_gate_baseline:
            base = read_gate_baseline(root)
            grown = set(unlinked) - base
            if (root / GATE_BASELINE).exists() and grown:
                print(
                    f"refusing to GROW {GATE_BASELINE} ({len(grown)} new): link these "
                    f"instead: {', '.join(sorted(grown))}",
                    file=sys.stderr,
                )
                return 1
            (root / GATE_BASELINE).parent.mkdir(parents=True, exist_ok=True)
            (root / GATE_BASELINE).write_text(
                GATE_BASELINE_HEAD + "".join(f"{r}\n" for r in sorted(unlinked)), encoding="utf-8"
            )
            print(f"wrote {GATE_BASELINE}: {len(unlinked)} recipe(s)")
            return 0
        if probs:
            print(f"guideline-gate-links: {len(probs)} problem(s):", file=sys.stderr)
            for x in probs:
                print(f"  {x}", file=sys.stderr)
            print("  The rule: GL-0001; the link format: docs/guidelines/README.md (RFC-0147 D7.2).",
                  file=sys.stderr)
            return 1
        print(
            f"guideline-gate-links: OK ({c['linked']} recipe(s) linked, {c['none']} `none`, "
            f"{c['baselined']} baselined)"
        )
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
