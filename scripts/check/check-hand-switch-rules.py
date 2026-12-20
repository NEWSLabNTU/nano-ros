#!/usr/bin/env python3
"""check-hand-switch-rules — GitHub #7365.

A switch knob is read in build code by ONE reader:
`nros_zephyr_build::Knob::stated_switch`, which takes the knob's ladder and
the registry's one spelling table (`nros_zephyr_build::knob_switch`). A raw
value read without the ladder still goes through `knob_switch`.

Before this gate three build scripts carried their own rule,
`!v.is_empty() && v != "0" && v != "n"`, so `false`, `off` and `N` were read
as ON (a fatal arena, a boot report nobody asked for), and two build helpers
took `1`/`true`/`on` or `1`/`y`/`true` and read every other spelling the
registry accepts as OFF. Each reader disagreed with the analysis, which reads
the same knob by the table.

This refuses, in build scripts (`build.rs`) and in the build-helper crates
under `packages/` (`*-build/src/`):
* a closure or function named `truthy`;
* a comparison chain against `"0"` (`v != "0" && ...`);
* an alternation of two or more switch spellings (`"1" | "true"`).

A protocol value (a cargo `CARGO_FEATURE_*`, a `DEP_*` links key, a marker
our own tooling writes as `1`) is a single comparison, which none of the
patterns match. A line carrying (or directly under a line carrying)
`switch-spelling-ok: <why>` is exempt, and the table's owner is allowlisted.

Buildless; self-tests its matcher on every run (a re-added rule must fail).
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import git_grep  # noqa: E402  a failed search is not "no match"

SPELLING = r'"(?:0|1|n|N|y|Y|no|yes|false|true|FALSE|TRUE|off|on|OFF|ON)"'
PATTERN = re.compile(
    r"\btruthy\b"
    r'|!=\s*"0"\s*&&'
    rf"|{SPELLING}\s*\|\s*{SPELLING}"
)
MARKER = "switch-spelling-ok:"

# path -> why it may spell the table.
ALLOWED = {
    "packages/tooling/nros-zephyr-build/src/lib.rs": (
        "owns the one table (`knob_switch`) and the Kconfig `y`/`n` parse"
    ),
}


def in_scope(path: str) -> bool:
    if not path.startswith("packages/") or not path.endswith(".rs"):
        return False
    if "/third-party/" in path or "/zenoh-pico/" in path:
        return False
    return path.endswith("/build.rs") or bool(re.search(r"-build/src/", path))


def code(line: str) -> str:
    """The line without a `//` comment (string contents are kept: a
    spelling table is a string literal)."""
    i = line.find("//")
    return line if i < 0 else line[:i]


def findings(path: str, text: str) -> list[tuple[int, str]]:
    out = []
    lines = text.splitlines()
    for n, line in enumerate(lines, 1):
        if MARKER in line or (n > 1 and MARKER in lines[n - 2]):
            continue
        if PATTERN.search(code(line)):
            out.append((n, line.strip()))
    return out


SELF_TESTS = [
    ('    let truthy = |v: &str| !v.is_empty() && v != "0" && v != "n";', True),
    ('    matches!(env::var(name).ok().as_deref(), Some("1" | "true" | "on"))', True),
    ('                let b = matches!(x.trim(), "1" | "y" | "true");', True),
    ('        Ok(v) => v != "0" && v != "false",', True),
    ('    if std::env::var("DEP_ZPICO_MATCHED_ONLY_WIRE").is_ok_and(|v| v.trim() == "1") {', False),
    ('        if v != "1" {', False),
    ('    // a truthy value used to mean on', False),
    ('    let on = knob("NROS_BOOT_REPORT").stated_switch().unwrap_or(false);', False),
]


def self_test() -> None:
    for text, want in SELF_TESTS:
        got = bool(findings("x/build.rs", text))
        if got != want:
            sys.exit(f"check-hand-switch-rules: self-test failed on {text!r}: matched={got}")
    marked = '    // switch-spelling-ok: a protocol table\n    matches!(v, "1" | "true")\n'
    if findings("x/build.rs", marked):
        sys.exit("check-hand-switch-rules: self-test failed: the marker did not exempt")


def main() -> int:
    self_test()
    # Every tracked Rust file under packages/, filtered to the scope; the
    # pattern is matched here (git grep's ERE has no non-capturing group).
    files = [p for p in git_grep.lines(["-l", "-e", "", "--", "packages/*.rs"], ROOT)
             if in_scope(p)]
    bad = []
    for path in files:
        if path in ALLOWED:
            continue
        text = (ROOT / path).read_text(encoding="utf-8", errors="replace")
        for n, line in findings(path, text):
            bad.append(f"  {path}:{n}: {line}")
    stale = [p for p in ALLOWED if not (ROOT / p).exists()]
    if stale:
        bad += [f"  allowlist names a file that is gone: {p}" for p in stale]
    if bad:
        print("check-hand-switch-rules: a build script spells its own switch rule (GitHub #7365):")
        print("\n".join(bad))
        print(
            "Read the knob with `nros_zephyr_build::knob(\"NROS_...\").stated_switch()`, "
            "or a raw value with `nros_zephyr_build::knob_switch`. A protocol value "
            "that is not a knob carries `switch-spelling-ok: <why>`."
        )
        return 1
    print(f"check-hand-switch-rules: OK ({len(files)} build file(s), none spells its own switch rule)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
