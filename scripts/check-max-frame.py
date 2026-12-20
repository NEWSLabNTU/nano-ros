#!/usr/bin/env python3
"""`just check max-frame` -- no single stack frame in nano-ros's own code is
over the table's `max_frame` (issue 2815).

One `sub sp` larger than an MPU stack guard (32-64 B) jumps it, so the
overflow writes past the stack with no fault. The Nucleo C talker died that
way through 9 KiB frames, and an an536 Cyclone image through 64 KiB ones
(issue 2818). `max_frame` (4096 B) is therefore a CODE-QUALITY cap, not what a
guard catches; the stack-floor walk is the protection.

There is ONE scanner. The stack-floor walk records every linked frame over the
cap in each build's report (`big_frames`), and this gate reads those reports
over the fixture builds rather than reading frames a second way. It decides
three things the walk does not:

* **Ours.** A C/C++ symbol whose first name is `nros_*` or `zpico_*`, or an
  Itanium-mangled one in a namespace `nros*` or `rclcpp`. A Rust symbol whose
  defining crate (the first crate root in the mangled name, v0 or legacy) is a
  crate under `packages/`. That set is derived from the tracked manifests,
  never listed by hand. Third-party code (zenoh-pico, Cyclone's ddsc, Zephyr,
  libc) is out of scope by construction.
* **Allowed.** A `[[frame_allow]]` row of `config/stack-floors.toml`, matched
  as a substring of the symbol, with its reason.
* **Already known.** `config/max-frame-baseline.json`, which is shrink-only: one
  row per (function, image), schema 3 (issue 3007). A generic function's frame
  is its INSTANTIATION's, and two images instantiate it differently: B48 read
  `install_in_with_launch_params<Talker>` at 8,048 B in the Zephyr sntp talker
  against a row of 7,960 B measured in a FreeRTOS image, as "growth", when the
  code had not moved. Both images are thumbv7m, so keying by target cannot
  tell them apart; the image can. So:
  - a (function, image) the baseline has fails only when that image's frame
    GREW: a real growth on the same image is still a regression;
  - a known function in an image the baseline has no row for is bounded by
    what is already accepted: at or under the function's largest row on ANY
    image it is a NOTE (not yet measured there); over it, it FAILS until
    `--write-baseline --merge` records it, so a new image can never silently
    exceed a size nobody accepted. B48's own case (+88 B over the largest
    row) is such a failure, recorded on purpose;
  - a function no row names is new and fails, whichever image has it.
  "Function" is a FAMILY when a generic of ours is instantiated by a user's
  type (issue 3072): `install_in_with_launch_params<talker_pkg::Talker>` and
  `<listener_pkg::Listener>` are the same nano-ros code, so the key erases the
  user's type arguments (and the consts that came with them), and a family
  keeps the largest size any member has on an image. A new node type at or
  under that size passes; one past it fails, and the message names the
  instance. A type argument of our own crates still tells instances apart.
  A row may be deleted or lowered by hand, which only tightens the gate. Adding
  or raising one goes through `--write-baseline`, which writes it from the
  reports; `--merge` keeps the rows this tree did not see and the larger size
  of those it did, so the baseline can be built one platform family at a time.
  A schema-2 row (one per function, `seen_in` naming one image) reads as that
  image's row.

Only 32-bit ARM fixture images are read (thumbv*, armv7*, armv8r*); RISC-V
waits for the walk to read its frames. A report without `big_frames` predates
this gate and fails, never counted as clean, and so does finding no report at
all: a gate that read nothing would pass on any tree.

  scripts/check-max-frame.py [--write-baseline [--merge]] [--self-test] [--check-allow]

`--check-allow` reads no report. It checks only that every `[[frame_allow]]`
row has a reason and names text a tracked source still holds, and it runs on
the fast line through rule `stack-floor-table` of `just check platform-lint`.
"""
from __future__ import annotations

import functools
import importlib.util
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts" / "lib"))

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib  # type: ignore[no-redef]

BASELINE = ROOT / "config" / "max-frame-baseline.json"
TABLE = ROOT / "config" / "stack-floors.toml"
SCAN_DIRS = ("examples", "packages/testing", "tests")
ARM32 = re.compile(r"^(thumbv|armv7|armv8r)")

_C_OWNED = re.compile(r"^(nros_|zpico_)")
# Itanium: `_ZN` / `_ZNK` (nested, const), `_ZZN` (a local static), `_ZL`
# (internal linkage) and an optional `.constprop.0`-style suffix; the first
# source-name is <len><id>.
_CXX_FIRST = re.compile(r"^_Z(?:Z?NK?|L)?(\d+)")
# Rust v0: a crate root is `C`, an optional `s<base62>_` disambiguator, then
# <len><ident>. Legacy: `_ZN<len><crate>...17h<hash>E`.
_V0_CRATE = re.compile(r"C(?:s[0-9A-Za-z]*_)?(\d+)")


# What a rebuild may change in a symbol without changing the function: a v0 crate
# disambiguator (`Cs<base62>_`), a legacy hash (`17h<16 hex>E`) and LLVM's
# ThinLTO suffix. The baseline keys on the symbol with these removed, or every
# change of flags or toolchain would read as a new frame.
#
# Two more v0 parts move with code that is not the function (B34, run-matrix
# 45533259451, where 9 of 20 "new" frames were baseline rows under another
# spelling):
# - an impl block's index in its module (`Ms<n>_`, `Xs<n>_`): adding an impl
#   block above renames every function after it (`Executor`'s
#   declare_parameter_overridden went `Msl_` -> `Msn_` at the same 8,720 B).
#   One type cannot define a method twice across its inherent impls, nor
#   implement one trait twice, so the index tells nothing apart here;
# - a back-reference (`B<base62>_`), a BYTE offset into the symbol, which
#   moves when anything before its target changes length.
_V0_DISAMBIG = re.compile(r"Cs[0-9A-Za-z]*_")
_V0_IMPL_INDEX = re.compile(r"([MX])s[0-9A-Za-z]*_")
_V0_BACKREF = re.compile(r"B[0-9A-Za-z]*_")
_LEGACY_HASH = re.compile(r"17h[0-9a-f]{16}E$")
_LLVM_SUFFIX = re.compile(r"\.llvm\.\d+$")


class _Unparsed(Exception):
    """A v0 symbol this reader does not follow; its args are then kept as they are."""


_V0_BASIC = set("abcdefhijlmnostuvxyzp")
# The standard library is nobody's USER type: `Result<(), NodeDeclError>` is
# ours, and stays in the key; only a crate that is neither ours nor these is.
_V0_NEUTRAL = frozenset({"core", "alloc", "std"})


