#!/usr/bin/env python3
"""The fast lane is DERIVED from the recipes; only its exceptions are authored.

WHY THERE IS NO LONGER A `fast-serial:` REGISTRY
------------------------------------------------
`just/check.just` names every gate twice: once as a recipe, and once as a
dependency of the lane that runs it. That second name is the shape issues
0883/0884 are about — a line EVERY pull request appends to.

The first fix was to make the list one-name-per-line and sorted, on the
reasoning that two gates with different names then land at different lines.
Measured on 2026-09-05, that is only true when the names are far enough apart.
Two ADJACENT names insert at the SAME base line, git has no unchanged line
between them to anchor on, and it conflicts with certainty. PR #472 hit exactly
that: `codegen-stamp-inputs` against main's `codegen-tool-reconfigure`, one
hunk, three lines. And names are not independent — related work produces
related names (`codegen-*`, `xrce-*`, `zenoh-*`), so sorting turns name
correlation directly into position correlation.

No merge driver can fix it. 0884 established that GitHub rebases queue entries
SERVER-SIDE, where `.gitattributes` drivers do not run; the fix that reached the
queue for `open.md` was to stop committing the shared line at all. The same
answer applies here, and this file is it:

    a recipe in `just/check.just` is a FAST-LANE GATE unless it carries
    `[metadata("tier", "build")]` (it needs something built) or
    `[metadata("tier", "exempt", "<why>")]` (in no lane, with a reason), or
    declares parameters (a gate is invoked as `just check <name>` with no
    arguments, so a recipe that requires one cannot be one).

Adding a gate is now writing its recipe. Nothing shared is touched, so two
authors adding gates cannot collide on a registry that no longer exists.

WHAT THIS BUYS BEYOND THE MERGE QUEUE
-------------------------------------
Issue 1071: PR #431 deleted four gates by dropping their registry lines and
`check-gate-lists` stayed green, because it verified the list's SHAPE and never
its size. There is no fast-lane registry line to drop now. A fast gate can only
leave the lane by having its RECIPE deleted, which is visible in review, and
which a name-set ratchet over `gate_names()` catches outright.

The polarity flip also inverts the failure mode. Forgetting the registry line
used to mean the gate NEVER RAN — silent, and the repo's most-repeated defect
(issue 0196's class). Forgetting to exempt a new recipe now means it runs on the
fast lane, which is loud and lands on the author's own pull request.

phase-543 W6 finished the inversion: the build tier and the exemptions moved
from the `build-serial:` list and `.config/gate-lane-exempt.txt` onto the
recipes, as `tier` metadata read through `just --dump`. No authored list of
gates is left anywhere.

FOR A NAME-SET RATCHET
----------------------
`gate_names()` returns the full sorted set (fast + build). A baseline file of
names that may only grow compares against that one call — the same interface a
registry-parsing ratchet had, minus the registry.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
JUSTFILE = REPO / "just" / "check.just"

# phase-425/issue 1071 — the deletion ratchet's baseline. It survived the
# 1072 rewrite unchanged in CONTENT: its 239 names are byte-identical to the
# derived fast+build set, so inverting where membership is WRITTEN did not
# move what the ratchet reads.
BASELINE = REPO / ".config" / "gate-registry-baseline.txt"
# Module-level so `check-baseline-shape` can hold the file to it.
BASELINE_HEADER = (
    "# The gate names `just/check.just`'s registries have carried.\n"
    "# May only GROW. A name here and not in a registry fails\n"
    "# `check-gate-lists` (issue 1071 -- a PR deleted four gates and every\n"
    "# gate stayed green, because sorted-and-one-per-line is a property a\n"
    "# deletion satisfies).\n"
    "#\n"
    "# Regenerate ONLY for a deliberate retirement, and say which gate went:\n"
    "#   python3 scripts/check/check-gate-lists.py --write-baseline\n"
)

# phase-543 W6 — a recipe's TIER is an attribute on the recipe itself:
#   [metadata("tier", "build")]             compiles, or needs something built
#   [metadata("tier", "gate")]              run by `just ci gate` only (phase-584 W1)
#   [metadata("tier", "exempt", "<why>")]   in no lane; the reason is required
# No attribute: a fast gate. There is no list to append to, so two pull
# requests adding gates never touch the same line (issues 0883/0884/1072), and
# the reason for an exemption sits beside the recipe it explains.
TIERS = ("build", "exempt", "gate")
# Every tier a test name can carry, in listing order.
LISTED_TIERS = ("fast", "build", "gate", "exempt")

# A recipe header at column 0. Variables use `:=`, attributes start with `[`,
# comments with `#`, and bodies are indented, so none of them match.
RECIPE_RE = re.compile(r"^([a-z_][a-z0-9_-]*)([^:\n]*):(?!=)")

def justfile_sources() -> list[Path]:
    """`just/check.just` and every topic file it imports.

    The gates live in `just/check/*.just` and are brought in with `import`,
    which MERGES definitions -- so a recipe there is `just check <name>` just
    like one written here. Reading only the index would derive a fast lane of
    the seven lane recipes and silently drop 286 gates, which is the exact
    shape of failure this file exists to prevent. Measured when the split
    landed: the derived list went 231 -> 8 before this function existed.

    Resolved relative to the importing file, and NOT globbed: the set is
    whatever `check.just` actually imports, so a topic file that stops being
    imported stops contributing gates here too, rather than counting from disk
    while `just` cannot see it.
    """
    text = JUSTFILE.read_text(encoding="utf-8")
    out = [JUSTFILE]
    for m in re.finditer(r"^import\s+'([^']+)'", text, re.MULTILINE):
        p = (JUSTFILE.parent / m.group(1)).resolve()
        if p.is_file():
            out.append(p)
    return out


def justfile_text() -> str:
    return "\n".join(p.read_text(encoding="utf-8") for p in justfile_sources())


def recipes(lines: list[str]) -> dict[str, bool]:
    """Every top-level recipe name -> whether it declares parameters.

    A recipe that takes an argument cannot be a gate: the runners invoke
    `just check <name>` with nothing after the name. `stack-elf elf top="30"`
    would fail on the missing `elf` every time, so excluding it is a property
    of the recipe rather than a decision someone has to remember to record.
    """
    out: dict[str, bool] = {}
    for line in lines:
        m = RECIPE_RE.match(line)
        if m:
            out[m.group(1)] = bool(m.group(2).strip())
    return out


_DUMP: dict | None = None


def just_dump() -> dict:
    """`just --dump --dump-format json`, once per process: the one view of a
    recipe's attributes, read by every function below."""
    global _DUMP
    if _DUMP is None:
        out = subprocess.run(
            ["just", "--dump", "--dump-format", "json"],
            cwd=REPO, capture_output=True, text=True, check=True,
        ).stdout
        _DUMP = json.loads(out)
    return _DUMP


