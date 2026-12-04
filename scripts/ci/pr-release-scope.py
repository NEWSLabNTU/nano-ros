#!/usr/bin/env python3
"""#5205 W10 (RFC-0148 D9) -- which fixture rows a pull request touches, and
which of them its PR job can judge.

The release checks that judge build output (`check max-frame`, the identity
and stack budgets) ran first at the cut, so nros12's B62 was five frames that
examples had added days earlier. On a pull request they run over the rows the
pull request touches, and only those.

A row is TOUCHED when:
  * its manifest entry (examples/fixtures.toml, by `id`) is new or changed
    against the base; or
  * a changed path lies under its `dir`.
A changed board package (`packages/boards/<pkg>/`) is reported separately:
no row names its board package, so its rows are the lanes' to judge.

Each touched row is then:
  BUILD    a 32-bit ARM image the hosted CI image can build (cargo or cmake,
           platform in ARM_HOSTED);
  NOT RUN  with the reason and the lane that measures it instead: a Zephyr
           row (the hosted image has no Zephyr SDK; tier 2 / nightly), or a
           host-only platform (max-frame reads 32-bit ARM images only).
More than CAP rows to build means the PR defers to the lanes and says so.
None at all is a green "nothing to check". Never silent.

    pr-release-scope.py [--base REV] [--json]
    pr-release-scope.py --self-test

Output (--json): {"build": [ids], "not_run": [{"id", "why"}], "boards": [pkgs],
"deferred": bool, "reason": str, "identity": {"run": bool, "why": str}}.

THE IDENTITY BUDGET (`just check artifact-identity-budget`) measures ONE row,
the native mixed workspace (its id is read from the budget script, never
spelled here), so it runs on a pull request that touches that row or the
cmake/corrosion wiring its three identity axes come from (IDENTITY_WIRING),
and is otherwise reported "not touched". Max-frame's 32-bit ARM scope does not
apply to it: the row is a host build.
"""
from __future__ import annotations

import importlib.util
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
MANIFEST = "examples/fixtures.toml"
CAP = 6
# Platforms whose fixture image is 32-bit ARM and builds on a hosted runner by
# id (scripts/build/workspace-fixtures-build.sh <platform> <lang> --id <id>).
# NuttX is 32-bit ARM too, but its rows need a NuttX kernel build first.
ARM_HOSTED = {"freertos", "baremetal"}
ARM_LANES_ONLY = {"nuttx": "a NuttX row: it needs a NuttX kernel build, which the PR job does not provision"}
LANES = "tier 2 (run-matrix) and the tier-2 nightly"
MATRIX_RS = "packages/testing/nros-tests/src/matrix.rs"
SCOPE_SH = "scripts/build/scope.sh"


def setup_scopes(root: Path = ROOT) -> dict[str, str]:
    """{fixtures.toml platform token: the `just setup` scope that provisions it}.

    READ from matrix.rs, never hand-listed: the token list (`&["baremetal"]`)
    and `just_module` (`=> "qemu"`) are the vocabulary's own home, and its doc
    says why a workflow must not keep a copy. The provision step ran
    `just setup <token>`, which refused `baremetal` (its module is `qemu`) the
    first time a pull request touched a bare-metal row (run 47182891289)."""
    text = (root / MATRIX_RS).read_text(encoding="utf-8")
    head, sep, tail = text.partition("pub const fn just_module")
    if not sep:
        raise SystemExit(f"pr-release-scope: {MATRIX_RS} has no `just_module`")
    tokens = {v: re.findall(r'"([^"]+)"', t)
              for v, t in re.findall(r"PlatformId::(\w+)\s*=>\s*&\[([^\]]*)\]", head)}
    body = tail.split("\n    }\n", 1)[0]
    module = {}
    for arm, mod in re.findall(r"((?:\|?\s*PlatformId::\w+\s*)+)=>\s*\"([\w-]+)\"", body):
        for v in re.findall(r"PlatformId::(\w+)", arm):
            module[v] = mod
    return {tok: module[v] for v, toks in tokens.items() if v in module for tok in toks}


def scope_platforms(root: Path = ROOT) -> set[str]:
    """The platform scope tokens `just setup` accepts (scope.sh)."""
    m = re.search(r'^_NROS_SCOPE_PLATFORMS="([^"]*)"', (root / SCOPE_SH).read_text(encoding="utf-8"), re.M)
    if not m:
        raise SystemExit(f"pr-release-scope: {SCOPE_SH} names no _NROS_SCOPE_PLATFORMS")
    return set(m.group(1).split())
