#!/usr/bin/env python3
"""check-fixture-row-rmw -- a `[[fixture]]` row's coordinate names the backend it links.

Issue 3075. `row_coord()` in `scripts/build/fixtures-manifest.py` gives a row
without `rmw` the coordinate `(platform, lang, "zenoh")`, and that coordinate is
what a lane-scoped fixture BUILD selects on. Three rows linked
`nros-rmw-xrce-cffi` and stated no `rmw`, so `fixtures-build.sh linux rust
xrce` built none of them and seven `large_msg` XRCE cells went red as
`[UNMET PRECONDITION] fixture not built`, while the zenoh lane paid for three
images it never ran. The rule was already written beside the field in
`examples/fixtures.toml` ("naming a DIFFERENT backend and omitting it puts the
row in the wrong lane"); nothing checked it.

WHAT THIS READS, AND WHY NOT `cargo metadata`

The backend a row links is decided by the inputs its build reads, so the gate
reads those, not the row's name or dir (a `-xrce` suffix is a convention):

* a cargo leaf's own dependency edges: a dependency whose path lies under
  `packages/rmw/<backend>/` (or, without a path, whose name is
  `nros-rmw-<backend>...`), counting an optional one only when the leaf's
  default features, plus the row's `features`, enable it. No core crate links
  a concrete backend (phase-248 removed them from `nros`), so the leaf's edge
  is the only cargo edge there is;
* the leaf's `system.toml`: `rmw` of the row's image (`image`, or a west
  row's `west_image`; `[image.<id>]`, then
  `[image_defaults]`, then `[system]`), which the `nros build` road turns into
  the board's backend;
* a west leaf's `prj.conf`: `CONFIG_NROS_RMW_<BACKEND>=y`.

A cmake-built row, and every C / C++ row, passes its `rmw` to the build as
`NROS_RMW`, so a STATED coordinate there is the build's input and agrees by
construction.

A full resolve (`cargo metadata`) was measured on 2026-12-02 in a provisioned
worktree and failed for 6 of 7 sampled rows: a leaf's path deps into its
uncommitted `generated/` tree do not exist before `nros configure`, and the offline
registry is not populated on every host. It also writes a `Cargo.lock` into the
leaf. So it cannot be a fast-line input; the leaf's direct edges are what the
resolver starts from, and they are readable in a bare clone.

OUTCOMES (issue 1043's three)

* FAIL: the row links a backend its coordinate does not name, or states a
  backend its build does not link, or links several and states none.
* NOT VERIFIED: an input this reader cannot interpret (a leaf manifest that
  does not parse, a `workspace = true` edge that could reach a backend, a
  multi-image `system.toml` whose images disagree and a row that names none).
  Recorded in the `nros_check_skip` ledger, never counted as OK.
* OK: everything else. A row that links NO backend (a bare-metal driver probe,
  a CDR round trip) has nothing to disagree with, so it passes as it stands;
  the gate states that it links none rather than inventing a coordinate word
  the matrix cannot model.

Self-tests on every run, including a live mutation of the real manifest: drop
`rmw = "xrce"` from each row that links XRCE and the gate must refuse it.

Run: python3 scripts/check/check-fixture-row-rmw.py [--list]
"""

from __future__ import annotations

import os
import re
import sys
import tempfile

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "scripts" / "lib"))
import check_skip  # noqa: E402
import fixture_rows  # noqa: E402
import system_toml  # noqa: E402

GATE = "fixture-row-rmw"
MANIFEST = REPO / "examples" / "fixtures.toml"
BACKENDS = ("zenoh", "xrce", "cyclonedds", "uorb")
RMW_ROOT = REPO / "packages" / "rmw"
NAME_RE = re.compile(r"^nros-rmw-(zenoh|xrce|cyclonedds|uorb)(?:$|-)")
KCONFIG_RE = re.compile(r"^\s*CONFIG_NROS_RMW_(ZENOH|XRCE|CYCLONEDDS|UORB)\s*=\s*y\s*$", re.M)


# `row_coord()` is THE coordinate computation (issue 0482); borrow it rather
# than re-derive the zenoh default here.
FM = fixture_rows._fixtures_manifest()


