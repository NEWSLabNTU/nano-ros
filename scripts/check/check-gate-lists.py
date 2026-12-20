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
    `[metadata("tier", "build")]` (it needs something built),
    `[metadata("tier", "compile")]` (`just ci gate` only), or one of the four
    laneless tiers with a reason (`post-build`, `live`, `manual`, `verb`), or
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

import functools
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
#   [metadata("tier", "compile")]           run by `just ci gate` only (phase-584 W1)
# and four tiers in NO lane, each with a required reason (GitHub #7182 split
# the old `exempt` by what keeps a recipe out of a lane):
#   [metadata("tier", "post-build", "<why>")]  needs a build first: a build
#       step's artifacts, or a build of its own too heavy for a lane; a named
#       CI step runs it after that build
#   [metadata("tier", "live", "<why>")]        needs something outside the
#       checkout: the network, a remote, a provisioned workspace, a nightly
#       toolchain component
#   [metadata("tier", "manual", "<why>")]      run by hand: hardware no runner
#       has, or it rewrites tracked files
#   [metadata("tier", "verb", "<why>")]        not a gate: a lane verb, an
#       aggregate, a precondition reporter, or a helper another gate calls
# No attribute: a fast gate. There is no list to append to, so two pull
# requests adding gates never touch the same line (issues 0883/0884/1072), and
# the reason sits beside the recipe it explains.
LANED_TIERS = ("fast", "build", "compile")
LANELESS_TIERS = ("post-build", "live", "manual", "verb")
TIERS = ("build", "compile") + LANELESS_TIERS
# Every tier a test name can carry, in listing order.
LISTED_TIERS = LANED_TIERS + LANELESS_TIERS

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
    """Split every recipe into one bucket per tier, plus parameterized.

    Returns (buckets, problems). A recipe lands in exactly one bucket: its
    `tier` metadata names one, a recipe with parameters can never be a gate,
    and the fast lane is whatever is left over.
    """
    rec = recipes(just_text.split("\n"))
    problems: list[str] = []
    parameterized = sorted(n for n, has_args in rec.items() if has_args)
    by_tier: dict[str, list[str]] = {t: [] for t in TIERS}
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
        if tier in LANELESS_TIERS and (len(vals) < 2 or not vals[1].strip()):
            problems.append(
                f"  `{name}`: tier `{tier}` with no reason.\n"
                f'      Write `[metadata("tier", "{tier}", "<why>")]`: say why it is in no\n'
                f"      lane. A bare exemption is how a temporary one becomes permanent."
            )
        by_tier[tier].append(name)
    plain = {n for n, has_args in rec.items() if not has_args}
    fast = sorted(plain - {n for names in by_tier.values() for n in names})
    if not fast:
        problems.append(
            "  the derived FAST lane is EMPTY.\n"
            "      Refusing to report OK over nothing — the runner would too."
        )
    out = {"fast": fast, "parameterized": parameterized}
    out.update({t: sorted(v) for t, v in by_tier.items()})
    return out, problems


def laneless(b: dict[str, list[str]]) -> list[str]:
    """Every recipe in no lane, across the four laneless tiers."""
    return sorted(n for t in LANELESS_TIERS for n in b[t])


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
            if tier not in LANED_TIERS:
                problems.append(f"  `{target}`: a `[group('gate')]` recipe with tier "
                                f"`{tier}`; outside `check` a gate is fast, build or compile")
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


# A unit listing is a `just` start-up per gate (about 1 s), and one fast-lane
# run asked for the same ~16 listings five times: the harness's two nextest
# listings, then lane-contracts, lane-step-duplicates and
# default-gates-run-somewhere. One gate's listing is cached per TREE, so each is
# computed once and every caller reads the same answer:
# - the key is HEAD, the full `git diff HEAD`, every untracked file that is not
#   ignored (path and content), and PATH (a lister runs tools it finds there);
#   a different key is a different directory, so a stale entry is never read;
# - one file per gate, so a reader that asks only some gates (a lane listing)
#   never leaves an incomplete set for another: a missing entry is computed;
# - a failed listing is not cached, so it stays a red at every ask;
# - `NROS_GATE_UNIT_CACHE=0` bypasses it.
UNIT_CACHE_ROOT = REPO / "build" / "gates" / "unit-cache"