IDENTITY_SCRIPT = "scripts/check-artifact-identity-budget.sh"
# The files that decide how many times the mixed workspace compiles a crate:
# the corrosion roots (R2), the explicit host --target (R3, in the codegen
# core's _nros_resolve_rust_target), the cargo profile (its third axis), and
# the per-package FFI crate template (R1's copies). The self-test refuses a
# name that left the tree, so a rename cannot silently narrow the scope.
IDENTITY_WIRING = (
    IDENTITY_SCRIPT,
    "cmake/NanoRosCargoProfile.cmake",
    "cmake/NanoRosRootProfiles.cmake",
    "cmake/NanoRosCorrosion.cmake",
    "cmake/NanoRosCorrosionEnv.cmake",
    "cmake/NanoRosRuntimeCrate.cmake",
    "cmake/NanoRosImageCrate.cmake",
    "cmake/NanoRosCodegenCore.cmake",
    "cmake/cpp_ffi_Cargo.toml.in",
)


def identity_row(root: Path = ROOT) -> str:
    """The row the identity budget measures, as its script names it."""
    for line in (root / IDENTITY_SCRIPT).read_text(encoding="utf-8").splitlines():
        if line.startswith("IDENTITY_BUDGET_ROW="):
            return line.split("=", 1)[1].strip().strip('"\'')
    raise SystemExit(f"pr-release-scope: {IDENTITY_SCRIPT} names no IDENTITY_BUDGET_ROW")


def identity_scope(changed: list[str], touched: set[str], row: str) -> dict:
    """Whether this pull request runs the identity budget, and why."""
    wiring = sorted(c for c in changed if c in IDENTITY_WIRING)
    if row in touched:
        return {"run": True, "why": f"the pull request touches row `{row}`"}
    if wiring:
        return {"run": True, "why": "the pull request changes its wiring: " + ", ".join(wiring)}
    return {"run": False, "why": f"not touched: neither row `{row}` nor its cmake/corrosion wiring changed"}