def recipe_metadata(key: str) -> dict[str, list[str]]:
    """Every `check` recipe's `[metadata("<key>", ...)]` values (without the
    leading key), from `just --dump`, the one view of a recipe's attributes."""
    recs = just_dump()["modules"]["check"]["recipes"]
    found: dict[str, list[str]] = {}
    for name, r in recs.items():
        for a in r.get("attributes", []):
            if isinstance(a, dict) and isinstance(a.get("metadata"), list) \
                    and a["metadata"][:1] == [key]:
                found[name] = a["metadata"][1:]
    return found


def recipe_tiers() -> dict[str, list[str]]:
    return recipe_metadata("tier")


def classify(just_text: str, tiers: dict[str, list[str]]) -> tuple[dict[str, list[str]], list[str]]:
    """Split every recipe into fast / build / exempt / parameterized.

    Returns (buckets, problems). A recipe lands in exactly one bucket: its
    `tier` metadata says build or exempt, a recipe with parameters can never
    be a gate, and the fast lane is whatever is left over.
    """
    rec = recipes(just_text.split("\n"))
    problems: list[str] = []
    parameterized = sorted(n for n, has_args in rec.items() if has_args)
    build: list[str] = []
    exempt: list[str] = []
    gate: list[str] = []
    for name, vals in sorted(tiers.items()):
        tier = vals[0] if vals else ""
        if name not in rec:
            problems.append(f"  `{name}`: a tier for a recipe this file set does not define")
            continue
        if tier not in TIERS:
            problems.append(
                f"  `{name}`: tier `{tier}` is not one of {', '.join(TIERS)}.\n"
                f"      A fast gate carries no tier attribute at all."
            )
            continue
        if rec[name]:
            problems.append(
                f"  `{name}`: declares parameters but carries a tier.\n"
                f"      A recipe with arguments can never run as `just check <name>`,\n"
                f"      so it is excluded structurally and needs no attribute."
            )
            continue
        if tier == "exempt":
            if len(vals) < 2 or not vals[1].strip():
                problems.append(
                    f"  `{name}`: exempt with no reason.\n"
                    f'      Write `[metadata("tier", "exempt", "<why>")]`: say why it is not\n'
                    f"      a gate. A bare exemption is how a temporary one becomes permanent."
                )
            exempt.append(name)
        elif tier == "gate":
            gate.append(name)
        else:
            build.append(name)
    plain = {n for n, has_args in rec.items() if not has_args}
    fast = sorted(plain - set(build) - set(exempt) - set(gate))
    if not fast:
        problems.append(
            "  the derived FAST lane is EMPTY.\n"
            "      Refusing to report OK over nothing — the runner would too."
        )
    return (
        {"fast": fast, "build": sorted(build), "exempt": sorted(exempt),
         "gate": sorted(gate), "parameterized": parameterized},
        problems,
    )


def recipe_groups() -> dict[str, set[str]]:
    """Every `check` recipe's `[group(...)]` values, read from `just --dump`,
    the one view of a recipe's attributes (phase-543)."""
    recipes = just_dump()["modules"]["check"]["recipes"]
    return {
        name: {a["group"] for a in r.get("attributes", []) if isinstance(a, dict) and "group" in a}
        for name, r in recipes.items()
    }


def declared_weight(groups: set[str]) -> int:
    """A gate's declared weight: its largest `[group('cpu:<n>')]`, else 1.

    Issue 2683. The weight is what the harness reserves (`threads-required`),
    so a gate that runs N things side by side must run exactly the N it
    declares. Its scripts ask for it with `--weight <recipe>` rather than
    stating the number again: `workspace-probes` declared 1 while running 6
    configures, and on a 4-slot CI runner that starved its neighbours into
    2400 s timeouts."""
    cpus = [int(g.removeprefix("cpu:")) for g in groups
            if g.startswith("cpu:") and g.removeprefix("cpu:").isdigit()]
    return max(cpus) if cpus else 1


# Issue 2625. Every build-tier gate states its weight AND how it was chosen,
# `[metadata("cpu-basis", "<kind>", "<how>")]` beside `[group('cpu:<n>')]`
# (the number stays in ONE place, the group; this says where it came from):
#   knee     measured: idle wall time against the gate's own parallelism,
#            set at the knee (`cli-tests`: 530 s at nproc, 523 s at 4, 596 s
#            at 2, so 4). The text holds the numbers.
#   default  a parallel build whose knee is not measured yet: exactly
#            DEFAULT_BUILDER_WEIGHT.
#   light    runs one thing at a time: weight 1, and the text says why.
# NOT a measured peak: a peak counts the pool tokens a gate's cargo held at its
# busiest moment, so it scales with the host and varied 2 to 54 for one gate
# on one host (issue 2683). A peak above the whole POOL is a different fault,
# reported by the lane's load sampler.
DEFAULT_BUILDER_WEIGHT = 2
CPU_BASIS_KINDS = ("knee", "default", "light")


def weight_basis_problems(build: list[str], groups: dict[str, set[str]],
                          basis: dict[str, list[str]]) -> list[str]:
    out = []
    for name in sorted(build):
        w = declared_weight(groups.get(name, set()))
        vals = basis.get(name)
        if not vals:
            out.append(
                f"  `{name}`: a build-tier gate with no stated weight basis.\n"
                f'      Add `[metadata("cpu-basis", "<knee|default|light>", "<how>")]`: a build\n'
                f"      gate that runs a parallel build takes `cpu:{DEFAULT_BUILDER_WEIGHT}` until its\n"
                f"      knee is measured; one that does not, `light` with the reason.")
            continue
        kind, how = vals[0], " ".join(vals[1:]).strip()
        if kind not in CPU_BASIS_KINDS:
            out.append(f"  `{name}`: cpu-basis `{kind}` is not one of {', '.join(CPU_BASIS_KINDS)}.")
        elif kind == "default" and w != DEFAULT_BUILDER_WEIGHT:
            out.append(f"  `{name}`: cpu-basis `default` means `cpu:{DEFAULT_BUILDER_WEIGHT}`; it "
                       f"declares {w}. A measured weight is `knee`, with its numbers.")
        elif kind == "light" and w != 1:
            out.append(f"  `{name}`: cpu-basis `light` means weight 1; it declares {w}.")
        elif kind in ("knee", "light") and not how:
            out.append(f"  `{name}`: cpu-basis `{kind}` with no text. Say how it was measured "
                       "(knee) or why it runs one thing at a time (light).")
    return out


