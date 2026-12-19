#!/usr/bin/env python3
"""A gate CI never runs, and a gate CI runs but cannot hear — issue 1040.

Rules over one scan of `.github/workflows/`. R1 and R2 are the two halves of one
question, "does this gate report", and both halves have now failed in
production:

  R1 PLACEMENT   Every gate `just check` runs -- the derived fast lane, the
                 build tier, and the names on `default:` -- AND
                 every step of `just ci gate` must be reached by SOME workflow
                 event. A gate no event runs is invisible between local
                 full-tier runs, so its reds accumulate until whoever next runs
                 the tier finds five at once with five unrelated owners.
                 `check-api-parity` was exactly this: `grep -rl api-parity
                 .github/workflows/` returned nothing, and three unclassified
                 ledger rows landed on main on 2026-09-04 alone.

  R2 VERDICT     A placement must be able to REPORT. A GitHub `run:` block is
                 `bash -e`, so a `just check <gate>` sequenced after another
                 `just check` in the same block does not execute when the
                 earlier one is red -- and a gate that did not execute is
                 indistinguishable from one that passed.

  R3 HEARD BY CI (phase-489 W1) In the workflow holding the required `CI`
                 job, every job that runs a gate is in its `needs:` and is
                 inspected by a `sibling` line whose excused events equal the
                 job's own `if:`. Once the gate became parallel `check-*`
                 siblings, a sibling `CI` does not wait for blocks nothing.

  R4 NO CRON ON CI (phase-559 W7) The workflow holding the required `CI` has
                 no `schedule` trigger. A daily gate belongs to a tier file
                 that owns a cron (host-tests.yml, nightly.yml), where a red is
                 a verdict on `main`. On `CI`'s workflow a scheduled job is a
                 sibling `CI` excuses on every merge-gating event, so it looks
                 like part of the required check while gating nothing — and it
                 makes every scheduled run of the file a second, slower copy
                 of the merge gate. `check-build` and the Zephyr part of
                 `template-copy-out` lived that way until W7.

R2 is not hypothetical and it is why R1 alone is not enough. Measured
2026-09-05: gate.yml ran `check build`, `check no-std` and `check api-parity`
from a single `run:` block. `check build` had been red on that lane since
2026-09-01 (`workspace-all`, `workspace-features`), so on all five scheduled
runs since api-parity was wired there it NEVER EXECUTED -- while `grep -rl`
answered yes and the fix for 1040 read as landed. One red was reported for
three gates and two of them had no verdict at all. That is issue 0952's
withdrawal class (`ci::gate` prints what it withdrew for the same reason) one
level down, in YAML, where no recipe can print anything.

WHY R1's SCOPE IS THE `ci gate` LANE AND NOT JUST `check` NAMES -- issue 1226

The rule was written about gates and the SCOPE was written about `just check`,
which is narrower than the rule (the recurring shape CLAUDE.md's 2026-07-28
audit found in four gates at once). `just ci gate` has two steps that are not
`check::` names -- `test-unit` and `test-lane-contracts` -- and the second of
them reached NO workflow event, on any trigger.

That is not a hypothetical either. `test-lane-contracts` owns
`fixture_rows_all_modeled_by_matrix`, which asserts every `examples/fixtures.toml`
coordinate is modeled by a `matrix::CELLS` cell. `9ae271174` (2026-09-06) added a
`(zephyr-native-sim, cpp, cyclonedds, workspace)` fixture row and no cell; nothing
between that commit and its merge asked the question, so the lane every contributor
is told to run before every push was red on `main` for two days, and each of them
had to triage a red that was not theirs before they could read the green above it.

A step of that lane is in scope EXACTLY BECAUSE it is that lane: CLAUDE.md tells
every agent to run it before every push, so a red in it is paid by everyone, and
a step no event reaches accumulates reds between local full-tier runs for the
same reason a `check` gate does. `check::*` steps resolve through the lane
machinery below and were already covered; the rest are matched as `just <recipe>`.

WHAT THIS DOES NOT REQUIRE

Merge-gating. `check-build` is deliberately daily/manual only (host-tests.yml):
it resolves artifacts no PR job builds, and making it required once turned every
pull request red for a day (`check-lane-contracts` now forbids that shape). A
DAILY or PER-COMMIT signal is the bar here, not a blocking one -- so both rules
ask only that a verdict EXISTS somewhere, never that it gates.

MEMBERSHIP IS READ, NEVER RE-DERIVED

`check-gate-lists.py --list <lane>` is the one place lane membership lives
(issue 1072 deleted the authored `fast-serial:` registry; a fast gate is now any
recipe in `just/check.just` with no `[metadata("tier", ...)]` attribute and
no parameters; phase-543 W6 moved the build tier and the exemptions onto the
recipes too). A second derivation
here would be the two-spellings bug this repo has paid for repeatedly -- and it
would answer from a stale set the day the derivation moves again.

The same rule for the lane: the `just ci gate` step list is READ from the
`steps=(...)` array in `just/ci.just`, which is where the lane itself reads it.
An authored copy here would go stale the next time a step is added, and would go
stale in the safe-looking direction -- reporting OK over a smaller set.

Usage::

    check-default-gates-run-somewhere.py            # the gate
    check-default-gates-run-somewhere.py --survey   # gate -> events, never fails
"""

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CHECK_JUST = ROOT / "just/check.just"
CI_JUST = ROOT / "just/ci.just"
WORKFLOWS = ROOT / ".github/workflows"
GATE_LISTS = ROOT / "scripts/check/check-gate-lists.py"

EVENTS = ("pull_request", "merge_group", "push", "schedule", "workflow_dispatch",
          "workflow_run")

# ---------------------------------------------------------------------------
# Gates that need no workflow placement, each with the reason it needs none.
#
# EMPTY BY MEASUREMENT, not by weakening. Every gate in scope reaches at least
# one event today, so there is nothing to excuse and inventing entries to be
# safe would be the six-entry false baseline issue 1030 rejected for the sibling
# rule. The shape stays because the honest exemption does exist in principle --
# a gate that can only run on hardware CI does not have, say -- and when one
# turns up it belongs here with its reason, not in a bare list and not by
# quietly narrowing the scope above.
#
# NOT the place for "it is not really a gate": that classification already has a
# home in the recipe's `[metadata("tier", "exempt", ...)]`, which decides lane
# MEMBERSHIP. This
# file only ever asks whether something already in a lane is heard.
# ---------------------------------------------------------------------------
NO_PLACEMENT_NEEDED: "dict[str, str]" = {}

