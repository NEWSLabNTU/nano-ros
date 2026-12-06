#!/usr/bin/env python3
"""Issues 3146 and 3147 -- only the named edges read `NROS_INTERFACE_SEARCH_PATH`
from the process environment, in every Rust crate under `packages/`.

Every other reader asks for the COMPUTED search path (the workspace's interface
roots, then the user's exported value -- `configure::interface_search_path_for`
in nros-cli-core, handed down as `interface_search_path` to cargo-nano-ros). A
bare environment read drops the workspace's roots: the cargo road's facade,
the west refusal, and cargo-nano-ros' nested-type lookup each did, and each
missed a workspace's own message packages while every other lookup found them.

A read is `env::var(` / `env::var_os(` whose argument is the variable's name, as
a literal or through a `const` that holds it. The edges allowed to read it are
listed below by (file, enclosing function), each with its reason; any other
read fails. Rust sources under `packages/*/src/` are scanned (tracked files
only, `git ls-files`), test modules included; integration tests under `tests/`
are not production readers and may set or inspect the variable.

Why a script gate and not a Rust test: the rule spans two cargo workspaces
(`packages/cli` and the root), and a test lives in ONE crate, so a test in
nros-cli-core was exactly as narrow as the crate it sat in (issue 0196's
shape) -- the guard 3146 added could not see cargo-nano-ros, where 3147's
reader was.

  python3 scripts/check/check-interface-search-path-readers.py
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
from comments import strip_comments  # noqa: E402

VAR = "NROS_INTERFACE_SEARCH_PATH"

# (file, enclosing fn) -> why that function may read the environment.
ALLOWED = {
    ("packages/cli/nros-cli-core/src/cmd/configure.rs", "user_interface_search_path"):
        "THE edge: the user's exported value, read once; every other nros-cli-core "
        "reader takes `interface_search_path_for`, which puts the workspace's roots first",
    ("packages/cli/cargo-nano-ros/src/lib.rs", "load_index_with_fallback"):
        "the environment form of `load_index_with_search_path`, for the codegen "
        "subprocess entry points, whose environment IS the path cmake forwarded "
        "(`nros_codegen_env_prefix`); an in-process caller hands its path instead",
    ("packages/cli/cargo-nano-ros/src/lib.rs", "resolve_interface_package_names"):
        "the environment form of `resolve_interface_package_names_in`, for the same "
        "subprocess entry points; nros-cli-core calls the `_in` form",
    ("packages/cli/nros-cli-core/src/configure_stamp.rs",
     "second_configure_is_a_no_op_without_exported_search_path"):
        "a TEST: it saves the process value to restore it after writing other values, "
        "to prove the stamp reads none of them",
}

# The ENVIRONMENT FORMS: functions that read the variable (or an index built
# from it) for their caller. Calling one from a caller that holds a computed
# path is the same defect one frame up -- issue 3147 was exactly that, a
# generation call carrying `interface_search_path` whose nested-type lookup
# went through `shared_interface_index`. So each is callable only from:
ENV_FORMS = ("load_index_with_fallback", "resolve_interface_package_names",
             "shared_interface_index")
CALLERS = {
    ("packages/cli/cargo-nano-ros/src/lib.rs", "shared_interface_index"):
        "the process-wide index over the environment, for the subprocess entry points",
    ("packages/cli/cargo-nano-ros/src/lib.rs", "interface_index_for"):
        "its `None` branch only: a call that names no path, i.e. a codegen subprocess",
    ("packages/cli/cargo-nano-ros/src/lib.rs", "generate_from_package_xml"):
        "a subprocess entry point (`nros interface generate rust`, cargo's road): no path is handed",
    ("packages/cli/cargo-nano-ros/src/lib.rs", "generate_bindings"):
        "a subprocess entry point: no path is handed",
    ("packages/cli/cargo-nano-ros/src/lib.rs", "resolve_deps_from_package_xml"):
        "a subprocess entry point (cmake's `resolve-deps`, run under the forwarded path)",
    ("packages/cli/cargo-nano-ros/src/lib.rs", "standalone_interface_packages"):
        "its `None` branch only, when the caller handed no `interface_search_path`",
}
CALL = re.compile(r'(?<![A-Za-z0-9_])(?:[A-Za-z0-9_]+::)*(' + "|".join(ENV_FORMS) + r')\s*\(')

CONST = re.compile(r'\bconst\s+([A-Z_][A-Z0-9_]*)\s*:\s*&(?:\'static\s+)?str\s*=\s*"' + VAR + r'"')
FN = re.compile(r'^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+|async\s+|unsafe\s+)*fn\s+([A-Za-z0-9_]+)')


def reads(text: str) -> list[tuple[int, str]]:
    """(line, enclosing fn) of every environment read of the variable in `text`."""
    code = strip_comments(text, "rust")
    names = [re.escape(f'"{VAR}"')] + [re.escape(m.group(1)) for m in CONST.finditer(code)]
    read = re.compile(r'env::var(?:_os)?\(\s*(?:' + "|".join(names) + r')\s*\)')
    lines = code.splitlines()
    out = []
    for n, line in enumerate(lines):
        if not read.search(line):
            continue
        fn = "<top level>"
        for back in range(n, -1, -1):
            m = FN.match(lines[back])
            if m:
                fn = m.group(1)
                break
        out.append((n + 1, fn))
    return out


def calls(text: str) -> list[tuple[int, str, str]]:
    """(line, enclosing fn, callee) of every call of an environment form."""
    code = strip_comments(text, "rust", strings=True)
    lines = code.splitlines()
    out = []
    for n, line in enumerate(lines):
        if FN.match(line):
            continue  # the definition itself
        for m in CALL.finditer(line):
            fn = "<top level>"
            for back in range(n, -1, -1):
                f = FN.match(lines[back])
                if f:
                    fn = f.group(1)
                    break
            out.append((n + 1, fn, m.group(1)))
    return out


def scan(files: dict[str, str]) -> list[str]:
    errs = []
    for path, text in sorted(files.items()):
        for line, fn, callee in calls(text):
            if (path, fn) not in CALLERS:
                errs.append(f"{path}:{line}: `{fn}` calls `{callee}`, the ENVIRONMENT form; hand "
                            "it the computed search path (`load_index_with_search_path`, "
                            "`resolve_interface_package_names_in`, `interface_index_for(Some)`), "
                            f"or, if `{fn}` is a subprocess entry point, list it in CALLERS")
        for line, fn in reads(text):
            if (path, fn) not in ALLOWED:
                errs.append(f"{path}:{line}: `{fn}` reads {VAR} from the process environment; "
                            "take the computed search path instead (nros-cli-core: "
                            "`configure::interface_search_path_for`; cargo-nano-ros: the "
                            "caller's `interface_search_path`), or, if it is a new EDGE, "
                            "list it in ALLOWED with the reason")
    return errs


def tracked() -> dict[str, str]:
    out = subprocess.run(["git", "-C", str(ROOT), "ls-files", "--", "packages/*.rs"],
                         check=True, capture_output=True, text=True).stdout
    files = {}
    for p in out.splitlines():
        if "/src/" not in p or "/third-party/" in p:
            continue
        files[p] = (ROOT / p).read_text(errors="replace")
    return files


def self_test(files: dict[str, str]) -> None:
    lib = "packages/cli/cargo-nano-ros/src/lib.rs"
    real = files[lib]
    assert scan({lib: real}) == [], scan({lib: real})
    # Planted: a NEW reader in cargo-nano-ros' own source text is caught.
    planted = real + '\nfn planted() -> Option<String> {\n    std::env::var("' + VAR + '").ok()\n}\n'
    errs = scan({lib: planted})
    assert len(errs) == 1 and "`planted`" in errs[0], errs
    # Through a const, and with `var_os`.
    via_const = real + ('\nconst PLANTED_VAR: &str = "' + VAR + '";\n'
                        'fn planted2() -> bool {\n    std::env::var_os(PLANTED_VAR).is_some()\n}\n')
    errs = scan({lib: via_const})
    assert len(errs) == 1 and "`planted2`" in errs[0], errs
    # A mention in a comment, or a string that is not a read, is not a read.
    quiet = real + '\n// std::env::var("' + VAR + '")\nfn f() -> &\'static str { "' + VAR + '" }\n'
    assert scan({lib: quiet}) == [], scan({lib: quiet})
    # Issue 3147's shape: a function that holds a path calling the env form.
    via_call = real + '\nfn planted3() -> bool {\n    shared_interface_index().is_some()\n}\n'
    errs = scan({lib: via_call})
    assert len(errs) == 1 and "`planted3`" in errs[0] and "shared_interface_index" in errs[0], errs
    # An allowed function moved into another file is not allowed there.
    other = "packages/cli/rosidl-bindgen/src/x.rs"
    moved = 'pub fn load_index_with_fallback() {\n    let _ = std::env::var("' + VAR + '");\n}\n'
    assert len(scan({other: moved})) == 1, scan({other: moved})


def main() -> int:
    files = tracked()
    try:
        self_test(files)
    except AssertionError as e:
        print(f"check-interface-search-path-readers self-test: FAILED -- {e}", file=sys.stderr)
        return 1
    errs = scan(files)
    if errs:
        print("check-interface-search-path-readers: FAILED", file=sys.stderr)
        for e in errs:
            print(f"  {e}", file=sys.stderr)
        return 1
    seen = sum(len(reads(t)) for t in files.values())
    print(f"check-interface-search-path-readers: OK ({len(files)} Rust source(s) under packages/, "
          f"{seen} environment read(s), all at the {len(ALLOWED)} named edges; environment-form calls only from the {len(CALLERS)} named callers; self-test 5 cases)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
