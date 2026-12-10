#!/usr/bin/env python3
"""Every test ignored on a BUILD-SCRIPT cfg is excluded from `just test-ignored`.

A test written

    #[cfg_attr(not(zpico_multi_session), ignore = "...")]

is ignored because the default build cannot answer it, not because it needs
infrastructure. The cfg comes from a build script (`cargo::rustc-check-cfg=
cfg(zpico_multi_session)`) and is set only when a build-variant lane sets the
env knob behind it. `just test-ignored` runs every ignored test with
`--run-ignored` in the DEFAULT build, so such a test runs there where it is
guaranteed to fail. `[profile.ignored]` in `.config/nextest.toml` therefore
excludes each one by name, and names the lane that owns it.

That list is authored, so it drifts: issue #5517 was a third such test, added
beside two that were listed, and it turned the nightly host-tests lane red
with "second session refused (InvalidConfig)", which is the correct answer in
a one-session build.

This gate derives the set from the sources. The cfg names come from every
tracked `build.rs`'s `rustc-check-cfg=cfg(<name>)`. A `#[cfg_attr(<pred>,
ignore ...)]` whose predicate names one of them marks the next `fn` as
build-variant owned, and that name must appear as `test(<name>)` in
`[profile.ignored]`'s `default-filter`. Cargo features (`feature = "..."`) are
not build-script cfgs, so a feature-gated ignore is out of scope here.

Static: reads sources and one TOML file, builds nothing.

Run: python3 scripts/check-ignored-build-variant-owned.py [--self-test]
"""

from __future__ import annotations

import re
import subprocess
import sys
import tempfile
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
CHECK_CFG = re.compile(r"rustc-check-cfg=cfg\((\w+)")
CFG_ATTR = re.compile(r"#\[cfg_attr\(")
FN = re.compile(r"\bfn\s+(\w+)")
TEST_PRED = re.compile(r"\btest\(([^)]*)\)")


def tracked(root: Path, *pathspecs: str) -> list[Path]:
    out = subprocess.run(
        ["git", "-C", str(root), "ls-files", "-z", "--", *pathspecs],
        capture_output=True,
        check=True,
    ).stdout.decode()
    return [root / p for p in out.split("\0") if p]


def build_cfgs(root: Path) -> set[str]:
    names: set[str] = set()
    for f in tracked(root, "*build.rs"):
        if f.is_file():
            names.update(CHECK_CFG.findall(f.read_text(errors="replace")))
    return names


def attr_body(text: str, start: int) -> tuple[str, int] | None:
    """The inside of `#[cfg_attr(...)]` from `start`, with string literal
    contents blanked (a comma or paren in an `ignore = "..."` reason is not
    syntax, and a `feature = "x"` value is not a cfg name), and the offset of
    its closing paren. Local to the attribute: blanking the whole file
    desyncs on char and raw-string literals."""
    i = text.index("(", start)
    depth, in_str, esc = 0, False, False
    body = []
    for j in range(i, len(text)):
        c = text[j]
        if in_str:
            if esc:
                esc = False
            elif c == "\\":
                esc = True
            elif c == '"':
                in_str = False
                body.append(c)
                continue
            body.append(" ")
            continue
        if c == '"':
            in_str = True
        elif c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
            if depth == 0:
                return "".join(body[1:]), j
        body.append(c)
    return None


def owned_tests(root: Path, cfgs: set[str]) -> list[tuple[str, str, int]]:
    """(test name, file, line) for every test ignored on a build-script cfg."""
    if not cfgs:
        return []
    word = re.compile(r"\b(" + "|".join(sorted(map(re.escape, cfgs))) + r")\b")
    out = []
    for f in tracked(root, "*.rs"):
        if f.name == "build.rs" or not f.is_file():
            continue
        text = f.read_text(errors="replace")
        for m in CFG_ATTR.finditer(text):
            got = attr_body(text, m.start())
            if got is None:
                continue
            body, end = got
            # `cfg_attr(<pred>, <attrs>)`: the last top-level comma splits them.
            depth, split = 0, -1
            for k, c in enumerate(body):
                if c == "(":
                    depth += 1
                elif c == ")":
                    depth -= 1
                elif c == "," and depth == 0:
                    split = k
            if split < 0:
                continue
            pred, attrs = body[:split], body[split + 1 :]
            if not re.match(r"\s*ignore\b", attrs):
                continue
            if not word.search(pred):
                continue
            fn = FN.search(text, end)
            if fn:
                line = text.count("\n", 0, m.start()) + 1
                out.append((fn.group(1), str(f.relative_to(root)), line))
    return out


