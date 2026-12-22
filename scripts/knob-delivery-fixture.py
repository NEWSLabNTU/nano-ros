#!/usr/bin/env python3
"""phase-567 W4 -- a configured Zephyr build dir, cut down to what
`check-knob-delivery.py` reads, so the merge queue can run that gate.

The island-shaped workspace (examples/workspaces/island-shaped) states its
Zephyr image's pools above the derived counts in a Kconfig fragment, the shape
issue 2618 refused after link. The merge queue has no west workspace (user
ruling 2026-11-13: Zephyr builds run daily), so it cannot configure that image.
It checks this snapshot instead, and the daily Zephyr lane configures the image
live, checks the live build dir, and fails when the snapshot differs from it.

The snapshot holds only the lines `check-knob-delivery.py` parses:

  CMakeCache.txt                  NROS_RESOLVED_* and NROS_KNOB_SOURCE_*
  nros/entity_inventory.cmake     set(NROS_DERIVED_* ...)
  nros/message_bound_knobs.cmake  set(NROS_DERIVED_* ...)
  build.ninja                     the -D<define>=<n> of the C define knobs,
                                  one line per distinct value
  inputs.txt                      issue 2957: the tracked files this checkout
                                  holds that the configure READ -- the inputs
                                  of build.ninja's RERUN_CMAKE edge, i.e.
                                  every CMake/Kconfig file whose edit re-runs
                                  the configure. `check island-snapshot-inputs`
                                  asks a branch that edits one of them for a
                                  regenerated snapshot or a live check. Derived
                                  from the build, so it cannot fall behind the
                                  resolver the way an authored list would.

with this checkout's path written as `<nano-ros>`, so the snapshot does not
depend on where it was taken.

Usage:
  knob-delivery-fixture.py extract <build-dir> <fixture-dir>
  knob-delivery-fixture.py diff    <build-dir> <fixture-dir>
  knob-delivery-fixture.py diff-derived <build-dir> <fixture-dir>
  knob-delivery-fixture.py diff-rendered <fixture-dir> <nros-cli>
  knob-delivery-fixture.py diff-stamp-inputs <project> <image> <fixture-dir> <nros-cli>
  knob-delivery-fixture.py digest  [<rev>]
  knob-delivery-fixture.py --self-test

`diff-derived` compares only the NROS_DERIVED_* files (the census half), so a
lane with no west workspace can check them against any configured nano-ros
build dir of the same workspace (issue 2957). `digest` prints the hash of the
snapshot's inputs at <rev> (default: the working tree), which the live check
prints as an `Island-Snapshot: checked <digest>` trailer.

`diff-rendered` (issue 2957, gap 2) re-runs the CLI command the Zephyr hook ran
(`nros dev image leaf-system`, its arguments recorded in the snapshot) with
this tree's CLI, and compares what it renders with the snapshot. A change to
the CLI alone that moves a knob the image's configure reads changes those
files, so a lane with no west workspace sees it.

`diff-stamp-inputs` (GitHub #7112) asks `nros locate configured
--inputs-only` for the files and directory searches an image's stamp
recorded (a host with no Zephyr tree skips the image, and its stamp still
records them: planning reads every one before the host refuses),
the half of the configure-input edge `NanoRosConfigureHook.cmake` takes from
the CLI, and refuses when one is missing from the snapshot's inputs.txt. A
change that makes the CLI read MORE files (#7059 added each platform's
`nros-platform.toml`) touches no listed input, so the trailer gate cannot see
it; the stamp names the new files, and no west workspace is needed.
"""
import hashlib
import importlib.util
import os
import re
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
import selftest_capture  # noqa: E402
from selftest_capture import planted  # noqa: E402
REGEN = ("just check island-shaped-zephyr-regen   # needs a Zephyr 3.7 west "
         "workspace (just setup zephyr)")
FIXTURE = "tests/fixtures/knob-delivery/island-shaped-zephyr"
INPUTS = "inputs.txt"
DERIVED = ("nros/entity_inventory.cmake", "nros/message_bound_knobs.cmake")
# Issue 2957 gap 2 -- what the CLI renders for the image, by the flag that names
# each output, and the snapshot file it is kept as.
RENDERED = "nros/rendered"
RENDERED_OUTPUTS = (
    ("--kconfig-out", "image.conf"),
    ("--image-env-out", "image-env.toml"),
    ("--kconfig-defaults-out", "Kconfig.from-system-toml"),
    ("--kconfig-packages-out", "Kconfig.packages"),
)
ARGV = RENDERED + "/argv"
OUT = "<out>"
TRAILER = "Island-Snapshot"


def _knob_delivery():
    spec = importlib.util.spec_from_file_location(
        "check_knob_delivery", os.path.join(ROOT, "scripts", "check-knob-delivery.py"))
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _header(name):
    if name.startswith(RENDERED + "/"):
        return [
            "# issue 2957 -- snapshot of %s, what `nros dev image leaf-system`"
            % name[len(RENDERED) + 1:],
            "# rendered for examples/workspaces/island-shaped, image island_bringup:zephyr"
            + (" (its arguments)" if name == ARGV else "") + ". GENERATED:",
            "# do not edit. Regenerate with:",
            "#   " + REGEN,
        ]
    return [
        "# phase-567 W4 -- snapshot of %s from a configured Zephyr build dir" % name,
        "# of examples/workspaces/island-shaped, image island_bringup:zephyr,",
        ("# the tracked files on its configure's RERUN_CMAKE edge (issue 2957). GENERATED:"
         if name == INPUTS else
         "# cut to the lines scripts/check-knob-delivery.py reads. GENERATED:"),
        "# do not edit. Regenerate with:",
        "#   " + REGEN,
    ]