# ---------------------------------------------------------------------------
# R4 — a gate in NO lane (`[metadata("tier", "exempt", ...)]`) still runs
# somewhere. The exempt tier decides lane MEMBERSHIP, so R1 never asked about
# these, and phase-565 W4 found `zephyr-kconfig-stamp` declared "in no lane and
# no caller found" for six weeks while every placement gate was green.
#
# An exempt gate passes R4 when a workflow event reaches it (`just check
# <name>`, like any placement), or when it is here, which takes one of:
#
#   ("lane", why)                 it is a lane VERB (`just check fast`), whose
#                                 members R1 already covers;
#   ("caller", why, file, text)   another recipe runs it, and `text` is in
#                                 `file` (CHECKED: a caller that is deleted
#                                 fails here instead of leaving a stale excuse);
#   ("by-hand", why)              a developer lane on purpose (network, a tool
#                                 CI does not install).
# ---------------------------------------------------------------------------
EXEMPT_NO_PLACEMENT: "dict[str, tuple]" = {
    "build": ("lane", "lane verb: the build tier through the gate harness"),
    "default": ("lane", "lane verb: what a bare `just check` runs"),
    "fast": ("lane", "lane verb: the fast tier through the gate harness"),
    "fast-parallel": ("lane", "lane verb: the fast tier, parallel spelling"),
    "fast-serial": ("lane", "lane verb: the fast tier, serial spelling"),
    "workspace": ("lane", "aggregate: depends on `workspace-fmt` and names where its jobs went"),
    "cpp": ("lane", "aggregate (issue 2683): `cpp-fmt` and the four C++ build gates, each its own gate test"),
    "action-client-arena-budget": ("caller", "reads built images; `build-test-fixtures` runs it",
                                   "justfile", "just check action-client-arena-budget"),
    "archive-lang-items": ("caller", "needs a built CMake link line; `build-test-fixtures` runs it",
                           "justfile", "bash scripts/check-archive-lang-items.sh"),
    "sdk-seed-mirrors-live": ("caller", "NETWORK (the GitHub API); `sdk-index`, which gate.yml runs, runs it",
                              "just/check/workflows.just", "python3 scripts/check-sdk-seed-mirrors-live.py"),
    "zephyr-pin-drift": ("caller", "reads the HOST's provisioned Zephyr workspaces; the Zephyr fixture lane's precondition runs it",
                         "justfile", "python3 scripts/check-zephyr-pin-drift.py"),
    "nextest-test-filters": ("caller", "needs the test binaries; `test-all` runs it first",
                             "justfile", "just check nextest-test-filters"),
    "nuttx-libc-graph": ("caller", "needs NuttX workspace entries; `just nuttx build-fixtures` runs it",
                         "just/nuttx.just", "just check nuttx-libc-graph"),
    "cli-clippy": ("caller", "part of a lane gate's body",
                   "just/check/lanes.just", "just check cli-clippy"),
    # GitHub #6682 -- the CLI checked for an arm64 host, inside `test-targets`.
    "cli-aarch64": ("caller", "part of a lane gate's body",
                    "just/check/lanes.just", "just check cli-aarch64"),
    "board-runner-resolves": ("caller", "its test is in `cli-tests`' `--workspace` run",
                              "just/check/lanes.just",
                              "gate-nextest.sh cli-tests-cli --manifest-path packages/cli/Cargo.toml --workspace"),
    "cli-embedded-files": ("caller", "needs a fresh release `nros` and its dep-info; `cli-tests` runs it after the CLI is built",
                           "just/check/lanes.just", "just check cli-embedded-files"),
    "tier-preconditions": ("caller", "a precondition reporter at the head of `just ci`",
                           "just/ci.just", "steps=(check::tier-preconditions)"),
    "deny": ("by-hand", "developer lane (RFC-0104 D8): needs cargo-deny and the network"),
    "ivc-fsp": ("by-hand", "GitHub #7180: needs NVIDIA's Orin SPE FSP tree (NV_SPE_FSP_DIR), "
                "which no runner carries"),
    "workspace-embedded": ("caller", "the embedded half of `workspace-all`, run beside its host half",
                           "just/check/lanes.just", "just check workspace-embedded &"),
    "submodule-drift": ("caller", "the first probe of `check-tier-preconditions`",
                        "scripts/check-tier-preconditions.sh", "bash scripts/check-submodule-drift.sh"),
    "sdk-index": ("caller", "network; gate.yml's SDK-index job runs its three commands as steps",
                  ".github/workflows/gate.yml",
                  "run: python3 scripts/sdk/verify-index.py nros-sdk-index.toml"),
    "island-shaped-workspace": ("caller", "phase-567 W4: the tail of `workspace-all`'s body",
                                "just/check/lanes.just", "just check island-shaped-workspace"),
    "census-launch-change": ("caller", "#6805: the tail of `workspace-all`'s body, after the island workspace",
                             "just/check/lanes.just", "just check census-launch-change"),
    "island-shaped-zephyr-regen": ("by-hand", "phase-567 W4: rewrites a tracked fixture when "
                                   "`island-shaped-zephyr` reports it stale"),
}

# The exempt gates that run NOWHERE today, measured when R4 landed. A RATCHET:
# it may only shrink. A new exempt gate that no workflow reaches fails, and an
# entry here that a workflow now reaches (or whose recipe is gone) must leave.
EXEMPT_ORPHAN_BASELINE: "frozenset[str]" = frozenset()
# EMPTY since 2026-11-16, when the seven it held were each placed, excused or
# deleted: stack-floor moved to the fast tier; zephyr-kconfig-symbols runs in
# nightly.yml; workspace-embedded, submodule-drift and sdk-index are excused
# above with checked callers; `zenoh` (a duplicate of workspace-features'
# clippy line) and `zenoh-archive` (superseded by the zenoh_archive_symbols
# test, and reading a path the build stopped writing at phase-150) were
# deleted. Two of the seven had been broken all along.


def exempt_gates():
    """`{name: reason}` for every gate in no lane, from the one derivation."""
    out = subprocess.run(
        [sys.executable, str(GATE_LISTS), "--list", "exempt"],
        capture_output=True, text=True, cwd=str(ROOT),
    )
    if out.returncode != 0:
        raise SystemExit(
            "check-default-gates-run-somewhere: `check-gate-lists.py --list exempt` "
            f"failed:\n{out.stderr.strip()}")
    rows = {}
    for line in out.stdout.splitlines():
        if line.strip():
            name, _, why = line.partition("\t")
            rows[name.strip()] = why.strip()
    return rows


def exempt_errors(exempt, place, table, baseline, read=None):
    """R4 over `exempt` ({name: reason}); `read(path) -> text` for callers."""
    read = read or (lambda f: (ROOT / f).read_text() if (ROOT / f).exists() else "")
    errs = []
    for name in sorted(exempt):
        placed = bool(place.get(name))
        entry = table.get(name)
        if entry and entry[0] == "caller":
            _kind, _why, f, text = entry
            if text not in read(f):
                errs.append(f"`just check {name}` is excused as run by a caller, but "
                            f"`{text}` is no longer in {f}: the caller went, so the gate "
                            "runs nowhere. Place it in a workflow or name its new caller.")
            continue
        if entry:
            continue
        if name in baseline:
            if placed:
                errs.append(f"`just check {name}` is now reached by a workflow: remove it "
                            "from EXEMPT_ORPHAN_BASELINE (the ratchet only shrinks).")
            continue
        if not placed:
            errs.append(
                f"`just check {name}` is in NO lane (tier exempt: {exempt[name] or 'no reason'})\n"
                "      and no workflow runs it, so its reds are never reported. Run it in\n"
                "      a workflow job whose host provides what it needs, or excuse it in\n"
                "      EXEMPT_NO_PLACEMENT (a lane verb, a checked caller, or by-hand).")
    for name in sorted((set(table) | baseline) - set(exempt)):
        errs.append(f"`{name}` is excused in R4's tables but is no exempt gate: remove it.")
    return errs