def _fm():
    spec = importlib.util.spec_from_file_location("fm", ROOT / "scripts/build/fixtures-manifest.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def row_key(e: dict) -> str:
    """A row's `id`, or for a single-node row that authors none, its dir plus
    coordinate (47 rows today): the same key at base and head."""
    return e.get("id") or f"{e.get('dir', '?')}@{e.get('platform')},{e.get('lang')},{e.get('rmw', '')}"


def rows(fm, path: str) -> dict[str, dict]:
    return {row_key(e): e for e in fm.load(path) + fm.load_workspace_fixtures(path)}


def classify(e: dict, fm, workspace: bool = True) -> str | None:
    """None to build it here, or why it is not run here."""
    p = e.get("platform", "")
    if fm.row_builder(e) == "west" or p.startswith("zephyr"):
        return f"a Zephyr row: the hosted CI image has no Zephyr SDK; measured by {LANES}"
    if p in ARM_LANES_ONLY:
        return f"{ARM_LANES_ONLY[p]}; measured by {LANES}"
    if p in ARM_HOSTED and not workspace:
        return f"a single-node row: built only by `just build {p}`; measured by {LANES}"
    if p not in ARM_HOSTED:
        return f"platform `{p}` builds no 32-bit ARM image, which is all max-frame reads"
    return None


def raw_rows(text: str) -> tuple[dict[str, dict], dict]:
    """The AUTHORED rows (`[[fixture]]`, `[[workspace_fixture]]`) by key, and
    the tables rows are GENERATED from (`board_example_*`). Compared raw: the
    loader resolves files relative to the manifest's own path, so a base
    manifest read from anywhere else would differ in every row."""
    try:
        import tomllib
    except ModuleNotFoundError:  # Python < 3.11
        import tomli as tomllib  # type: ignore[no-redef]
    d = tomllib.loads(text) if text else {}
    authored = {row_key(e): e for e in d.get("fixture", []) + d.get("workspace_fixture", [])}
    generators = {k: v for k, v in d.items() if k.startswith("board_example")}
    return authored, generators


def scope(changed: list[str], head: dict[str, dict], base: dict[str, dict], fm,
          cap: int = CAP, head_raw=None, base_raw=None, workspace_keys=None,
          id_row: str = "workspace-mixed-native") -> dict:
    """`head`: every loaded row by key. `head_raw`/`base_raw`: `raw_rows` of the
    two manifests; without them `head` and `base` are compared directly."""
    if head_raw is None:
        touched = {i for i, e in head.items() if base.get(i) != e}
    else:
        (ha, hg), (ba, bg) = head_raw, base_raw
        touched = {i for i, e in ha.items() if ba.get(i) != e}
        if hg != bg:  # a generator table moved: every row it generates is new
            touched |= {i for i in head if i not in ha}
    for i, e in head.items():
        d = (e.get("dir") or "").rstrip("/")
        if d and any(c == d or c.startswith(d + "/") for c in changed):
            touched.add(i)
    boards = sorted({c.split("/")[2] for c in changed
                     if c.startswith("packages/boards/") and c.count("/") >= 3})
    build, not_run = [], []
    setup = setup_scopes()
    for i in sorted(touched):
        why = classify(head[i], fm, workspace_keys is None or i in workspace_keys)
        if why:
            not_run.append({"id": i, "why": why})
        else:
            p = head[i]["platform"]
            build.append({"id": i, "platform": p, "lang": head[i]["lang"], "setup": setup[p]})
    out = {"build": build, "not_run": not_run, "boards": boards, "deferred": False, "reason": "",
           "identity": identity_scope(changed, touched, id_row)}
    if len(build) > cap:
        out["deferred"] = True
        out["reason"] = (f"{len(build)} rows to build, over the cap of {cap}: "
                         f"{LANES} judge them instead")
        out["build"] = []
    elif not build:
        out["reason"] = "no touched row builds a 32-bit ARM image here: nothing to check on the PR"
    return out


def git(*a) -> str:
    return subprocess.run(["git", *a], cwd=ROOT, capture_output=True, text=True, check=True).stdout


def history(*a, fetch: bool = False) -> str:
    """A read of history objects, through the bounded helper (issue 2442):
    CI's treeless clones fetch trees and blobs lazily."""
    sys.path.insert(0, str(ROOT / "scripts" / "lib"))
    from git_history import history_git
    return history_git(str(ROOT), *a, fetch=fetch).stdout


def self_test() -> int:
    class FM:
        @staticmethod
        def row_builder(e):
            return e.get("builder", "cargo")
    fm = FM()
    base = {
        "a": {"id": "a", "platform": "freertos", "lang": "rust", "dir": "examples/fr/rust/talker"},
        "b": {"id": "b", "platform": "zephyr", "dir": "examples/z/rust/talker"},
        "c": {"id": "c", "platform": "linux", "dir": "examples/linux/rust/talker"},
        "w": {"id": "w", "platform": "nuttx", "builder": "west", "dir": "examples/x"},
    }
    head = dict(base)
    head["n"] = {"id": "n", "platform": "baremetal", "lang": "rust", "dir": "examples/bm/rust/new"}
    bad = []
    r = scope(["examples/fr/rust/talker/src/main.rs", "examples/z/rust/talker/x"], head, base, fm)
    if [x["id"] for x in r["build"]] != ["a", "n"]:
        bad.append(f"a new row and a row under a changed dir are built ({r['build']})")
    if [x["id"] for x in r["not_run"]] != ["b"] or "Zephyr" not in r["not_run"][0]["why"]:
        bad.append("a Zephyr row is NOT RUN, naming why")
    r = scope(["examples/linux/rust/talker/a"], base, base, fm)
    if r["build"] or "32-bit ARM" not in r["not_run"][0]["why"]:
        bad.append("a host-only row is not built, and says why")
    r = scope(["docs/x.md"], base, base, fm)
    if r["build"] or r["not_run"] or "nothing to check" not in r["reason"]:
        bad.append("a PR that touches no row checks nothing, and says so")
    r = scope(["examples/x/y"], head, base, fm)
    if [x["id"] for x in r["build"]] != ["n"] or r["not_run"][0]["id"] != "w":
        bad.append("a west row is never built here")
    many = {f"r{i}": {"id": f"r{i}", "platform": "freertos", "lang": "c", "dir": f"examples/m{i}"} for i in range(8)}
    r = scope([], many, {}, fm, cap=6)
    if not r["deferred"] or r["build"]:
        bad.append("over the cap defers to the lanes")
    r = scope(["packages/boards/nros-board-x/src/lib.rs"], base, base, fm)
    if r["boards"] != ["nros-board-x"]:
        bad.append("a changed board package is reported")
    nut = {"u": {"id": "u", "platform": "nuttx", "lang": "rust", "dir": "examples/u"},
           "s": {"id": "s", "platform": "freertos", "lang": "rust", "dir": "examples/s"}}
    r = scope(["examples/u/a", "examples/s/a"], nut, nut, fm, workspace_keys={"u"})
    if r["build"] or sorted(x["id"] for x in r["not_run"]) != ["s", "u"]:
        bad.append("a NuttX row and a single-node row are NOT RUN, with why")
    # The identity budget, both ways: its row or its wiring runs it; a
    # FreeRTOS-only change and a docs change do not, and say "not touched".
    mixed = dict(base)
    mixed["m"] = {"id": "m", "platform": "linux", "lang": "mixed", "dir": "examples/workspaces/mixed"}
    r = scope(["examples/workspaces/mixed/src/x.rs"], mixed, mixed, fm, id_row="m")
    if not r["identity"]["run"] or "row `m`" not in r["identity"]["why"]:
        bad.append(f"a change under the identity row runs the identity budget ({r['identity']})")
    r = scope(["cmake/NanoRosCargoProfile.cmake"], mixed, mixed, fm, id_row="m")
    if not r["identity"]["run"] or "NanoRosCargoProfile" not in r["identity"]["why"]:
        bad.append("a change to the budget's cmake wiring runs it")
    r = scope(["examples/fr/rust/talker/src/main.rs"], mixed, mixed, fm, id_row="m")
    if r["identity"]["run"] or "not touched" not in r["identity"]["why"]:
        bad.append("a FreeRTOS-only change does not run the identity budget, and says so")
    r = scope(["docs/x.md"], mixed, mixed, fm, id_row="m")
    if r["identity"]["run"]:
        bad.append("a docs change does not run the identity budget")
    gone = [f for f in IDENTITY_WIRING if not (ROOT / f).exists()]
    if gone:
        bad.append(f"IDENTITY_WIRING names files that are gone: {gone}")
    # Run 47182891289: `just setup baremetal` refused; the scope is `qemu`.
    try:
        su, sp = setup_scopes(), scope_platforms()
        if su.get("baremetal") != "qemu" or su.get("freertos") != "freertos":
            bad.append(f"matrix.rs reads baremetal -> qemu and freertos -> freertos ({su})")
        for plat in sorted(ARM_HOSTED):
            if su.get(plat) not in sp:
                bad.append(f"ARM_HOSTED platform `{plat}` has no `just setup` scope "
                           f"(matrix.rs gives {su.get(plat)!r}; scope.sh accepts {sorted(sp)})")
    except SystemExit as e:
        bad.append(str(e))
    try:
        row = identity_row()
        if row not in rows(_fm(), str(ROOT / MANIFEST)):
            bad.append(f"the identity budget's row `{row}` is not in {MANIFEST}")
    except SystemExit as e:
        bad.append(str(e))
    if bad:
        print("pr-release-scope self-test: FAILED: " + "; ".join(bad), file=sys.stderr)
        return 1
    print("pr-release-scope self-test: OK (14 checks)", file=sys.stderr)
    return 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    if self_test() != 0:
        return 1
    base_rev = argv[argv.index("--base") + 1] if "--base" in argv else "origin/main"
    mb = git("merge-base", base_rev, "HEAD").strip()
    changed = [x for x in history("diff", "--name-only", f"{mb}...HEAD", fetch=True).splitlines() if x]
    changed += [x for x in git("diff", "--name-only", "HEAD").splitlines() if x]
    fm = _fm()
    head = rows(fm, str(ROOT / MANIFEST))
    try:
        base_text = history("show", f"{mb}:{MANIFEST}", fetch=True)
    except Exception:  # noqa: BLE001 -- HistoryUnknown, or no manifest at the base
        base_text = ""  # no manifest at the base: every authored row is new
    ws = {row_key(e) for e in fm.load_workspace_fixtures(str(ROOT / MANIFEST))}
    out = scope(sorted(set(changed)), head, {}, fm, workspace_keys=ws, id_row=identity_row(),
                head_raw=raw_rows((ROOT / MANIFEST).read_text(encoding="utf-8")),
                base_raw=raw_rows(base_text))
    if "--json" in argv:
        print(json.dumps(out, indent=1))
    else:
        print(f"build: {' '.join(x['id'] for x in out['build']) or '-'}")
        for x in out["not_run"]:
            print(f"NOT RUN {x['id']}: {x['why']}")
        for b in out["boards"]:
            print(f"NOT RUN board {b}: no row names its board package; measured by {LANES}")
        if out["reason"]:
            print(out["reason"])
        print(f"identity budget: {'RUN' if out['identity']['run'] else 'NOT RUN'} -- {out['identity']['why']}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