class _V0Args:
    """Issue 3072 -- a generic nano-ros owns, instantiated by a USER's type, is one
    function: `install_in_with_launch_params<talker_pkg::Talker>` and
    `<listener_pkg::Listener>` are the same nano-ros code. A reader of the Rust v0
    grammar just deep enough to find each instantiation (`I <path> {arg} E`) whose
    path is defined in one of OUR crates, and to edit, for an instantiation with a
    type argument from a crate that is not ours:
      - that type argument becomes the placeholder type `p`;
      - each const argument becomes the placeholder const `Kp` -- the user's type
        chose those (the node's entity counts), so they are the user's too;
      - a type argument of OUR crates, and every lifetime, stays.
    The standard library's crates count as nobody's (`_V0_NEUTRAL`), and a
    node package of an example or test fixture counts as a user's
    (`node_package_crates`, issue 3134). The instantiating crate after the
    symbol's path (`...E C17action_client_pkg`) always goes (issue 3134). Back-references are followed on the raw symbol; one
    that points at an item still being read (a stored key's `B_`, which
    `stable_name` writes) tells nothing, and counts as ours -- so a stored key
    reads as itself."""

    def __init__(self, sym: str, crates: set[str]):
        self.s, self.crates = sym, crates
        # Issue 3134: a node or entry package of an example or test fixture
        # (`talker_pkg`, `freertos_entry`) is in `packages/` and so in
        # `crates`, but it is a USER of our generics, so its types are erased.
        self.mine = (set(crates) - node_package_crates()) | _V0_NEUTRAL
        self.edits: list[tuple[int, int, str]] = []
        self.active: list[int] = []

    def b62(self, i: int) -> tuple[int, int]:
        s = self.s
        if s[i] == "_":
            return 0, i + 1
        v = 0
        while s[i] != "_":
            c = s[i]
            d = (ord(c) - 48 if c.isdigit() else ord(c) - 87 if c.islower()
                 else ord(c) - 29 if c.isupper() else None)
            if d is None:
                raise _Unparsed(i)
            v, i = v * 62 + d, i + 1
        return v + 1, i + 1

    def undis(self, i: int) -> tuple[str, int]:
        s = self.s
        if s[i] == "u":
            i += 1
        j = i
        while s[j].isdigit():
            j += 1
        if j == i:
            raise _Unparsed(i)
        n, i = int(s[i:j]), j
        if s[i] == "_":
            i += 1
        return s[i:i + n], i + n

    def disamb(self, i: int) -> int:
        return self.b62(i + 1)[1] if self.s[i] == "s" else i

    def backref(self, i: int, kind, rec: bool) -> tuple[int, list[str]]:
        off, end = self.b62(i + 1)
        target = 2 + off
        if target >= i or target in self.active:
            return end, []
        return end, kind(target, False)[1]

    def path(self, i: int, rec: bool) -> tuple[int, list[str]]:
        s, c = self.s, self.s[i]
        if c == "B":
            return self.backref(i, self.path, rec)
        self.active.append(i)
        try:
            if c == "C":
                name, j = self.undis(self.disamb(i + 1))
                return j, [name]
            if c == "M":
                j, a = self.path(self.disamb(i + 1), rec)
                j, b = self.type(j, rec)
                return j, a + b
            if c == "X":
                j, a = self.path(self.disamb(i + 1), rec)
                j, b = self.type(j, rec)
                j, d = self.path(j, rec)
                return j, a + b + d
            if c == "Y":
                j, a = self.type(i + 1, rec)
                j, b = self.path(j, rec)
                return j, a + b
            if c == "N":
                if not s[i + 1].isalpha():
                    raise _Unparsed(i)
                j, a = self.path(i + 2, rec)
                _, j = self.undis(self.disamb(j))
                return j, a
            if c == "I":
                return self.instantiation(i, rec)
            raise _Unparsed(i)
        finally:
            self.active.pop()

    def instantiation(self, i: int, rec: bool) -> tuple[int, list[str]]:
        j, inner = self.path(i + 1, rec)
        args, out = [], list(inner)
        while self.s[j] != "E":
            c = self.s[j]
            if c == "L":
                k, cr = self.b62(j + 1)[1], []
            elif c == "K":
                k, cr = self.const(j + 1, rec)
            else:
                k, cr = self.type(j, rec)
            args.append((j, k, c if c in "LK" else "T", cr))
            out += cr
            j = k
        if rec and inner and inner[0] in self.crates:
            user = any(kind == "T" and any(x not in self.mine for x in cr)
                       for _, _, kind, cr in args)
            for a, b, kind, cr in args if user else ():
                put = ("p" if kind == "T" and any(x not in self.mine for x in cr)
                       else "Kp" if kind == "K" else None)
                if put is not None:
                    self.edits = [e for e in self.edits if not a <= e[0] < b]
                    self.edits.append((a, b, put))
        return j + 1, out

    def const(self, i: int, rec: bool) -> tuple[int, list[str]]:
        s = self.s
        if s[i] == "p":
            return i + 1, []
        if s[i] == "B":
            return self.backref(i, self.const, rec)
        if s[i] not in _V0_BASIC:
            raise _Unparsed(i)
        i += 1
        if s[i] == "n":
            i += 1
        while s[i] != "_":
            if s[i] not in "0123456789abcdef":
                raise _Unparsed(i)
            i += 1
        return i + 1, []

    def type(self, i: int, rec: bool) -> tuple[int, list[str]]:
        s, c = self.s, self.s[i]
        if c in _V0_BASIC:
            return i + 1, []
        if c == "B":
            return self.backref(i, self.type, rec)
        if c == "A":
            j, a = self.type(i + 1, rec)
            j, b = self.const(j, rec)
            return j, a + b
        if c in "SPO":
            return self.type(i + 1, rec)
        if c in "RQ":
            j = self.b62(i + 2)[1] if s[i + 1] == "L" else i + 1
            return self.type(j, rec)
        if c == "T":
            j, out = i + 1, []
            while s[j] != "E":
                j, a = self.type(j, rec)
                out += a
            return j + 1, out
        if c == "F":
            j = self.b62(i + 2)[1] if s[i + 1] == "G" else i + 1
            if s[j] == "U":
                j += 1
            if s[j] == "K":
                j = j + 2 if s[j + 1] == "C" else self.undis(j + 1)[1]
            out = []
            while s[j] != "E":
                j, a = self.type(j, rec)
                out += a
            j, a = self.type(j + 1, rec)
            return j, out + a
        if c == "D":
            j = self.b62(i + 2)[1] if s[i + 1] == "G" else i + 1
            out = []
            while s[j] != "E":
                j, a = self.path(j, rec)
                out += a
                while s[j] == "p":
                    _, j = self.undis(j + 1)
                    j, a = self.type(j, rec)
                    out += a
            if s[j + 1] != "L":
                raise _Unparsed(j)
            return self.b62(j + 2)[1], out
        return self.path(i, rec)

    def erase(self) -> str:
        s = self.s
        if not s.startswith("_R") or s[2:3].isdigit():
            return s
        end, top = self.path(2, True)
        if end < len(s) and s[end] in "CB":
            # The instantiating crate goes whatever it is (issue 3134): it
            # names where a copy was made, never what the frame holds, and a
            # stored key's flattened `B_` there cannot be read back as a crate,
            # so keeping "ours" kept it on the row and dropped it on the
            # measured symbol.
            k, _ = self.path(end, False)
            if top and top[0] in self.crates:
                self.edits.append((end, k, ""))
        for a, b, put in sorted(self.edits, reverse=True):
            s = s[:a] + put + s[b:]
        return s


def erase_foreign_args(sym: str, crates: set[str]) -> str:
    """`sym` with a user's type arguments of OUR generics erased (`_V0Args`);
    unchanged when it is not v0, or not v0 this reader follows."""
    try:
        return _V0Args(sym, crates).erase()
    except (_Unparsed, IndexError, ValueError, RecursionError):
        return sym


def _noise_free(sym: str) -> str:
    """`sym` with what a rebuild may change removed (above)."""
    if sym.startswith("_R"):
        sym = _V0_DISAMBIG.sub("C", sym)
        sym = _V0_IMPL_INDEX.sub(r"\1", sym)
        return _V0_BACKREF.sub("B_", sym)
    return _LEGACY_HASH.sub("E", sym)


