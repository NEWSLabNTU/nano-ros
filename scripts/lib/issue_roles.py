"""The issue labels the dev-workflow tools act on, by ROLE: one spelling for
every tool (RFC-0149 D3, #6210).

A tool never names a label; it asks for a role:

    from issue_roles import ROLES
    ROLES.no_claim      # what `/claim` refuses            (issue-claim.py)
    ROLES.held          # what sets the board's Held       (board-status.py)
    ROLES.release       # regex, group 1 is the Release    (board-status.py)
    ROLES.area_prefix   # an area label's prefix           (issues.py, issue-needs-triage.py)
    ROLES.class_prefix  # a class label's prefix           (issue-needs-triage.py)
    ROLES.triage        # the triage-queue label           (issue-needs-triage.py, issues.py)
    ROLES.tracking      # a phase's tracking issue         (issues.py)
    ROLES.ci, ROLES.infra, ROLES.bug, ROLES.flake           (lane-triage.py)
    ROLES.board_add     # labels whose issues the reconciler adds to the board
                        # itself, for a board GitHub's Auto-add cannot serve
                        # (one owned by another account); empty here

`no_claim` and `held` are different questions: "may someone take this?" and
"is it waiting on something other than its owner?". So `S-blocked` is in
`held` only: a blocked item may have an owner who waits on the blocker. User
ruling 2026-12-10 (#6210): `S-deferred` and `S-needs-ruling` show as Held,
with no Status of their own.

The DEFAULTS are nano-ros's own labels, and nano-ros has no map file, so
nothing here changes what nano-ros's tools do. A repository with other
conventions writes a map, `.github/issue-labels.toml` at its root or the file
`$NROS_ISSUE_LABELS` names, stating only the roles it changes:

    [labels]
    area_prefix = "component:"
    class_prefix = "type:"
    no_claim = ["status:blocked", "status:on-hold"]

An unknown role, or a value of the wrong type, is refused: a typo must not
quietly fall back to a nano-ros label. `$NROS_ISSUE_LABELS` naming a missing
file is refused too. A job with a sparse checkout must include the map's path,
or it runs with the defaults.

GitHub label names compare ignoring case; callers casefold.

    python3 scripts/lib/issue_roles.py            # self-test
    python3 scripts/lib/issue_roles.py --show     # the roles in effect here
"""
from __future__ import annotations

import os
import re
from contextlib import contextmanager
import sys
import tempfile
from dataclasses import dataclass, fields, replace
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11, as other repo scripts do.
    try:
        import tomli as tomllib
    except ModuleNotFoundError:  # only a map file needs one
        tomllib = None

ENV = "NROS_ISSUE_LABELS"
MAP_FILE = Path(".github") / "issue-labels.toml"


@dataclass(frozen=True)
class Roles:
    no_claim: tuple[str, ...] = ("S-held", "S-parked", "S-deferred", "S-needs-ruling")
    held: tuple[str, ...] = ("S-held", "S-parked", "S-deferred", "S-needs-ruling",
                             "S-blocked")
    release: str = r"^R-(nros\d+)$"
    area_prefix: str = "A-"
    class_prefix: str = "C-"
    triage: str = "needs-triage"
    tracking: str = "C-tracking"
    ci: str = "A-ci"
    infra: str = "A-infra"
    bug: str = "C-bug"
    flake: str = "C-flake"
    board_add: tuple[str, ...] = ()

    def is_area(self, label: str) -> bool:
        return label.startswith(self.area_prefix)

    def is_class(self, label: str) -> bool:
        return label.startswith(self.class_prefix)


def parse(text: str, where: str) -> Roles:
    """Roles from a map file's text: the defaults with what it states."""
    if tomllib is None:
        raise SystemExit(f"issue_roles: reading {where} needs tomllib (Python 3.11) or tomli")
    try:
        doc = tomllib.loads(text)
    except tomllib.TOMLDecodeError as e:
        raise SystemExit(f"issue_roles: {where}: {e}")
    extra = set(doc) - {"labels"}
    if extra:
        raise SystemExit(f"issue_roles: {where}: unknown table(s) {sorted(extra)}; "
                         f"every role is under [labels]")
    given = doc.get("labels", {})
    known = {f.name: f for f in fields(Roles)}
    bad = sorted(set(given) - set(known))
    if bad:
        raise SystemExit(f"issue_roles: {where}: unknown role(s) {bad}; "
                         f"the roles are {sorted(known)}")
    out = {}
    for k, v in given.items():
        if isinstance(known[k].default, tuple):
            if not (isinstance(v, list) and all(isinstance(x, str) and x for x in v)):
                raise SystemExit(f"issue_roles: {where}: `{k}` is a list of label names")
            out[k] = tuple(v)
        else:
            if not (isinstance(v, str) and v):
                raise SystemExit(f"issue_roles: {where}: `{k}` is a non-empty string")
            out[k] = v
    roles = replace(Roles(), **out)
    try:
        groups = re.compile(roles.release).groups
    except re.error as e:
        raise SystemExit(f"issue_roles: {where}: `release` is not a regex: {e}")
    if groups != 1:
        raise SystemExit(f"issue_roles: {where}: `release` needs exactly one group "
                         f"(the Release value)")
    return roles