# Gates allowed to sit behind another gate in one `run:` block. Same reasoning
# as above, and the same emptiness: after the 2026-09-05 split every placement
# in the tree is first in its own block, and a shared block has no upside worth
# an exemption -- splitting a step costs three lines of YAML.
SHADOWED_PLACEMENT_OK: "dict[str, str]" = {}


def lane_members(lane):
    """Gate names in `lane`, from the ONE derivation that owns them."""
    out = subprocess.run(
        [sys.executable, str(GATE_LISTS), "--list", lane],
        capture_output=True, text=True, cwd=str(ROOT),
    )
    if out.returncode != 0:
        raise SystemExit(
            f"check-default-gates-run-somewhere: `check-gate-lists.py --list {lane}` "
            f"failed — membership has exactly one home and it did not answer:\n"
            f"{out.stderr.strip()}"
        )
    return [n.strip() for n in out.stdout.split() if n.strip()]


def default_list():
    """The recipes `just check` runs with no argument."""
    for line in CHECK_JUST.read_text().splitlines():
        m = re.match(r"^default:\s*(.+?)\s*$", line)
        if m:
            return m.group(1).split()
    return []


def _constant_false(guard):
    """True for a guard that can never hold: `false`, `${{ false }}`, or a
    conjunction (no `||`) with a literal `false` conjunct."""
    g = re.sub(r"^\s*if:\s*(>-?|\|)?", "", guard.strip()).strip()
    m = re.fullmatch(r"\$\{\{(.*)\}\}", g, re.S)
    if m:
        g = m.group(1).strip()
    if "||" in g:
        return False
    return any(c.strip().strip("()").strip() in ("false", "0")
               for c in g.split("&&"))


def _events_of(guard, wf_events):
    """Which of the workflow's events this `if:` guard admits.

    Over-approximates, like `check-lane-contracts._events_of` and for the same
    reason: this decides whether a gate is HEARD, and crediting an event too
    many costs a missed finding only if the guard was already narrower than it
    looks, while crediting too few invents findings nobody can act on.
    """
    if not guard:
        return set(wf_events)
    if _constant_false(guard):
        # issue 1617 (W8): `if: false` admits NO event. Over-approximating it
        # to "every event" credited a disabled step with running everywhere.
        return set()
    in_list = re.search(r"fromJSON\(\s*'\[([^\]]*)\]'\s*\)\s*,\s*github\.event_name", guard)
    if in_list:
        named = set(re.findall(r"['\"](" + "|".join(EVENTS) + r")['\"]", in_list.group(1)))
        if guard[: in_list.start()].rstrip().endswith("!"):
            return set(wf_events) - named
        return (named & set(wf_events)) or named
    eq = set(re.findall(r"github\.event_name\s*==\s*['\"](" + "|".join(EVENTS) + r")['\"]", guard))
    if eq:
        return (eq & set(wf_events)) or eq
    ne = set(re.findall(r"github\.event_name\s*!=\s*['\"](" + "|".join(EVENTS) + r")['\"]", guard))
    if ne and "||" not in guard:
        return set(wf_events) - ne
    return set(wf_events)


def run_blocks():
    """[(workflow, events, [command lines])] — one entry per `run:` block.

    Text-scanned, not YAML-parsed. The unit that matters is the `run:` BLOCK,
    because that is the unit `bash -e` aborts: two `just check` lines in one
    block share a fate, and two in adjacent steps do not. A YAML load would give
    the same blocks and would also have to re-implement the `if:` handling, so
    it buys nothing here.

    A step's own `if:` wins over the workflow's event list, including the folded
    form whose events live on continuation lines — reading only the `if:` line
    credits every step with every event the workflow declares, which is the
    scanner bug issue 1030 had to fix in the sibling gate before its rule could
    fire at all.
    """
    out = []
    if not WORKFLOWS.is_dir():
        return out
    for path in sorted(WORKFLOWS.glob("*.yml")) + sorted(WORKFLOWS.glob("*.yaml")):
        lines = path.read_text().split("\n")
        wf_events = set(re.findall(r"^\s{2}(" + "|".join(EVENTS) + r")\s*:", "\n".join(lines), re.M))
        guard, guard_indent = "", None
        block, block_indent = None, None
        for line in lines:
            stripped = line.strip()
            indent = len(line) - len(line.lstrip())
            # Inside a `run:` block: everything more-indented than the key.
            if block is not None:
                if not stripped or indent > block_indent:
                    block.append(stripped)
                    continue
                out.append((path.name, _events_of(guard, wf_events), block))
                block, block_indent = None, None
            if re.match(r"^\s*- (name|uses|run):", line):
                if re.match(r"^\s*- (name|uses):", line):
                    guard, guard_indent = "", None
            m_if = re.match(r"^(\s+)if:", line)
            if m_if:
                guard, guard_indent = line, len(m_if.group(1))
                continue
            if guard and guard_indent is not None:
                if (stripped and indent > guard_indent
                        and not re.match(r"^(name|uses|run|with|env|shell|id|"
                                         r"continue-on-error|timeout-minutes):", stripped)):
                    guard += "\n" + line
                    continue
                guard_indent = None
            m_run = re.match(r"^(\s*)-?\s*run:\s*(\S.*)?$", line)
            if m_run:
                inline = (m_run.group(2) or "").strip()
                if inline and inline not in ("|", ">", "|-", ">-", "|+", ">+"):
                    out.append((path.name, _events_of(guard, wf_events), [inline]))
                else:
                    block, block_indent = [], indent
        if block is not None:
            out.append((path.name, _events_of(guard, wf_events), block))
    return out


def lane_gates(lane, fast, build, default):
    """`just check <lane>` -> the gate names it runs."""
    if lane in ("fast", "fast-serial", "fast-parallel"):
        return set(fast)
    if lane in ("build", "build-serial"):
        return set(build)
    if lane == "default":
        out = set()
        for name in default:
            out |= lane_gates(name, fast, build, default)
        return out
    return {lane}