@functools.lru_cache(maxsize=None)
def tree_key() -> str | None:
    """The tree a unit listing was made from, or None when git cannot say."""
    import hashlib

    def git(*args: str) -> bytes:
        return subprocess.run(["git", "-C", str(REPO), *args], check=True,
                              capture_output=True).stdout

    try:
        h = hashlib.sha256()
        h.update(git("rev-parse", "HEAD"))
        h.update(git("diff", "HEAD", "--binary"))
        for rel in git("ls-files", "-o", "--exclude-standard", "-z").split(b"\0"):
            if not rel:
                continue
            h.update(b"\0untracked\0" + rel + b"\0")
            f = REPO / os.fsdecode(rel)
            if f.is_file() and not f.is_symlink():
                h.update(f.read_bytes())
        h.update(b"\0PATH\0" + os.environ.get("PATH", "").encode())
    except (OSError, subprocess.CalledProcessError):
        return None
    return h.hexdigest()[:24]


def _unit_cache_trailer(body: str) -> str:
    """The entry's last line: its line count and the sha256 of everything
    before it. A rename is atomic, but without an fsync a crash can leave a
    renamed file TRUNCATED, and a truncated listing parses as a shorter one,
    which a gate would then judge as complete. The trailer turns any such
    entry into a miss."""
    import hashlib

    return f"#end {body.count(chr(10))} {hashlib.sha256(body.encode()).hexdigest()}\n"


def unit_cache_load(root: Path, key: str, name: str) -> list[tuple[str, set[str]]] | None:
    try:
        text = (root / key / f"{name}.units").read_text()
    except OSError:
        return None
    body, sep, trailer = text[:-1].rpartition("\n")
    body = body + sep
    if not text.endswith("\n") or not sep or trailer + "\n" != _unit_cache_trailer(body):
        return None  # truncated, or written by a version without the trailer
    units = []
    for line in body.splitlines():
        unit, _, caps = line.partition("\t")
        units.append((unit, set(c for c in caps.split(",") if c)))
    return units or None


def unit_cache_store(root: Path, key: str, name: str, units) -> None:
    d = root / key
    try:
        if not d.is_dir():
            d.mkdir(parents=True, exist_ok=True)
            unit_cache_prune(root, keep=d)
        tmp = d / f".{name}.{os.getpid()}.tmp"
        body = "".join(f"{u}\t{','.join(sorted(c))}\n" for u, c in units)
        tmp.write_text(body + _unit_cache_trailer(body))
        os.replace(tmp, d / f"{name}.units")
    except OSError:
        pass  # a cache that cannot be written is only a slower run


UNIT_CACHE_KEEP = 8


def unit_cache_prune(root: Path, keep: Path) -> None:
    """Bounded by count: every edit makes a new key, so a tree that is worked
    on piles them up. Keep `keep` and the newest others, up to
    UNIT_CACHE_KEEP in all. A directory removed under a concurrent run only
    costs that run a recomputation: its reads miss and its writes are
    dropped."""
    import shutil

    try:
        others = sorted((p for p in root.iterdir() if p.is_dir() and p != keep),
                        key=lambda p: p.stat().st_mtime, reverse=True)
    except OSError:
        return
    for old in others[UNIT_CACHE_KEEP - 1:]:
        shutil.rmtree(old, ignore_errors=True)


def gate_units(name: str) -> list[tuple[str, set[str]]] | None:
    """The units a `[group('units')]` gate lists, each with the capabilities
    it needs beyond the gate's own (a lister line is `<unit>` or
    `<unit>\tneeds:<cap>[,<cap>]`), or None when it cannot list them. `None`
    makes the gate ONE test, which then fails when run for the same reason, so
    a broken lister is a red and never a dropped gate. Cached per tree (see
    `UNIT_CACHE_ROOT`)."""
    key = tree_key() if os.environ.get("NROS_GATE_UNIT_CACHE", "1") != "0" else None
    if key is not None:
        hit = unit_cache_load(UNIT_CACHE_ROOT, key, name)
        if hit is not None:
            return hit
    units = _list_gate_units(name)
    if units is not None and key is not None:
        unit_cache_store(UNIT_CACHE_ROOT, key, name, units)
    return units


def _list_gate_units(name: str) -> list[tuple[str, set[str]]] | None:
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
    the target. A laneless recipe is listed under its tier (`verb::`, `live::`, …), so ONE listing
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


