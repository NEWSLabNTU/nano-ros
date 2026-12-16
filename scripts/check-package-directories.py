#!/usr/bin/env python3
"""The `packages/{...}` list in CLAUDE.md and ARCHITECTURE section 1 matches `ls packages/`.

Issue 1211. Both files stated the workspace layout, identically and wrongly, and
had done through two directory moves:

    packages/{core,zpico,xrce,dds,boards,drivers,interfaces,testing,
              verification,reference,codegen,cli}/

`zpico`, `xrce` and `dds` collapsed into `packages/rmw/{zenoh,xrce,cyclonedds}/`
and `packages/codegen` was retired into `packages/cli/` -- CLAUDE.md says so
itself thirty lines later, so the file contradicted itself on the same page.
Meanwhile `api` (the three user-facing language surfaces), `platform` (every
platform port), `rmw` and `tooling` appeared in neither, which is the half that
costs a reader something: section 1 describes the platform layer in prose one
line below a path list that points away from `packages/platform/`.

WHY A GATE, for a list of twelve words.

Because the workaround was already there. CLAUDE.md's own line read "Run
`ls packages/` for the current crate list" -- the list was KNOWN to be
untrustworthy and was patched with an instruction to ignore it rather than
corrected. A correction with nothing holding it lasts until the next directory
moves, and this one had already survived two. Three lines of comparison is the
cheapest ratchet available for a fact that is mechanically checkable.

It checks BOTH directions. A missing directory hides a whole layer from the
reader; an extra one sends them looking for something that is not there, which
is how `packages/codegen` outlived its own retirement note.

Run: python3 scripts/check-package-directories.py [--self-test]
"""

import os
import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]