def _lines(path, pattern):
    if not os.path.exists(path):
        return None
    out = []
    with open(path, encoding="utf8", errors="ignore") as fh:
        for line in fh:
            line = line.rstrip("\n")
            if re.match(pattern, line):
                out.append(line)
    return sorted(set(out))


def _derived_lines(build_dir):
    """{nros/<file>: NROS_DERIVED_* lines} of the files the build dir has."""
    out = {}
    for name in DERIVED:
        got = _lines(os.path.join(build_dir, name), r"^set\(NROS_DERIVED_")
        if got is not None:
            out[name] = got
    return out


def _rendered(build_dir, root):
    """{snapshot name: lines} of the CLI's rendered files, and its arguments,
    with `root` written `<nano-ros>` and each output path `<out>/<name>`."""
    argv_path = os.path.join(build_dir, "nros", "leaf-system.argv")
    if not os.path.exists(argv_path):
        return {}
    with open(argv_path, encoding="utf8") as fh:
        argv = [a for a in fh.read().split("\n") if a != ""]
    out, kept = {}, []
    flags = dict(RENDERED_OUTPUTS)
    i = 0
    while i < len(argv):
        a = argv[i]
        if a in flags and i + 1 < len(argv):
            kept += [a, "%s/%s" % (OUT, flags[a])]
            if os.path.exists(argv[i + 1]):
                with open(argv[i + 1], encoding="utf8", errors="ignore") as fh:
                    out["%s/%s" % (RENDERED, flags[a])] = [
                        line.replace(root, "<nano-ros>") for line in fh.read().splitlines()]
            i += 2
            continue
        kept.append(a.replace(root, "<nano-ros>"))
        i += 1
    out[ARGV] = kept
    return out


def snapshot(build_dir):
    """{relative path: text} of the cut-down build dir."""
    files = {}
    cache = _lines(os.path.join(build_dir, "CMakeCache.txt"),
                   r"^(NROS_RESOLVED_|NROS_KNOB_SOURCE_)[A-Z0-9_]+:[A-Z]+=")
    if not cache:
        raise SystemExit("knob-delivery-fixture: no NROS_RESOLVED_* in %s/CMakeCache.txt"
                         " -- not a configured nano-ros Zephyr build dir" % build_dir)
    files["CMakeCache.txt"] = cache
    files.update(_derived_lines(build_dir))
    defines = sorted(set(_knob_delivery().C_DEFINE_KNOBS.values()))
    ninja = os.path.join(build_dir, "build.ninja")
    seen = set()
    if os.path.exists(ninja):
        with open(ninja, encoding="utf8", errors="ignore") as fh:
            for m in re.finditer(r"-D([A-Z0-9_]+)=([0-9]*)", fh.read()):
                if m.group(1) in defines:
                    seen.add("-D%s=%s" % (m.group(1), m.group(2)))
    files["build.ninja"] = sorted(seen)
    # A path names the checkout it was configured in; the snapshot must not.
    root = os.path.realpath(ROOT)
    files = {name: sorted(set(line.replace(root, "<nano-ros>") for line in lines))
             for name, lines in files.items()}
    # Issue 2957 gap 2 -- kept in order: an argument list and a rendered file
    # are sequences, not sets.
    files.update(_rendered(build_dir, root))
    inputs = configure_inputs(build_dir, root)
    if inputs is not None:
        files[INPUTS] = inputs
    return {name: "\n".join(_header(name) + lines) + "\n" for name, lines in files.items()}


def _tracked(root, paths):
    """The subset of `paths` (checkout-relative) git tracks in `root`: files,
    and submodule roots (gitlinks). The configure names submodule roots on its
    edge, and a pin move there can change what it reads, so a gitlink is an
    input; `digest` hashes it by its pin."""
    return set(_index_entries(root, paths))


def _index_entries(root, paths):
    """`{path: (mode, oid)}` of the index entries among `paths`."""
    if not paths:
        return {}
    p = subprocess.run(["git", "-C", root, "ls-files", "-s", "-z", "--"] + sorted(paths),
                       capture_output=True, text=True)
    if p.returncode != 0:
        raise SystemExit("knob-delivery-fixture: git ls-files failed in %s: %s"
                         % (root, p.stderr.strip()))
    out = {}
    for entry in p.stdout.split("\0"):
        if entry:
            meta, path = entry.split("\t", 1)
            mode, oid = meta.split()[:2]
            out[path] = (mode, oid)
    return out


def configure_inputs(build_dir, root):
    """Checkout-relative tracked files on build.ninja's RERUN_CMAKE edge, or
    None when the build dir has no such edge (not a CMake/ninja build dir).

    Build output (a generated file, the CLI binary) is not tracked and so is
    dropped: only a file a branch can edit belongs on the list.

    The edge carries what the configure's stamp hands its host as file
    dependencies: the project's files AND the files outside it it read for
    their content (the resolved board descriptor, the package knob files),
    so a board-rung knob is on the list (issue 2957). Then one `listing
    <glob>` line per directory search the configure depended on
    (`NROS_CONFIGURED_LISTINGS` in the cache), checkout-relative: a file
    ADDED or REMOVED there can change the answer, though editing one that
    was only scanned cannot. A DIRECTORY on the edge is such a search too: the
    package lookup watches each one it walked (#6333), so it is a listing of
    the `package.xml` files below it, never every file it holds."""
    ninja = os.path.join(build_dir, "build.ninja")
    if not os.path.exists(ninja):
        return None
    with open(ninja, encoding="utf8", errors="ignore") as fh:
        text = fh.read().replace("$\n", " ")
    found = set()
    for m in re.finditer(r"^build [^\n]*?: RERUN_CMAKE ([^\n]*)", text, re.M):
        for tok in m.group(1).replace("|", " ").split():
            path = os.path.normpath(tok.replace("$ ", " "))
            if path.startswith(root + os.sep):
                found.add(os.path.relpath(path, root))
    if not found:
        return None
    tracked = _tracked(root, found)
    walked = {LISTING + d + "/*/package.xml" for d in found - tracked
              if any(t.startswith(d + os.sep) for t in tracked)}
    return sorted(tracked & found) + sorted(walked | set(configure_listings(build_dir, root)))