def stable_name(sym: str, crates: set[str] | None = None) -> str:
    """The baseline's key for a symbol: idempotent, so a stored key keys the
    same as the symbol it was made from. A user's instantiation of a generic of
    ours keys as its family (issue 3072): every node type's
    `install_in_with_launch_params` is one key, judged by its largest row."""
    sym = _LLVM_SUFFIX.sub("", sym)
    if sym.startswith("_R"):
        sym = erase_foreign_args(sym, owned_crates() if crates is None else crates)
    return _noise_free(sym)


def family_member(sym: str, crates: set[str]) -> str:
    """What tells two members of one key apart for the B34 check in `offenders`:
    the erased symbol with only its back-references normalised (they are byte
    offsets, so an erased argument of another length moves them). Two symbols
    the ERASURE merged agree here; two that only noise removal merged do not."""
    sym = _LLVM_SUFFIX.sub("", sym)
    return _V0_BACKREF.sub("B_", erase_foreign_args(sym, crates)) if sym.startswith("_R") else sym


def image_key(r: dict) -> str:
    """Which build a frame came from, for a message: the image name and the
    report's directory (the rust, c, cpp and mixed workspaces build bringups of
    the same name for the same board).

    On the cargo road the directory is the TARGET DIR's `nros-stack-floor`.
    #6524 moved each cargo image's report one level per image deeper,
    `<target dir>/nros-stack-floor/<triple|host>/<profile>/<bin>`, and the
    key followed it, so all 32 cargo-road rows of the baseline stopped
    matching their images: each frame was judged against its function's
    largest row anywhere, never its own (#6561). The key stops at
    `nros-stack-floor`, as every row is keyed. Two images linked into one
    target dir share a row, as before #6524: the row is the larger frame,
    which judges neither image below its own."""
    where = _cargo_target_dir_key(str(Path(r.get("_path", "?")).parent))
    return f"{r.get('image') or '?'} ({where})"


def _cargo_target_dir_key(where: str) -> str:
    """`where` cut back to its `.../nros-stack-floor` component, when a cargo
    image's per-image directory sits under one; anything else unchanged."""
    cut = where.replace("\\", "/").find("/nros-stack-floor/")
    return where[: cut + len("/nros-stack-floor")] if cut >= 0 else where


@functools.lru_cache(maxsize=None)
def owned_crates() -> frozenset[str]:
    """Every crate under `packages/`, from the tracked manifests: the
    `[lib] name` if it sets one, else the package name with `-` as `_`."""
    out = subprocess.run(["git", "-C", str(ROOT), "ls-files", "packages/**/Cargo.toml",
                          "packages/*/Cargo.toml"], capture_output=True, text=True, check=True)
    crates = set()
    for rel in out.stdout.split():
        try:
            doc = tomllib.loads((ROOT / rel).read_text())
        except (OSError, ValueError):
            continue
        pkg = doc.get("package", {}).get("name")
        if not pkg:
            continue
        crates.add(pkg.replace("-", "_"))
        lib = doc.get("lib", {}).get("name")
        if lib:
            crates.add(lib)
    return frozenset(crates)


_NODE_PACKAGE_DIRS = ("examples", "fixtures", "bins")


@functools.lru_cache(maxsize=1)
def node_package_crates() -> frozenset[str]:
    """Crates of `owned_crates` whose every manifest sits under an `examples/`,
    `fixtures/` or `bins/` directory: a node or entry package of an example or
    a test, i.e. a user of nano-ros's generics (issue 3134). A name a library
    manifest also carries is not one."""
    out = subprocess.run(["git", "-C", str(ROOT), "ls-files", "packages/**/Cargo.toml",
                          "packages/*/Cargo.toml"], capture_output=True, text=True, check=True)
    node, library = set(), set()
    for rel in out.stdout.split():
        try:
            doc = tomllib.loads((ROOT / rel).read_text())
        except (OSError, ValueError):
            continue
        names = {n.replace("-", "_") for n in (doc.get("package", {}).get("name"),
                                                doc.get("lib", {}).get("name")) if n}
        under = any(part in _NODE_PACKAGE_DIRS for part in Path(rel).parts[:-1])
        (node if under else library).update(names)
    return frozenset(node - library)


def _ident_at(sym: str, m: re.Match) -> str:
    n = int(m.group(1))
    return sym[m.end():m.end() + n]


def owner(sym: str, crates: set[str]) -> str | None:
    """Why `sym` is nano-ros's own code, or None when it is not."""
    if _C_OWNED.match(sym):
        return "C name"
    if sym.startswith("_R"):
        m = _V0_CRATE.search(sym)
        if m:
            crate = _ident_at(sym, m)
            return f"crate {crate}" if crate in crates else None
        return None
    m = _CXX_FIRST.match(sym)
    if m:
        first = _ident_at(sym, m)
        if first in crates:
            return f"crate {first}"
        if first == "rclcpp" or first.startswith("nros"):
            return f"C++ namespace {first}"
    return None


# Where each road writes its report: cmake and west under `<build>/nros/stack-floor/`,
# the cargo road under `<target dir>/nros-stack-floor/<triple|host>/<profile>/<bin>/` (#6524),
# keyed by its target dir's `nros-stack-floor` (`image_key`, #6561).
_REPORT_DIRS = ("/nros/stack-floor", "/nros-stack-floor")


def zephyr_root() -> Path | None:
    """The checkout's Zephyr build root, from the one helper that names it: the
    west leaves build there, outside every directory SCAN_DIRS names."""
    out = subprocess.run(["bash", str(ROOT / "scripts" / "lib" / "zephyr-workspace.sh"),
                          "build-root"], capture_output=True, text=True, cwd=ROOT)
    root = Path(out.stdout.strip()) if out.returncode == 0 and out.stdout.strip() else None
    return root.parent.resolve() if root and root.parent.is_dir() else None


def find_reports() -> list[Path]:
    from repo_walk import walk
    tops = [ROOT / d for d in SCAN_DIRS]
    zroot = zephyr_root()
    if zroot:
        tops.append(zroot)
    found = set()
    for top in tops:
        if not top.is_dir():
            continue
        for dirpath, _dirs, files in walk(str(top)):
            d = dirpath.replace("\\", "/")
            if "report.json" in files and any(r in d for r in _REPORT_DIRS):
                found.add(Path(dirpath).resolve() / "report.json")
    return sorted(found)


# B34 -- which reports this run may judge. The check read every report on
# disk, and a self-hosted runner's workspace persists, so the tier-2 run that
# refused (run-matrix 45533259451) judged half its frames from builds tier 2
# never makes (another lane's fixtures, left from an earlier run). The scope
# is MEMBERSHIP, never mtime: an in-lane image that was already current is not
# relinked, so its report is older than the build and still ships. A report is
# RESIDUE only when it is proven to belong to rows outside the lane; anything
# unattributable, or attributed to an in-lane row, is checked (fail closed).
# The rows, their coordinates and roots come from the fixture manifest's own
# functions, the predicate the fixture build and the test resolver use.
STAMP = ROOT / os.environ.get("NROS_FIXTURE_STAMP", "target/nextest/.fixtures-built")
MANIFEST = ROOT / "scripts" / "build" / "fixtures-manifest.py"


