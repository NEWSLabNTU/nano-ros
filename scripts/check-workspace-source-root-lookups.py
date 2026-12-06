#!/usr/bin/env python3
"""issue 3121 -- workspace packages are looked up through ONE source-root set.

`nros configure --base-paths` (colcon's flag) names the workspace's source
roots. For a while only the provider search honoured it: every other lookup
found packages by joining `src` onto the workspace root itself, so sync's
layout check, the image stage's `<depend>` and `entry` lookups, the bringup
readers and the census all read `<ws>/src` whatever the flag said. Part (a)
added the one resolver -- `cmd::ws::source_roots`, `package_roots`,
`package_root_dirs`, `bringup_dirs`, and `build::hand_written_entry_dir` --
and part (b) swept every site onto it. This gate keeps the class closed
(GL-0050: logic is written once, behind one shared helper).

The rule. In non-test Rust under `packages/cli` (a `#[cfg(test)]` module and a
`tests/` directory are fixtures, not lookups), every spelling of "`src` under
some root" --

* `.join("src")`;
* a string literal that starts `"src/`;
* a format string with `}/src/` or `}/src"` (`format!("{}/src/...")`);
* `PathBuf::from("src")` and `Path::new("src")`

-- carries a marker naming why it is NOT a package lookup:

    // source-root: <class>

on the line itself or on the line directly above it. `<class>` is one of
`CLASSES` below. A site that IS a lookup of the workspace's packages has no
class: it goes through the resolver instead. An unknown class is refused, so
the list cannot grow by a typo.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / "scripts" / "lib"))
import comments  # noqa: E402  phase-472 W3 -- the one comment stripper

ISSUE = "issue 3121"
GUIDELINE = "GL-0050"

# The classes of a `src` spelling that is not a workspace package lookup.
CLASSES = {
    "writes": "creates or names a NEW `src/` (scaffolding, `nros new`, a "
              "generated entry, codegen output): decides where a thing goes",
    "package-src": "a package's OWN `src/` (its Rust/C sources), not a root",
    "workspace-recognition": "decides WHETHER or WHERE a directory is a "
                             "workspace, before any source-root set exists",
    "resolver-home": "the `home` argument of `ws::package_roots` / "
                     "`package_root_dirs`: the resolver itself",
    "interface-search-path": "the single interface search root emitted for "
                             "CMake and `nros dev ws env` (multi-root: issue 3141)",
    "build-output": "a path inside a build or generated tree",
    "message": "error/help text, or the conventional path named when a "
               "lookup found nothing",
}

MARKER = re.compile(r"//\s*source-root:\s*([A-Za-z0-9_-]+)")
SPELLINGS = [
    re.compile(r'\.join\(\s*"src"\s*\)'),
    re.compile(r'"src/'),
    re.compile(r'"[^"\n]*\}/src[/"]'),
    re.compile(r'\bPathBuf::from\(\s*"src"\s*\)'),
    re.compile(r'\bPath::new\(\s*"src"\s*\)'),
]


def test_ranges(code: str) -> list[tuple[int, int]]:
    """Byte ranges of `#[cfg(test)]` modules in comment- AND string-blanked
    code, so a brace inside a literal never unbalances the count."""
    out = []
    for m in re.finditer(r"#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{", code):
        depth, i = 0, m.end() - 1
        while i < len(code):
            c = code[i]
            if c == "{":
                depth += 1
            elif c == "}":
                depth -= 1
                if depth == 0:
                    break
            i += 1
        out.append((m.start(), i))
    return out


def anchor(text: str, blank: str, at: int) -> int:
    """The offset a marker is placed against: `at` itself, or -- for a hit
    inside a string literal, where no comment can go -- the literal's opening
    quote. `blank` is `text` with comments and literal CONTENTS blanked (the
    quotes kept), so the nearest quote before the content is the opening one."""
    p = at + 1
    if p >= len(text) or blank[p] == text[p]:
        return at
    q = blank.rfind('"', 0, p)
    return q if q >= 0 else at


def comment_marker(text: str, code: str, starts: list[int], ln: int):
    """The `// source-root:` marker on line `ln`, only when it is a COMMENT:
    the same words inside a string literal are text the program writes."""
    line = text[starts[ln - 1]:starts[ln] - 1]
    m = MARKER.search(line)
    if m and not code[starts[ln - 1] + m.start()].strip():
        return m
    return None


def violations(text: str) -> list[tuple[int, str]]:
    """(line, problem) for each unmarked or mis-marked spelling.

    The marker sits on the line of the hit, or on the line directly above it;
    for a hit inside a multi-line string literal, on the line the literal
    opens on or the line above that."""
    code = comments.strip_comments(text, "rust")
    blank = comments.strip_comments(text, "rust", strings=True)
    skip = test_ranges(blank)
    starts = [0]
    for line in text.split("\n"):
        starts.append(starts[-1] + len(line) + 1)
    seen: set[int] = set()
    out = []
    for pat in SPELLINGS:
        for m in pat.finditer(code):
            if any(a <= m.start() <= b for a, b in skip):
                continue
            ln = code.count("\n", 0, m.start()) + 1
            if ln in seen:
                continue
            seen.add(ln)
            at = code.count("\n", 0, anchor(text, blank, m.start())) + 1
            mark = None
            for cand in sorted({ln, at}):
                mark = mark or comment_marker(text, code, starts, cand)
                if not mark and cand >= 2:
                    mark = comment_marker(text, code, starts, cand - 1)
            if not mark:
                out.append((ln, "no `// source-root: <class>` marker"))
            elif mark.group(1) not in CLASSES:
                out.append((ln, f"unknown class `{mark.group(1)}`"))
    return sorted(out)


def classes_used(text: str) -> list[str]:
    return MARKER.findall(text)


def files() -> list[str]:
    r = subprocess.run(
        ["git", "-C", str(REPO), "ls-files", "--", "packages/cli/*.rs"],
        capture_output=True, text=True, check=True,
    )
    return [
        f for f in r.stdout.split()
        if "/tests/" not in f
        and "/third-party/" not in f
        and "/testing_workspaces/" not in f
    ]


def self_test() -> list[str]:
    lookup = 'fn f(ws: &Path) -> PathBuf {\n    ws.join("src").join("pkg")\n}\n'
    cases = [
        (lookup, True, "an unmarked lookup is refused"),
        ('fn f(ws: &Path) -> PathBuf {\n    ws.join("src") // source-root: writes\n}\n',
         False, "a trailing marker passes"),
        ('fn f(ws: &Path) -> PathBuf {\n    // source-root: package-src\n    ws.join("src")\n}\n',
         False, "a marker on the line above passes"),
        ('fn f(ws: &Path) -> PathBuf {\n    ws.join("src") // source-root: lookup-ok\n}\n',
         True, "an unknown class is refused"),
        ('fn f() {}\n\n#[cfg(test)]\nmod tests {\n    fn g(ws: &Path) {\n        let _ = ws.join("src");\n        let _ = "}";\n    }\n}\n',
         False, "a site inside a #[cfg(test)] module is ignored"),
        ('#[cfg(test)]\nmod tests {\n    fn g() {}\n}\n\nfn f(ws: &Path) -> PathBuf {\n    ws.join("src")\n}\n',
         True, "a site AFTER a test module is still checked"),
        ('fn f(n: &str) -> String {\n    format!("src/{n}")\n}\n', True,
         'a `"src/` literal is a spelling'),
        ('fn f(w: &str) -> String {\n    format!("{w}/src/x")\n}\n', True,
         'a `}/src/` format string is a spelling'),
        ('fn f(n: &str) -> PathBuf {\n    PathBuf::from("src").join(n)\n}\n', True,
         '`PathBuf::from("src")` is a spelling'),
        ('fn f() -> bool {\n    Path::new("src").is_dir()\n}\n', True,
         '`Path::new("src")` is a spelling'),
        ('fn f(n: &str) -> PathBuf {\n    PathBuf::from("src").join(n) // source-root: writes\n}\n', False,
         'a marked `PathBuf::from("src")` passes'),
        ('/// ws.join("src") in a doc comment\nfn f() {}\n', False,
         "a spelling in a comment is prose"),
        ('fn f() -> &str {\n    // source-root: writes\n    "[lib]\\n\\\n     path = \\"src/lib.rs\\"\\n"\n}\n',
         False, "a multi-line literal is marked above the line it opens on"),
        ('fn f() -> &str {\n    "[lib]\\n\\\n     path = \\"src/lib.rs\\"\\n"\n}\n',
         True, "an unmarked multi-line literal is refused"),
        ('fn f() -> String {\n    // source-root: writes\n    format!(r#"[lib]\n\npath = "src/lib.rs"\n"#)\n}\n',
         False, "a raw literal with a blank line is marked above where it opens"),
        ('fn f() -> String {\n    format!(r#"[lib]\n\n// source-root: writes\npath = "src/lib.rs"\n"#)\n}\n',
         True, "a marker INSIDE the literal is literal text, not a marker"),
    ]
    bad = []
    for text, want, label in cases:
        got = bool(violations(text))
        if got != want:
            bad.append(f"  self-test FAIL: {label} -- got {'a violation' if got else 'none'}")
    return bad


def main() -> int:
    bad = self_test()
    if bad:
        print("check-workspace-source-root-lookups: self-test failed:", file=sys.stderr)
        print("\n".join(bad), file=sys.stderr)
        return 2
    if "--self-test" in sys.argv:
        print("check-workspace-source-root-lookups: self-test OK")
        return 0
    problems = []
    used: dict[str, int] = {}
    for rel in files():
        text = (REPO / rel).read_text(encoding="utf-8", errors="replace")
        for ln, why in violations(text):
            problems.append(f"  {rel}:{ln}: {why}")
        for c in classes_used(text):
            used[c] = used.get(c, 0) + 1
    if "--counts" in sys.argv:
        for c in sorted(used):
            print(f"{c}\t{used[c]}")
    if problems:
        print(f"check-workspace-source-root-lookups FAILED ({ISSUE}, {GUIDELINE}):", file=sys.stderr)
        print("\n".join(problems), file=sys.stderr)
        print(
            "\n  A `src` joined onto a root by hand is a second spelling of the workspace's\n"
            f"  source roots, and it ignores `--base-paths` ({GUIDELINE}: one\n"
            "  shared helper, not a copy). Remedy:\n"
            "  * a lookup of the workspace's packages goes through the one resolver:\n"
            "    `cmd::ws::package_roots` / `package_root_dirs` (or `bringup_dirs`,\n"
            "    `build::hand_written_entry_dir`, `discover::discover_with`);\n"
            "  * anything else says why it is not a lookup, on the line or the line\n"
            "    above: `// source-root: <class>`, one of:",
            file=sys.stderr,
        )
        for c, why in CLASSES.items():
            print(f"      {c:<23} {why}", file=sys.stderr)
        return 1
    print(f"check-workspace-source-root-lookups OK -- every `src` spelling in packages/cli "
          f"names its class ({sum(used.values())} marker(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