# Issue 2683. Step 8's reds were a shared DISK cost, not CPU: in every sampled
# red the lane was mostly idle (runnable p50 1-3) while `cli-tests` waited on
# the disk 50-90 times longer than it ran, and the gates that timed out did so
# TOGETHER. A cpu weight bounds builders against the CPUs; nothing bounded how
# many cold parallel builds write to one disk at once. So a build-tier gate
# that runs a parallel build (weight > 1) holds the `disk-build` resource BY
# DEFAULT -- derived from the weight it already declares, so a new gate is
# bounded without anyone remembering to tag it -- unless:
#   * it holds another resource (`uses:root-target`, `uses:scratch-tree`): that
#     group already bounds it, and nextest puts a test in ONE group; or
#   * it says `[metadata("disk-basis", "light", "<how measured>")]`: a parallel
#     build that measurably does not load the disk.
DISK_RESOURCE = "disk-build"
DISK_BASIS_KINDS = ("light",)


def gate_resource(tier: str, groups: set[str], disk_basis: list[str] | None) -> str | None:
    """The one resource group a gate's tests join, or None (issue 2683)."""
    uses = sorted(x.removeprefix("uses:") for x in groups if x.startswith("uses:"))
    if uses:
        return uses[0]
    if tier == "build" and declared_weight(groups) > 1 and not disk_basis:
        return DISK_RESOURCE
    return None


def disk_basis_problems(build: list[str], groups: dict[str, set[str]],
                        basis: dict[str, list[str]]) -> list[str]:
    out = []
    for name in sorted(basis):
        g = groups.get(name, set())
        kind, how = (basis[name] or [""])[0], " ".join(basis[name][1:]).strip()
        if name not in build:
            out.append(f"  `{name}`: disk-basis on a recipe that is not a build-tier gate; "
                       "only step 8's gates hold the disk-build resource.")
        elif kind not in DISK_BASIS_KINDS:
            out.append(f"  `{name}`: disk-basis `{kind}` is not one of {', '.join(DISK_BASIS_KINDS)}.")
        elif any(x.startswith("uses:") for x in g):
            out.append(f"  `{name}`: disk-basis `light` on a gate that holds a resource; that "
                       "group already decides its bound, so the exemption says nothing.")
        elif declared_weight(g) <= 1:
            out.append(f"  `{name}`: disk-basis `light` on a weight-1 gate, which never holds "
                       "disk-build; drop it.")
        elif not how:
            out.append(f"  `{name}`: disk-basis `light` with no text. Say how it was measured "
                       "not to load the disk (issue 2683).")
    return out


def outside_gates(dump: dict | None = None) -> tuple[list[tuple[str, str, set[str]]], list[str]]:
    """RFC-0131 D2: a recipe OUTSIDE the `check` module is a gate when it says
    `[group('gate')]`. Returns ([(just target, tier, groups)], problems).

    The target is the recipe's path (`test-unit`, `<module>::<recipe>`), which
    is what the harness runs. Its tier is its `tier` metadata, `fast` without
    one. A gate runs with no arguments, so a parameter without a default is a
    problem; one WITH a default is not (phase-584 W1: `test-unit verbose=""`
    runs as `just test-unit`). Units are not supported outside `check`."""
    dump = dump if dump is not None else just_dump()
    out: list[tuple[str, str, set[str]]] = []
    problems: list[str] = []

    def walk(mod: dict, prefix: str) -> None:
        for name, r in mod.get("recipes", {}).items():
            attrs = r.get("attributes", [])
            groups = {a["group"] for a in attrs if isinstance(a, dict) and "group" in a}
            if "gate" not in groups:
                continue
            target = prefix + name
            tier = "fast"
            for a in attrs:
                if isinstance(a, dict) and isinstance(a.get("metadata"), list) \
                        and a["metadata"][:1] == ["tier"]:
                    tier = (a["metadata"][1:] or [""])[0]
            if tier not in ("fast", "build", "gate"):
                problems.append(f"  `{target}`: a `[group('gate')]` recipe with tier "
                                f"`{tier}`; outside `check` a gate is fast, build or gate")
                continue
            if any(prm.get("default") is None for prm in r.get("parameters", [])):
                problems.append(f"  `{target}`: a `[group('gate')]` recipe with a parameter "
                                "that has no default; a gate runs with no arguments")
                continue
            if "units" in groups:
                problems.append(f"  `{target}`: `[group('units')]` is supported only in `check`")
                continue
            out.append((target, tier, groups - {"gate"}))
        for mname, m in mod.get("modules", {}).items():
            if prefix == "" and mname == "check":
                continue
            walk(m, f"{prefix}{mname}::")

    walk(dump, "")
    return sorted(out), problems


def needs_of(groups: set[str]) -> set[str]:
    return {g.removeprefix("needs:") for g in groups if g.startswith("needs:")}


# Issue 3132 -- a unit name becomes part of a nextest test name, which the
# generated tool config quotes into a filter (`test(=<name>)`). A comma, a space
# or a parenthesis there is a config nextest refuses to load, which stops the
# whole lane before any gate runs. A lister that printed its RESULTS in list
# mode produced exactly that (`zephyr-python-floor: 6 passed, 0 failed`).
UNIT_NAME = re.compile(r"[A-Za-z0-9_.:@/+=-]+")
# A gate test name as nextest reports it: `<tier>::<target>[#<unit>]`.
TEST_NAME = re.compile(r"[a-z]+::[A-Za-z0-9_:-]+(#[A-Za-z0-9_.:@/+=-]+)?")


def parse_units(name: str, stdout: str) -> list[tuple[str, set[str]]]:
    """A unit lister's stdout as `(unit, caps)` rows. A unit name outside
    `UNIT_NAME` refuses the listing, naming the gate and the line: the lister
    is broken (it ran its cases instead of listing them, say), and a test name
    built from that line would break the lane for every gate."""
    units = []
    for line in stdout.splitlines():
        if not line.strip():
            continue
        unit, _, extra = line.partition("\t")
        if not UNIT_NAME.fullmatch(unit):
            raise SystemExit(
                f"check-gate-lists: `{name}` listed the unit {unit!r}, which is not a "
                "unit name (letters, digits and `_.:@/+=-` only). Its lister printed "
                "something other than unit names under NROS_GATE_LIST_UNITS=1 -- "
                "it must print one name per line and exit (issue 3132).")
        caps = set(extra.removeprefix("needs:").split(",")) - {""} if extra else set()
        units.append((unit, caps))
    return units


def gate_units(name: str) -> list[tuple[str, set[str]]] | None:
    """The units a `[group('units')]` gate lists, each with the capabilities
    it needs beyond the gate's own (a lister line is `<unit>` or
    `<unit>\tneeds:<cap>[,<cap>]`), or None when it cannot list them. `None`
    makes the gate ONE test, which then fails when run for the same reason, so
    a broken lister is a red and never a dropped gate."""
    env = dict(os.environ, NROS_GATE_LIST_UNITS="1")
    env.pop("NROS_GATE_UNIT", None)
    p = subprocess.run(
        ["just", f"check::{name}"], cwd=REPO, env=env,
        capture_output=True, text=True,
    )
    units = parse_units(name, p.stdout)
    if p.returncode != 0 or not units:
        print(f"check-gate-lists: `{name}` could not list its units "
              f"(rc={p.returncode}); listed as one test", file=sys.stderr)
        return None
    return units