def _ci_lane_body(lane):
    """The body lines of `just ci <lane>`, continuation-joined."""
    text = CI_JUST.read_text() if CI_JUST.exists() else ""
    m = re.search(r"^%s(?:\s+\w+=\S*)*:.*$" % re.escape(lane), text, re.M)
    if not m:
        return []
    body, started = [], False
    for line in text[m.end():].split("\n"):
        if not started:
            started = True
        if line and not line[:1].isspace():
            break
        body.append(line)
    # A module-qualified PRIVATE delegate (`just ci::_gate-inner`, issue 2602's
    # host lock wraps the gate's body) is the same recipe split in two, so its
    # body is this lane's too.
    for d in sorted(set(re.findall(r"just ci::(_[\w-]+)", "\n".join(body)))):
        if d != lane:
            body += _ci_lane_body(d)
    return body


def ci_gate_steps():
    """The steps of `just ci gate`, read from the lane's own `steps=(...)` array.

    Issue 1226 — this is R1's second scope. `check::<name>` steps resolve through
    `lane_gates` like any other gate; the rest are plain recipes (`test-unit`,
    `test-lane-contracts`) that no `just check` name reaches, so nothing here
    asked whether a workflow runs them, and one of the two did not.

    Read, never re-derived: an authored copy would answer from a stale set the
    next time the lane gains a step, and in the direction that reports OK.

    phase-584 W2: the gate now runs ONE lane (`just check lane ci`), so its
    steps are that lane's, from the harness's own listing
    (`check-gate-lists.py --lane-steps <lane>`). A body that still writes a
    `steps=(...)` array is read as before.
    """
    for line in _ci_lane_body("gate"):
        if line.lstrip().startswith("#"):
            continue
        m = re.search(r"^\s*steps=\(([^)]*)\)", line)
        if m:
            return m.group(1).split()
        m = re.search(r"\bjust check lane ([A-Za-z0-9_-]+)", line)
        if m:
            return lane_steps(m.group(1))
    return []


def lane_steps(lane):
    """The `just` addresses gate lane `lane` runs (phase-584 W2)."""
    tool = ROOT / "scripts" / "check" / "check-gate-lists.py"
    r = subprocess.run([sys.executable, str(tool), "--lane-steps", lane],
                       capture_output=True, text=True)
    if r.returncode != 0:
        sys.stderr.write(r.stderr)
        return []
    return [s for s in r.stdout.split() if s]


def ci_gate_check_gates(steps, fast, build, default):
    """The gates the `check::<name>` steps of `just ci gate` run — issue 1739.

    R1 credited those steps as covered "through the lane", and for a lane name
    (`check::fast`) that is right: its members are in scope already. But a step
    naming ONE gate that is lane-EXEMPT (`check::launch-resolve-fresh`) is in
    no lane, so it fell through both scopes: adding `check::book-identifiers`
    (exempt, run by no workflow) to the lane passed while adding the
    non-`check::` step `doctor` failed. Every gate the lane's `check::` steps
    reach is in scope, whichever lane (if any) it belongs to.
    """
    out = set()
    for st in steps:
        if st.startswith("check::"):
            out |= lane_gates(st[len("check::"):], fast, build, default)
    return out


def ci_lane_recipes(lane, recipes):
    """Which of `recipes` a `just ci <lane>` invocation reaches.

    Bounded to the lane's own body, exactly like `ci_lane_gates` and for the same
    reason. A forwarder whose body is empty (`l1: gate`) therefore credits
    nothing, which is the conservative direction: `just ci l1` appears inside a
    heredoc in `automation.yml` (`notify`), and crediting a step from a line that only
    TELLS a human to run it is how a placement gate stops being one.
    """
    body = "\n".join(l for l in _ci_lane_body(lane) if not l.lstrip().startswith("#"))
    return {r for r in recipes if re.search(r"(?<![\w-])%s(?![\w-])" % re.escape(r), body)}


def ci_lane_gates(lane, depth, fast, build, default):
    """`just ci <lane> [depth]` -> the gate names it reaches.

    Bounded at one hop on purpose: a tier reaches gates by naming `just check`
    (bare, or with an argument) or a `check::<gate>` step, and both are visible
    in the tier's own body. A full recipe-graph walk would over-attribute --
    `ci::matrix`'s `case` arms are two branches of which a given invocation runs
    exactly one, and crediting both makes `check::default` look merge-gating
    when only `_matrix-build` runs in the queue.
    """
    if lane == "matrix" and depth in ("run", "build"):
        lane = "_matrix-" + depth
    out = set()
    for line in _ci_lane_body(lane):
        if line.lstrip().startswith("#"):
            continue
        for m in re.finditer(r"check::([a-z0-9-]+)", line):
            out |= lane_gates(m.group(1), fast, build, default)
        for m in re.finditer(r"\bjust\s+check\b([^\n|&;]*)", line):
            args = [w for w in m.group(1).split() if re.fullmatch(r"[a-z0-9-]+", w)]
            out |= lane_gates(args[0] if args else "default", fast, build, default)
        for m in re.finditer(r"\bjust\s+ci::(_?[a-z0-9-]+)", line):
            if m.group(1) != lane:
                out |= ci_lane_gates(m.group(1), None, fast, build, default)
    return out


def placements(fast, build, default, recipes=()):
    """{gate: [(workflow, events, shadowed_by)]} over every workflow `run:` block.

    `recipes` are the non-`check::` steps of `just ci gate` (issue 1226): they are
    invoked as a bare `just <recipe>`, and they share R1 and R2 with the gates —
    a lane step CI never runs is invisible the same way, and one sequenced behind
    a red step in the same `run:` block reports nothing the same way.
    """
    found = {}
    for wf, events, cmds in run_blocks():
        seen_gate = None
        for cmd in cmds:
            if cmd.startswith("#"):
                continue
            hits = set()
            m = re.search(r"\bjust\s+check\b([^\n|&;#]*)", cmd)
            if m:
                args = [w for w in m.group(1).split() if re.fullmatch(r"[a-z0-9-]+", w)]
                hits |= lane_gates(args[0] if args else "default", fast, build, default)
            m = re.search(r"\bjust\s+ci\s+([a-z0-9-]+)(?:\s+([a-z0-9-]+))?", cmd)
            if m:
                hits |= ci_lane_gates(m.group(1), m.group(2), fast, build, default)
                hits |= ci_lane_recipes(m.group(1), recipes)
            for r in recipes:
                if re.search(r"\bjust\s+%s(?![\w-])" % re.escape(r), cmd):
                    hits.add(r)
            if not hits:
                continue
            named = sorted(hits)[0] if len(hits) == 1 else None
            for gate in hits:
                found.setdefault(gate, []).append((wf, frozenset(events), seen_gate))
            seen_gate = seen_gate or named or "a lane"
    return found


PORT_SMOKE = "test-c-port"