def junit_tsv(path: Path, usage: Path | None = None) -> str:
    """`name rc wall_ms cpu_ms` per test, the pre-push log's format. The CPU
    comes from the harness's usage records (`--usage <dir>`, GitHub #7128);
    a test without one reads 0."""
    import xml.etree.ElementTree as ET
    cpu = {}
    if usage is not None and usage.is_dir():
        for f in usage.iterdir():
            for line in f.read_text().splitlines():
                parts = line.split("\t")
                if len(parts) == 3:
                    cpu[parts[0]] = parts[2]
    rows = []
    for c in ET.parse(path).getroot().iter("testcase"):
        failed = any(x.tag in ("failure", "error") for x in c)
        name = c.get('name', '')
        rows.append(f"{name}\t{1 if failed else 0}\t"
                    f"{int(float(c.get('time') or 0) * 1000)}\t{cpu.get(name, 0)}")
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
                   order: str | None = None) -> str:
    """phase-543 W4 — the harness's nextest TOOL config, generated from the
    recipes' attributes so it cannot drift from them.

    * `[group('uses:<res>')]` puts every test of that gate in the test group
      `@tool:nros-gates:<res>`, whose `max-threads` is `[resources]` in
      `.config/gate-lanes.toml`. A gate blocked on a shared lock still holds a
      slot; bounding the holders leaves slots for gates that can run.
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
    resources = tomllib.loads(LANES_FILE.read_text()).get("resources", {})
    groups = recipe_groups()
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
    rows = [(t, f"check::{n}", groups.get(n, set())) for t in LISTED_TIERS for n in b[t]]
    rows += [(t, target, g) for target, t, g in b.get("outside", [])]
    for tier, target, g in rows:

        uses = sorted(x.removeprefix("uses:") for x in g if x.startswith("uses:"))
        weight = declared_weight(g)
        if len(uses) > 1:
            raise SystemExit(f"check-gate-lists: `{n}` uses {uses}; nextest puts a "
                             "test in ONE group, so a gate may use one resource")
        if not uses and weight == 1:
            continue
        lines.append("[[profile.default.overrides]]")
        lines.append(f"filter = 'test(/^{tier}::{target}(#.*)?$/)'")
        if uses:
            lines.append(f'test-group = "@tool:{TOOL}:{uses[0]}"')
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
    # phase-584 W1: tier `compile` (was `gate`) is its own bucket, never fast.
    b, probs = classify("a:\nb:\nc:\n", {"b": ["compile"], "c": ["build"]})
    assert b["compile"] == ["b"] and b["fast"] == ["a"] and b["build"] == ["c"], (b, probs)
    # GitHub #7182: the old name is refused, not read as the new one.
    assert any("is not one of" in p for p in classify("a:\n", {"a": ["gate"]})[1])
    assert any("is not one of" in p for p in classify("a:\n", {"a": ["exempt", "x"]})[1])
    # phase-584 W1 (RFC-0131 D2): `[group('gate')]` outside `check` is a gate,
    # named by its path; a defaulted parameter is fine, a bare one is refused.
    def rec(groups, tier=None, params=()):
        attrs = [{"group": g} for g in groups]
        if tier:
            attrs.append({"metadata": ["tier", tier]})
        return {"attributes": attrs, "parameters": [{"default": d} for d in params]}
    dump = {
        "recipes": {
            "test-unit": rec(["main", "gate"], "compile", params=[""]),
            "plain": rec(["main"]),
            "needs-arg": rec(["gate"], params=[None]),
        },
        "modules": {
            "check": {"recipes": {"inside": rec(["gate"])}, "modules": {}},
            "zephyr": {"recipes": {"probe": rec(["gate", "needs:west"])}, "modules": {}},
        },
    }
    got, probs = outside_gates(dump)
    assert got == [("test-unit", "compile", {"main"}), ("zephyr::probe", "fast", {"needs:west"})], got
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
    t = {"heavy-gate": ["build"], "some-verb": ["verb", "a verb"]}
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
    assert b["verb"] == ["some-verb"] and laneless(b) == ["some-verb"], b["verb"]
    assert b["parameterized"] == ["stack-elf"], b["parameterized"]

    # A NEW recipe joins the fast lane with nothing else to edit.
    plus = mini + "\n\n[private]\ngamma-gate:\n    @true\n"
    assert classify(plus, t)[0]["fast"] == ["alpha-gate", "beta-gate", "gamma-gate"], (
        "selftest: a new recipe did not become a fast gate"
    )
    # A reason is mandatory.
    assert any("no reason" in p for p in classify(mini, {**t, "beta-gate": ["live"]})[1]), (
        "selftest: accepted an exemption with no reason"
    )
    assert any("no reason" in p for p in classify(mini, {**t, "beta-gate": ["manual", " "]})[1]), (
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
    # The unit cache gives the answer the lister gives: what is stored from a
    # parsed listing is what a later read returns, caps included, and a read
    # under another tree's key is a miss, never that tree's listing.
    import tempfile
    computed = parse_units("g", "plain\nwith-caps\tneeds:zeta,alpha\n")
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        assert unit_cache_load(root, "k1", "g") is None, "selftest: an empty cache hit"
        unit_cache_store(root, "k1", "g", computed)
        assert unit_cache_load(root, "k1", "g") == computed, (
            f"selftest: the cached listing differs from the computed one: "
            f"{unit_cache_load(root, 'k1', 'g')} != {computed}")
        assert unit_cache_load(root, "k2", "g") is None, (
            "selftest: another tree's listing was read")
        assert unit_cache_load(root, "k1", "other") is None, (
            "selftest: one gate's listing was read for another")
        # Self-checking: an entry cut short anywhere (a crash after an
        # unsynced rename) is a miss, never a shorter listing.
        entry = root / "k1" / "g.units"
        whole = entry.read_text()
        for cut in range(len(whole)):
            entry.write_text(whole[:cut])
            assert unit_cache_load(root, "k1", "g") is None, (
                f"selftest: an entry truncated to {cut} of {len(whole)} chars was read")
        entry.write_text(whole)
        assert unit_cache_load(root, "k1", "g") == computed, "selftest: the restored entry missed"
        # Bounded: a new key keeps itself and the newest others, no more
        # than UNIT_CACHE_KEEP directories in all.
        import os as _os
        for i in range(UNIT_CACHE_KEEP + 3):
            (root / f"old{i}").mkdir()
            _os.utime(root / f"old{i}", (1000 + i, 1000 + i))
        unit_cache_store(root, "fresh", "g", computed)
        left = sorted(p.name for p in root.iterdir())
        assert len(left) == UNIT_CACHE_KEEP and "fresh" in left, (
            f"selftest: the cache kept {len(left)} key dir(s): {left}")
        assert "old0" not in left, "selftest: the prune kept the oldest key, not the newest"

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
        known = {n for t in LISTED_TIERS for n in b[t]} | set(recipe_groups())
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
        usage = Path(argv[argv.index("--usage") + 1]) if "--usage" in argv else None
        print(junit_tsv(Path(argv[1]), usage), end="")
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
        if lane == "laneless":
            # The recipes in NO lane, with the reason each carries:
            # `<name>\t<tier>: <reason>` (check-default-gates-run-somewhere's R4).
            # phase-584 W1: tier `compile` is listed here too until W2/W6 give
            # it its lane (`ci`) and R4 reads that lane, so a gate moved out of
            # a laneless tier is still proved to run somewhere in between.
            tiers = recipe_tiers()
            for name in laneless(b):
                t = tiers.get(name, [""])
                print(f"{name}\t{t[0]}: {' '.join(t[1:])}")
            for name in b["compile"]:
                print(f"{name}\ttier compile: run by `just ci gate`")
            return 0
        if lane == "compile":
            print("\n".join(b["compile"] + [t for t, tier, _ in b["outside"] if tier == "compile"]))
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
    # having its recipe deleted, and this is what notices. Every tier counts as
    # present: a gate moved to `compile` or a laneless tier still exists, and
    # reading only fast + build made a tier change look like a deletion
    # (GitHub #7180).
    if not problems:
        problems = ratchet({n for t in LISTED_TIERS for n in b[t]}, load_baseline())
    problems += weight_basis_problems(b["build"], recipe_groups(), recipe_metadata("cpu-basis"))

    if problems:
        print("check-gate-lists: the gate classification does not hold\n")
        print("\n".join(problems))
        print(
            "\nA recipe in just/check.just is a FAST gate unless it carries\n"
            "`[metadata(\"tier\", \"build\")]`, `[metadata(\"tier\", \"compile\")]`, a laneless\n"
            "tier with its reason (`post-build`, `live`, `manual`, `verb`),\n"
            "or declares parameters. There is deliberately no gate list to\n"
            "append to: a shared authored list is the\n"
            "conflict issues 0883/0884/1072 measured, and no merge driver can\n"
            "fix it because GitHub rebases queue entries server-side."
        )
        return 1

    print(
        f"check-gate-lists OK — {len(b['fast'])} fast gate(s) derived, "
        f"{len(b['build'])} build-tier, "
        f"{len(b['compile'])} compile-tier ({len(b['outside'])} outside `check`), "
        + ", ".join(f"{len(b[t])} {t}" for t in LANELESS_TIERS) + " (in no lane, each with a reason), "
        f"{len(b['parameterized'])} parameterized recipe(s) excluded."
    )
    return 0


if __name__ == "__main__":
    self_test()
    sys.exit(main(sys.argv[1:]))