#: The inputs.txt prefix of a directory search's line (issue 2957).
LISTING = "listing "


def configure_listings(build_dir, root):
    """`listing <glob>` lines for the configure's searches under `root`
    (`NROS_CONFIGURED_LISTINGS` in the build dir's cache), sorted."""
    cache = os.path.join(build_dir, "CMakeCache.txt")
    if not os.path.exists(cache):
        return []
    with open(cache, encoding="utf8", errors="ignore") as fh:
        m = re.search(r"^NROS_CONFIGURED_LISTINGS:[A-Z]+=(.*)$", fh.read(), re.M)
    if not m:
        return []
    out = set()
    for glob in m.group(1).split(";"):
        glob = glob.strip()
        if glob.startswith(root + os.sep):
            out.add(LISTING + os.path.relpath(glob, root))
    return sorted(out)


def parse_locate(text, root):
    """The checkout-relative files and `listing <glob>` lines `nros locate
    configured --format cmake` prints in `NROS_LOCATE_INPUTS` and
    `NROS_LOCATE_LISTINGS` (GitHub #7112). A path outside `root` is dropped,
    as `configure_inputs` drops one: only a file a branch can edit counts."""
    def field(name):
        m = re.search(r'set\(%s "([^"]*)"\)' % name, text)
        return [p for p in (m.group(1).split(";") if m else []) if p]
    files = {os.path.relpath(p, root) for p in field("NROS_LOCATE_INPUTS")
             if p.startswith(root + os.sep)}
    listings = {LISTING + os.path.relpath(g, root) for g in field("NROS_LOCATE_LISTINGS")
                if g.startswith(root + os.sep)}
    return files, listings


def stamp_gaps(files, listings, inputs_text):
    """What the stamp covers that the snapshot's inputs.txt does not list:
    (files, listings), each sorted. `files` should already be the TRACKED
    ones. The reverse is not a gap: a listed input the CLI no longer reads
    costs a needless trailer, never a missed one."""
    listed = set(fixture_inputs(inputs_text))
    searched = {LISTING + g for g in fixture_listings(inputs_text)}
    return sorted(set(files) - listed), sorted(set(listings) - searched)


def diff_stamp_inputs(project, image, fixture_dir, nros, root=None):
    """0 when every file and search `image`'s stamp recorded is in the
    snapshot's inputs.txt, else 1, naming each one missing. The stamp may be
    a skipped one (no Zephyr tree on this host): it records the same list."""
    root = os.path.realpath(root or ROOT)
    p = subprocess.run([nros, "locate", "configured", "--project", project, "--image", image,
                        "--inputs-only", "--format", "cmake"], capture_output=True, text=True)
    if p.returncode != 0:
        print("diff-stamp-inputs: `nros locate configured --project %s --image %s --inputs-only` "
              "failed (rc %d); configure the project first:\n%s"
              % (project, image, p.returncode, (p.stderr or p.stdout).strip()), file=sys.stderr)
        return 1
    files, listings = parse_locate(p.stdout, root)
    with open(os.path.join(fixture_dir, INPUTS), encoding="utf8") as fh:
        text = fh.read()
    new_files, new_listings = stamp_gaps(_tracked(root, files), listings, text)
    if not new_files and not new_listings:
        print("diff-stamp-inputs: OK (the stamp's %d file(s) and %d search(es) are all in %s)"
              % (len(files), len(listings), INPUTS))
        return 0
    print("diff-stamp-inputs: the CLI's configure of %s now reads what the snapshot's %s does "
          "not list, so the trailer gate cannot see a change to it (GitHub #7112):"
          % (image, INPUTS), file=sys.stderr)
    for line in new_files + new_listings:
        print("    " + line, file=sys.stderr)
    print("Regenerate the snapshot on a host with a Zephyr 3.7 west workspace and commit it:\n"
          "    " + REGEN, file=sys.stderr)
    return 1


def fixture_inputs(text):
    """The FILE paths an inputs.txt text lists (comment and listing lines
    dropped)."""
    return [l.strip() for l in text.splitlines()
            if l.strip() and not l.startswith("#") and not l.startswith(LISTING)]


def fixture_listings(text):
    """The search globs an inputs.txt text lists (`listing <glob>` lines)."""
    return [l[len(LISTING):].strip() for l in text.splitlines() if l.startswith(LISTING)]


def _glob_regex(glob):
    """A search glob as a regex over checkout-relative paths: `**/` is any
    number of directories, `*` one path segment."""
    out, i = "", 0
    while i < len(glob):
        if glob.startswith("**/", i):
            out, i = out + "(?:[^/]+/)*", i + 3
        elif glob[i] == "*":
            out, i = out + "[^/]*", i + 1
        else:
            out, i = out + re.escape(glob[i]), i + 1
    return re.compile(out + r"\Z")


def branch_inputs(text, name_status):
    """The inputs a branch is judged against (issue 2957): the listed files,
    and each path the branch ADDED or DELETED where a listed search looks.
    `name_status` is `git diff --name-status --no-renames <base> <head>`.
    An edit to a file the search only scanned (M) is not an input."""
    files = fixture_inputs(text)
    globs = [_glob_regex(g) for g in fixture_listings(text)]
    extra = set()
    for line in name_status.splitlines():
        parts = line.split("\t")
        if len(parts) == 2 and parts[0][:1] in ("A", "D") and \
                any(g.match(parts[1]) for g in globs):
            extra.add(parts[1])
    return sorted(set(files) | extra)