def port_smoke_recipes():
    """Every `<module>::test-c-port` recipe, asked of `just` itself — issue 1720.

    R1's third scope. The platform C-port smokes boot the REAL kernel over the
    port's own `platform.c`; they are the only runtime test of a port's
    allocator (issue 1717's exhausted-pool NULL, 1719's realloc), and for as
    long as they lived in `[group("debug")]` no workflow ran them — the FreeRTOS
    one stopped LINKING and nothing noticed. They are not `just check` names and
    not `ci gate` steps, so neither earlier scope could see them.

    The set is `just --summary`'s, never a list written here: modules `import`
    other files (`zephyr::test-c-port` is defined in `zephyr-dev.just`), so a
    text scan of `just/*.just` is a second derivation of the recipe graph, and a
    new platform's smoke would join it only if someone remembered.
    """
    out = subprocess.run(["just", "--summary"], capture_output=True, text=True, cwd=str(ROOT))
    if out.returncode != 0:
        raise SystemExit(
            "check-default-gates-run-somewhere: `just --summary` failed — the port-smoke "
            f"scope (issue 1720) has one source and it did not answer:\n{out.stderr.strip()}"
        )
    return sorted(n for n in out.stdout.split() if n.endswith("::" + PORT_SMOKE))


def _port_smoke_re(smoke):
    """`just <module> test-c-port` or `just <module>::test-c-port`, literally."""
    mod = smoke.split("::", 1)[0]
    return re.compile(r"\bjust\s+%s(?:\s+|::)%s(?![\w-])" % (re.escape(mod), re.escape(PORT_SMOKE)))


def port_smoke_placements(blocks, smokes):
    """{smoke: [(workflow, events, shadowed_by)]}, same shape as `placements`.

    A `${{ matrix.plat }}` module credits nothing — the scanner cannot resolve
    it, and crediting a template with every module is how a placement gate
    stops being one. Shadowing is judged against ANY earlier `just` command in
    the block, since a smoke sequenced after a build shares its fate.
    """
    found = {}
    for wf, events, cmds in blocks:
        seen = None
        for cmd in cmds:
            if cmd.startswith("#"):
                continue
            for s in smokes:
                if _port_smoke_re(s).search(cmd):
                    found.setdefault(s, []).append((wf, frozenset(events), seen))
            if re.search(r"\bjust\s+[a-z]", cmd):
                seen = seen or cmd.split("#")[0].strip()
    return found


def port_smoke_errors(smokes, place):
    """R1 (placement) and R2 (verdict) over the port smokes."""
    errs = []
    for s in smokes:
        where = place.get(s, [])
        mod = s.split("::", 1)[0]
        if not where:
            errs.append(
                f"`just {mod} {PORT_SMOKE}` runs in NO workflow.\n"
                f"      A platform C-port smoke boots the real kernel over the port's\n"
                f"      `platform.c`; it is the only runtime test of that port's\n"
                f"      allocator. With no event reaching it, the FreeRTOS one stopped\n"
                f"      LINKING and nothing noticed (issue 1720). Give it its own step\n"
                f"      in the lane that provisions its kernel (nightly.yml's platform\n"
                f"      sweep / Zephyr cron), spelled literally — a `${{{{ matrix.plat }}}}`\n"
                f"      template is not a placement this gate can read."
            )
            continue
        shadowed = sorted({f"{wf} (behind `{sh}`)" for wf, _ev, sh in where if sh})
        if shadowed:
            errs.append(
                f"`just {mod} {PORT_SMOKE}` is SEQUENCED BEHIND another `just` command in\n"
                f"      the same `run:` block: {', '.join(shadowed)}. A red there means\n"
                f"      this never executes (issue 1040's R2). Give it its own step."
            )
    return errs


# ---------------------------------------------------------------------------
# R3 — phase-489 W1. A gate job the required aggregator does not inspect.
#
# R1 asks whether SOME event runs a gate. That stopped being enough when the
# one `check` job became parallel `check-*` siblings: a sibling missing from
# `CI`'s `needs:` still runs, still goes red, and blocks nothing — R1 green, the
# gate decorative. And a sibling skipped on an event it has work on reads as
# `skipped`, which an aggregator that accepts skips turns into a pass.
#
# So, in the workflow that holds the required `CI` job: every job that runs a
# gate (`just check …`, or a non-`check` step of `just ci gate`) must be in
# `CI`'s `needs:` AND have a `sibling <job> "${{ needs.<job>.result }}"
# "<events>"` line in its step, whose <events> equal the events the job's OWN
# `if:` admits. That list is what the aggregator excuses a skip on; one wider
# than the job's `if:` excuses a skip on an event the job should have run on.
# Read from YAML, not text: the shape is jobs, needs and a job-level `if:`.
# ---------------------------------------------------------------------------
AGGREGATOR_NAME = "CI"
_SIBLING = re.compile(
    r'^\s*sibling\s+(\S+)\s+"\$\{\{\s*needs\.([A-Za-z0-9_-]+)\.result\s*\}\}"\s+"([^"]*)"',
    re.M)


def aggregator_errors(text, wf_name, recipes):
    """[error] for one workflow's text; [] when it has no `CI` job.

    Returns (errors, examined) — `examined` counts the gate jobs checked, so a
    caller can refuse a pass over nothing.
    """
    import yaml

    doc = yaml.safe_load(text) or {}
    jobs = doc.get("jobs") or {}
    agg = [j for j, b in jobs.items() if isinstance(b, dict) and b.get("name") == AGGREGATOR_NAME]
    if not agg:
        return [], 0
    aid = agg[0]
    abody = jobs[aid]
    needs = abody.get("needs") or []
    needs = [needs] if isinstance(needs, str) else list(needs)
    run = "\n".join(str(st.get("run", "")) for st in abody.get("steps") or [] if isinstance(st, dict))
    listed = {}
    errs = []
    for m in _SIBLING.finditer(run):
        if m.group(1) != m.group(2):
            errs.append(f"{wf_name}: `{aid}` checks `sibling {m.group(1)}` against "
                        f"`needs.{m.group(2)}.result` — a verdict read for the wrong job.")
        listed[m.group(1)] = set(m.group(3).split())
    wf_events = set(re.findall(r"^\s{2}(" + "|".join(EVENTS) + r")\s*:", text, re.M))
    on = doc.get("on", doc.get(True)) or {}
    if "schedule" in (on if isinstance(on, (dict, list)) else [on]):
        errs.append(
            f"{wf_name}: holds the required `{AGGREGATOR_NAME}` and has a `schedule` trigger (R4).\n"
            f"      A daily job here is a sibling `{AGGREGATOR_NAME}` excuses on every merge-gating\n"
            f"      event — it reads as part of the required check and gates nothing.\n"
            f"      Move it to a tier file that owns a cron (host-tests.yml, nightly.yml;\n"
            f"      phase-559 W7) and drop the trigger.")
    for n in needs:
        if n not in jobs:
            errs.append(f"{wf_name}: `{aid}` needs `{n}`, which is not a job here.")
    for name in sorted(set(listed) - set(jobs)):
        errs.append(f"{wf_name}: `{aid}` inspects `sibling {name}`, which is not a job here.")
    gate_re = re.compile(r"\bjust\s+(?:check\b|(?:%s)(?![\w-]))"
                         % "|".join(re.escape(r) for r in recipes) if recipes else r"\bjust\s+check\b")
    examined = 0
    for jid, body in jobs.items():
        if jid == aid or not isinstance(body, dict):
            continue
        runs = [str(st.get("run", "")) for st in body.get("steps") or [] if isinstance(st, dict)]
        cmds = [ln for r in runs for ln in r.split("\n") if not ln.lstrip().startswith("#")]
        if not any(gate_re.search(ln) for ln in cmds):
            continue
        examined += 1
        if jid not in needs:
            errs.append(
                f"{wf_name}: job `{jid}` runs a gate and is not in `{aid}`'s `needs:`.\n"
                f"      It still runs and still goes red — and blocks nothing, because the\n"
                f"      required `{AGGREGATOR_NAME}` context never waits for it (phase-489 W1).")
            continue
        if jid not in listed:
            errs.append(
                f"{wf_name}: job `{jid}` runs a gate and `{aid}` never inspects its result.\n"
                f"      Give it a `sibling {jid} \"${{{{ needs.{jid}.result }}}}\" \"<events>\"` line —\n"
                f"      `needs:` alone passes on a skip (GitHub reports skipped as success).")
            continue
        guard = body.get("if")
        own = _events_of(f"if: {guard}" if guard else "", wf_events)
        if listed[jid] != own:
            errs.append(
                f"{wf_name}: `{aid}` excuses a skip of `{jid}` on {sorted(listed[jid])}, but\n"
                f"      its own `if:` runs it on {sorted(own)}. The two lists are one fact:\n"
                f"      an excuse wider than the `if:` turns a skip on a working event into a\n"
                f"      pass, a narrower one fails `{AGGREGATOR_NAME}` on an event it has no work on.")
    return errs, examined