LANES_FILE = REPO / ".config" / "gate-lanes.toml"


def load_lane(name: str | None) -> dict | None:
    """The lane's `{tiers, claims, preconditions}`, or None for no lane:
    everything in scope."""
    if not name:
        return None
    try:
        import tomllib
    except ModuleNotFoundError:
        import tomli as tomllib
    lanes = tomllib.loads(LANES_FILE.read_text())["lane"]
    if name not in lanes:
        raise SystemExit(f"check-gate-lists: no lane `{name}` in {LANES_FILE.relative_to(REPO)}")
    return {
        "tiers": set(lanes[name]["tiers"]),
        "claims": set(lanes[name]["claims"]),
        # phase-584 W3 (RFC-0131 D3): `check` gates the lane wrapper runs before
        # nextest starts, in this order.
        "preconditions": list(lanes[name].get("preconditions", [])),
    }


def scope(lane: dict | None, tier: str, needs: set[str]) -> str | None:
    """None when in scope, else the reason it is not."""
    if lane is None:
        return None
    if tier not in lane["tiers"]:
        return f"tier `{tier}` is not in this lane"
    missing = sorted(needs - lane["claims"])
    if missing:
        return "needs " + ", ".join(missing) + ", which this lane does not claim"
    return None


def test_names(b: dict[str, list[str]], lane_name: str | None = None) -> list[tuple[str, str | None]]:
    """phase-543 — the nextest harness's listing: `(name, out-of-scope reason)`.

    A name is `<tier>::<just target>`, or `<tier>::<just target>#<unit>` for
    a `[group('units')]` gate; the part after the first `::` and before `#` is
    the target. Lane-exempt recipes are listed as `exempt::`, so ONE listing
    names every gate. With a lane, a test whose tier or `needs:` the lane does
    not cover carries the reason, and the harness lists it as ignored. A gate
    out of scope as a whole is not asked for its units: a lister may need what
    the lane lacks."""
    lane = load_lane(lane_name)
    groups = recipe_groups()
    out: list[tuple[str, str | None]] = []
    pre = lane["preconditions"] if lane else []
    # phase-584 W3: a precondition is listed once, as `precondition::check::<n>`,
    # a test that reports the verdict the lane wrapper recorded; its regular
    # entry is listed as ignored, so it never runs twice in the lane.
    for n in pre:
        out.append((f"precondition::check::{n}", None))
    for tier in LISTED_TIERS:
        for n in b[tier]:
            g = groups.get(n, set())
            needs = needs_of(g)
            why = scope(lane, tier, needs)
            if why is None and n in pre:
                why = "a precondition of this lane: `precondition::check::" + n + "` reports it"
            units = gate_units(n) if "units" in g and why is None else None
            if units is None:
                out.append((f"{tier}::check::{n}", why))
            else:
                out.extend(
                    (f"{tier}::check::{n}#{u}", scope(lane, tier, needs | caps))
                    for u, caps in units
                )
    for target, tier, g in b.get("outside", []):
        out.append((f"{tier}::{target}", scope(lane, tier, needs_of(g))))
    return out

TOOL = "nros-gates"


def junit_seconds(path: Path | None) -> dict[str, float]:
    """Each test's wall time in a previous run's junit, by test name. Empty
    when there is none: priority is an ordering hint, never a requirement."""
    if path is None or not path.is_file():
        return {}
    import xml.etree.ElementTree as ET
    try:
        root = ET.parse(path).getroot()
    except ET.ParseError:
        return {}
    return {c.get("name", ""): float(c.get("time") or 0) for c in root.iter("testcase")}


def junit_tsv(path: Path) -> str:
    """`name rc wall_ms cpu_ms` per test, the pre-push log's format."""
    import xml.etree.ElementTree as ET
    rows = []
    for c in ET.parse(path).getroot().iter("testcase"):
        failed = any(x.tag in ("failure", "error") for x in c)
        rows.append(f"{c.get('name', '')}\t{1 if failed else 0}\t"
                    f"{int(float(c.get('time') or 0) * 1000)}\t0")
    return "\n".join(rows) + ("\n" if rows else "")


def order_priorities(names: list[str], order: str) -> dict[str, int]:
    """Spread `names` over nextest's priority range (-100..=100) by NAME, in
    `asc` or `desc` order, so two runs start the tests in opposite orders
    (phase-543's order-independence check, `scripts/check/check-gate-order.sh`).
    Neighbours share a level when there are more tests than levels."""
    ordered = sorted(names, reverse=(order == "asc"))  # higher priority starts first
    n = len(ordered)
    return {name: (round(i * 200 / (n - 1)) - 100 if n > 1 else 0)
            for i, name in enumerate(ordered)}


def scratch_free_kib() -> int | None:
    """Free KiB under `$TMPDIR` (else /tmp), where the gates' scratch trees go
    (scripts/build/gate-scratch.sh). None when it cannot be measured."""
    import os
    try:
        st = os.statvfs(os.environ.get("TMPDIR") or "/tmp")
    except OSError:
        return None
    return st.f_bavail * st.f_frsize // 1024


def host_cpus() -> int | None:
    """CPUs this process may run on (its affinity mask, else the host's)."""
    import os
    try:
        return len(os.sched_getaffinity(0))
    except (AttributeError, OSError):
        return os.cpu_count()