def _manifest():
    spec = importlib.util.spec_from_file_location("fixtures_manifest", MANIFEST)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def lane_coords(stamp_text: str | None) -> tuple[set | None, str]:
    """The coordinates the last fixture build covered, from its stamp, or None
    (scope nothing, check every report) with the reason. `lane=all`, or a
    stamp with no `lane=` (pre-0393), means everything."""
    if stamp_text is None:
        return None, (f"no fixture-build stamp at {STAMP.relative_to(ROOT) if STAMP.is_relative_to(ROOT) else STAMP}, "
                      "so no lane is known: every report is checked")
    lane = next((l[5:].strip() for l in stamp_text.splitlines() if l.startswith("lane=")),
                "all")
    coords = {tuple(l[6:].strip().split(",")) for l in stamp_text.splitlines()
              if l.startswith("coord=")}
    if lane == "all" or not coords:
        return None, f"lane `{lane}` names every coordinate: every report is checked"
    return coords, f"lane `{lane}`, {len(coords)} coordinate(s)"


def row_roots(fm, manifest: Path) -> list[tuple[str, dict]]:
    """(root, row) for every buildable row: a cargo/cmake row's artifact root
    (`row_artifact_root`), a west row's build dir under the Zephyr build root,
    spelled as `report_where` spells it (`<zephyr-builds>/<line>/<name>`, the
    line left as `*`)."""
    out = []
    for e in fm.load(str(manifest)) + fm.load_workspace_fixtures(str(manifest)):
        if e.get("skip_build"):
            continue
        if fm.row_builder(e) == "west" or e.get("west_build_name"):
            out.append((f"<zephyr-builds>/*/{fm.west_build_name(e)}", e))
        elif fm.row_artifact_root(e):
            out.append((fm.row_artifact_root(e), e))
    return out


# #6359 -- a report from a road no fixture row builds. `cd <bench> && nros build`
# writes a second report for a leaf a row DOES build, under the leaf's own
# `build/<road>/...` instead of the row's artifact root, from another profile
# (`release` where the row builds `nros-relwithdebinfo`). That image has no
# baseline row, so every frame was judged against the largest row of any
# image, and the profile difference alone read as a regression (#6349's
# large-msg half: 6240 B against a 6232 B row the gate's own build met).
# B34 keeps an UNATTRIBUTABLE report checked, and that stays: this is narrower.
# A report inside a row's leaf (`dir`) but under none of the rows' artifact
# roots was built by a road no lane builds, so no baseline can hold it and the
# only remedy the failure offered (`--write-baseline --merge`) would commit rows
# for somebody's local build. It is reported UNJUDGED through the skip ledger,
# never judged and never silently dropped. A report under no leaf at all, or
# under the Zephyr build root, is not this case and stays checked.
def unbuilt_road(reports: list[dict], roots: list[tuple[str, dict]]
                 ) -> tuple[list[dict], list[dict]]:
    """(the reports kept for judging, the ones a road no fixture row builds wrote)."""
    def under(where: str, root: str) -> bool:
        rp, parts = root.split("/"), where.split("/")
        return len(rp) <= len(parts) and all(a == "*" or a == b for a, b in zip(rp, parts))
    leaves = {e.get("dir", "").rstrip("/") for _, e in roots if e.get("dir")}
    keep, unbuilt = [], []
    for r in reports:
        where = r.get("_path", "")
        in_leaf = not where.startswith(("<", "/")) and any(under(where, d) for d in leaves)
        if in_leaf and not any(under(where, root) for root, _ in roots):
            unbuilt.append(r)
        else:
            keep.append(r)
    return keep, unbuilt


def is_residue(where: str, roots: list[tuple[str, dict]], coords: set, in_coords) -> bool:
    """Whether the report at `where` (as `report_where` spells it) belongs only
    to rows outside `coords`. The longest root containing it decides; no root,
    or any in-lane row at that root, keeps it checked."""
    best, rows = -1, []
    parts = where.split("/")
    for root, e in roots:
        rp = root.split("/")
        if len(rp) > len(parts):
            continue
        if all(a == "*" or a == b for a, b in zip(rp, parts)):
            if len(rp) > best:
                best, rows = len(rp), [e]
            elif len(rp) == best:
                rows.append(e)
    return bool(rows) and not any(in_coords(e, coords) for e in rows)


def scope(reports: list[dict], coords: set | None, roots, in_coords
          ) -> tuple[list[dict], list[dict]]:
    """(the reports this run judges, the residue it skips)."""
    if coords is None:
        return reports, []
    keep, skip = [], []
    for r in reports:
        (skip if is_residue(r.get("_path", ""), roots, coords, in_coords) else keep).append(r)
    return keep, skip


# B55 -- a report whose SOURCE this tree does not hold. B52 attempt 2 (tier 2 on
# newslab-118) failed on three frames in `bins/lifecycle-freertos-mps2`, a bin
# that came in with e22905498c, after the release commit ef0adcd9d2 the run had
# checked out. A later main build had left its report in the runner's persistent
# fixture tree, the bin's rows were not in that commit's manifest, so the report
# was unattributable and kept (fail closed), and the gate judged code the commit
# does not contain. Lane scoping cannot see this: no row names the directory.
#
# The test is the checkout's own index, not a manifest or an mtime. Build output
# sits in gitignored directories inside a tracked leaf (`<leaf>/build/`,
# `<leaf>/target-*/`), so the shallowest ancestor of a live report that holds
# no tracked file is IGNORED. A report under a directory that holds no tracked
# file and is NOT ignored was built from a leaf this tree lacks: residue. A
# report under the Zephyr build root, or outside the checkout, has no source
# directory to ask about, so it stays checked. So does any report whose leaf is
# tracked, which is every report a present fixture can write. The one thing this
# skips that a check should not is an uncommitted new leaf in a developer's own
# tree; CI's checkout holds every committed leaf, so it judges those.
def tracked_dirs(paths: list[str]) -> set[str]:
    """Every directory (checkout-relative, `/`-separated) holding a tracked file."""
    out = set()
    for p in paths:
        parts = p.split("/")[:-1]
        for i in range(1, len(parts) + 1):
            out.add("/".join(parts[:i]))
    return out


def untracked_top(where: str, tracked: set[str]) -> str | None:
    """The shallowest directory on the way to the report at `where` that holds no
    tracked file, or None when the path is not checkout-relative."""
    if where.startswith(("<", "/")):
        return None
    parts = where.split("/")[:-1]
    for i in range(1, len(parts) + 1):
        d = "/".join(parts[:i])
        if d not in tracked:
            return d
    return None


def source_absent(reports: list[dict], tracked: set[str], is_ignored
                  ) -> tuple[list[dict], list[tuple[dict, str]]]:
    """(the reports to go on with, (report, the absent directory) for each whose
    leaf this tree does not hold)."""
    keep, gone = [], []
    for r in reports:
        top = untracked_top(r.get("_path", ""), tracked)
        if top is not None and not is_ignored(top):
            gone.append((r, top))
        else:
            keep.append(r)
    return keep, gone


def git_is_ignored(path: str) -> bool:
    return subprocess.run(["git", "-C", str(ROOT), "check-ignore", "-q", path],
                          capture_output=True).returncode == 0


def git_tracked_dirs() -> set[str]:
    out = subprocess.run(["git", "-C", str(ROOT), "ls-files", "-z", "--", *SCAN_DIRS],
                         capture_output=True, text=True, check=True)
    return tracked_dirs([p for p in out.stdout.split("\0") if p])