def aggregator_scan(recipes):
    errs, examined = [], 0
    if not WORKFLOWS.is_dir():
        return errs, examined
    for path in sorted(WORKFLOWS.glob("*.yml")) + sorted(WORKFLOWS.glob("*.yaml")):
        e, n = aggregator_errors(path.read_text(), path.name, recipes)
        errs += e
        examined += n
    return errs, examined


def self_test():
    """Prove both rules can fail. Runs on the NORMAL path, every invocation —
    a negative control nobody runs decays into a comment."""
    ok = True

    def chk(desc, cond):
        nonlocal ok
        if not cond:
            print(f"self-test FAILED: {desc}", file=sys.stderr)
            ok = False

    # The parse must find the real lists, not empty ones that pass vacuously.
    fast, build, default = lane_members("fast-serial"), lane_members("build-serial"), default_list()
    chk("the fast lane is empty", len(fast) > 50)
    chk("the build lane is empty", len(build) > 5)
    chk("`default:` did not parse", bool(default))
    chk("a lane name looks wrong",
        all(re.fullmatch(r"[a-z0-9-]+", n) for n in fast + build + default))

    # R1's expansion: `just check fast` IS every fast gate, not the literal name.
    chk("`fast` does not expand to the lane",
        lane_gates("fast", fast, build, default) == set(fast))
    chk("a bare `just check` does not reach the build tier",
        set(build) <= lane_gates("default", fast, build, default))

    # R1's second scope — issue 1226. The step list must PARSE (an empty one
    # reports OK over nothing, which is how the scope was narrow in the first
    # place), and it must contain steps that are not `check::` names, since those
    # are the ones no `just check` lane covers.
    steps = ci_gate_steps()
    chk("the `just ci gate` step list did not parse", len(steps) >= 2)
    recipes = [s for s in steps if not s.startswith("check::")]
    chk("no non-`check::` step in `ci gate` — R1's second scope is vacuous",
        bool(recipes))
    chk("a `ci gate` step name looks wrong",
        all(re.fullmatch(r"[a-z0-9:-]+", s) for s in steps))
    # Issue 1739 — a `check::<one exempt gate>` step is IN SCOPE, not assumed
    # covered by a lane it is not in; a lane-name step expands to its members.
    g = ci_gate_check_gates(["check::fast", "check::lane-exempt-x", "test-unit"],
                            ["f1", "f2"], ["b1"], ["fast"])
    chk("a `check::` step naming one lane-exempt gate fell out of R1's scope",
        g == {"f1", "f2", "lane-exempt-x"})

    # A recipe step is credited by a bare `just <recipe>` and NOT by a line that
    # merely mentions it — `just ci l1` sits inside a heredoc in automation.yml (notify)
    # telling a human what to run, and crediting that is how this stops being a
    # placement gate.
    probe_recipes = ["test-lane-contracts"]
    def _hits(cmd):
        return {r for r in probe_recipes
                if re.search(r"\bjust\s+%s(?![\w-])" % re.escape(r), cmd)}
    chk("a bare `just <recipe>` is not credited as a placement",
        _hits("just test-lane-contracts") == {"test-lane-contracts"})
    chk("a longer recipe name is credited to the shorter one",
        _hits("just test-lane-contracts-extra") == set())
    chk("prose naming a recipe is credited as a placement",
        _hits("run `test-lane-contracts` before pushing") == set())

    # R2's shadow detection, on the exact shape measured on 2026-09-05.
    blocks = run_blocks()
    chk("no `run:` block was scanned at all", len(blocks) > 10)
    probe = ["source ./activate.sh", "just check build", "just check api-parity"]
    seen, shadow = None, {}
    for cmd in probe:
        hits = set()
        m = re.search(r"\bjust\s+check\b([^\n|&;#]*)", cmd)
        if m:
            args = [w for w in m.group(1).split() if re.fullmatch(r"[a-z0-9-]+", w)]
            if args:
                hits = {args[0]}
        for g in hits:
            shadow[g] = seen
        seen = seen or (sorted(hits)[0] if len(hits) == 1 else None)
    chk("a leading `just check` is not credited as unshadowed", shadow.get("build") is None)
    chk("a trailing `just check` is not seen as shadowed", shadow.get("api-parity") == "build")

    # The event reader decides which lane a placement counts for.
    allev = {"pull_request", "merge_group", "push", "schedule"}
    chk("no `if:` must mean every event the workflow declares",
        _events_of("", allev) == allev)
    chk("a fromJSON list must narrow to exactly those events",
        _events_of("""if: ${{ contains(fromJSON('["schedule","workflow_dispatch"]'),"""
                   """ github.event_name) }}""", allev) == {"schedule"})
    chk("a folded guard must keep the events on its continuation lines",
        _events_of("        if: >-\n"
                   "          ${{ contains(fromJSON('[\"pull_request\"]'), github.event_name)\n"
                   "              && !cancelled() }}", allev) == {"pull_request"})
    chk("`if: false` must admit no event (issue 1617)", _events_of("if: false", allev) == set())
    chk("`if: ${{ false }}` must admit no event", _events_of("if: ${{ false }}", allev) == set())
    chk("a false conjunct must admit no event",
        _events_of("if: ${{ false && github.event_name == 'push' }}", allev) == set())
    chk("`false || x` is not constant",
        _events_of("if: ${{ false || github.event_name == 'push' }}", allev) == {"push"})
    chk("an exclusion OR-ed with a non-event condition must not exclude",
        _events_of("if: ${{ always() && (github.event_name != 'pull_request'"
                   " || needs.changes.outputs.code == 'true') }}", allev) == allev)

    # R1's third scope — issue 1720. The derivation must find the real smokes
    # (an empty set reports OK over nothing), and the placement reader must
    # credit a literal spelling, refuse a templated one, and REPORT a smoke no
    # block runs — the planted negative control, on the normal path.
    smokes = port_smoke_recipes()
    chk("`just --summary` found fewer than 3 `test-c-port` recipes — the port-smoke "
        "scope is vacuous", len(smokes) >= 3)
    probe_smokes = ["threadx_linux::test-c-port", "freertos::test-c-port"]
    synth = [
        ("probe.yml", {"schedule"}, ["source ./activate.sh", "just threadx_linux test-c-port"]),
        ("probe.yml", {"schedule"}, ["just ${{ matrix.plat }} test-c-port"]),
        ("probe.yml", {"schedule"}, ["just freertos build-all", "just freertos::test-c-port"]),
    ]
    sp = port_smoke_placements(synth, probe_smokes)
    chk("a literal `just <mod> test-c-port` is not credited",
        [w for w, _e, sh in sp.get("threadx_linux::test-c-port", []) if sh is None] == ["probe.yml"])
    chk("a `just <mod>::test-c-port` behind another `just` is not seen as shadowed",
        [sh for _w, _e, sh in sp.get("freertos::test-c-port", [])] == ["just freertos build-all"])
    sp_unrun = port_smoke_placements(synth[1:2], probe_smokes)
    chk("a templated `${{ matrix.plat }}` placement is credited (it must credit nothing)",
        sp_unrun == {})
    chk("an unplaced smoke is not reported",
        len(port_smoke_errors(probe_smokes, sp_unrun)) == len(probe_smokes))
    chk("a placed smoke is reported",
        port_smoke_errors(["threadx_linux::test-c-port"], sp) == [])

    # R3 — phase-489 W1. Synthetic workflows: the planted defects must each be
    # reported, and the well-formed one must not.
    def wf(needs, sib_events, job_if="${{ always() && contains(fromJSON('[\"merge_group\"]'), github.event_name) }}"):
        sib = (f'          sibling t "${{{{ needs.t.result }}}}" "{sib_events}"\n'
               if sib_events is not None else "")
        return ("on:\n  pull_request:\n  merge_group:\njobs:\n"
                "  t:\n"
                f"    if: {job_if}\n"
                "    steps:\n      - run: just test-unit\n"
                "  w:\n    steps:\n      - run: just setup-launch-resolve\n"
                f"  ci-ok:\n    name: CI\n    needs: [{needs}]\n    steps:\n      - run: |\n"
                + sib + "          true\n")
    good, n_good = aggregator_errors(wf("t", "merge_group"), "probe.yml", ["test-unit"])
    chk(f"R3 reports a well-formed aggregator: {good}", good == [] and n_good == 1)
    e, _ = aggregator_errors(wf("w", "merge_group"), "probe.yml", ["test-unit"])
    chk("R3 misses a gate job absent from `needs:`", any("not in `ci-ok`'s `needs:`" in x for x in e))
    e, _ = aggregator_errors(wf("t", None), "probe.yml", ["test-unit"])
    chk("R3 misses a gate job whose result is never inspected", any("never inspects" in x for x in e))
    e, _ = aggregator_errors(wf("t", "merge_group pull_request"), "probe.yml", ["test-unit"])
    chk("R3 misses an excuse list wider than the job's `if:`", any("excuses a skip" in x for x in e))
    e, _ = aggregator_errors(wf("t, gone", "merge_group"), "probe.yml", ["test-unit"])
    chk("R3 misses a `needs:` naming no job", any("not a job here" in x for x in e))
    # R4 — phase-559 W7: the pre-W7 gate.yml shape, a cron on CI's workflow.
    sched = wf("t", "merge_group").replace(
        "  merge_group:\n", "  merge_group:\n  schedule:\n    - cron: \"0 2 * * *\"\n", 1)
    e, _ = aggregator_errors(sched, "probe.yml", ["test-unit"])
    chk("R4 misses a `schedule` trigger on the workflow holding CI", any("(R4)" in x for x in e))
    e, _ = aggregator_errors(sched.replace("name: CI", "name: not-ci"), "probe.yml", ["test-unit"])
    chk("R4 fires on a workflow that holds no CI", e == [])

    if ok:
        print(
            f"check-default-gates-run-somewhere self-test: OK "
            f"({len(fast)} fast + {len(build)} build gate(s), "
            f"{len(blocks)} workflow `run:` block(s))"
        )
    # R4 (phase-565 W4): an exempt gate no workflow runs fails; each excuse
    # holds only while it is true; the orphan baseline only shrinks.
    ex = {"lonely": "in no lane", "called": "x", "verb": "x", "old": "x"}
    tbl = {"called": ("caller", "x", "f", "just check called"), "verb": ("lane", "x")}
    reads = lambda _f: "    just check called\n"
    chk("R4: a covered table reports a violation",
        exempt_errors({k: v for k, v in ex.items() if k != "lonely"}, {}, tbl, frozenset({"old"}),
                      reads) == [])
    chk("R4 negative control: an exempt gate no workflow runs passed",
        any("`just check lonely` is in NO lane" in e
            for e in exempt_errors(ex, {}, tbl, frozenset({"old"}), reads)))
    chk("R4: a workflow placement does not clear an exempt gate",
        not any("lonely" in e for e in
                exempt_errors(ex, {"lonely": [("w", frozenset(), None)]}, tbl,
                              frozenset({"old"}), reads)))
    chk("R4 negative control: a deleted caller still excuses the gate",
        any("no longer in f" in e
            for e in exempt_errors(ex, {"lonely": [1]}, tbl, frozenset({"old"}), lambda _f: "")))
    chk("R4 negative control: a placed baseline orphan did not have to leave",
        any("remove it from EXEMPT_ORPHAN_BASELINE" in e
            for e in exempt_errors(ex, {"lonely": [1], "old": [1]}, tbl, frozenset({"old"}), reads)))
    chk("R4 negative control: an excuse for a gate that is gone passed",
        any("no exempt gate" in e
            for e in exempt_errors(ex, {"lonely": [1]}, {**tbl, "gone": ("lane", "x")},
                                   frozenset({"old"}), reads)))
    return ok