def resource_capacity(name: str, spec, free_kib: int | None,
                      cpus: int | None = None) -> int:
    """How many tests may hold resource `name` at once.

    An integer is taken as given. A table sizes the resource from the host
    (issue 2356), each key one bound and the count the smallest, never below 1:

    * `scratch-gib = N` — each holder keeps a tree of up to N GiB under
      `$TMPDIR`, so TMPDIR's free space at config time over N;
    * `cpus = N` — each holder runs its own parallel build, so the CPUs this
      run may use over N.

    The config is generated per run, so the count is the host and moment that
    run has, not a number chosen for one machine. A bound that cannot be
    measured allows one holder: the safe side."""
    if isinstance(spec, bool):
        raise SystemExit(f"check-gate-lists: [resources] {name} = {spec!r} is not a count")
    if isinstance(spec, int):
        if spec < 1:
            raise SystemExit(f"check-gate-lists: [resources] {name} = {spec}; a resource needs >= 1 holder")
        return spec
    keys = {"scratch-gib": free_kib, "cpus": cpus}
    if isinstance(spec, dict) and spec and set(spec) <= set(keys):
        bounds = []
        for key, value in sorted(spec.items()):
            if isinstance(value, bool) or not isinstance(value, (int, float)) or value <= 0:
                raise SystemExit(f"check-gate-lists: [resources] {name}: {key} must be > 0, got {value!r}")
            have = keys[key]
            if have is None:
                bounds.append(1)
            elif key == "scratch-gib":
                bounds.append(int(have // (value * 1024 * 1024)))
            else:
                bounds.append(int(have // value))
        return max(1, min(bounds))
    raise SystemExit(f"check-gate-lists: [resources] {name} = {spec!r}; want a count, or a "
                     "table of { scratch-gib = <GiB per holder>, cpus = <CPUs per holder> }")


def nextest_config(b: dict[str, list[str]], junit: Path | None = None,
                   order: str | None = None, groups: dict[str, set[str]] | None = None,
                   disk_basis: dict[str, list[str]] | None = None,
                   resources: dict | None = None) -> str:
    """phase-543 W4 — the harness's nextest TOOL config, generated from the
    recipes' attributes so it cannot drift from them.

    * `[group('uses:<res>')]` puts every test of that gate in the test group
      `@tool:nros-gates:<res>`, whose `max-threads` is `[resources]` in
      `.config/gate-lanes.toml`. A gate blocked on a shared lock still holds a
      slot; bounding the holders leaves slots for gates that can run.
    * A build-tier gate with a weight above 1 and no `uses:` holds `disk-build`
      unless it states `disk-basis light` (`gate_resource`, issue 2683).
    * `[group('cpu:<n>')]` is `threads-required = n`: a gate that runs its own
      parallel build takes that many slots of `--test-threads`.
    * A previous run's junit orders the slowest tests first (`priority`), so the
      long pole starts at once instead of last.

    Names are matched by an anchored regex over the whole test name, units
    included, so a gate's override covers exactly its own tests."""
    try:
        import tomllib
    except ModuleNotFoundError:
        import tomli as tomllib
    if resources is None:
        resources = tomllib.loads(LANES_FILE.read_text()).get("resources", {})
    groups = recipe_groups() if groups is None else groups
    secs = junit_seconds(junit)
    lines = [
        "# GENERATED by scripts/check/check-gate-lists.py --list nextest-config",
        "# (phase-543 W4). Do not edit: change the recipe attributes or",
        "# .config/gate-lanes.toml [resources].",
        "",
        "[test-groups]",
    ]
    free_kib, cpus = scratch_free_kib(), host_cpus()
    for r, spec in sorted(resources.items()):
        n = resource_capacity(r, spec, free_kib, cpus)
        lines.append(f'"@tool:{TOOL}:{r}" = {{ max-threads = {n} }}')
    lines.append("")
    disk_basis = recipe_metadata("disk-basis") if disk_basis is None else disk_basis
    rows = [(t, f"check::{n}", groups.get(n, set()), disk_basis.get(n))
            for t in LISTED_TIERS for n in b[t]]
    rows += [(t, target, g, None) for target, t, g in b.get("outside", [])]
    for tier, target, g, basis in rows:
        uses = sorted(x.removeprefix("uses:") for x in g if x.startswith("uses:"))
        weight = declared_weight(g)
        if len(uses) > 1:
            raise SystemExit(f"check-gate-lists: `{target}` uses {uses}; nextest puts a "
                             "test in ONE group, so a gate may use one resource")
        resource = gate_resource(tier, g, basis)
        if resource is not None and resource not in resources:
            raise SystemExit(f"check-gate-lists: `{target}` holds `{resource}`, which "
                             f"{LANES_FILE.name} [resources] does not define")
        if resource is None and weight == 1:
            continue
        lines.append("[[profile.default.overrides]]")
        lines.append(f"filter = 'test(/^{tier}::{target}(#.*)?$/)'")
        if resource is not None:
            lines.append(f'test-group = "@tool:{TOOL}:{resource}"')
        if weight > 1:
            lines.append(f"threads-required = {weight}")
        lines.append("")
    if order is not None:
        # The order-independence check: priority by NAME, not by last run's
        # time, so the two runs it compares differ in order and in nothing else.
        for name, prio in order_priorities([n for n, _ in test_names(b)], order).items():
            if "'" in name:
                continue
            lines.append("[[profile.default.overrides]]")
            lines.append(f"filter = 'test(={name})'")
            lines.append(f"priority = {prio}")
            lines.append("")
        return "\n".join(lines)
    # Slowest first. Bucketed to whole tens of seconds so a run-to-run jitter
    # does not reorder the whole list; nextest's range is -100..=100.
    for name, t in sorted(secs.items(), key=lambda kv: (-kv[1], kv[0])):
        prio = min(100, int(t // 10))
        # Issue 3132: only a well-formed gate test name goes into a filter; one
        # bad name from an earlier run's junit must not stop this run.
        if prio < 1 or not TEST_NAME.fullmatch(name):
            continue
        lines.append("[[profile.default.overrides]]")
        lines.append(f"filter = 'test(={name})'")
        lines.append(f"priority = {prio}")
        lines.append("")
    return "\n".join(lines)


def lane_steps(b: dict[str, list[str]], lane_name: str) -> list[str]:
    """The `just` addresses `lane_name` runs, in listing order (phase-584 W2).

    Derived from `test_names`, the harness's own listing, so the steps a
    checker credits are exactly the tests the lane runs: a deselected entry
    (it carries a reason) is not a step, a unit (`#<unit>`) is its recipe's,
    and the tier prefix (`fast::`, `gate::`, `precondition::`) is dropped."""
    out: list[str] = []
    for name, why in test_names(b, lane_name):
        if why is not None or "::" not in name:
            continue
        target = name.split("::", 1)[1].split("#", 1)[0]
        if target and target not in out:
            out.append(target)
    return out


def buckets() -> tuple[dict[str, list[str]], list[str]]:
    b, problems = classify(justfile_text(), recipe_tiers())
    outside, more = outside_gates()
    b["outside"] = outside
    return b, problems + more


def gate_names() -> list[str]:
    """Every gate `just check <name>` can run, fast lane and build lane.

    The hook a name-set ratchet reads (issue 1071). One call, one sorted list,
    with no knowledge of where the names are written down.
    """
    b, problems = buckets()
    if problems:
        raise SystemExit(
            "check-gate-lists: cannot derive the gate set:\n" + "\n".join(problems)
        )
    return sorted(b["fast"] + b["build"])


def load_baseline() -> set[str] | None:
    if not BASELINE.exists():
        return None
    return {
        line.strip()
        for line in BASELINE.read_text(encoding="utf-8").splitlines()
        if line.strip() and not line.startswith("#")
    }


def write_baseline(names: set[str]) -> None:
    BASELINE.parent.mkdir(parents=True, exist_ok=True)
    BASELINE.write_text(
        BASELINE_HEADER + "".join(f"{n}\n" for n in sorted(names)),
        encoding="utf-8",
    )


def ratchet(present: set[str], baseline: set[str] | None) -> list[str]:
    """Names the baseline knows and the registries no longer name."""
    if baseline is None:
        return [
            f"  the baseline is missing at {BASELINE.relative_to(REPO)}.\n"
            f"      Without it a deleted gate is invisible again. Create it with\n"
            f"      `python3 scripts/check/check-gate-lists.py --write-baseline`."
        ]
    gone = sorted(baseline - present)
    if not gone:
        return []
    return [
        "  {} gate(s) in the baseline are no longer in any registry:\n{}".format(
            len(gone), "".join(f"      {n}\n" for n in gone)
        ).rstrip()
    ]


def self_test() -> None:
    # phase-584 W1: tier `gate` is its own bucket, never fast.
    b, probs = classify("a:\nb:\nc:\n", {"b": ["gate"], "c": ["build"]})
    assert b["gate"] == ["b"] and b["fast"] == ["a"] and b["build"] == ["c"], (b, probs)
    # phase-584 W1 (RFC-0131 D2): `[group('gate')]` outside `check` is a gate,
    # named by its path; a defaulted parameter is fine, a bare one is refused.
    def rec(groups, tier=None, params=()):
        attrs = [{"group": g} for g in groups]
        if tier:
            attrs.append({"metadata": ["tier", tier]})
        return {"attributes": attrs, "parameters": [{"default": d} for d in params]}
    dump = {
        "recipes": {
            "test-unit": rec(["main", "gate"], "gate", params=[""]),
            "plain": rec(["main"]),
            "needs-arg": rec(["gate"], params=[None]),
        },
        "modules": {
            "check": {"recipes": {"inside": rec(["gate"])}, "modules": {}},
            "zephyr": {"recipes": {"probe": rec(["gate", "needs:west"])}, "modules": {}},
        },
    }
    got, probs = outside_gates(dump)
    assert got == [("test-unit", "gate", {"main"}), ("zephyr::probe", "fast", {"needs:west"})], got
    assert len(probs) == 1 and "needs-arg" in probs[0], probs
    # issue 3132: a lister's lines are unit names, or the listing is refused.
    assert parse_units("g", "a\nb\tneeds:west,nuttx\n\n") == [("a", set()), ("b", {"west", "nuttx"})]
    for bad in ("  ok    NROS_PYTHON wins", "g: 6 passed, 0 failed", "x(y)"):
        try:
            parse_units("g", bad + "\n")
        except SystemExit as e:
            assert "`g`" in str(e) and "issue 3132" in str(e), e
        else:
            raise AssertionError(f"parse_units accepted {bad!r}")
    assert TEST_NAME.fullmatch("fast::check::zephyr-python-floor#floor-read")
    assert not TEST_NAME.fullmatch("fast::check::zephyr-python-floor#g: 6 passed, 0 failed")
    # issue 2683: the declared weight is the largest `cpu:<n>`, else 1.
    assert declared_weight(set()) == 1
    assert declared_weight({"needs:cli", "cpu:6"}) == 6
    assert declared_weight({"cpu:2", "cpu:4", "cpu:x"}) == 4
    # phase-543 W4: junit times read by test name; a missing or broken file is
    # no priority, never an error.
    import tempfile
    with tempfile.TemporaryDirectory(prefix="nros-gate-lists-") as t:
        j = Path(t) / "junit.xml"
        j.write_text('<testsuites><testsuite name="nros-gates::gates">'
                     '<testcase name="build::check::x" classname="nros-gates::gates" time="125.5"/>'
                     '<testcase name="fast::check::y" classname="nros-gates::gates" time="0.4"/>'
                     '</testsuite></testsuites>')
        assert junit_seconds(j) == {"build::check::x": 125.5, "fast::check::y": 0.4}, junit_seconds(j)
        assert junit_tsv(j) == "build::check::x\t0\t125500\t0\nfast::check::y\t0\t400\t0\n", junit_tsv(j)
        j.write_text("<testsuites")
        assert junit_seconds(j) == {}
        assert junit_seconds(Path(t) / "absent.xml") == {}
    # phase-543 — the order check's two orders are exact opposites, and use
    # the whole priority range.
    asc, desc = order_priorities(["a", "b", "c"], "asc"), order_priorities(["a", "b", "c"], "desc")
    assert asc == {"a": 100, "b": 0, "c": -100}, asc
    assert desc == {"a": -100, "b": 0, "c": 100}, desc
    assert order_priorities(["x"], "asc") == {"x": 0}
    # issue 2356 — a scratch-sized resource admits what TMPDIR holds, at least
    # one, and one when free space cannot be measured; a count is as given.
    gib = 1024 * 1024
    assert resource_capacity("s", {"scratch-gib": 5}, 48 * gib) == 9
    assert resource_capacity("s", {"scratch-gib": 5}, 4 * gib) == 1
    assert resource_capacity("s", {"scratch-gib": 5}, None) == 1
    assert resource_capacity("s", {"scratch-gib": 2.5}, 10 * gib) == 4
    assert resource_capacity("r", 2, None) == 2
    # Both bounds: the smaller wins, so a big disk does not admit a holder per
    # CPU (issue 2356 on a disk-backed /tmp: load 100-130 on 32 cores).
    both = {"scratch-gib": 5, "cpus": 8}
    assert resource_capacity("s", both, 931 * gib, 48) == 6
    assert resource_capacity("s", both, 48 * gib, 96) == 9
    assert resource_capacity("s", both, 931 * gib, 4) == 1
    assert resource_capacity("s", both, 931 * gib, None) == 1
    assert resource_capacity("s", {"cpus": 8}, None, 32) == 4
    for bad in (0, True, {}, {"scratch-gib": 0}, {"scratch-gib": "5"}, {"gib": 5},
                {"cpus": 0}, {"cpus": 8, "x": 1}, "2"):
        try:
            resource_capacity("x", bad, 48 * gib)
        except SystemExit:
            continue
        raise AssertionError(f"selftest: accepted [resources] x = {bad!r}")
    # Both directions, on synthetic input. `check-gate-selftests` requires
    # this on the normal path: a control nobody runs decays into a comment.
    mini = "\n".join([
        "NIGHTLY := `true`",
        "",
        "[private]",
        "alpha-gate:",
        "    @true",
        "",
        "[private]",
        "beta-gate:",
        "    @true",
        "",
        "[private]",
        "heavy-gate:",
        "    @true",
        "",
        "[private]",
        "some-verb:",
        "    @true",
        "",
        "[private]",
        'stack-elf elf top="30":',
        "    @true",
    ])
    t = {"heavy-gate": ["build"], "some-verb": ["exempt", "a verb"]}
    b, problems = classify(mini, t)
    assert problems == [], f"selftest: rejected a well-formed tree: {problems}"
    # Issue 2625: every build gate states its weight's basis.
    wg = {"k": {"cpu:6"}, "d": {"cpu:2"}, "l": set(), "bad-d": {"cpu:8"}, "bad-l": {"cpu:2"},
          "none": set(), "mute": {"cpu:3"}}
    wb = {"k": ["knee", "540 s at 6, 610 s at 3"], "d": ["default"], "l": ["light", "one cargo"],
          "bad-d": ["default"], "bad-l": ["light", "x"], "mute": ["knee"]}
    wp = "\n".join(weight_basis_problems(list(wg), wg, wb))
    assert "`k`" not in wp and "`d`" not in wp and "`l`" not in wp, \
        f"selftest: a well-stated weight was refused: {wp}"
    for bad in ("bad-d", "bad-l", "none", "mute"):
        assert f"`{bad}`" in wp, f"selftest: weight basis `{bad}` passed: {wp}"
    assert b["fast"] == ["alpha-gate", "beta-gate"], b["fast"]
    assert b["build"] == ["heavy-gate"], b["build"]
    assert b["exempt"] == ["some-verb"], b["exempt"]
    assert b["parameterized"] == ["stack-elf"], b["parameterized"]

    # A NEW recipe joins the fast lane with nothing else to edit.
    plus = mini + "\n\n[private]\ngamma-gate:\n    @true\n"
    assert classify(plus, t)[0]["fast"] == ["alpha-gate", "beta-gate", "gamma-gate"], (
        "selftest: a new recipe did not become a fast gate"
    )
    # A reason is mandatory.
    assert any("no reason" in p for p in classify(mini, {**t, "beta-gate": ["exempt"]})[1]), (
        "selftest: accepted an exemption with no reason"
    )
    assert any("no reason" in p for p in classify(mini, {**t, "beta-gate": ["exempt", " "]})[1]), (
        "selftest: accepted a blank reason"
    )
    # An unknown tier.
    assert any("is not one of" in p for p in classify(mini, {**t, "beta-gate": ["slow"]})[1]), (
        "selftest: accepted an unknown tier"
    )
    # A parameterized recipe cannot carry one.
    assert any("declares parameters" in p
               for p in classify(mini, {**t, "stack-elf": ["build"]})[1]), (
        "selftest: accepted a tier on a parameterized recipe"
    )
    # Everything tiered away: an empty fast lane is refused.
    assert any("EMPTY" in p for p in classify(mini, {
        "alpha-gate": ["build"], "beta-gate": ["build"], "heavy-gate": ["build"],
        "some-verb": ["build"]})[1]), "selftest: accepted an empty fast lane"

    # --- the deletion ratchet (issue 1071) -------------------------------
    # Carried through the 1072 rewrite. What changed is only WHERE the present
    # set comes from — a derived classification instead of a registry line —
    # so these cases are about the ratchet itself and stay as they were.
    #
    # A deletion, which every other check here accepts: sorted, one per line,
    # terminated, and missing `beta`.
    assert ratchet({"alpha", "gamma"}, {"alpha", "beta", "gamma"}), (
        "selftest: a gate that left the set was not reported"
    )
    # Growth is free — that is the whole point of a ratchet.
    assert ratchet({"alpha", "beta", "delta"}, {"alpha", "beta"}) == [], (
        "selftest: an ADDED gate was reported as a problem"
    )
    # A delete-plus-add netting to ZERO: #431's exact shape, and the case a
    # count ratchet cannot see.
    assert ratchet({"alpha", "delta"}, {"alpha", "beta"}), (
        "selftest: one added and one removed netted out and passed"
    )
    # A missing baseline fails, or the ratchet disappears the moment someone
    # deletes the file.
    assert ratchet({"alpha"}, None), "selftest: a missing baseline passed"

    # --- the disk-build resource (issue 2683) -----------------------------
    # Derived from the weight: a parallel build gate holds it with no tag, a
    # gate holding another resource stays in that group, a weight-1 gate and
    # a stated `light` hold none, and outside step 8 nothing is derived.
    assert gate_resource("build", {"cpu:4"}, None) == DISK_RESOURCE
    assert gate_resource("build", {"cpu:2", "uses:root-target"}, None) == "root-target"
    assert gate_resource("build", set(), None) is None
    assert gate_resource("build", {"cpu:2"}, ["light", "one link"]) is None
    assert gate_resource("fast", {"cpu:2"}, None) is None
    assert gate_resource("gate", {"cpu:16"}, None) is None
    cfg = nextest_config(
        {"fast": [], "build": ["big", "lock", "one", "lite"], "gate": [], "exempt": []},
        groups={"big": {"cpu:4"}, "lock": {"cpu:2", "uses:root-target"}, "one": set(),
                "lite": {"cpu:2"}},
        disk_basis={"lite": ["light", "measured"]},
        resources={"root-target": 2, DISK_RESOURCE: 8})
    for gate, group in (("big", DISK_RESOURCE), ("lock", "root-target")):
        stanza = cfg.split(f"test(/^build::check::{gate}(#.*)?$/)", 1)[1].split("\n\n", 1)[0]
        assert f'test-group = "@tool:{TOOL}:{group}"' in stanza, \
            f"selftest: `{gate}` is not in `{group}`:\n{cfg}"
    assert "build::check::one(" not in cfg, f"selftest: a weight-1 gate got a stanza:\n{cfg}"
    lite = cfg.split("test(/^build::check::lite(#.*)?$/)", 1)[1].split("\n\n", 1)[0]
    assert "test-group" not in lite, f"selftest: a stated `light` gate holds a group:\n{cfg}"
    try:
        nextest_config({"fast": [], "build": ["big"], "gate": [], "exempt": []},
                       groups={"big": {"cpu:4"}}, disk_basis={}, resources={})
    except SystemExit:
        pass
    else:
        raise AssertionError("selftest: a derived resource nobody defines was accepted")
    dg = {"ok": {"cpu:2"}, "held": {"cpu:2", "uses:root-target"}, "w1": set(),
          "mute": {"cpu:2"}, "odd": {"cpu:2"}}
    db = {"ok": ["light", "one link, 3 MiB written"], "held": ["light", "x"],
          "w1": ["light", "x"], "mute": ["light"], "odd": ["heavy", "x"], "stray": ["light", "x"]}
    dp = "\n".join(disk_basis_problems(list(dg), dg, db))
    assert "`ok`" not in dp, f"selftest: a well-stated disk basis was refused: {dp}"
    for bad in ("held", "w1", "mute", "odd", "stray"):
        assert f"`{bad}`" in dp, f"selftest: disk basis `{bad}` passed: {dp}"

def main(argv: list[str]) -> int:
    if argv[:1] == ["--weight"]:
        # Issue 2683: `--weight <recipe>` prints the weight that recipe
        # declares, so the one number lives in its `cpu:<n>` attribute.
        if len(argv) != 2:
            print("usage: check-gate-lists.py --weight <recipe>", file=sys.stderr)
            return 2
        groups = recipe_groups()
        if argv[1] not in groups:
            print(f"check-gate-lists: --weight: no check recipe `{argv[1]}`", file=sys.stderr)
            return 1
        print(declared_weight(groups[argv[1]]))
        return 0
    if argv[:1] == ["--preconditions"]:
        # phase-584 W3: the lane's preconditions, one per line, in order, for
        # the lane wrapper (`scripts/build/gate-lane.sh`).
        if len(argv) != 2:
            print("usage: check-gate-lists.py --preconditions <lane>", file=sys.stderr)
            return 2
        lane = load_lane(argv[1])
        b, problems = buckets()
        known = set(b["fast"]) | set(b["build"]) | set(b["exempt"]) | set(b["gate"]) \
            | set(recipe_groups())
        bad = [n for n in lane["preconditions"] if n not in known]
        if bad:
            print(f"check-gate-lists: lane `{argv[1]}` names precondition(s) no `check` "
                  f"recipe defines: {', '.join(bad)}", file=sys.stderr)
            return 1
        print("\n".join(lane["preconditions"]))
        return 0
    if argv[:1] == ["--lane-steps"]:
        # phase-584 W2: the `just` addresses a lane runs, one per line, in the
        # harness's order: its preconditions, then every in-scope gate
        # (`check::<name>`, or an outside recipe's path such as `test-unit`).
        # A gate the lane deselects (a tier or claim it lacks) is not one of its
        # steps. `just ci gate` IS `just check lane ci`, so the checkers that
        # used to read its `steps=(...)` array read this instead.
        if len(argv) != 2:
            print("usage: check-gate-lists.py --lane-steps <lane>", file=sys.stderr)
            return 2
        b, problems = buckets()
        if problems:
            print("check-gate-lists: refusing to emit lane steps over a broken registry:",
                  file=sys.stderr)
            print("\n".join(problems), file=sys.stderr)
            return 1
        print("\n".join(lane_steps(b, argv[1])))
        return 0
    if argv[:1] == ["--junit-tsv"]:
        print(junit_tsv(Path(argv[1])), end="")
        return 0
    b, problems = buckets()

    if "--write-baseline" in argv:
        if problems:
            print("check-gate-lists: refusing to write a baseline over a broken "
                  "classification:", file=sys.stderr)
            print("\n".join(problems), file=sys.stderr)
            return 1
        present = set(gate_names())
        write_baseline(present)
        print(
            f"check-gate-lists: wrote {len(present)} gate name(s) to "
            f"{BASELINE.relative_to(REPO)}.\n"
            "Say in the commit message which gate was retired and why — this "
            "file exists\nbecause a deletion nobody meant to make passed every "
            "gate (issue 1071)."
        )
        return 0

    if argv and argv[0] == "--list":
        # The runners' one source of truth. `fast-serial`/`build-serial` are
        # accepted as well as the verbs, because `NROS_GATE_LANE` is spelled
        # with the suffix and predates this.
        if problems:
            print("check-gate-lists: refusing to emit a list over a broken registry:",
                  file=sys.stderr)
            print("\n".join(problems), file=sys.stderr)
            return 1
        lane = (argv[1] if len(argv) > 1 else "fast").removesuffix("-serial")
        if lane == "tests":
            # `--list tests [--lane <lane>]`: one line per test, `<name>` when
            # in scope, `<name>\t<reason>` when not.
            lane_name = argv[argv.index("--lane") + 1] if "--lane" in argv else None
            for name, why in test_names(b, lane_name or None):
                print(name if why is None else f"{name}\t{why}")
            return 0
        if lane == "nextest-config":
            # `--list nextest-config [--junit <path>]`: the harness's tool config.
            junit = Path(argv[argv.index("--junit") + 1]) if "--junit" in argv else None
            order = argv[argv.index("--order") + 1] if "--order" in argv else None
            if order not in (None, "asc", "desc"):
                print(f"check-gate-lists: --order is asc or desc, not `{order}`", file=sys.stderr)
                return 2
            print(nextest_config(b, junit, order))
            return 0
        if lane == "exempt":
            # The gates in NO lane, with the reason each carries:
            # `<name>\t<reason>` (check-default-gates-run-somewhere's R4).
            # phase-584 W1: tier `gate` is listed here too until W2/W6 give it
            # its lane (`ci`) and R4 reads that lane, so a gate moved out of
            # `exempt` is still proved to run somewhere in between.
            tiers = recipe_tiers()
            for name in b["exempt"]:
                print(f"{name}\t{' '.join(tiers.get(name, [])[1:])}")
            for name in b["gate"]:
                print(f"{name}\ttier gate: run by `just ci gate`")
            return 0
        if lane == "gate":
            print("\n".join(b["gate"] + [t for t, tier, _ in b["outside"] if tier == "gate"]))
            return 0
        if lane == "all":
            names = sorted(b["fast"] + b["build"])
        elif lane in ("fast", "build"):
            names = b[lane]
        else:
            print(f"check-gate-lists: unknown lane `{lane}`", file=sys.stderr)
            return 2
        print("\n".join(names))
        return 0

    # The deletion ratchet (issue 1071) reads the DERIVED set, not a registry
    # line — that is the whole of its 1072 rebase. A gate can now only leave by
    # having its recipe deleted, and this is what notices.
    if not problems:
        problems = ratchet(set(b["fast"] + b["build"]), load_baseline())
    problems += weight_basis_problems(b["build"], recipe_groups(), recipe_metadata("cpu-basis"))
    problems += disk_basis_problems(b["build"], recipe_groups(), recipe_metadata("disk-basis"))

    if problems:
        print("check-gate-lists: the gate classification does not hold\n")
        print("\n".join(problems))
        print(
            "\nA recipe in just/check.just is a FAST gate unless it carries\n"
            "`[metadata(\"tier\", \"build\")]`, `[metadata(\"tier\", \"exempt\", \"<why>\")]`,\n"
            "or declares parameters. There is deliberately no gate list to\n"
            "append to: a shared authored list is the\n"
            "conflict issues 0883/0884/1072 measured, and no merge driver can\n"
            "fix it because GitHub rebases queue entries server-side."
        )
        return 1

    print(
        f"check-gate-lists OK — {len(b['fast'])} fast gate(s) derived, "
        f"{len(b['build'])} build-tier, "
        f"{len(b['gate'])} `ci gate`-tier ({len(b['outside'])} outside `check`), "
        f"{len(b['exempt'])} exempt with a reason, "
        f"{len(b['parameterized'])} parameterized recipe(s) excluded."
    )
    return 0


if __name__ == "__main__":
    self_test()
    sys.exit(main(sys.argv[1:]))