def offenders(reports: list[dict], crates: set[str], allow: list[dict],
              inst: dict[tuple[str, str], str] | None = None
              ) -> tuple[dict[tuple[str, str], int], list[str]]:
    """(the nros-owned frames over the cap that no allow row accepts, keyed by
    (the function's stable name, the image): its size there; problems with the
    reports). A key that is a family (issue 3072) holds its largest member's
    size, and `inst`, when given, gets that member's symbol, so a message names
    the instance that grew."""
    seen: dict[tuple[str, str], int] = {}
    problems = []
    for r in reports:
        image = image_key(r)
        if "big_frames" not in r:
            problems.append(f"{r.get('_path', image)}: the report has no `big_frames`, so "
                            "it predates this gate; rebuild the fixture")
            continue
        # B34 -- one image holds each function once, so two DIFFERENT symbols
        # of one image under one key are two functions the key would merge.
        # Refuse, naming both, rather than let one hide the other's frame. Two
        # instances of one generic of ours for two user types are one family
        # (issue 3072), and `family_member` says so.
        names: dict[str, set[str]] = {}
        for fn, n in r["big_frames"]:
            if owner(fn, crates) is None:
                continue
            if any(a["match"] in fn for a in allow):
                continue
            key = stable_name(fn, crates)
            names.setdefault(key, set()).add(family_member(fn, crates))
            if int(n) > seen.get((key, image), 0):
                seen[(key, image)] = int(n)
                if inst is not None:
                    inst[(key, image)] = _LLVM_SUFFIX.sub("", fn)
        for key, raw in sorted(names.items()):
            if len(raw) > 1:
                problems.append(f"{image}: {len(raw)} different functions share the baseline "
                                f"key {key}: {', '.join(sorted(raw))}. The key would merge "
                                "them; make `stable_name` tell them apart")
    return seen, problems


def compare(seen: dict[tuple[str, str], int], baseline: dict[tuple[str, str], int],
            cap: int, inst: dict[tuple[str, str], str] | None = None
            ) -> tuple[list[str], list[str]]:
    """(failures, notes). Issue 3007: a frame is judged against ITS image's row.
    A known function in an image with no row is a note (not yet measured there),
    never a failure; a function no row names fails. A family's message names the
    instance `inst` records for it (issue 3072)."""
    known = {fn for fn, _ in baseline}
    fails, notes = [], []
    for (key, image), n in sorted(seen.items()):
        fn = key
        if inst and inst.get((key, image), key) != key:
            fn = f"{key} (instance {inst[(key, image)]})"
        was = baseline.get((key, image))
        if was is not None:
            if n > was:
                fails.append(f"{image}: {fn}: a {n} B frame, grown from {was} B on this "
                             f"image (over the {cap} B cap)")
        elif key in known:
            other = max(b for (f, _), b in baseline.items() if f == key)
            if n > other:
                fails.append(f"{image}: {fn}: a {n} B frame on an image with no row, over "
                             f"the {other} B this function is accepted at on any image "
                             f"(over the {cap} B cap). If the instantiation is what this "
                             "image needs, record it: --write-baseline --merge")
            else:
                notes.append(f"{image}: {fn}: {n} B, not yet measured on this image "
                             f"(at or under its largest row, {other} B); record it with "
                             "--write-baseline --merge")
        else:
            fails.append(f"{image}: {fn}: a {n} B frame, over the {cap} B cap (new)")
    return fails, notes


def report_where(p: Path, zroot: Path | None) -> str:
    """A report's place, spelled the same on every host: under the Zephyr build
    root (which may sit outside the checkout) relative to that root, else
    relative to the checkout. It names a build in messages and `seen_in`."""
    if zroot and p.is_relative_to(zroot):
        return f"<zephyr-builds>/{p.relative_to(zroot)}"
    return str(p.relative_to(ROOT)) if p.is_relative_to(ROOT) else str(p)


def load_reports(paths: list[Path], zroot: Path | None = None) -> list[dict]:
    out = []
    for p in paths:
        try:
            doc = json.loads(p.read_text())
        except (OSError, ValueError):
            continue
        if not ARM32.match(doc.get("target") or ""):
            continue
        doc["_path"] = report_where(p, zroot)
        out.append(doc)
    return out


# B55's class one table over. A `[[frame_allow]]` row is a symbol SUBSTRING, so
# a row whose name left the tree matches nothing today and is read as inert. It
# is not: it stays an exemption, waiting for any later symbol that happens to
# contain it. The image gate cannot see that, because it only reads frames
# that exist. So the rows are checked against the tracked sources, offline, on
# the fast line (rule `stack-floor-table` of `just check platform-lint`): every row names text some
# tracked source still holds, and gives a reason.
ALLOW_SOURCES = ("packages", "examples")


def stale_allow_rows(allow: list[dict], in_source) -> list[str]:
    """The problems with the `[[frame_allow]]` rows: a missing or empty `match`
    or `reason`, or a `match` that `in_source` finds in no tracked source."""
    out = []
    for i, a in enumerate(allow):
        m, why = (a.get("match") or "").strip(), (a.get("reason") or "").strip()
        if not m:
            out.append(f"[[frame_allow]] row {i + 1}: no `match`")
            continue
        if not why:
            out.append(f"[[frame_allow]] `{m}`: no `reason`")
        if not in_source(m):
            out.append(f"[[frame_allow]] `{m}`: no tracked source under "
                       f"{', '.join(ALLOW_SOURCES)} holds it, so the row exempts no "
                       "frame today and would exempt any later symbol containing it. "
                       "Delete the row, or point it at the symbol it was written for")
    return out


def git_source_holds(text: str) -> bool:
    import git_grep  # issue 1816 -- a failed search is not "no match"
    return git_grep.any_match(["-F", "-e", text, "--", *ALLOW_SOURCES], ROOT)


def baseline_rows(doc: dict) -> dict[tuple[str, str], int]:
    """{(stable function, image): bytes}. Schema 3 rows name their `image`; a
    schema-2 row (one per function) reads as the row of the image its
    `seen_in` names, which is where its size was measured."""
    out: dict[tuple[str, str], int] = {}
    for r in doc.get("frames", []):
        # A row is read through the same key as a measured symbol. Rows the
        # pre-3072 key wrote were re-keyed once (issue 3134), because a key
        # that flattened back-references can corrupt an identifier next to
        # one, which no reader can undo; stable_name is idempotent on every
        # row since. Two rows that now share a key keep the larger size.
        k = (stable_name(r["function"]), r.get("image") or r.get("seen_in", ""))
        out[k] = max(out.get(k, 0), int(r["bytes"]))
    return out


def read_baseline() -> dict[tuple[str, str], int]:
    if not BASELINE.is_file():
        return {}
    return baseline_rows(json.loads(BASELINE.read_text()))


def baseline_doc(rows: dict[tuple[str, str], int]) -> dict:
    return {"schema": 3,
            "about": "issue 2815: the nros-owned stack frames over `max_frame` that exist "
                     "today, one row per (function, image) with that image's size (issue "
                     "3007: a generic function's frame is its instantiation's, so each "
                     "image is judged against its own row), shrink-only. A row may be "
                     "DELETED or LOWERED by hand when its frame shrinks (that only "
                     "tightens the gate); a row is added or raised only by "
                     "`scripts/check-max-frame.py --write-baseline`.",
            "frames": [{"function": f, "image": i, "bytes": n}
                       for (f, i), n in sorted(rows.items())]}


def write_baseline(seen: dict[tuple[str, str], int], merge: bool = False) -> None:
    """Write the baseline from `seen`. With `merge`, rows this tree did not see
    are kept and a row it did see keeps the larger of the two sizes, so a
    baseline can be built one platform family at a time without one family
    lowering a size another needs."""
    rows = dict(seen)
    if merge:
        for k, n in read_baseline().items():
            rows[k] = max(rows.get(k, 0), n)
    BASELINE.write_text(json.dumps(baseline_doc(rows), indent=2) + "\n")