def fixture_table(path: Path = MANIFEST) -> list[dict]:
    """The `[[fixture]]` rows, read through the one row reader."""
    return fixture_rows.load_manifest(path).get("fixture", [])


def _rel(p: Path) -> str:
    try:
        return str(p.relative_to(REPO))
    except ValueError:
        return str(p)


class Unreadable(Exception):
    """An input this reader cannot interpret: NOT VERIFIED, never OK."""


def _backend_of_dep(leaf: Path, name: str, spec) -> str | None:
    if isinstance(spec, dict):
        pkg = spec.get("package", name)
        if spec.get("workspace"):
            if NAME_RE.match(pkg):
                raise Unreadable(f"`{name}` is a `workspace = true` edge")
            return None
        if "path" in spec:
            target = (leaf / spec["path"]).resolve()
            try:
                rel = target.relative_to(RMW_ROOT)
            except ValueError:
                return None
            first = rel.parts[0] if rel.parts else ""
            return first if first in BACKENDS else None
        name = pkg
    m = NAME_RE.match(name)
    return m.group(1) if m else None


def _enabled_optionals(manifest: dict, extra: list[str]) -> set[str]:
    """Optional dep names the leaf's default features (+ `extra`) turn on."""
    feats = manifest.get("features", {})
    todo = list(feats.get("default", [])) + list(extra)
    seen: set[str] = set()
    deps: set[str] = set()
    while todo:
        f = todo.pop()
        if f in seen:
            continue
        seen.add(f)
        if f.startswith("dep:"):
            deps.add(f[4:])
            continue
        head = f.split("/", 1)[0].rstrip("?")
        if "/" in f:
            deps.add(head)
        if head in feats:
            todo.extend(feats[head])
        else:
            deps.add(head)
    return deps


def cargo_backends(leaf: Path, extra_features: list[str]) -> set[str] | None:
    p = leaf / "Cargo.toml"
    if not p.is_file():
        return None
    try:
        m = tomllib.loads(p.read_text())
    except tomllib.TOMLDecodeError as e:
        raise Unreadable(f"{_rel(p)} does not parse: {e}")
    tables = [m.get("dependencies", {})]
    tables += [t.get("dependencies", {}) for t in m.get("target", {}).values()]
    on = _enabled_optionals(m, extra_features)
    out: set[str] = set()
    for table in tables:
        for name, spec in table.items():
            if isinstance(spec, dict) and spec.get("optional") and name not in on:
                continue
            b = _backend_of_dep(leaf, name, spec)
            if b:
                out.add(b)
    return out


def system_toml_backends(leaf: Path, image: str | None) -> set[str] | None:
    p = leaf / "system.toml"
    if not p.is_file():
        return None
    try:
        s = system_toml.load(p)
    except Exception as e:  # noqa: BLE001 -- any failure to read is NOT VERIFIED
        raise Unreadable(f"{_rel(p)} does not read: {e}")
    base = s.get("image_defaults", {}).get("rmw") or s.get("system", {}).get("rmw")
    images = s.get("image", {})
    if image is not None:
        r = images.get(image, {}).get("rmw") or base
        return {r} if r else None
    found = {i.get("rmw") or base for i in images.values()} or {base}
    found.discard(None)
    if len(found) > 1:
        raise Unreadable(
            f"{_rel(p)} has images on {sorted(found)} and the row names no `image`"
        )
    return found or None


def prjconf_backends(leaf: Path) -> set[str] | None:
    p = leaf / "prj.conf"
    if not p.is_file():
        return None
    return {m.lower() for m in KCONFIG_RE.findall(p.read_text())} or None


def linked_backends(row: dict, root: Path = REPO) -> tuple[set[str], list[str]]:
    """The backends the row's build links, and the inputs that said so."""
    leaf = root / row["dir"]
    if not leaf.is_dir():
        raise Unreadable(f"`dir` {row['dir']} does not exist")
    linked: set[str] = set()
    said: list[str] = []
    for label, got in (
        ("Cargo.toml", cargo_backends(leaf, list(row.get("features", [])))),
        ("system.toml", system_toml_backends(leaf, row.get("image") or row.get("west_image"))),
        ("prj.conf", prjconf_backends(leaf)),
    ):
        if got:
            linked |= got
            said.append(f"{label}: {','.join(sorted(got))}")
    return linked, said


