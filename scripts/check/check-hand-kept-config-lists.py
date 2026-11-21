#!/usr/bin/env python3
"""check-hand-kept-config-lists -- no configuration name lives in a hand-kept list
(RFC-0140 D7, D13 G4; phase-581 W9).

Four places held configuration names that no registry row knew about. Each
entry of each is now a registry row or an entry of
`packages/tooling/nros-knob-catalog/config-exemptions.toml`, which carries the
reason it is not a row:

  kconfig    every `config` / `menuconfig` / named `choice` in zephyr/Kconfig
             and integrations/nuttx/Kconfig outside a generated block (the knob
             registry's, the RMW choice members', the statement symbols'). A row is never an excuse
             here: a registry knob's definition is rendered INTO the knob block
             (`just check zephyr-kconfig-knobs` refuses one outside it), so a
             hand definition outside the blocks is an exemption or nothing.
  tenant     every field of a typed tenant struct reached from `Knobs` in
             nros-platform-config (`#[serde(flatten)]` and `from` honoured): its
             `[knobs]` path must be a ladder row's `toml` key, and its struct
             must be one tenants.rs GENERATES from those rows. A tenant struct
             written by hand in platform_config.rs is a hand-kept list however
             its fields are spelled (phase-581 W9 generated the last ones).
  cmake      every `set(NROS_* ... CACHE <type> ...)` with a type other than
             INTERNAL, and every `option(NROS_* ...)`, in a tracked *.cmake or
             CMakeLists.txt outside third-party/: the name must be a registry
             spelling (a knob's build env or cmake override, a statement's
             carrier, an env row) or a resource variable of nros-sdk-index.toml.
  build-env  every literal `rerun-if-env-changed=<NAME>` in a tracked build.rs
             outside packages/cli/ whose name is nano-ros-shaped (NROS_,
             ZPICO_, XRCE_, CYCLONE): a live or retired registry spelling, or a
             resource variable.

An exemption has a non-empty reason, and names something that is still there
(a stale entry fails, so the file only describes the tree). `[[pending]]`
entries are names W9 has classified as rows but not yet folded; they carry a
reason too, their count is the file's `pending_entries`, and that number only
goes down. A self-test plants a hand `config NROS_X` outside the knob block and
a new typed tenant field, and requires both to be named.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lib"))
import config_names as cn  # noqa: E402
import knob_registry as kr  # noqa: E402

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

REPO = cn.REPO
EXEMPTIONS = REPO / "packages/tooling/nros-knob-catalog/config-exemptions.toml"
KCONFIG_FILES = ("zephyr/Kconfig", "integrations/nuttx/Kconfig")
PLATFORM_CONFIG = "packages/tooling/nros-platform-config/src/platform_config.rs"
# The typed tenants, GENERATED from the registry's ladder rows (phase-581 W9).
TENANTS = "packages/tooling/nros-platform-config/src/tenants.rs"
LISTS = ("kconfig", "tenant", "cmake", "build-env", "read")
# `read` entries are `check-config-reads-through-registry`'s (RFC-0140 G3, phase-581
# W15): a name an environment read names. That gate holds them to the tree; this
# one collects nothing for that list, so it skips their staleness.
OTHER_GATES_LISTS = ("read",)
# The generated blocks of a Kconfig file: (begin marker, end marker).
BLOCKS = (("# >>> knob registry >>>", "# <<< knob registry <<<"),
          ("# >>> rmw choice members >>>", "# <<< rmw choice members <<<"),
          ("# >>> statement symbols >>>", "# <<< statement symbols <<<"))
# Fields of `Knobs` that are not tenants: the generic row map and its open
# backend map.
NOT_TENANTS = {"registry", "backends"}
BUILD_ENV_SHAPE = re.compile(r"^(NROS_|ZPICO_|XRCE_|CYCLONE)")


def git_files(*patterns):
    out = subprocess.run(["git", "-C", str(REPO), "ls-files", "--", *patterns],
                         capture_output=True, text=True, check=True).stdout.split()
    return [f for f in out if not f.startswith("third-party/") and "/third-party/" not in f]


# --- the four lists ---------------------------------------------------------------

def kconfig_entries(text, where):
    """[(name, where:line)] of every hand `config`/`menuconfig`/named `choice`
    outside the generated blocks. `name` is `CONFIG_<SYMBOL>`."""
    out, inside = [], None
    for i, line in enumerate(text.splitlines(), 1):
        s = line.strip()
        if inside is None:
            for b, e in BLOCKS:
                if s == b:
                    inside = e
            if inside is not None:
                continue
        elif s == inside:
            inside = None
            continue
        if inside is not None:
            continue
        m = re.match(r"^\s*(?:menuconfig|config|choice)\s+([A-Za-z0-9_]+)\s*$", line)
        if m:
            out.append(("CONFIG_" + m.group(1), f"{where}:{i}"))
    return out


def _struct_fields(text):
    """{struct name: [(field, type, flatten, rename)]} of every `pub struct`."""
    out, froms = {}, {}
    for m in re.finditer(r"((?:^#\[[^\n]*\]\n)*)(?:pub )?struct (\w+)\s*\{(.*?)\n\}", text, re.S | re.M):
        fm = re.search(r'#\[serde\([^\]]*\bfrom\s*=\s*"(\w+)"', m.group(1))
        if fm:
            froms[m.group(2)] = fm.group(1)
        fields, attrs = [], []
        for line in m.group(3).splitlines():
            s = line.strip()
            if s.startswith("#["):
                attrs.append(s)
                continue
            f = re.match(r"^(?:pub )?(\w+):\s*([^,]+),?$", s)
            if f:
                joined = " ".join(attrs)
                rename = re.search(r'rename\s*=\s*"([^"]+)"', joined)
                fields.append((f.group(1), f.group(2).strip(), "flatten" in joined,
                               rename.group(1) if rename else None))
                attrs = []
            elif s and not s.startswith("//"):
                attrs = []
        out[m.group(2)] = fields
    # `#[serde(from = "Y")]`: the table as written is Y's, so Y's fields are
    # what a `[knobs]` file spells.
    for name, src in froms.items():
        if src in out:
            out[name] = out[src]
    return out


def tenant_fields(text, where=PLATFORM_CONFIG, generated=""):
    """[(`<tenant>.<field>` path, where)] of every typed leaf field reached from
    `Knobs`, with `#[serde(flatten)]` read as no path segment. `generated` is
    the generated tenants' source: a field of a struct defined THERE is a
    row's by construction (`where` names the generated file); one defined in
    `text` is hand-written (`where` carries `HAND`)."""
    gen = _struct_fields(generated) if generated else {}
    hand = _struct_fields(text)
    structs = {**gen, **hand}
    out = []

    def walk(name, prefix, seen):
        for field, ty, flatten, rename in structs.get(name, []):
            word = rename or field
            path = prefix if flatten else (prefix + [word])
            inner = re.sub(r"^Option<(.*)>$", r"\1", ty)
            if inner in structs and inner not in seen:
                walk(inner, path, seen | {inner})
            elif name in hand:
                out.append((".".join(path), f"{where} ({name}.{field}) HAND"))
            else:
                out.append((".".join(path), f"{TENANTS} ({name}.{field})"))

    for field, ty, flatten, rename in structs.get("Knobs", []):
        if field in NOT_TENANTS or ty not in structs:
            continue
        walk(ty, [] if flatten else [rename or field], {ty})
    return out


def _strip_cmake_comments(text):
    return "\n".join(re.sub(r"(^|\s)#.*$", r"\1", line) for line in text.splitlines())


def cmake_entries(text, where):
    """[(name, where)] of every non-INTERNAL `set(NROS_* ... CACHE <type>` and
    every `option(NROS_*`."""
    t = _strip_cmake_comments(text)
    out = []
    for m in re.finditer(r"\bset\(\s*(NROS_[A-Z0-9_]+)\b([^()]*?)\bCACHE\s+([A-Z]+)", t, re.S):
        if m.group(3) != "INTERNAL":
            out.append((m.group(1), where))
    for m in re.finditer(r"\boption\(\s*(NROS_[A-Z0-9_]+)\b", t):
        out.append((m.group(1), where))
    return out


def build_env_entries(text, where):
    out = []
    for m in re.finditer(r"rerun-if-env-changed=([A-Z][A-Z0-9_]*)", text):
        if BUILD_ENV_SHAPE.match(m.group(1)):
            out.append((m.group(1), where))
    return out


# --- what counts as a row ---------------------------------------------------------

def row_names(reg):
    """(tenant keys, names a cmake/build-env entry may be): the ladder rows'
    `toml` keys; every live and retired spelling of every row, the cmake
    overrides, and the resource variables."""
    tenant = {k["toml"] for k in reg["knob"] if k.get("toml")}
    names = {s for s, _ in kr.spellings((reg["knob"], reg["statement"], reg["env"],
                                         reg.get("kconfig", [])))}
    names |= {"NROS_OVERRIDE_" + k["id"] for k in reg["knob"]}
    names |= set(cn.resource_vars())
    return tenant, names


def collect():
    """{list: [(name, where)]} over the tree."""
    found = {k: [] for k in LISTS}
    for f in KCONFIG_FILES:
        found["kconfig"] += kconfig_entries((REPO / f).read_text(), f)
    found["tenant"] = tenant_fields((REPO / PLATFORM_CONFIG).read_text(),
                                    generated=(REPO / TENANTS).read_text())
    for f in git_files("*.cmake", "CMakeLists.txt", "*/CMakeLists.txt"):
        p = REPO / f
        if p.is_file():
            found["cmake"] += cmake_entries(p.read_text(errors="replace"), f)
    for f in git_files("build.rs", "*/build.rs"):
        if f.startswith("packages/cli/"):
            continue
        p = REPO / f
        if p.is_file():
            found["build-env"] += build_env_entries(p.read_text(errors="replace"), f)
    return found


def load_exemptions(path=EXEMPTIONS, text=None):
    doc = tomllib.loads(text if text is not None else path.read_text())
    problems = []
    entries = {}
    for kind in ("exempt", "pending"):
        for i, e in enumerate(doc.get(kind, [])):
            where = f"[[{kind}]] #{i + 1} ({e.get('name', '?')})"
            if e.get("list") not in LISTS:
                problems.append(f"{where}: `list` is one of {list(LISTS)}")
                continue
            if not isinstance(e.get("reason"), str) or not e["reason"].strip():
                problems.append(f"{where}: an entry with an empty reason fails -- say why "
                                "it is not a registry row")
            k = (e["list"], e.get("name"))
            if k in entries:
                problems.append(f"{where}: `{k[1]}` ({k[0]}) is listed twice")
            entries[k] = kind
    n_pending = sum(1 for v in entries.values() if v == "pending")
    if doc.get("pending_entries") != n_pending:
        problems.append(f"`pending_entries = {doc.get('pending_entries')}` but the file holds "
                        f"{n_pending} [[pending]] entries; the number only goes down, so lower "
                        "it with every fold (a new name is a row or an exemption, never pending)")
    # phase-581 W9 ended at zero (RFC-0140 G4): the table stays so a later
    # campaign can classify before it folds, but the ceiling is now 0.
    if n_pending or doc.get("pending_entries", 0) != 0:
        problems.append(f"{n_pending} [[pending]] entries: the count reached zero with "
                        "phase-581 W9 and stays there -- fold the name into a row or "
                        "exempt it with a reason")
    return entries, problems


def judge(found, entries, tenant_keys, names):
    """Sentences for every entry that is neither a row nor listed, and every
    listed entry that names nothing."""
    problems = []
    present = set()
    for lst, items in found.items():
        for name, where in items:
            present.add((lst, name))
            if (lst, name) in entries:
                continue
            if lst == "tenant" and name in tenant_keys and not where.endswith(" HAND"):
                continue
            if lst in ("cmake", "build-env") and name in names:
                continue
            what = {
                "kconfig": f"hand Kconfig entry `{name}`: fold it into a registry row "
                           "(its definition is then rendered into the knob block)",
                "tenant": (f"typed tenant field `[knobs] {name}` is written by hand: "
                           "tenants.rs generates every tenant from its ladder rows -- "
                           "add the row (`ladder = true`) and delete the struct")
                if where.endswith(" HAND") else
                f"typed tenant field `[knobs] {name}`: no ladder row has this "
                "`toml` key -- add the row (`ladder = true`)",
                "cmake": f"cmake cache entry / option `{name}`: no registry row or resource "
                         "variable spells it",
                "build-env": f"build-script read `rerun-if-env-changed={name}`: no registry row "
                             "or resource variable spells it",
            }[lst]
            problems.append(f"  {where}: {what}, or list it in "
                            f"{EXEMPTIONS.relative_to(REPO)} with the reason it is not one")
    for (lst, name), kind in sorted(entries.items()):
        if lst in OTHER_GATES_LISTS:
            continue
        if (lst, name) not in present:
            problems.append(f"  {EXEMPTIONS.relative_to(REPO)}: [[{kind}]] `{name}` ({lst}) "
                            "names nothing in the tree any more -- delete the entry")
    return problems


# --- self-test ---------------------------------------------------------------------

def self_test(found, entries, tenant_keys, names):
    kz = (REPO / "zephyr/Kconfig").read_text()
    planted = kz.replace("# >>> knob registry >>>",
                         "config NROS_SELFTEST_PLANTED\n    int \"x\"\n\n# >>> knob registry >>>", 1)
    pc = (REPO / PLATFORM_CONFIG).read_text()
    gen = (REPO / TENANTS).read_text()
    # A hand tenant struct reached from `Knobs` -- even one whose field IS a
    # row's key (`executor.max_cbs`) -- is named; a generated one is not.
    pc_planted = re.sub(r"(pub struct Knobs\s*\{)",
                        r"\1\n    pub selftest: SelftestKnobs,", pc, count=1)
    assert pc_planted != pc, "self-test: Knobs not found to plant a tenant in"
    pc_planted += ("\npub struct SelftestKnobs {\n    pub selftest_planted: Option<usize>,\n}\n"
                   "pub struct ExecutorKnobs {\n    pub max_cbs: Option<usize>,\n}\n")
    f2 = dict(found)
    f2["kconfig"] = [x for x in found["kconfig"] if not x[1].startswith("zephyr/Kconfig")] \
        + kconfig_entries(planted, "zephyr/Kconfig")
    f2["tenant"] = tenant_fields(pc_planted, generated=gen)
    out = "\n".join(judge(f2, entries, tenant_keys, names))
    for want in ("`CONFIG_NROS_SELFTEST_PLANTED`", "`[knobs] selftest.selftest_planted`",
                 "`[knobs] executor.max_cbs` is written by hand"):
        assert want in out, f"self-test: the planted {want} was not named:\n{out}"
    # A planted entry inside the knob block is the knob gate's business, not this one's.
    inside = kz.replace("# <<< knob registry <<<",
                        "config NROS_SELFTEST_INSIDE\n    int\n\n# <<< knob registry <<<", 1)
    assert not any("SELFTEST_INSIDE" in n for n, _ in kconfig_entries(inside, "z")), \
        "self-test: an entry inside the generated block was counted"
    # flatten: a flattened struct's fields take no path segment.
    flat = ("pub struct Knobs {\n    #[serde(flatten)]\n    pub a: AKnobs,\n"
            "    pub b: BKnobs,\n}\npub struct AKnobs {\n    pub x: Option<u8>,\n}\n"
            "pub struct BKnobs {\n    #[serde(flatten)]\n    pub w: AKnobs,\n"
            "    pub y: Option<u8>,\n}\n")
    paths = sorted(p for p, _ in tenant_fields(flat, "t"))
    assert paths == ["b.x", "b.y", "x"], f"self-test: flatten read wrong: {paths}"
    # An empty reason fails; a stale entry fails; the pending count is held.
    _, probs = load_exemptions(text='pending_entries = 0\n[[exempt]]\nlist = "kconfig"\n'
                                    'name = "CONFIG_NROS"\nreason = " "\n')
    assert any("empty reason" in p for p in probs), probs
    _, probs = load_exemptions(text='pending_entries = 2\n[[pending]]\nlist = "cmake"\n'
                                    'name = "NROS_X"\nreason = "y"\n')
    assert any("pending_entries = 2" in p for p in probs), probs
    _, probs = load_exemptions(text='pending_entries = 1\n[[pending]]\nlist = "cmake"\n'
                                    'name = "NROS_X"\nreason = "y"\n')
    assert any("reached zero" in p for p in probs), probs
    stale = judge({k: [] for k in LISTS}, {("cmake", "NROS_GONE"): "exempt"}, set(), set())
    assert any("NROS_GONE" in p and "names nothing" in p for p in stale), stale
    # cmake: INTERNAL is plumbing by construction, a typed cache entry is not.
    got = cmake_entries('set(NROS_A 1 CACHE INTERNAL "")\nset(NROS_B 1 CACHE BOOL "x")\n'
                        '# option(NROS_C "x")\noption(NROS_D "x" OFF)\n', "t")
    assert [n for n, _ in got] == ["NROS_B", "NROS_D"], got


def main():
    entries, problems = load_exemptions()
    reg = kr.registry()
    tenant_keys, names = row_names(reg)
    found = collect()
    try:
        self_test(found, entries, tenant_keys, names)
    except AssertionError as e:
        print(f"check-hand-kept-config-lists: SELF-TEST FAILED: {e}", file=sys.stderr)
        return 1
    problems = [f"  {p}" for p in problems] + judge(found, entries, tenant_keys, names)
    if problems:
        print("check-hand-kept-config-lists: FAILED (RFC-0140 D7/G4: every configuration "
              "name is a registry row or an exemption with a reason)", file=sys.stderr)
        print("\n".join(problems), file=sys.stderr)
        return 1
    n_hand = sum(1 for _, w in found["tenant"] if w.endswith(" HAND"))
    counts = ", ".join(f"{len(v)} {k}" + (f" ({n_hand} hand-written)" if k == "tenant" else "")
                       for k, v in found.items())
    n_ex = sum(1 for v in entries.values() if v == "exempt")
    n_pe = sum(1 for v in entries.values() if v == "pending")
    print(f"check-hand-kept-config-lists: OK ({counts}; "
          f"{n_ex} exempt, {n_pe} pending; self-test planted a hand Kconfig entry, a "
          "typed field and a hand tenant struct, all named)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