def load(root: Path | None = None, env: dict | None = None) -> Roles:
    """The roles in effect: `$NROS_ISSUE_LABELS`, else `<root>/.github/issue-labels.toml`,
    else the defaults."""
    env = os.environ if env is None else env
    named = env.get(ENV, "")
    if named:
        p = Path(named)
        if not p.is_file():
            raise SystemExit(f"issue_roles: {ENV}={named} names no file")
        return parse(p.read_text(), str(p))
    root = Path(__file__).resolve().parents[2] if root is None else root
    p = root / MAP_FILE
    return parse(p.read_text(), str(p)) if p.is_file() else Roles()


ROLES = load()


@contextmanager
def defaults_in(namespace: dict):
    """Run a tool's self-test against the DEFAULT roles: `with defaults_in(globals()):`.

    A tool reads `ROLES` from its module globals at call time, and its
    self-test asserts nano-ros's names, so in a repository with a map the
    self-test (which runs on the normal path) would fail on that repository's
    names instead of testing the rules."""
    saved = namespace["ROLES"]
    namespace["ROLES"] = Roles()
    try:
        yield
    finally:
        namespace["ROLES"] = saved
# The names the first version exported, kept for their importers.
NO_CLAIM = ROLES.no_claim
HELD = ROLES.held


def self_test() -> int:
    d = Roles()

    def refused(text: str) -> bool:
        try:
            parse(text, "t")
        except SystemExit:
            return True
        return False

    with tempfile.TemporaryDirectory() as t:
        root = Path(t)
        no_map = load(root, {})
        (root / ".github").mkdir()
        (root / MAP_FILE).write_text('[labels]\narea_prefix = "component:"\n'
                                     'no_claim = ["status:on-hold"]\n')
        mapped = load(root, {})
        other = root / "other.toml"
        other.write_text('[labels]\ntriage = "status:needs-triage"\n')
        by_env = load(root, {ENV: str(other)})
        try:
            load(root, {ENV: str(root / "absent.toml")})
            missing_env_refused = False
        except SystemExit:
            missing_env_refused = True

    ns = {"ROLES": mapped}
    with defaults_in(ns):
        inside = ns["ROLES"]
    swapped = inside == d and ns["ROLES"] is mapped

    checks = [
        ("defaults_in runs a self-test on the defaults and restores the map", swapped),
        ("the defaults are nano-ros's labels",
         d.no_claim == ("S-held", "S-parked", "S-deferred", "S-needs-ruling")
         and d.held == d.no_claim + ("S-blocked",) and d.release == r"^R-(nros\d+)$"
         and (d.area_prefix, d.class_prefix, d.triage, d.tracking)
         == ("A-", "C-", "needs-triage", "C-tracking")
         and (d.ci, d.infra, d.bug, d.flake) == ("A-ci", "A-infra", "C-bug", "C-flake")
         and d.board_add == ()),
        ("held is no_claim plus S-blocked; S-blocked does not refuse a claim",
         "S-blocked" in d.held and "S-blocked" not in d.no_claim),
        ("no map file: the defaults", no_map == d),
        ("a map changes only the roles it states",
         mapped.area_prefix == "component:" and mapped.no_claim == ("status:on-hold",)
         and mapped.held == d.held and mapped.triage == d.triage),
        ("$NROS_ISSUE_LABELS wins over the root's map",
         by_env.triage == "status:needs-triage" and by_env.area_prefix == "A-"),
        ("$NROS_ISSUE_LABELS naming no file is refused", missing_env_refused),
        ("an unknown role is refused", refused('[labels]\narea = "x"\n')),
        ("an unknown table is refused", refused('[label]\narea_prefix = "x"\n')),
        ("a list role given a string is refused", refused('[labels]\nheld = "S-held"\n')),
        ("an empty name is refused", refused('[labels]\ntriage = ""\n')),
        ("a release pattern without one group is refused",
         refused('[labels]\nrelease = "^R-nros"\n')),
        ("the prefixes are what is_area/is_class ask",
         mapped.is_area("component:cli") and not mapped.is_area("A-cli")
         and d.is_class("C-bug")),
    ]
    bad = [n for n, ok in checks if not ok]
    for n, ok in checks:
        print(f"  {'ok  ' if ok else 'FAIL'} {n}")
    print(f"issue_roles self-test: {'FAILED (%d)' % len(bad) if bad else 'OK (%d checks)' % len(checks)}")
    return 1 if bad else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--show"]:
        for f in fields(Roles):
            print(f"{f.name} = {getattr(ROLES, f.name)!r}")
        sys.exit(0)
    # A library: running it as a program is its self-test (check-gate-selftests).
    sys.exit(self_test())