def self_test(quiet: bool = False) -> int:
    crates = {"nros_node", "nros_rmw_cffi"}
    cases = [
        ("_RNvMsh_NtNtCsjR1TXmGj4Tx_9nros_node8executor4spinNtB5_8Executor4pass", True),
        ("_RINvNtNtCs1mC7cpYT4Tw_17compiler_builtins5float3cmp3cmpC3f16EB6_", False),
        ("_ZN9nros_node8executor4pass17h0123456789abcdefE", True),
        ("_ZN19nros_rmw_cyclonedds21service_send_responseEPK13rmw_service_tx15rmw_byte_span_t",
         True),
        ("_ZN19nros_rmw_cycloneddsL24service_take_request_lenEPK13rmw_service_t.constprop.0",
         True),
        ("_ZN6rclcpp4Node17create_wall_timerEv", True),
        ("nros_cpp_publish_raw", True),
        ("zpico_spin_once", True),
        ("dds_write", False),
        ("_z_session_open", False),
        ("_ZN4core3fmt5write17h0123456789abcdefE", False),
    ]
    fails = [s for s, want in cases if (owner(s, crates) is not None) != want]
    reports = [{"image": "a@b", "target": "thumbv7m-none-eabi", "big_frames": [
        ["nros_big", 9000], ["dds_big", 70000], ["nros_bind_subscription_x", 16384]]}]
    allow = [{"match": "bind_subscription", "reason": "user M"}]
    seen, probs = offenders(reports, crates, allow)
    k = "nros_big"
    img = image_key(reports[0])
    if seen != {(k, img): 9000} or probs:
        fails.append("offenders: ours, not third-party, not allowed")
    if not compare(seen, {}, 4096)[0]:
        fails.append("a new frame over the cap fails")
    if compare(seen, {(k, img): 9000}, 4096)[0]:
        fails.append("a frame at its baseline passes")
    if compare(seen, {(k, img): 9500}, 4096)[0]:
        fails.append("a frame that shrank passes")
    if not compare(seen, {(k, img): 8000}, 4096)[0]:
        fails.append("a frame that grew fails")
    # Issue 3007 (B48): a NEW image's bigger instantiation of a known function
    # is not a regression; a growth on the image the row measured still is.
    other = "freertos-talker@mps2 (examples/x/target-freertos/nros-stack-floor)"
    f3, n3 = compare(seen, {(k, other): 9500}, 4096)
    if f3 or not any("not yet measured on this image" in n for n in n3):
        fails.append("a known function on an unmeasured image, at or under its largest "
                     "row, is a note, not a failure")
    f4, _ = compare(seen, {(k, other): 8000}, 4096)
    if not any("no row, over" in f for f in f4):
        fails.append("a known function on an unmeasured image OVER its largest row "
                     "fails until recorded (B48's +88 B shape)")
    if not compare({(k, other): 8100}, {(k, other): 8000}, 4096)[0]:
        fails.append("a growth on the image the row measured still fails")
    if compare({(k, other): 8000, (k, img): 9000},
               {(k, other): 8000, (k, img): 9000}, 4096)[0]:
        fails.append("each image at its own row passes, whatever the other image's size")
    # A schema-2 row reads as its `seen_in` image's row.
    if baseline_rows({"frames": [{"function": k, "bytes": 7, "seen_in": img}]}) != {(k, img): 7}:
        fails.append("a schema-2 row is its seen_in image's row")
    if baseline_rows(baseline_doc({(k, img): 7})) != {(k, img): 7}:
        fails.append("a written schema-3 baseline reads back as written")
    a = "_RNvMsh_NtNtCsjR1TXmGj4Tx_9nros_node8executor4spinNtB5_8Executor4pass"
    b = "_RNvMsh_NtNtCs4xKnRAC4kOP_9nros_node8executor4spinNtB5_8Executor4pass.llvm.123"
    if stable_name(a) != stable_name(b):
        fails.append("a crate disambiguator or LLVM suffix does not change the key")
    # B34 -- an impl block's index and a back-reference move with unrelated
    # code; the function does not.
    if stable_name("_RNvMsl_NtNtC9nros_node8executor4spinNtB5_8Executor28declare_parameter_overridden") \
            != stable_name("_RNvMsn_NtNtC9nros_node8executor4spinNtB6_8Executor28declare_parameter_overridden"):
        fails.append("an impl index or a back-reference does not change the key")
    if stable_name("_RNvMs_NtNtC4nros4spinNtB4_8Executor4pass") == \
            stable_name("_RNvMs_NtNtC4nros4spinNtB4_8Executor5spin2"):
        fails.append("two different functions keep different keys")
    # 243's controls: normalising never hides a NEW frame, and never merges two
    # functions of one image.
    fresh = "_RNvMs3_NtNtC9nros_node8executor4spinNtB5_8Executor20brand_new_big_function"
    s_new, _ = offenders([{"image": "n@b", "big_frames": [[fresh, 6000]]}], crates, allow)
    if not compare(s_new, {(stable_name(a), "n@b (.)"): 9000}, 4096)[0]:
        fails.append("a NEW frame under a fresh name still fails after normalising")
    clash = [{"image": "c@b", "big_frames": [
        ["_RNvMs1_NtC9nros_node4spinNtB2_4Exec3run", 5000],
        ["_RNvMs2_NtC9nros_node4spinNtB3_4Exec3run", 6000]]}]
    _, probs = offenders(clash, crates, allow)
    if not any("different functions share the baseline key" in p for p in probs):
        fails.append("two functions of one image under one key are refused, by name")
    # B34 scoping, both directions. Roots and the lane are given here; the
    # manifest's own `row_in_coords` is the predicate.
    fm = _manifest()
    roots = [("packages/testing/x/target-freertos", {"platform": "freertos", "lang": "rust"}),
             ("<zephyr-builds>/*/build-lc", {"platform": "zephyr-cortex-m", "lang": "c"}),
             ("examples/shared/target", {"platform": "freertos", "lang": "rust"}),
             ("examples/shared/target", {"platform": "nuttx", "lang": "rust"})]
    lane = {("nuttx", "rust", "zenoh"), ("zephyr-cortex-m", "c", "zenoh")}
    big = [[fresh, 6000]]
    stale_out = {"image": "o@b", "_path": "packages/testing/x/target-freertos/nros-stack-floor/report.json",
                 "big_frames": big}
    old_in = {"image": "i@b", "_path": "<zephyr-builds>/3.7/build-lc/nros/stack-floor/report.json",
              "big_frames": big, "_mtime": 0}
    unknown = {"image": "u@b", "_path": "somewhere/else/nros-stack-floor/report.json",
               "big_frames": big}
    shared = {"image": "s@b", "_path": "examples/shared/target/nros-stack-floor/report.json",
              "big_frames": big}
    keep, skip = scope([stale_out, old_in, unknown, shared], lane, roots, fm.row_in_coords)
    if stale_out not in skip:
        fails.append("a report of an out-of-lane row is residue, skipped")
    if old_in not in keep or not compare(offenders([old_in], crates, allow)[0], {}, 4096)[0]:
        fails.append("an in-lane report is checked whatever its age, and fails over the cap")
    if unknown not in keep:
        fails.append("an unattributable report is checked (fail closed)")
    if shared not in keep:
        fails.append("a root shared with an in-lane row is checked")
    if scope([stale_out], None, roots, fm.row_in_coords)[0] != [stale_out]:
        fails.append("with no lane known, every report is checked")
    if lane_coords(None)[0] is not None or lane_coords("lane=all\n")[0] is not None \
            or lane_coords("lane=tier2\ncoord=a,b,c\n")[0] != {("a", "b", "c")}:
        fails.append("the stamp's lane is read: missing or `all` scopes nothing")
    k2 = stable_name(a)
    if stable_name(k2) != k2:
        fails.append("the key is idempotent, so a stored key reads as itself")
    if stable_name("_ZN9nros_node4pass17h0123456789abcdefE") != \
            stable_name("_ZN9nros_node4pass17hfedcba9876543210E"):
        fails.append("a legacy hash does not change the key")
    two = [{"image": "x@b", "_path": p, "big_frames": [["nros_big", n]]}
           for p, n in (("examples/workspaces/c/build/nros/stack-floor/x/report.json", 9000),
                        ("examples/workspaces/cpp/build/nros/stack-floor/x/report.json", 9200))]
    got = offenders(two, crates, allow)[0]
    if sorted(got.values()) != [9000, 9200] or len({i for _, i in got}) != 2:
        fails.append("one row per (function, image): the c and cpp builds keep their own")
    _, probs = offenders([{"image": "old@b"}], crates, allow)
    if not probs:
        fails.append("a report without big_frames is a problem, never clean")
    # B55, both directions: a stale report beside a bin this tree lacks is
    # skipped, a real over-cap frame in a present bin still fails.
    bins = "packages/testing/nros-tests/bins"
    tracked = tracked_dirs([f"{bins}/present/.colcon_workspace", f"{bins}/present/src/a.c",
                            "examples/x/Cargo.toml"])
    ignored = {f"{bins}/present/build", "examples/x/target-freertos"}
    gone_r = {"image": "g@b", "_path": f"{bins}/missing/build/nros/stack-floor/i/report.json",
              "big_frames": big}
    here_r = {"image": "h@b", "_path": f"{bins}/present/build/nros/stack-floor/i/report.json",
              "big_frames": big}
    cargo_r = {"image": "c@b", "_path": "examples/x/target-freertos/nros-stack-floor/report.json",
               "big_frames": big}
    zeph_r = {"image": "z@b", "_path": "<zephyr-builds>/3.7/build-zz/nros/stack-floor/report.json",
              "big_frames": big}
    keep, gone = source_absent([gone_r, here_r, cargo_r, zeph_r], tracked, ignored.__contains__)
    if [g for g, _ in gone] != [gone_r] or gone[0][1] != f"{bins}/missing":
        fails.append("a report under a bin this tree does not hold is residue, named by its directory")
    if here_r not in keep or not compare(offenders([here_r], crates, allow)[0], {}, 4096):
        fails.append("a report in a present bin is checked, and fails over the cap")
    if cargo_r not in keep or zeph_r not in keep:
        fails.append("a present cargo leaf, and the Zephyr build root, stay checked")
    # #6359 -- a report a hand `nros build` left inside a row's leaf, under none
    # of the rows' artifact roots, is unjudged; the row's own report, a report
    # under no leaf and the Zephyr build root's are kept, and the row's own still
    # fails over the cap.
    road_rows = [("pkgs/bench/target", {"dir": "pkgs/bench", "id": "b"}),
                 ("<zephyr-builds>/*/build-zz", {"dir": "examples/z", "id": "z"})]
    stray_r = {"image": "b@x", "_path": "pkgs/bench/build/road/e/target/nros-stack-floor/report.json",
               "big_frames": big}
    row_r = {"image": "b@x", "_path": "pkgs/bench/target/nros-stack-floor/report.json",
             "big_frames": big}
    loose_r = {"image": "u@x", "_path": "elsewhere/nros-stack-floor/report.json", "big_frames": big}
    keep6359, unbuilt6359 = unbuilt_road([stray_r, row_r, loose_r, zeph_r], road_rows)
    if unbuilt6359 != [stray_r]:
        fails.append("a report a road no row builds left inside the row's leaf is unjudged")
    if keep6359 != [row_r, loose_r, zeph_r]:
        fails.append("the row's own report, an unattributable one and the Zephyr root's stay checked")
    if not compare(offenders([row_r], crates, allow)[0], {}, 4096):
        fails.append("the row's own report still fails over the cap")
    if source_absent([gone_r], tracked, lambda _d: True)[0] != [gone_r]:
        fails.append("an ignored untracked directory is build output, not an absent leaf")
    # Allow rows, both directions: a row naming live source passes, one whose
    # name left the tree fails by name, and a row with no reason fails.
    held = {"bind_subscription"}.__contains__
    if stale_allow_rows(allow, held):
        fails.append("an allow row naming live source, with a reason, passes")
    stale = stale_allow_rows([{"match": "retired_trampoline", "reason": "r"}], held)
    if len(stale) != 1 or "retired_trampoline" not in stale[0]:
        fails.append("an allow row naming no tracked source fails, by name")
    if not stale_allow_rows([{"match": "bind_subscription", "reason": " "}], held):
        fails.append("an allow row with no reason fails")
    # Issue 3072 -- real v0 symbols (rustc nightly, `-Csymbol-mangling-version=v0`)
    # of one generic of OURS (`nros`), instantiated by a user crate (`talker_pkg`).
    ours = {"nros"}
    head = "_RINvNtCscjiDBb9dEbZ_4nros12node_runtime29install_in_with_launch_params"
    talker = head + "NtCsdUqn0FKtw8U_10talker_pkg6TalkerKj2_Kj1_Kj0_EB18_"
    listener = head + "NtCsdUqn0FKtw8U_10talker_pkg8ListenerKj2_Kj0_KB1M_EB18_"
    alpha = head + "NtB2_5AlphaKj2_Kj1_Kj0_ECsdUqn0FKtw8U_10talker_pkg"
    beta = head + "NtB2_4BetaKj2_Kj1_Kj0_ECsdUqn0FKtw8U_10talker_pkg"
    wrap = ("_RINvNtCscjiDBb9dEbZ_4nros12node_runtime11out_of_lineINtNtCs9xW7P2vDFDD_4core6"
            "result6ResultuNtB2_4SinkENCNvB2_4call0EB4_")
    if stable_name(talker, ours) != stable_name(listener, ours):
        fails.append("two instances differing only in a user's type (and the consts it "
                     "chose) key alike")
    if stable_name(alpha, ours) == stable_name(beta, ours):
        fails.append("two instances differing in a type of OUR crate keep different keys")
    if "talker_pkg" in stable_name(alpha, ours):
        fails.append("a user crate that only INSTANTIATED our generic leaves the key")
    if "core6result" not in stable_name(wrap, ours):
        fails.append("a standard-library type around ours is nobody's user type, so it stays")
    if any(stable_name(stable_name(s, ours), ours) != stable_name(s, ours)
           for s in (talker, listener, alpha, wrap)):
        fails.append("an erased key is idempotent, so a stored family key reads as itself")
    fam, probs = offenders([{"image": "f@b", "big_frames": [[talker, 7480], [listener, 7952]]}],
                           ours, [], inst := {})
    fk = (stable_name(talker, ours), "f@b (.)")
    if probs or fam != {fk: 7952} or inst.get(fk) != listener:
        fails.append("one image's two instances of a family are one row at the larger size, "
                     "naming that instance, and no B34 clash")
    f5, _ = compare(fam, {fk: 7480}, 4096, inst)
    if not f5 or "8ListenerKj2_" not in f5[0]:
        fails.append("a family's growth fails naming the instance that grew")
    # Issue 3134 -- a row the baseline stored under an older key (back-references
    # flattened to `B_`, nothing erased: `_noise_free` alone) must key as the
    # instance it was measured from does today, after a derived count moved
    # the consts (`Kj2_Kj1_Kj0_` -> `Kj1_KB1G_Kj0_`, real rustc v0, same crates
    # as above), and with the instantiating crate written as `B18_` on the
    # symbol and as `B_` on the row.
    head2 = "_RINvNtCs57YuoYRRu1n_4nros12node_runtime29install_in_with_launch_params"
    was = head2 + "NtCs19JepvHhwMs_10talker_pkg6TalkerKj2_Kj1_Kj0_EB18_"
    now = head2 + "NtCs19JepvHhwMs_10talker_pkg6TalkerKj1_KB1G_Kj0_EB18_"
    row = _noise_free(was)
    if not row.endswith("EB_") or stable_name(row, ours) != stable_name(now, ours):
        fails.append("an old-key row (flattened `B_`, unerased consts) keys as its instance "
                     "measured today, after the consts moved")
    own_inst = head2 + "NtB2_5AlphaKj2_Kj1_Kj0_EB2_"
    if stable_name(_noise_free(own_inst), ours) != stable_name(own_inst, ours) \
            or stable_name(own_inst, ours).endswith("B_"):
        fails.append("the instantiating crate leaves the key even when it is ours, on the "
                     "row and on the symbol alike")
    # A node package of a test fixture shares its name space with ours (it is
    # under `packages/`), but it is a user of our generics: its type erases.
    node_pkgs = node_package_crates()
    if "talker_pkg" not in node_pkgs or "nros" in node_pkgs or "nros_node" in node_pkgs:
        fails.append("a fixture's node package is a user crate; a library crate is not")
    with_fixture = {"nros", "talker_pkg"}
    if stable_name(row, with_fixture) != stable_name(now, with_fixture) \
            or "talker_pkg" in stable_name(now, with_fixture):
        fails.append("an instance over a fixture node package's type keys as the family, "
                     "on the row and on the symbol alike")
    # #6561: a cargo image's per-image report directory keys as its
    # target dir, as every baseline row does; the cmake and west roads' keys
    # are unchanged.
    cargo = {"image": "a@b", "_path": "ex/target-fixtures/x/nros-stack-floor/"
             "thumbv7m-none-eabi/nros-relwithdebinfo/x_entry/report.json"}
    if image_key(cargo) != "a@b (ex/target-fixtures/x/nros-stack-floor)":
        fails.append("a cargo image's per-image report keys as its target dir's row")
    west = {"image": "a@b", "_path": "<zephyr-builds>/3.7/build-x/nros/stack-floor/report.json"}
    if image_key(west) != "a@b (<zephyr-builds>/3.7/build-x/nros/stack-floor)":
        fails.append("a west or cmake report keeps its own directory as its key")
    for f in fails:
        print(f"check-max-frame self-test FAIL: {f}", file=sys.stderr)
    if not quiet or fails:
        print(f"check-max-frame self-test: {len(cases) + 46} checks, {len(fails)} failed")
    return 1 if fails else 0