def digest(root, paths, rev=None):
    """sha256 over `path <blob id>` for each listed path, at `rev` (a commit)
    or, with rev None, in the working tree. A path absent there hashes as
    `path -`, so deleting an input moves the digest too."""
    blobs = {}
    if rev is None:
        # A gitlink has no working-tree blob: hash it by its PIN, the index
        # oid, which is what `ls-tree` reports for it at a commit. So a clean
        # tree and its HEAD agree, and a pin move moves the digest.
        pins = {path: oid for path, (mode, oid) in _index_entries(root, paths).items()
                if mode == "160000"}
        for path in paths:
            full = os.path.join(root, path)
            if path in pins:
                blobs[path] = pins[path]
            elif os.path.isfile(full):
                p = subprocess.run(["git", "-C", root, "hash-object", "--", path],
                                   capture_output=True, text=True, check=True)
                blobs[path] = p.stdout.strip()
    else:
        p = subprocess.run(["git", "-C", root, "ls-tree", "-r", "-z", rev, "--"] + list(paths),
                           capture_output=True, text=True, check=True)
        for entry in p.stdout.split("\0"):
            if entry:
                meta, path = entry.split("\t", 1)
                blobs[path] = meta.split()[2]
    h = hashlib.sha256()
    for path in sorted(paths):
        h.update(("%s %s\n" % (path, blobs.get(path, "-"))).encode())
    return h.hexdigest()[:16]


def branch_digest(root, paths, base, head="HEAD"):
    """The digest of a BRANCH's own change to the listed paths (#5382): the
    stable patch id of `git diff <base> <head> -- <paths>`, or None when the
    branch changes none of them.

    `digest` hashes the inputs' whole content, so any merge to main that
    touches one voids every open trailer, though no pull request's own change
    moved. A patch id is the change itself, line numbers and whitespace
    aside, so a rebase that leaves this branch's edit alone keeps it. Two
    branches each checked against an older base can still break the
    configure together; the daily Zephyr lane, which configures it live, is
    what catches that (maintainer ruling on #5382, option b)."""
    # Issue 3107 -- `diff-tree`, plumbing, not porcelain `diff`: its output
    # does not read the caller's diff.* settings. Porcelain took a gitlink's
    # format from `diff.submodule`, which `just setup-hooks` sets to `log` (a
    # commit list, or "commits not present" in a clone without the submodule's
    # objects), and its prefixes from `diff.noprefix`, so a branch that moved a
    # pin got one digest from the live check on a contributor's host and
    # another in CI and the queue. Measured by nros 118: `--submodule=short`
    # alone still moved with `diff.noprefix`; `diff-tree -p` moved with none of
    # diff.submodule, noprefix, algorithm, mnemonicPrefix, renames, relative.
    d = subprocess.run(["git", "-C", root, "diff-tree", "-p", "--no-ext-diff",
                        "--no-color", "--no-renames", base, head, "--"] + list(paths),
                       capture_output=True, check=True)
    if not d.stdout.strip():
        return None
    p = subprocess.run(["git", "-C", root, "patch-id", "--stable"], input=d.stdout,
                       capture_output=True, check=True)
    ids = p.stdout.decode().split()
    return ids[0][:16] if ids else None


def trailer(root, paths, main_ref="origin/main"):
    """(the `Island-Snapshot: checked <digest>` line, None) when this checkout
    can state the BRANCH digest (#5382) the merge queue keeps accepting after a
    rebase, else (None, why not).

    There is deliberately no whole-content fallback. A content digest is
    voided by main's next edit to any input, so printing one as "the trailer"
    hands the author a line the merge queue later rejects. That happened to
    #5452 and #5473 on 2026-12-04: the dispatched check ran in a depth-1 clone
    with no merge base, and printed the content digest."""
    mb = subprocess.run(["git", "-C", root, "merge-base", "HEAD", main_ref],
                        capture_output=True, text=True)
    base = mb.stdout.strip()
    if mb.returncode != 0 or not base:
        return None, ("this checkout has no merge base with %s (a shallow clone, or main not "
                      "fetched), so it cannot compute the branch digest. A whole-content digest "
                      "would be voided by main's next edit to any input. Fetch main's history "
                      "(`git fetch --filter=tree:0 origin main`) and re-run." % main_ref)
    if digest(root, paths) != digest(root, paths, "HEAD"):
        return None, ("an input has an uncommitted edit, which HEAD's diff does not describe. "
                      "Commit it and re-run.")
    mine = branch_digest(root, paths, base)
    if mine is None:
        return None, ("this branch changes none of the configure inputs, so it needs no "
                      "trailer.")
    return "%s: checked %s" % (TRAILER, mine), None


def read_fixture(fixture_dir):
    out = {}
    for base, _, names in os.walk(fixture_dir):  # walk-ok: a 4-file fixture dir, or a temp dir
        for n in names:
            p = os.path.join(base, n)
            with open(p, encoding="utf8") as fh:
                out[os.path.relpath(p, fixture_dir)] = fh.read()
    return out