def survey(fast, build, default, recipes, place):
    """gate -> the events that run it. Never fails; this is the measurement."""
    scope = sorted(set(fast) | set(build) | set(default) | set(recipes) | set(place))
    rows = []
    for gate in scope:
        ev = set()
        for _wf, events, _sh in place.get(gate, []):
            ev |= set(events)
        rows.append((gate, ev))
    for gate, ev in rows:
        lane = ("fast" if gate in fast else "build" if gate in build
                else "ci-gate" if gate in recipes else "other")
        print(f"  {lane:7s} {gate:44s} {','.join(sorted(ev)) or 'NO EVENT'}")
    # Three buckets, because two would hide the interesting one. "not
    # merge-gating" lumps a post-submit gate (a verdict per landed commit)
    # together with a nightly-only one (a verdict per day, attributed to a
    # batch), and the whole of issue 1040 is about that difference.
    gating = [g for g, e in rows if e & {"pull_request", "merge_group"}]
    post = [g for g, e in rows if not (e & {"pull_request", "merge_group"}) and "push" in e]
    sched = [g for g, e in rows
             if e and not (e & {"pull_request", "merge_group", "push"})]
    none = [g for g, e in rows if not e]
    print(f"\n  {len(rows)} gate(s): {len(gating)} merge-gating, {len(post)} "
          f"post-submit (push) but not gating, {len(sched)} schedule/dispatch "
          f"only, {len(none)} on NO event")
    if post:
        print("  post-submit only: " + " ".join(sorted(post)))
    if sched:
        print("  schedule/dispatch only: " + " ".join(sorted(sched)))
    if none:
        print("  NO event: " + " ".join(sorted(none)))