def main(argv: list[str]) -> int:
    if "--self-test" in argv:
        return self_test()
    # Always, not only behind the flag: a negative control nobody runs decays
    # into a comment.
    if self_test(quiet=True):
        return 1
    table = tomllib.loads(TABLE.read_text())
    if "--check-allow" in argv:
        rows = table.get("frame_allow", [])
        probs = stale_allow_rows(rows, git_source_holds)
        if probs:
            print("check-max-frame --check-allow: FAIL --\n  " + "\n  ".join(probs),
                  file=sys.stderr)
            return 1
        print(f"check-max-frame --check-allow: OK -- {len(rows)} [[frame_allow]] row(s), "
              "each with a reason and naming tracked source")
        return 0
    cap = int(table["max_frame"])
    allow = table.get("frame_allow", [])
    paths = find_reports()
    reports = load_reports(paths, zephyr_root())
    reports, absent = source_absent(reports, git_tracked_dirs(), git_is_ignored)
    for r, d in absent:
        print(f"  skipped (residue, no such leaf in this tree: {d}/): {r.get('_path')}")
    stamp_text = STAMP.read_text() if STAMP.is_file() else None
    coords, why = lane_coords(stamp_text)
    fm = _manifest()
    roots = row_roots(fm, ROOT / fm.DEFAULT_MANIFEST)
    reports, unbuilt = unbuilt_road(reports, roots)
    skip_rc = 0
    if unbuilt:
        import check_skip
        for r in unbuilt:
            print(f"  unjudged (built by a road no fixture row builds): {r.get('_path')}")
        skip_rc = check_skip.unverified(
            "max-frame",
            f"{len(unbuilt)} stack-floor report(s) inside a fixture row's leaf but under none "
            "of the rows' artifact roots (a hand `nros build`?) are not judged: no lane builds "
            "that image, so no baseline row can hold it. Build the row "
            "(`scripts/build/workspace-fixtures-build.sh <platform> <lang> --id <row>`) to "
            "judge the leaf, or delete the stray build dir")
    reports, residue = scope(reports, coords, roots, fm.row_in_coords)
    print(f"check-max-frame: {why}; {len(reports)} report(s) judged, {len(residue)} "
          f"skipped as residue of rows outside the lane, {len(absent)} as residue of "
          "leaves this tree does not hold")
    for r in residue:
        print(f"  skipped (residue): {r.get('_path')}")
    if not reports:
        print("check-max-frame: FAIL -- no 32-bit ARM fixture build has a stack-floor "
              f"report under {', '.join(SCAN_DIRS)} ({len(paths)} report(s) in all). Build "
              "the fixtures first (`just build-test-fixtures`); a gate that read nothing "
              "would pass on any tree.", file=sys.stderr)
        return 1
    inst: dict[tuple[str, str], str] = {}
    seen, problems = offenders(reports, owned_crates(), allow, inst)
    if "--write-baseline" in argv:
        if problems:
            print("check-max-frame: not writing the baseline:\n  " + "\n  ".join(problems),
                  file=sys.stderr)
            return 1
        write_baseline(seen, merge="--merge" in argv)
        print(f"check-max-frame: wrote {BASELINE.relative_to(ROOT)}: {len(seen)} (function, image) row(s) "
              f"over {cap} B from {len(reports)} image report(s)")
        return 0
    grew, notes = compare(seen, read_baseline(), cap, inst)
    fails = problems + grew
    for n in notes:
        print(f"check-max-frame: NOTE {n}")
    if fails:
        print(f"check-max-frame: FAIL -- {len(fails)} frame(s) in nano-ros's own code over "
              f"the {cap} B cap (config/stack-floors.toml `max_frame`):\n  "
              + "\n  ".join(fails)
              + "\nShrink the frame (move a large local off the stack), or, for a frame "
              "whose size is not ours, add a reasoned [[frame_allow]] row. A frame that "
              "shrank needs no change here.", file=sys.stderr)
        return 1
    print(f"check-max-frame: OK -- {len(reports)} 32-bit ARM image report(s), every "
          f"nros-owned frame over {cap} B is at or under its image's baseline row; "
          f"{len(notes)} not yet measured on their image")
    return skip_rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