sys.path.insert(0, str(REPO / "scripts" / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

# Before the first git call, at module scope so no entry path can skip it. The
# self-test below builds a throwaway repository, and an inherited `GIT_DIR`
# overrides both `cwd=` and `git -C` (issue 0986). This gate is on
# `check-fast`, which the pre-push hook runs, so that environment is the
# NORMAL one here, not an exotic case.
nros_clear_inherited_git_env()

# Each site states the set once, as a brace list. The regex spans newlines
# because both files wrap it -- ARCHITECTURE breaks inside the braces.
SITES = [
    "CLAUDE.md",
    "docs/design/ARCHITECTURE.md",
]

BRACE_LIST = re.compile(r"`packages/\{([^}]*)\}/`", re.S)

# GitHub issue #6845: the same rule one level down. Each of these documents names the
# subdirectories of a `packages/` directory as ONE brace list
# (`packages/drivers/{can,ipc,net,serial}/`), and the list is held to the tree
# exactly like the top-level one. The drivers row had read `net/ serial/ ipc/
# sys/` in RFC-0001 and guideline 0016 for months after `sys/` was emptied and
# `can/` was added.
SUB_SITES = {
    "drivers": [
        "docs/design/0001-architecture-overview.md",
        "docs/guidelines/0016-layer-map-conformance.md",
        "packages/drivers/README.md",
    ],
    "rmw": [
        "docs/design/0001-architecture-overview.md",
    ],
}

# The drivers README also lists each category's MEMBERS. Every tracked
# directory in a category must be named in that category's row, and every
# hyphenated name in the row (a crate or CMake target, never a file) must be a
# directory there: `openeth-smoltcp` stayed listed for a board retired in
# phase-521.
DRIVERS_README = "packages/drivers/README.md"

# GitHub issue #6845: a crate's directory carries its `[package] name`. These do not
# yet, each with the reason. An entry that has started conforming is itself an
# error, so the list only shrinks.
DIR_NAME_EXCEPTIONS = {
    # #6845 B1: the directory is renamed in its own PR.
    "packages/cli/colcon-cargo-ros2": "colcon-nano-ros",
    # #6845 B3: the four rmw directories take their crate names.
    "packages/rmw/bridge": "nros-bridge",
    "packages/rmw/cffi": "nros-rmw-cffi",
    "packages/rmw/metadata": "nros-rmw-metadata",
    "packages/rmw/transport-callbacks": "nros-transport-callbacks",
    # #6845 B4: test and bench crates take their directory names.
    "packages/testing/nros-bench/executor-fairness": "native-rs-fairness-bench",
    "packages/testing/nros-bench/large-msg-xrce": "native-rs-xrce-large-msg-test",
    "packages/testing/nros-bench/stress-xrce": "native-rs-xrce-stress-test",
    "packages/testing/nros-bench/stress-zenoh": "native-rs-zenoh-stress-test",
    "packages/testing/nros-bench/port-metric": "nros-port-metric-bench",
    "packages/testing/nros-bench/wcet-cycles-qemu": "qemu-rs-wcet-bench",
    "packages/testing/nros-tests/bins/lan9118-qemu": "qemu-rs-lan9118",
    "packages/testing/nros-tests/bins/cdr-roundtrip-qemu": "qemu-rs-test",
    "packages/testing/qemu-smoltcp-bridge": "qemu-rs-common",
    "packages/testing/nros-smoke/stm32f4-smoltcp-echo": "stm32f4-rs-smoltcp",
    # #6845 B5, kept: role-named sub-examples inside a porting guide, where the
    # parent directory already carries the words the crate name repeats.
    "packages/reference/stm32f4-porting/polling": "stm32f4-rs-polling-example",
    "packages/reference/stm32f4-porting/rtic": "stm32f4-rs-rtic-example",
}

# Trees whose manifests are not crates of this project: vendored sources,
# generated message crates, test fixtures (named for the case they model),
# scaffold templates and the CLI's test workspaces.
NAME_SCOPE_SKIP = re.compile(
    r"(^|/)(third-party|generated|fixtures|templates|testing_workspaces|tests|examples)/"
)


def actual_dirs(repo):
    """The package directories the REPOSITORY has, from git rather than disk.

    `iterdir()` was the first version and it reported a contributor's local
    tooling state as a documentation defect: an untracked
    `packages/.claude/settings.local.json` made this gate red on a docs-only
    commit, blaming CLAUDE.md and ARCHITECTURE for "omitting .claude" — two
    files that would be wrong to mention it.

    The documented list describes the workspace, and a directory git tracks
    nothing in is not part of it. This is also the repo's standing rule for
    enumerating the tree: ask git, never walk the filesystem.

    A directory holding only ignored or untracked files therefore does not
    appear, which is the intended difference and not an oversight.
    """
    out = subprocess.run(
        ["git", "-C", str(repo), "ls-files", "-z", "--", "packages/"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    names = set()
    for rel in out.split("\0"):
        parts = rel.split("/")
        # "packages/<name>/..." — a file directly in packages/ names no dir.
        if len(parts) >= 3 and parts[0] == "packages":
            names.add(parts[1])
    return sorted(names)


def offenders(repo=None):
    base = Path(repo) if repo else REPO
    want = actual_dirs(base)
    out = []
    for rel in SITES:
        path = base / rel
        if not path.is_file():
            out.append((rel, "file not found"))
            continue
        text = path.read_text(errors="replace")
        matches = BRACE_LIST.findall(text)
        if not matches:
            out.append((rel, "no `packages/{...}/` list found -- did the sentence move?"))
            continue
        if len(matches) > 1:
            out.append((rel, f"{len(matches)} `packages/{{...}}/` lists; there must be exactly one"))
            continue
        # Whitespace and line breaks are formatting, not content.
        got = sorted(x.strip() for x in re.sub(r"\s+", "", matches[0]).split(",") if x.strip())
        if got == want:
            continue
        missing = [d for d in want if d not in got]
        extra = [d for d in got if d not in want]
        why = []
        if missing:
            why.append(f"omits {', '.join(missing)}")
        if extra:
            why.append(f"names {', '.join(extra)} (no such directory)")
        out.append((rel, "; ".join(why)))
    return out


def tracked(repo, prefix):
    out = subprocess.run(
        ["git", "-C", str(repo), "ls-files", "-z", "--", prefix],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    return [r for r in out.split("\0") if r]


def actual_subdirs(repo, parent):
    """Tracked directories directly under `packages/<parent>/`."""
    names = set()
    for rel in tracked(repo, f"packages/{parent}/"):
        parts = rel.split("/")
        if len(parts) >= 4:
            names.add(parts[2])
    return sorted(names)


def sub_offenders(repo):
    out = []
    for parent, sites in SUB_SITES.items():
        want = actual_subdirs(repo, parent)
        pat = re.compile(r"`packages/" + re.escape(parent) + r"/\{([^}]*)\}/`", re.S)
        for rel in sites:
            path = Path(repo) / rel
            if not path.is_file():
                out.append((rel, "file not found"))
                continue
            found = pat.findall(path.read_text(errors="replace"))
            if len(found) != 1:
                out.append((rel, f"{len(found)} `packages/{parent}/{{...}}/` lists; there must be exactly one"))
                continue
            got = sorted(x for x in re.sub(r"\s+", "", found[0]).split(",") if x)
            if got != want:
                missing = [d for d in want if d not in got]
                extra = [d for d in got if d not in want]
                why = []
                if missing:
                    why.append(f"omits {', '.join(missing)}")
                if extra:
                    why.append(f"names {', '.join(extra)} (no such directory)")
                out.append((rel, f"packages/{parent}/: " + "; ".join(why)))
    return out


def members_offenders(repo):
    path = Path(repo) / DRIVERS_README
    if not path.is_file():
        return [(DRIVERS_README, "file not found")]
    rows = {}
    for line in path.read_text(errors="replace").splitlines():
        m = re.match(r"\|\s*`([a-z]+)/`\s*\|[^|]*\|([^|]*)\|", line)
        if m:
            rows[m.group(1)] = re.findall(r"`([^`]+)`", m.group(2))
    out = []
    for cat in actual_subdirs(repo, "drivers"):
        members = set()
        for rel in tracked(repo, f"packages/drivers/{cat}/"):
            parts = rel.split("/")
            if len(parts) >= 5:
                members.add(parts[3])
        if cat not in rows:
            out.append((DRIVERS_README, f"no Members row for `{cat}/`"))
            continue
        named = set(rows[cat])
        for m in sorted(members - named):
            out.append((DRIVERS_README, f"`{cat}/` row omits `{m}`"))
        for n in sorted(named):
            if "-" in n and "." not in n and n not in members:
                out.append((DRIVERS_README, f"`{cat}/` row names `{n}` (no such directory)"))
    return out


def name_offenders(repo):
    out = []
    seen = set()
    for rel in tracked(repo, "packages/"):
        base = rel.rsplit("/", 1)[-1]
        if base not in ("Cargo.toml", "pyproject.toml") or NAME_SCOPE_SKIP.search(rel):
            continue
        d = rel.rsplit("/", 1)[0]
        text = (Path(repo) / rel).read_text(errors="replace")
        table = r"^\[package\]" if base == "Cargo.toml" else r"^\[project\]"
        sec = re.search(table + r"(.*?)(?=^\[|\Z)", text, re.S | re.M)
        if not sec:
            continue
        m = re.search(r'^name\s*=\s*"([^"]+)"', sec.group(1), re.M)
        if not m:
            continue
        name = m.group(1)
        if name == d.rsplit("/", 1)[-1]:
            if d in DIR_NAME_EXCEPTIONS:
                out.append((d, f"now matches its name `{name}`: delete its DIR_NAME_EXCEPTIONS entry"))
            continue
        seen.add(d)
        if DIR_NAME_EXCEPTIONS.get(d) != name:
            out.append((d, f"holds `{name}`; a directory carries its crate's name (RFC-0001 \"Crate names\")"))
    for d in sorted(set(DIR_NAME_EXCEPTIONS) - seen):
        if not any(o[0] == d for o in out):
            out.append((d, "DIR_NAME_EXCEPTIONS names a directory that no longer holds that crate"))
    return out


def self_test():
    """A tree whose docs are right, and one of each way they can be wrong."""
    import tempfile

    cases = [
        ("{alpha,beta}", 0, None, "an exact match passes"),
        ("{alpha}", 1, "omits beta", "a missing directory is caught"),
        ("{alpha,beta,gone}", 1, "no such directory", "a dead directory is caught"),
        ("{beta,alpha}", 0, None, "order is not content"),
        ("{alpha,\n  beta}", 0, None, "a wrapped list is one list"),
        ("nothing here", 1, "no `packages/", "a moved sentence is caught, not ignored"),
    ]
    failures = 0
    with tempfile.TemporaryDirectory() as td:
        root = Path(td)
        for name in ("alpha", "beta"):
            (root / "packages" / name).mkdir(parents=True)
            # A TRACKED file, because `actual_dirs` asks git and a directory
            # git knows nothing about is deliberately invisible to it.
            (root / "packages" / name / "Cargo.toml").write_text("[package]\n")
        (root / "docs" / "design").mkdir(parents=True)
        # A real repository: the enumeration is a `git ls-files`, so a plain
        # temp tree would exercise a code path that does not exist.
        env = nros_clear_inherited_git_env(dict(os.environ))
        for args in (
            ["init", "-q"],
            ["-c", "user.email=t@t", "-c", "user.name=t", "add", "-A"],
        ):
            subprocess.run(
                ["git", "-C", str(root), *args], check=True, env=env, capture_output=True
            )
        # The local dirt that made this gate red on a docs-only commit: an
        # untracked dot-directory under `packages/`. It must NOT be reported,
        # and `iterdir()` reported it.
        (root / "packages" / ".claude").mkdir()
        (root / "packages" / ".claude" / "settings.local.json").write_text("{}\n")
        for i, (body, want, want_why, name) in enumerate(cases):
            text = f"Workspace: `packages/{body}/`, examples/.\n" if body.startswith("{") else body
            for rel in SITES:
                (root / rel).write_text(text)
            found = offenders(repo=root)
            # Both sites carry the same text, so every case is 0 or 2 offenders.
            if len(found) != want * len(SITES):
                print(
                    f"  self-test FAIL: {name} -- got {len(found)}, want {want * len(SITES)}",
                    file=sys.stderr,
                )
                failures += 1
            elif want_why is not None and want_why not in found[0][1]:
                print(
                    f"  self-test FAIL: {name} -- reason {found[0][1]!r}"
                    f" does not mention {want_why!r}",
                    file=sys.stderr,
                )
                failures += 1
            _ = i
    if failures:
        print(f"check-package-directories self-test: FAILED ({failures})", file=sys.stderr)
        return 1
    print(f"check-package-directories self-test: OK ({len(cases)} cases)")
    return 0


def self_test_layout():
    """Negative controls for the GitHub #6845 checks, on a throwaway repository."""
    import tempfile

    failures = 0
    with tempfile.TemporaryDirectory() as td:
        root = Path(td)

        def write(rel, body):
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            (root / rel).write_text(body)

        write("packages/drivers/net/eth-a/Cargo.toml", '[package]\nname = "eth-a"\n')
        write("packages/drivers/can/can-a/Cargo.toml", '[package]\nname = "can-a"\n')
        write("packages/rmw/zenoh/zz/Cargo.toml", '[package]\nname = "zz"\n')
        write("packages/tools/misnamed/Cargo.toml", '[package]\nname = "other-name"\n')
        write("packages/tools/fixtures/x/Cargo.toml", '[package]\nname = "anything"\n')
        env = nros_clear_inherited_git_env(dict(os.environ))
        for args in (["init", "-q"], ["-c", "user.email=t@t", "-c", "user.name=t", "add", "-A"]):
            subprocess.run(["git", "-C", str(root), *args], check=True, env=env, capture_output=True)

        def site(parent_list):
            # A file can carry several parents' lists (RFC-0001 carries two).
            bodies = {}
            for parent, sites in SUB_SITES.items():
                for rel in sites:
                    bodies.setdefault(rel, []).append(parent_list.get(parent, ""))
            for rel, parts in bodies.items():
                write(rel, "\n".join(parts) + "\n")

        def readme(net_members):
            body = "`packages/drivers/{can,net}/`\n\n| Directory | Holds | Members |\n| --- | --- | --- |\n"
            body += f"| `net/` | x | {net_members} |\n| `can/` | x | `can-a` |\n"
            write(DRIVERS_README, body)

        def check(name, got, want_substr):
            nonlocal failures
            hit = [w for _, w in got if want_substr in w] if want_substr else got
            if (want_substr and not hit) or (not want_substr and got):
                print(f"  self-test FAIL: {name} -- got {got!r}", file=sys.stderr)
                failures += 1

        lists = {"drivers": "`packages/drivers/{can,net}/`", "rmw": "`packages/rmw/{zenoh}/`"}
        site(lists)
        readme("`eth-a`")
        check("matching sub-lists pass", sub_offenders(root), None)
        check("matching members pass", members_offenders(root), None)
        site({"drivers": "`packages/drivers/{can,net,sys}/`", "rmw": lists["rmw"]})
        readme("`eth-a`")
        check("a dead subdirectory is caught", sub_offenders(root), "names sys")
        site({"drivers": "`packages/drivers/{net}/`", "rmw": lists["rmw"]})
        readme("`eth-a`")
        check("a missing subdirectory is caught", sub_offenders(root), "omits can")
        site(lists)
        readme("`eth-a`, `gone-driver`")
        check("a retired member is caught", members_offenders(root), "gone-driver")
        readme("`other`")
        check("an unlisted member is caught", members_offenders(root), "omits `eth-a`")
        check("a misnamed crate directory is caught", name_offenders(root), "holds `other-name`")
        saved = dict(DIR_NAME_EXCEPTIONS)
        try:
            DIR_NAME_EXCEPTIONS.clear()
            DIR_NAME_EXCEPTIONS["packages/tools/misnamed"] = "other-name"
            check("a listed exception passes, fixtures are out of scope", name_offenders(root), None)
            DIR_NAME_EXCEPTIONS["packages/tools/vanished"] = "x"
            check("a stale exception is caught", name_offenders(root), "no longer holds")
        finally:
            DIR_NAME_EXCEPTIONS.clear()
            DIR_NAME_EXCEPTIONS.update(saved)
    if failures:
        print(f"check-package-directories layout self-test: FAILED ({failures})", file=sys.stderr)
        return 1
    print("check-package-directories layout self-test: OK (9 cases)")
    return 0


def main(argv):
    if len(argv) == 2 and argv[1] == "--self-test":
        return self_test() or self_test_layout()
    if self_test() or self_test_layout():
        return 1
    bad = offenders() + sub_offenders(REPO) + members_offenders(REPO) + name_offenders(REPO)
    if not bad:
        print(
            f"check-package-directories: OK -- {len(SITES)} site(s) match"
            f" the {len(actual_dirs(REPO))} directories under packages/;"
            f" {sum(len(s) for s in SUB_SITES.values())} subdirectory list(s), the drivers"
            f" Members column, and every crate directory's name"
            f" ({len(DIR_NAME_EXCEPTIONS)} tracked exception(s), GitHub #6845)."
        )
        return 0
    print("check-package-directories: a documented layout or a crate directory disagrees with the tree:", file=sys.stderr)
    for rel, why in bad:
        print(f"  {rel}: {why}", file=sys.stderr)
    print("", file=sys.stderr)
    print(f"  On disk: packages/{{{','.join(actual_dirs(REPO))}}}/", file=sys.stderr)
    print("  A reader who cannot trust this line has no entry point into the tree;", file=sys.stderr)
    print("  RFC-0001's \"Directory map\" says what each directory holds.", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