def excluded_names(config: Path) -> set[str]:
    data = tomllib.loads(config.read_text())
    expr = data.get("profile", {}).get("ignored", {}).get("default-filter", "")
    return {n.strip().strip("'\"") for n in TEST_PRED.findall(expr)}


def check(root: Path) -> int:
    config = root / ".config" / "nextest.toml"
    cfgs = build_cfgs(root)
    owned = owned_tests(root, cfgs)
    if not owned:
        print(
            "check-ignored-build-variant-owned: found NO test ignored on a build-script "
            f"cfg ({len(cfgs)} cfg name(s) read from build.rs files). The tree has had "
            "such tests since issue 0393, so the scan itself is broken, not clean.",
            file=sys.stderr,
        )
        return 1
    excluded = excluded_names(config)
    missing = [(n, f, ln) for n, f, ln in owned if not any(e in n for e in excluded)]
    if missing:
        print(
            "check-ignored-build-variant-owned: FAIL. These tests are ignored on a "
            "build-script cfg, so `just test-ignored` runs them in the default build, "
            "where they cannot pass:",
            file=sys.stderr,
        )
        for n, f, ln in missing:
            print(f"  {f}:{ln}  {n}", file=sys.stderr)
        print(
            "Add `test(<name>)` to `[profile.ignored]` default-filter in "
            ".config/nextest.toml, with a comment naming the lane that sets the cfg "
            "and runs it.",
            file=sys.stderr,
        )
        return 1
    print(
        f"check-ignored-build-variant-owned: OK ({len(owned)} test(s) ignored on a "
        "build-script cfg, each excluded from `test-ignored`)"
    )
    return 0


def self_test() -> int:
    # One scratch root for every tree below, removed when it is collected
    # (or at exit).
    scratch = tempfile.TemporaryDirectory(prefix="ignored-owned-")

    def tree(listed: list[str]) -> Path:
        d = Path(tempfile.mkdtemp(dir=scratch.name))
        (d / ".config").mkdir()
        (d / "crate" / "tests").mkdir(parents=True)
        (d / "crate" / "build.rs").write_text(
            'fn main() { println!("cargo::rustc-check-cfg=cfg(knob_x)"); }\n'
        )
        (d / "crate" / "tests" / "t.rs").write_text(
            "#[test]\n"
            "#[cfg_attr(\n    not(all(knob_x, unix)),\n"
            '    ignore = "needs knob_x, not(feature = \\"y\\")"\n)]\n'
            "fn owned_by_lane() {}\n\n"
            '#[test]\n#[cfg_attr(not(feature = "knob_x"), ignore)]\n'
            "fn feature_gated_is_out_of_scope() {}\n\n"
            "#[test]\n#[ignore]\nfn plain_ignore() {}\n"
        )
        filt = " or ".join(f"test({n})" for n in listed) or "test(nothing)"
        (d / ".config" / "nextest.toml").write_text(
            f'[profile.ignored]\ndefault-filter = "not ({filt})"\n'
        )
        subprocess.run(["git", "init", "-q", str(d)], check=True)
        subprocess.run(["git", "-C", str(d), "add", "-A"], check=True)
        return d

    import contextlib
    import io

    def run(d: Path) -> tuple[int, str]:
        buf = io.StringIO()
        with contextlib.redirect_stderr(buf), contextlib.redirect_stdout(io.StringIO()):
            rc = check(d)
        return rc, buf.getvalue()

    ok = True
    rc, err = run(tree([]))
    # Negative control: the owned test is missing from the exclusion.
    if rc != 1 or "owned_by_lane" not in err:
        print(f"self-test: a missing owned test was NOT reported (rc={rc})", file=sys.stderr)
        ok = False
    if "feature_gated_is_out_of_scope" in err or "plain_ignore" in err:
        print("self-test: reported a test outside the rule", file=sys.stderr)
        ok = False
    rc, err = run(tree(["owned_by_lane"]))
    if rc != 0:
        print(f"self-test: a listed owned test still failed (rc={rc}):\n{err}", file=sys.stderr)
        ok = False
    print("check-ignored-build-variant-owned: self-test " + ("OK" if ok else "FAILED"))
    return 0 if ok else 1


if __name__ == "__main__":
    # The self-test runs `git init`; a hook's inherited GIT_DIR must not
    # redirect it into the caller's repository.
    nros_clear_inherited_git_env()
    if "--self-test" in sys.argv[1:]:
        sys.exit(self_test())
    rc = self_test()
    sys.exit(rc or check(ROOT))