def verdict(row: dict, root: Path = REPO) -> tuple[str, str]:
    """('ok'|'fail'|'unverified', message) for one `[[fixture]]` row."""
    stated = row.get("rmw")
    coord = FM.row_coord(row)[2]
    where = f"{row['dir']}" + (f" (id {row['id']})" if row.get("id") else "")
    if stated and (row.get("builder") == "cmake" or row.get("lang") in ("c", "cpp")):
        return "ok", f"{where}: `rmw` is the build's NROS_RMW input"
    try:
        linked, said = linked_backends(row, root)
    except Unreadable as e:
        return "unverified", f"{where}: {e}"
    if not linked:
        if stated:
            return "fail", (
                f"{where}: states rmw = \"{stated}\" but no input its build reads "
                f"selects a backend"
            )
        return "ok", f"{where}: links no backend"
    if coord in linked and (stated or len(linked) == 1):
        return "ok", f"{where}: {coord} ({'; '.join(said)})"
    if not stated and len(linked) > 1:
        return "fail", (
            f"{where}: links {sorted(linked)} ({'; '.join(said)}) and states no `rmw`; "
            f"state the backend whose lane builds it"
        )
    want = sorted(linked)[0] if len(linked) == 1 else " or ".join(sorted(linked))
    how = "defaults to" if not stated else "states"
    return "fail", (
        f"{where}: {how} rmw = \"{coord}\" but its build links {sorted(linked)} "
        f"({'; '.join(said)}); write `rmw = \"{want}\"` on the row"
    )


def run(rows: list[dict], root: Path = REPO, show: bool = False):
    fails, unverified = [], []
    for row in rows:
        v, msg = verdict(row, root)
        if show:
            print(f"  {v.upper():10} {msg}")
        if v == "fail":
            fails.append(msg)
        elif v == "unverified":
            unverified.append(msg)
    return fails, unverified


# --------------------------------------------------------------------------
# self-test


def _leaf(root: Path, name: str, cargo: str | None = None, system: str | None = None,
          prj: str | None = None) -> str:
    d = root / name
    d.mkdir(parents=True)
    if cargo is not None:
        (d / "Cargo.toml").write_text(cargo)
    if system is not None:
        (d / "system.toml").write_text(system)
    if prj is not None:
        (d / "prj.conf").write_text(prj)
    return name


def _dep(backend_dir: str) -> str:
    return f'"{RMW_ROOT / backend_dir}"'