def extract(build_dir, fixture_dir):
    snap = snapshot(build_dir)
    for name, text in snap.items():
        path = os.path.join(fixture_dir, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf8") as fh:
            fh.write(text)
    for name in set(read_fixture(fixture_dir)) - set(snap):
        os.remove(os.path.join(fixture_dir, name))
    print("knob-delivery-fixture: wrote %d file(s) to %s" % (len(snap), fixture_dir))
    return 0


def diff(build_dir, fixture_dir):
    snap = snapshot(build_dir)
    have = read_fixture(fixture_dir)
    bad = sorted(n for n in set(snap) | set(have) if snap.get(n) != have.get(n))
    if not bad:
        print("knob-delivery-fixture: %s matches the live build dir %s"
              % (fixture_dir, build_dir))
        return 0
    print("knob-delivery-fixture: the committed snapshot %s is STALE against the"
          " live build dir %s:" % (fixture_dir, build_dir))
    for n in bad:
        print("  - %s: %s" % (n, "missing from the snapshot" if n not in have else
                              "not in the build dir" if n not in snap else "differs"))
        live = set(snap.get(n, "").splitlines())
        for line in sorted(live ^ set(have.get(n, "").splitlines())):
            print("      %-8s %s" % ("live" if line in live else "snapshot", line))
    print("\n  The merge queue checks the snapshot, so it must equal what a live"
          " configure writes.\n  Regenerate it and commit the result:\n    " + REGEN)
    return 1


def diff_derived(build_dir, fixture_dir):
    """issue 2957 -- the census half alone. The NROS_DERIVED_* counts come from
    the workspace's census, which a lane with no west workspace builds too, so
    any configured nano-ros build dir of this workspace states them."""
    snap = {name: "\n".join(_header(name) + lines) + "\n"
            for name, lines in _derived_lines(build_dir).items()}
    if not snap:
        raise SystemExit("knob-delivery-fixture: no %s under %s -- not a configured"
                         " nano-ros build dir" % (" or ".join(DERIVED), build_dir))
    have = read_fixture(fixture_dir)
    bad = [n for n in DERIVED if snap.get(n) != have.get(n)]
    if not bad:
        print("knob-delivery-fixture: the derived counts in %s match %s" % (fixture_dir, build_dir))
        return 0
    print("knob-delivery-fixture: the derived counts in the committed snapshot %s"
          " differ from the census of this tree (%s):" % (fixture_dir, build_dir))
    for n in bad:
        live = set(snap.get(n, "").splitlines())
        print("  - %s" % n)
        for line in sorted(live ^ set(have.get(n, "").splitlines())):
            print("      %-8s %s" % ("census" if line in live else "snapshot", line))
    print("\n  The Zephyr image's configure takes these counts from the same census,"
          "\n  so its snapshot is stale too. Regenerate it and commit the result:\n    " + REGEN)
    return 1


def render(fixture_dir, nros, root=None):
    """Re-run the recorded CLI command with `nros` against this checkout.

    Returns ({snapshot name: text}, error). The outputs go to a temporary
    directory; `<nano-ros>` becomes this checkout's real path, so the snapshot
    taken in one checkout checks in any other.
    """
    root = os.path.realpath(root or ROOT)
    have = read_fixture(fixture_dir)
    if ARGV not in have:
        return None, "the snapshot records no CLI arguments (%s)" % ARGV
    argv = [a for a in have[ARGV].splitlines() if a and not a.startswith("#")]
    with tempfile.TemporaryDirectory() as tmp:
        run = [a.replace("<nano-ros>", root).replace(OUT, tmp) for a in argv]
        proc = subprocess.run([nros] + run, capture_output=True, text=True)
        if proc.returncode != 0:
            return None, "`nros %s` failed:\n%s" % (" ".join(argv[:4]), proc.stderr.strip())
        got = {}
        for _, name in RENDERED_OUTPUTS:
            path = os.path.join(tmp, name)
            if os.path.exists(path):
                with open(path, encoding="utf8", errors="ignore") as fh:
                    lines = [line.replace(root, "<nano-ros>") for line in fh.read().splitlines()]
                key = "%s/%s" % (RENDERED, name)
                got[key] = "\n".join(_header(key) + lines) + "\n"
    return got, None


def diff_rendered(fixture_dir, nros, root=None):
    """issue 2957 gap 2 -- what this tree's CLI renders for the island image,
    against the snapshot. No west workspace: the CLI renders without one."""
    got, err = render(fixture_dir, nros, root)
    if got is None:
        print("knob-delivery-fixture: cannot render the island image: %s" % err)
        return 1
    have = {n: t for n, t in read_fixture(fixture_dir).items()
            if n.startswith(RENDERED + "/") and n != ARGV}
    bad = sorted(n for n in set(got) | set(have) if got.get(n) != have.get(n))
    if not bad:
        print("knob-delivery-fixture: what this CLI renders for the island image"
              " matches %s" % fixture_dir)
        return 0
    print("knob-delivery-fixture: this tree's CLI renders the island image differently"
          " from the committed snapshot %s:" % fixture_dir)
    for n in bad:
        live = set(got.get(n, "").splitlines())
        print("  - %s" % n)
        for line in sorted(live ^ set(have.get(n, "").splitlines())):
            print("      %-8s %s" % ("cli" if line in live else "snapshot", line))
    print("\n  The Zephyr image's configure reads these files, so its snapshot is stale."
          "\n  Regenerate it and commit the result:\n    " + REGEN +
          "\n  or dispatch the live check: gh workflow run island-snapshot-check.yml"
          " --ref <branch>")
    return 1


def _self_test_rendered(tmp):
    """The CLI half: a snapshot taken in one checkout checks in another, an
    unchanged render passes, and a moved knob is refused."""
    failures = 0
    fake = os.path.join(tmp, "fake-nros")
    with open(fake, "w") as fh:
        fh.write(
            "#!/usr/bin/env python3\n"
            "import sys, os\n"
            "a = sys.argv[1:]\n"
            "root = a[a.index('--nano-ros-path') + 1]\n"
            "val = os.environ.get('FAKE_KNOB', '4')\n"
            "out = a[a.index('--kconfig-out') + 1]\n"
            "open(out, 'w').write('# from ' + root + '/system.toml\\nCONFIG_NROS_X=' + val + '\\n')\n"
            "pk = a[a.index('--kconfig-packages-out') + 1]\n"
            "open(pk, 'w').write('source \"' + root + '/k\"\\n')\n")
    os.chmod(fake, 0o755)
    first = os.path.join(tmp, "checkout-a")
    second = os.path.join(tmp, "checkout-b")
    build = os.path.join(first, "build")
    os.makedirs(os.path.join(build, "nros"))
    argv = ["dev", "image", "leaf-system", first + "/ws", "--nano-ros-path", first,
            "--kconfig-out", build + "/nros/zephyr.conf",
            "--kconfig-packages-out", build + "/nros/Kconfig.packages"]
    with open(os.path.join(build, "nros", "leaf-system.argv"), "w") as fh:
        fh.write("\n".join(argv) + "\n")
    subprocess.run([fake] + argv, check=True)
    fix = os.path.join(tmp, "rendered-fixture")
    for name, lines in _rendered(build, os.path.realpath(first)).items():
        path = os.path.join(fix, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as fh:
            fh.write("\n".join(_header(name) + lines) + "\n")
    argv_text = read_fixture(fix)[ARGV]
    if first in argv_text or build in argv_text or "<nano-ros>" not in argv_text:
        print("self-test: the recorded arguments name the checkout they were taken in")
        failures += 1
    os.makedirs(second)
    with planted() as cap:
        rc = diff_rendered(fix, fake, root=second)
    if rc != 0:
        print("self-test: a snapshot taken in one checkout does not check in another")
        cap.replay()
        failures += 1
    os.environ["FAKE_KNOB"] = "6"
    try:
        with planted() as cap:
            rc = diff_rendered(fix, fake, root=second)
    finally:
        del os.environ["FAKE_KNOB"]
    if rc == 0:
        print("self-test: a knob the CLI renders differently was not reported")
        failures += 1
    return failures


def self_test():
    with tempfile.TemporaryDirectory() as tmp:
        build = os.path.join(tmp, "build")
        os.makedirs(os.path.join(build, "nros"))
        with open(os.path.join(build, "CMakeCache.txt"), "w") as fh:
            fh.write("CMAKE_X:STRING=1\nNROS_RESOLVED_NROS_ENTITY_MAX_PUBLISHERS:STRING=6\n"
                     "NROS_KNOB_SOURCE_NROS_ENTITY_MAX_PUBLISHERS:STRING=kconfig\n")
        with open(os.path.join(build, "nros", "entity_inventory.cmake"), "w") as fh:
            fh.write("# x\nset(NROS_DERIVED_MAX_PUBLISHERS 3)\nset(OTHER 1)\n")
        with open(os.path.join(build, "build.ninja"), "w") as fh:
            fh.write("FLAGS = -DZPICO_MAX_PUBLISHERS=6 -DUNRELATED=4\n"
                     "FLAGS = -DZPICO_MAX_PUBLISHERS=6\n")
        fix = os.path.join(tmp, "fixture")
        failures = 0
        extract(build, fix)
        snap = read_fixture(fix)
        if "set(OTHER" in snap["nros/entity_inventory.cmake"] or \
                "CMAKE_X" in snap["CMakeCache.txt"] or "UNRELATED" in snap["build.ninja"]:
            print("self-test: an unread line reached the snapshot")
            failures += 1
        if snap["build.ninja"].count("-DZPICO_MAX_PUBLISHERS=6") != 1:
            print("self-test: a define value is not kept exactly once")
            failures += 1
        with planted() as cap:
            rc = diff(build, fix)
        if rc != 0:
            print("self-test: a fresh snapshot does not match its build dir")
            cap.replay()
            failures += 1
        kd = _knob_delivery()
        if kd.read_cache(fix) != kd.read_cache(build) or \
                kd.read_fragment(fix) != kd.read_fragment(build) or \
                kd.read_defines(fix) != kd.read_defines(build):
            print("self-test: check-knob-delivery reads the snapshot differently")
            failures += 1
        census = os.path.join(tmp, "census")
        os.makedirs(os.path.join(census, "nros"))
        with open(os.path.join(census, "nros", "entity_inventory.cmake"), "w") as fh:
            fh.write("set(NROS_DERIVED_MAX_PUBLISHERS 3)\n")
        with planted() as cap:
            rc = diff_derived(census, fix)
        if rc != 0:
            print("self-test: a census with the snapshot's counts was reported stale")
            cap.replay()
            failures += 1
        with open(os.path.join(census, "nros", "entity_inventory.cmake"), "w") as fh:
            fh.write("set(NROS_DERIVED_MAX_PUBLISHERS 4)\n")
        with planted() as cap:
            rc = diff_derived(census, fix)
        if rc == 0:
            print("self-test: a moved derived count was not reported")
            cap.replay()
            failures += 1
        with open(os.path.join(build, "CMakeCache.txt"), "a") as fh:
            fh.write("NROS_RESOLVED_NROS_ENTITY_MAX_SUBSCRIBERS:STRING=6\n")
        with planted() as cap:
            rc = diff(build, fix)
        if rc == 0:
            print("self-test: a stale snapshot was not reported")
            cap.replay()
            failures += 1
        failures += _self_test_inputs(tmp)
        failures += _self_test_rendered(tmp)
        failures += _self_test_trailer(tmp)
        failures += _self_test_stamp()
    # The capture helper's own negative control rides here, the first gate
    # that used it (a pass prints nothing, a fail replays).
    failures += selftest_capture.self_test()
    print("knob-delivery-fixture self-test: %s" % ("FAILED (%d)" % failures if failures else "ok"))
    return 1 if failures else 0


def _self_test_trailer(tmp):
    """`trailer` states the branch digest or nothing: never the whole-content
    digest a rebase voids (the 2026-12-04 #5452/#5473 trailers)."""
    failures = 0
    sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
    from git_hook_env import nros_clear_inherited_git_env  # noqa: E402
    env = nros_clear_inherited_git_env(dict(os.environ))
    up = os.path.realpath(os.path.join(tmp, "trailer-up"))
    os.makedirs(up)

    def git(cwd, *args):
        return subprocess.run(["git", "-C", cwd, "-c", "user.name=t", "-c", "user.email=t@t"]
                              + list(args), check=True, capture_output=True, text=True,
                              env=env).stdout.strip()

    def write(root, name, text):
        with open(os.path.join(root, name), "w") as fh:
            fh.write(text)
    write(up, "Kconfig", "k\n")
    write(up, "README", "r\n")
    git(up, "init", "-q", "-b", "main")
    git(up, "add", "Kconfig", "README")
    git(up, "commit", "-qm", "base")
    git(up, "checkout", "-q", "-b", "edits")
    write(up, "Kconfig", "k2\n")
    git(up, "commit", "-qam", "edit an input")
    git(up, "checkout", "-q", "-b", "readme", "main")
    write(up, "README", "r2\n")
    git(up, "commit", "-qam", "edit no input")
    paths = ["Kconfig"]
    old = os.environ.copy()
    os.environ.clear()
    os.environ.update(env)
    try:
        full = os.path.join(tmp, "trailer-full")
        git(tmp, "clone", "-q", "-b", "edits", "file://" + up, full)
        line, why = trailer(full, paths)
        want = "%s: checked %s" % (TRAILER, branch_digest(full, paths, git(full, "rev-parse",
                                                                             "origin/main")))
        if line != want:
            print("self-test: a branch with history got %r, want the branch digest %r" % (line, want))
            failures += 1
        # The defect: a depth-1 clone of the branch alone has no merge base. It
        # must state no trailer, and above all not the content digest.
        shallow = os.path.join(tmp, "trailer-shallow")
        git(tmp, "clone", "-q", "--depth", "1", "--single-branch", "-b", "edits",
            "file://" + up, shallow)
        line, why = trailer(shallow, paths)
        content = "%s: checked %s" % (TRAILER, digest(shallow, paths))
        if line == content:
            print("self-test: a shallow clone printed the whole-content digest as the trailer")
            failures += 1
        elif line is not None or "merge base" not in (why or ""):
            print("self-test: a shallow clone got %r / %r, want no trailer naming the merge base"
                  % (line, why))
            failures += 1
        write(full, "Kconfig", "dirty\n")
        line, why = trailer(full, paths)
        if line is not None or "uncommitted" not in (why or ""):
            print("self-test: an uncommitted input edit got %r, want no trailer" % line)
            failures += 1
        none = os.path.join(tmp, "trailer-none")
        git(tmp, "clone", "-q", "-b", "readme", "file://" + up, none)
        line, why = trailer(none, paths)
        if line is not None or "needs no" not in (why or ""):
            print("self-test: a branch editing no input got %r, want no trailer" % line)
            failures += 1
    finally:
        os.environ.clear()
        os.environ.update(old)
    return failures


def _self_test_inputs(tmp):
    """inputs.txt keeps the tracked inputs of the RERUN_CMAKE edge only (a
    submodule root among them), and the digest moves with an input's content
    and with a submodule pin (issue 2957)."""
    failures = 0
    repo = os.path.realpath(os.path.join(tmp, "repo"))
    os.makedirs(os.path.join(repo, "cmake"))
    env = dict(os.environ)
    sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
    from git_hook_env import nros_clear_inherited_git_env  # noqa: E402
    nros_clear_inherited_git_env(env)

    def git(*args):
        subprocess.run(["git", "-C", repo] + list(args), check=True, capture_output=True, env=env)
    for name, text in (("cmake/A.cmake", "a\n"), ("Kconfig", "k\n")):
        with open(os.path.join(repo, name), "w") as fh:
            fh.write(text)
    git("init", "-q")
    os.makedirs(os.path.join(repo, "src", "pkg"))
    with open(os.path.join(repo, "src", "pkg", "main.c"), "w") as fh:
        fh.write("c\n")
    git("add", "cmake/A.cmake", "Kconfig", "src/pkg/main.c")
    # A submodule root on the edge: a gitlink, listed and hashed by its pin.
    git("update-index", "--add", "--cacheinfo",
        "160000,0123456789abcdef0123456789abcdef01234567,sub")
    os.makedirs(os.path.join(repo, "sub"))
    git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "x")
    build = os.path.join(repo, "build")
    os.makedirs(build)
    with open(os.path.join(repo, "untracked.cmake"), "w") as fh:
        fh.write("u\n")
    with open(os.path.join(build, "build.ninja"), "w") as fh:
        fh.write("build build.ninja: RERUN_CMAKE | %s/cmake/A.cmake $\n    %s/Kconfig "
                 "%s/untracked.cmake %s/sub %s/src /usr/share/cmake/x.cmake\nbuild other: CC %s/cmake/B.c\n"
                 % (repo, repo, repo, repo, repo, repo))
    old = os.environ.copy()
    os.environ.clear()
    os.environ.update(env)
    try:
        got = configure_inputs(build, repo)
        walked = LISTING + "src/*/package.xml"
        if got != ["Kconfig", "cmake/A.cmake", "sub", walked]:
            print("self-test: configure_inputs read %r, want the three tracked edge inputs and "
                  "the walked directory as a listing, not its files" % got)
            failures += 1
        # Issue 2957: the configure's searches, from the cache, as listing
        # lines after the files; a glob outside the checkout is dropped.
        with open(os.path.join(build, "CMakeCache.txt"), "w") as fh:
            fh.write("NROS_CONFIGURED_LISTINGS:INTERNAL=%s/boards/**/nros-board.toml;"
                     "/elsewhere/**/nros-board.toml\n" % repo)
        with_listing = configure_inputs(build, repo)
        got = ["Kconfig", "cmake/A.cmake", "sub"]
        if with_listing != got + [LISTING + "boards/**/nros-board.toml", walked]:
            print("self-test: configure_inputs with a search read %r" % with_listing)
            failures += 1
        os.remove(os.path.join(build, "CMakeCache.txt"))
        text = "# h\nKconfig\n%sboards/**/nros-board.toml\n" % LISTING
        if fixture_inputs(text) != ["Kconfig"] or \
                fixture_listings(text) != ["boards/**/nros-board.toml"]:
            print("self-test: a listing line was read as a file, or lost")
            failures += 1
        status = ("M\tboards/a/nros-board.toml\nA\tboards/b/c/nros-board.toml\n"
                  "D\tboards/d/nros-board.toml\nA\tboards/e/other.toml\nM\tKconfig\n")
        want = ["Kconfig", "boards/b/c/nros-board.toml", "boards/d/nros-board.toml"]
        if branch_inputs(text, status) != want:
            print("self-test: branch_inputs read %r, want %r (an added or deleted "
                  "descriptor counts, an edited scanned one does not)"
                  % (branch_inputs(text, status), want))
            failures += 1
        before = digest(repo, got)
        if before != digest(repo, got, "HEAD"):
            print("self-test: the working-tree and HEAD digests of a clean tree differ")
            failures += 1
        with open(os.path.join(repo, "Kconfig"), "w") as fh:
            fh.write("k2\n")
        if digest(repo, got) == before:
            print("self-test: an edited input did not move the digest")
            failures += 1
        edited = digest(repo, got)
        git("update-index", "--cacheinfo",
            "160000,89abcdef0123456789abcdef0123456789abcdef,sub")
        if digest(repo, got) == edited:
            print("self-test: a submodule pin move did not move the digest")
            failures += 1
        # A branch's pin move hashes the same whatever the caller's
        # `diff.submodule` says (issue 3107).
        base = subprocess.run(["git", "-C", repo, "rev-parse", "HEAD"], check=True,
                              capture_output=True, env=env).stdout.decode().strip()
        git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qam", "pin")
        seen = {}
        for cfg in ("", "'diff.submodule=log'", "'diff.noprefix=true'"):
            os.environ["GIT_CONFIG_PARAMETERS"] = cfg
            seen[cfg or "default"] = branch_digest(repo, got, base)
        os.environ.pop("GIT_CONFIG_PARAMETERS", None)
        if seen["default"] is None or len(set(seen.values())) != 1:
            print("self-test: a pin move's branch digest depends on the caller's "
                  "diff config: %r" % seen)
            failures += 1
    finally:
        os.environ.clear()
        os.environ.update(old)
    return failures


def _self_test_stamp():
    """GitHub #7112: a file or search the stamp covers that inputs.txt does
    not list is a gap; one inputs.txt lists, or one outside the checkout, is
    not; a listed input the stamp no longer covers is not either."""
    failures = 0
    root = "/r"
    out = ('set(NROS_LOCATE_INPUTS "/r/cmake/A.cmake;/r/config/x/nros-platform.toml;/elsewhere/b")\n'
           'set(NROS_LOCATE_LISTINGS "/r/config/*/nros-platform.toml;/elsewhere/*")\n')
    files, listings = parse_locate(out, root)
    if files != {"cmake/A.cmake", "config/x/nros-platform.toml"} or \
            listings != {LISTING + "config/*/nros-platform.toml"}:
        print("FAIL: parse_locate read %r %r" % (files, listings))
        failures += 1
    inputs = "# h\ncmake/A.cmake\ncmake/Gone.cmake\n"
    got = stamp_gaps(files, listings, inputs)
    if got != (["config/x/nros-platform.toml"], [LISTING + "config/*/nros-platform.toml"]):
        print("FAIL: stamp_gaps missed the new inputs (#7059's shape): %r" % (got,))
        failures += 1
    inputs += "config/x/nros-platform.toml\nlisting config/*/nros-platform.toml\n"
    if stamp_gaps(files, listings, inputs) != ([], []):
        print("FAIL: stamp_gaps reported inputs the snapshot lists")
        failures += 1
    return failures


def main(argv):
    if argv[1:] == ["--self-test"]:
        return self_test()
    if len(argv) == 6 and argv[1] == "diff-stamp-inputs":
        return diff_stamp_inputs(argv[2], argv[3], argv[4], argv[5])
    if len(argv) == 4 and argv[1] == "diff-rendered":
        return diff_rendered(argv[2], argv[3])
    if len(argv) == 4 and argv[1] in ("extract", "diff", "diff-derived"):
        return {"extract": extract, "diff": diff, "diff-derived": diff_derived}[argv[1]](
            argv[2], argv[3])
    if argv[1:3] == ["digest", "--branch"] and len(argv) == 4:
        with open(os.path.join(ROOT, FIXTURE, INPUTS), encoding="utf8") as fh:
            text = fh.read()
        import git_history  # the bounded history reader (issue 2442)
        status = git_history.history_git(ROOT, "diff", "--name-status", "--no-renames",
                                         argv[3], "HEAD", fetch=True).stdout
        got = branch_digest(ROOT, branch_inputs(text, status), argv[3])
        if got is None:
            return 1
        print(got)
        return 0
    if argv[1:2] == ["trailer"] and len(argv) <= 3:
        with open(os.path.join(ROOT, FIXTURE, INPUTS), encoding="utf8") as fh:
            paths = fixture_inputs(fh.read())
        line, why = trailer(ROOT, paths, argv[2] if len(argv) == 3 else "origin/main")
        print(line if line else "NO TRAILER: " + why)
        return 0
    if argv[1:2] == ["digest"] and len(argv) <= 3:
        with open(os.path.join(ROOT, FIXTURE, INPUTS), encoding="utf8") as fh:
            paths = fixture_inputs(fh.read())
        print(digest(ROOT, paths, argv[2] if len(argv) == 3 else None))
        return 0
    print("\n".join((__doc__ or "").strip().splitlines()[-14:]))
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