def main() -> int:
    if not self_test():
        return 1
    fast, build, default = lane_members("fast-serial"), lane_members("build-serial"), default_list()
    default = sorted(lane_gates("default", fast, build, default))
    steps = ci_gate_steps()
    recipes = sorted({s for s in steps if not s.startswith("check::")})
    place = placements(fast, build, default, recipes)

    if "--survey" in sys.argv:
        survey(fast, build, default, recipes, place)
        return 0

    # Issue 1739 — plus every gate a `check::` step of `ci gate` reaches.
    scope = sorted(set(fast) | set(build) | set(default)
                   | ci_gate_check_gates(steps, fast, build, default))
    errs = []

    # R1 — a gate no workflow event runs.
    for gate in scope:
        if place.get(gate) or gate in NO_PLACEMENT_NEEDED:
            continue
        errs.append(
            f"`just check {gate}` runs in NO workflow.\n"
            f"      No event reaches it, so it is invisible between local\n"
            f"      full-tier runs and its reds accumulate until somebody finds\n"
            f"      several at once (issue 1040). It need not gate a merge — a\n"
            f"      nightly or post-submit signal is the bar. Add it to a daily\n"
            f"      tier file (host-tests.yml, nightly.yml — gate.yml has no\n"
            f"      `schedule`, R4), or to post-submit.yml if per-commit\n"
            f"      attribution is worth its cost."
        )

    # R1, second scope — a `just ci gate` step no workflow event runs (issue 1226).
    for step in recipes:
        if place.get(step) or step in NO_PLACEMENT_NEEDED:
            continue
        errs.append(
            f"`just {step}` is a step of `just ci gate` and runs in NO\n"
            f"      workflow. That lane is what CLAUDE.md tells every contributor\n"
            f"      to run before every push, so a red in it is paid by all of\n"
            f"      them — and with no event reaching it, nothing between a commit\n"
            f"      and its merge asks the question. `test-lane-contracts` was\n"
            f"      exactly this: a fixtures.toml row with no `matrix::CELLS` cell\n"
            f"      landed on 2026-09-06 and the lane stayed red for two days\n"
            f"      (issue 1226). Give it a step in gate.yml — or, if it cannot\n"
            f"      run there, say why in NO_PLACEMENT_NEEDED."
        )

    # R2 — a placement that cannot produce a verdict.
    #
    # PER PLACEMENT, not "every placement of this gate": a gate that is heard
    # elsewhere is still silent HERE, and the whole cost of the 2026-09-05
    # defect was a lane reporting one red for three gates. Weakening this to
    # "all placements shadowed" lets exactly that stand — `api-parity` also
    # reaches an unshadowed `just ci tier1` in host-tests.yml, so the weaker
    # rule found only `no-std` when run against the unfixed gate.yml.
    for gate, where in sorted(place.items()):
        if gate in SHADOWED_PLACEMENT_OK:
            continue
        shadowed = sorted({f"{wf} (behind `{sh}`)" for wf, _ev, sh in where if sh})
        if not shadowed:
            continue
        spelling = f"just {gate}" if gate in recipes else f"just check {gate}"
        errs.append(
            f"`{spelling}` is SEQUENCED BEHIND another\n"
            f"      gate in the same `run:` block: {', '.join(shadowed)}.\n"
            f"      A `run:` block is `bash -e`, so the earlier gate going red\n"
            f"      means this one never executes — and a gate that did not run\n"
            f"      is indistinguishable from one that passed. gate.yml reported\n"
            f"      one red for three gates for five consecutive nights that way\n"
            f"      (issue 1040; issue 0952's withdrawal class, in YAML).\n"
            f"      Give it its own step with the same `if:` — `!cancelled()` is\n"
            f"      what lets a later step run after an earlier failure."
        )

    # R4 — a gate in no lane still runs somewhere (phase-565 W4).
    exempt = exempt_gates()
    errs += exempt_errors(exempt, place, EXEMPT_NO_PLACEMENT, EXEMPT_ORPHAN_BASELINE)

    # R1/R2, third scope — the platform C-port smokes (issue 1720).
    smokes = port_smoke_recipes()
    errs += port_smoke_errors(smokes, port_smoke_placements(run_blocks(), smokes))

    # R3 — phase-489 W1: every gate job is one the required aggregator inspects.
    agg_errs, agg_jobs = aggregator_scan(recipes)
    errs += agg_errs
    if not agg_errs and agg_jobs == 0:
        errs.append(
            f"no workflow job named `{AGGREGATOR_NAME}` inspects any gate job — R3 "
            f"examined nothing, so it would pass over a deleted aggregator.")

    if errs:
        print(f"check-default-gates-run-somewhere: {len(errs)} gate(s) CI cannot hear\n",
              file=sys.stderr)
        for e in errs:
            print(f"  - {e}\n", file=sys.stderr)
        return 1

    heard = sum(1 for g in scope if place.get(g))
    gating = sum(1 for g in scope
                 for ev in [set().union(*(set(e) for _w, e, _s in place[g]))]
                 if place.get(g) and ev & {"pull_request", "merge_group"})
    print(
        f"check-default-gates-run-somewhere: OK — {len(scope)} gate(s) in "
        f"`just check`'s lanes plus {len(recipes)} non-`check` step(s) of "
        f"`just ci gate` and {len(smokes)} platform C-port smoke(s), all reached by "
        f"some workflow event ({gating} gate(s) on "
        f"a merge-gating one, {heard - gating} report-only); no placement anywhere "
        f"is sequenced behind another gate in its `run:` block; {agg_jobs} gate job(s) "
        f"each inspected by `{AGGREGATOR_NAME}` on exactly the events its `if:` admits. "
        f"`--survey` prints gate -> events."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