def self_test() -> None:
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
        root = Path(t)
        pkg = '[package]\nname = "x"\nversion = "0.0.0"\n'
        xrce = _leaf(root, "xrce", pkg + f"[dependencies]\nb = {{ path = {_dep('xrce/nros-rmw-xrce-cffi')} }}\n")
        zen = _leaf(root, "zen", pkg + f"[dependencies]\nb = {{ path = {_dep('zenoh/nros-rmw-zenoh')} }}\n")
        none = _leaf(root, "none", pkg + '[dependencies]\nsmoltcp = "0.12"\n')
        opt_on = _leaf(root, "opt_on", pkg + f"[features]\ndefault = [\"x\"]\nx = [\"dep:b\"]\n"
                       f"[dependencies]\nb = {{ path = {_dep('xrce/nros-rmw-xrce-cffi')}, optional = true }}\n")
        opt_off = _leaf(root, "opt_off", pkg + f"[features]\nx = [\"dep:b\"]\n"
                        f"[dependencies]\nb = {{ path = {_dep('xrce/nros-rmw-xrce-cffi')}, optional = true }}\n")
        named = _leaf(root, "named", pkg + '[dependencies]\nnros-rmw-cyclonedds = "*"\n')
        bridge = _leaf(root, "bridge", pkg + f"[dependencies]\na = {{ path = {_dep('zenoh/nros-rmw-zenoh')} }}\n"
                       f"b = {{ path = {_dep('xrce/nros-rmw-xrce-cffi')} }}\n")
        sysx = _leaf(root, "sysx", pkg, '[system]\nrmw = "xrce"\n')
        sysimg = _leaf(root, "sysimg", pkg, '[system]\nrmw = "zenoh"\n[image.a]\nboard = "linux"\n'
                       '[image.b]\nboard = "linux"\nrmw = "xrce"\n')
        west = _leaf(root, "west", None, None, "CONFIG_NROS_RMW_XRCE=y\n")
        ws = _leaf(root, "ws", pkg + "[dependencies]\nnros-rmw-xrce-cffi = { workspace = true }\n")
        bad = _leaf(root, "bad", "[package\n")

        def row(d, **kw):
            return dict(platform="linux", lang="rust", dir=d, **kw)

        cases = [
            ("xrce edge, rmw omitted", row(xrce), "fail"),
            ("xrce edge, rmw stated", row(xrce, rmw="xrce"), "ok"),
            ("zenoh edge, rmw omitted (default holds)", row(zen), "ok"),
            ("zenoh edge, rmw stated cyclonedds", row(zen, rmw="cyclonedds"), "fail"),
            ("no backend, rmw omitted", row(none), "ok"),
            ("no backend, rmw stated", row(none, rmw="xrce"), "fail"),
            ("optional xrce on by default", row(opt_on), "fail"),
            ("optional xrce off", row(opt_off), "ok"),
            ("optional xrce on by the row's features", row(opt_off, features=["x"]), "fail"),
            ("backend by crate name", row(named), "fail"),
            ("bridge, rmw omitted", row(bridge), "fail"),
            ("bridge, rmw stated as one it links", row(bridge, rmw="xrce"), "ok"),
            ("system.toml rmw, row omits it", row(sysx), "fail"),
            ("system.toml image override", row(sysimg, image="b"), "fail"),
            ("system.toml image override, stated", row(sysimg, image="b", rmw="xrce"), "ok"),
            ("system.toml images disagree, no image", row(sysimg), "unverified"),
            ("west prj.conf", dict(platform="zephyr", lang="rust", dir=west, builder="west"), "fail"),
            ("workspace edge", row(ws), "unverified"),
            ("manifest does not parse", row(bad), "unverified"),
            ("missing dir", row("gone"), "unverified"),
            ("cmake row, stated", dict(platform="linux", lang="c", dir=none, rmw="xrce"), "ok"),
        ]
        bad_cases = []
        for label, r, want in cases:
            got, msg = verdict(r, root)
            if got != want:
                bad_cases.append(f"{label}: want {want}, got {got} ({msg})")
        if bad_cases:
            raise SystemExit("check-fixture-row-rmw self-test FAILED:\n  " + "\n  ".join(bad_cases))

    # Live mutation: every real row whose build links XRCE alone must be
    # refused once its `rmw` is dropped. A gate that passed this would pass
    # issue 3075 itself. Selected by what the row LINKS, not by what it
    # states, so on a manifest that already lost the line the self-test still
    # has rows to mutate and the real finding below is what gets reported.
    rows = fixture_table()
    mutated = 0
    for r in rows:
        if r.get("builder") == "cmake" or r.get("lang") != "rust":
            continue
        try:
            linked, _ = linked_backends(r)
        except Unreadable:
            continue
        if linked != {"xrce"}:
            continue
        m = dict(r)
        m.pop("rmw", None)
        got, msg = verdict(m)
        if got != "fail":
            raise SystemExit(f"check-fixture-row-rmw self-test FAILED: mutation not refused: {msg}")
        mutated += 1
    if mutated == 0:
        raise SystemExit(
            "check-fixture-row-rmw self-test FAILED: no real XRCE row to mutate "
            "(the live mutation would be vacuous)"
        )
    check_skip.self_test()


def main() -> int:
    self_test()
    show = "--list" in sys.argv[1:]
    rows = fixture_table()
    fails, unverified = run(rows, show=show)
    for f in fails:
        print(f"check-fixture-row-rmw: FAIL {f}", file=sys.stderr)
    if fails:
        print(
            f"check-fixture-row-rmw: {len(fails)} `[[fixture]]` row(s) sit in a lane whose "
            "backend their image does not link (issue 3075). The coordinate is "
            "(platform, lang, rmw) and `rmw` defaults to zenoh in `row_coord()`.",
            file=sys.stderr,
        )
        return 1
    if unverified:
        return check_skip.unverified(GATE, "; ".join(unverified))
    print(f"check-fixture-row-rmw: OK ({len(rows)} `[[fixture]]` rows; each coordinate "
          "names the backend its build links, or the row links none)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
