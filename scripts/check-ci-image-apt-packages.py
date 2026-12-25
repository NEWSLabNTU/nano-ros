#!/usr/bin/env python3
"""Every CI image installs the shared apt closure, and nothing restates it.

Phase-466. Issues 1359 (no `unzip` -> all 22 nightly `zephyr *` jobs die in
`_setup-common`) and 1364 (no TOML parser -> every repo script that reads a
manifest dies in the image).

WHAT WENT WRONG

`ci/docker/ci-base/Dockerfile` and `ci/docker/zephyr-ros/Dockerfile` are both
`FROM ros:humble-ros-base` and neither inherits from the other. Each carried its
own hand-written `apt-get install` list. The two drifted by exactly two
packages, and each absence emptied a whole lane of its verdict for weeks.

The FIX is not the two packages -- it is that there is now ONE list,
`ci/docker/apt-packages.txt`, which every image COPYs and installs. For anything
named there, drift is not detected, it is unrepresentable. Since #7718 that
file is GENERATED from `ci/docker/apt-packages.in` (`prereq <key>` / `apt
<package>` lines) by `scripts/ci/gen-ci-apt-packages.py`.

WHAT THIS GATE ADDS ON TOP OF THAT

Things one file cannot enforce by itself:

  1. CONSUMPTION. An image that quietly stops COPYing/installing the shared
     list is back where it started, and nothing else would notice until a lane
     went red. Checked over `ci/docker/*/Dockerfile`, by glob -- a THIRD image
     added later is covered without editing this gate, which is the reach gap
     the 2026-07-28 audit found in four gates at once. Minus the GENERATED
     contexts: `ci/docker/runner/` is written by `runner-container.sh` from
     `nros-sdk-index.toml` and is gitignored, so it has no hand-written list to
     drift, and holding build output to this rule made `just check fast` red
     for anyone who had run that script (issue 1482).

  2. NO PRIVATE RESTATEMENT. A package in the shared list must not also appear
     in an image's own apt list. That is how two lists come back: the second
     copy looks harmless, and then somebody edits one of them.

  3. THE SHARED LIST COVERS WHAT `_setup-common` NEEDS, derived from the index
     rather than asserted here. `_setup-common` runs `just setup-clang-format`
     in EVERY image, and `[tool.clang-format] system = [..]` in
     `nros-sdk-index.toml` names the OS prereq keys that tool needs;
     `[prereq.<key>].apt` names the packages. This is the rule that, had it
     existed, would have refused issue 1359 at authoring time.

  4. THE SHARED LIST CARRIES A TOML PARSER, derived from the TREE. The repo's
     scripts open `import tomllib` with an `import tomli` fallback; the images
     are jammy / Python 3.10, where `tomllib` does not exist. So as long as any
     script uses that chain, the images owe it `python3-tomli`. Issue 1364.

  5. THE PUBLISHED TAG AND ITS CONSUMERS AGREE. `publish.yml` declares each
     image's `TAG`; four `container:` lines across the workflows spell it out
     by hand. Four hand-copied literals of one fact is the same defect shape one
     level up, and bumping the tag without moving them deadlocks every lane on
     `manifest unknown`.

  6. THE SHARED LIST IS EXACTLY WHAT ITS INPUT RENDERS TO. GitHub #7718. Ten of
     the hand-written list's 21 entries restated a `[prereq.<key>].apt` name
     from the index, while the self-hosted runner image is generated from the
     index -- so an index rename or a new prereq reached one image and silently
     missed the other (`xmllint` and `graphviz`, missing from the hosted image
     while the tests needing them printed NOT VERIFIED and passed). Now an
     indexed package is named by its KEY in `apt-packages.in`, and
     `ci_apt_list.render()` -- the one renderer, shared with the generator --
     refuses an unknown key, a key with no `apt` list, a package named twice,
     and an `apt <package>` line that restates an index apt name (naming the
     key to write instead). This rule fails when `apt-packages.txt` differs
     from that render by one byte, so neither a hand edit of the output nor an
     index change without a regeneration gets through.

WHY REGEX AND NOT A TOML PARSER

Because of 4. This gate must run on a host that has no TOML parser -- that is
the state it exists to describe, and asking a parser to prove a parser is
missing is a bootstrap loop. `scripts/dev/clang-format.sh` reads the same file
with `sed` for the same reason: the index stays the SSoT, this reads it.

Usage::

    check-ci-image-apt-packages.py [--self-test] [--list-shared]
"""

import os
import re
import subprocess
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "lib"))
import ci_apt_list  # noqa: E402
from ci_image_ref import canonical  # noqa: E402
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# The generated list and its hand-written input (rule 6) -- named once, in the
# module that renders one from the other.
SHARED = ci_apt_list.OUTPUT
SHARED_INPUT = ci_apt_list.INPUT
IMAGE_DIR = os.path.join("ci", "docker")
INDEX = ci_apt_list.INDEX
WORKFLOWS = os.path.join(".github", "workflows")
IMAGES_YML = os.path.join(WORKFLOWS, "publish.yml")

# The tool `_setup-common` provisions in EVERY image, whatever the scope. Its
# OS prereqs are what the shared list must carry; the names come from the index.
SETUP_COMMON_TOOLS = ("clang-format",)

# The apt package that satisfies the `import tomli` arm of the repo's TOML
# chain on a Debian/Ubuntu base. Named here because Debian's spelling is not
# derivable from the module name; the REQUIREMENT is derived (see `toml_sites`).
TOML_PARSER_PACKAGE = "python3-tomli"

# Not packages: apt's own words, and the shell around them.
_NOT_A_PACKAGE = {"apt-get", "install", "update", "sed", "xargs", "rm", "true"}


# --------------------------------------------------------------------------
# reading


def read(root, rel):
    with open(os.path.join(root, rel), "r", encoding="utf-8") as fh:
        return fh.read()


def shared_packages(text):
    """The shared list, in file order. `#` comments, blank lines ignored."""
    out = []
    for line in text.splitlines():
        line = line.split("#", 1)[0].strip()
        if line:
            out.append(line)
    return out


def logical_lines(dockerfile_text):
    """Dockerfile instructions with `\\` continuations joined.

    The backtick-comment idiom (`` `# ...` ``) the Dockerfiles use to annotate
    individual packages is stripped, so a word inside a comment is never read as
    a package name.
    """
    text = re.sub(r"`#[^`]*`", " ", dockerfile_text)
    joined = re.sub(r"\\\s*\n", " ", text)
    out = []
    for line in joined.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        out.append(re.sub(r"\s+", " ", line))
    return out


def private_apt_packages(dockerfile_text):
    """Package names an image asks for in its OWN `apt-get install` lines.

    A line that installs FROM the shared list is not one of these -- it is the
    shared install, and its names live in the file.
    """
    out = []
    for line in logical_lines(dockerfile_text):
        if "apt-get install" not in line:
            continue
        if "apt-packages.txt" in line:
            continue
        tail = line.split("apt-get install", 1)[1]
        # Stop at the next shell command in the same RUN.
        tail = re.split(r"&&|\|\||;|\|", tail)[0]
        for tok in tail.split():
            if tok.startswith("-") or tok in _NOT_A_PACKAGE:
                continue
            if re.fullmatch(r"[a-z0-9][a-z0-9+.:-]*", tok):
                out.append(tok)
    return out


def consumes_shared(dockerfile_text):
    """(copies, installs) -- does this image COPY the shared list and use it?"""
    lines = logical_lines(dockerfile_text)
    copies = any(
        line.startswith("COPY") and "ci/docker/apt-packages.txt" in line
        for line in lines
    )
    installs = any(
        line.startswith("RUN")
        and "apt-packages.txt" in line
        and "apt-get install" in line
        for line in lines
    )
    return copies, installs


def _tracked_paths(root, rel_dir):
    """Paths under `rel_dir` that git TRACKS, or `None` outside a git repo.

    `None` is the fail-CLOSED answer: a tree with no git (the self-test's temp
    dirs, an unpacked tarball) checks every Dockerfile it finds, which is the
    behaviour this gate had before generated contexts existed.

    The inherited git environment is cleared first -- issue 0986: `GIT_DIR` and
    friends outrank `-C`, so from a hook or a linked worktree this would
    otherwise answer about a DIFFERENT repository.
    """
    env = nros_clear_inherited_git_env(dict(os.environ))
    try:
        proc = subprocess.run(
            ["git", "-C", root, "ls-files", "--", rel_dir],
            capture_output=True,
            text=True,
            check=False,
            env=env,
        )
    except OSError:
        return None
    if proc.returncode != 0:
        return None
    return {line.strip() for line in proc.stdout.splitlines() if line.strip()}


def image_dockerfiles(root):
    """`ci/docker/*/Dockerfile`, by glob -- a new image is covered for free.

    Minus the GENERATED ones. `scripts/ci/runner-container.sh` writes its build
    context to `ci/docker/runner/`, which `.gitignore` carries, and that
    Dockerfile has no hand-written apt list to drift: its packages are resolved
    from `nros-sdk-index.toml` at generation time, which is a stronger property
    than the shared list this gate enforces, not a weaker one. Before this, any
    contributor who ran that script turned `just check fast` red on a build
    artifact -- a gate answering about something nobody committed.

    TRACKEDNESS is the discriminator, not the directory name: a hand-maintained
    image is committed, build output is not, and a third generated context is
    covered without editing this gate.
    """
    base = os.path.join(root, IMAGE_DIR)
    tracked = _tracked_paths(root, IMAGE_DIR)
    out = []
    for name in sorted(os.listdir(base)):
        path = os.path.join(base, name, "Dockerfile")
        if not os.path.isfile(path):
            continue
        rel = os.path.join(IMAGE_DIR, name, "Dockerfile")
        if tracked is not None and rel.replace(os.sep, "/") not in tracked:
            continue
        out.append((name, rel))
    return out


# --------------------------------------------------------------------------
# the index (regex -- see the module docstring on why)


# The reader itself is `ci_apt_list.section` / `ci_apt_list.string_list`
# (`scripts/lib/ci_apt_list.py`), shared with the generator that renders the
# list (rule 6): one reader, not two.


def index_apt_packages_for_tool(index_text, tool):
    """apt packages `[tool.<tool>] system = [..]` demands, via `[prereq.*]`.

    Raises if the tool or one of its prereq keys is missing -- a silent empty
    answer would make this gate pass by knowing nothing, which is the shape the
    `prereq-packages.py` header refuses for the same reason.
    """
    body = ci_apt_list.section(index_text, "tool." + tool)
    if body is None:
        raise KeyError("no [tool.%s] in %s" % (tool, INDEX))
    out = []
    for key in ci_apt_list.string_list(body, "system"):
        prereq = ci_apt_list.section(index_text, "prereq." + key)
        if prereq is None:
            raise KeyError(
                "[tool.%s] names system prereq %r, but there is no [prereq.%s]"
                % (tool, key, key)
            )
        pkgs = ci_apt_list.string_list(prereq, "apt")
        if not pkgs:
            raise KeyError("[prereq.%s] declares no `apt` packages" % key)
        out.extend(pkgs)
    return out


# --------------------------------------------------------------------------
# the tree


def toml_sites(root):
    """Tracked scripts that open with the `tomllib` -> `tomli` import chain.

    `git ls-files`, never a filesystem walk: `check-no-tracked-file-find`
    measured 7m36s -> 0.8s for the same 232 paths, and a walk would also count
    vendored trees and build output the images never run. It raises rather than
    returning [] on a git failure -- an empty answer would make rule 4 pass by
    knowing nothing, which is the shape this whole gate is about.
    """
    out = subprocess.run(
        ["git", "-C", root, "ls-files", "-z", "--", "*.py"],
        capture_output=True,
        text=True,
        check=True,
        env=nros_clear_inherited_git_env(dict(os.environ)),
    ).stdout
    hits = []
    for rel in (p for p in out.split("\0") if p):
        if rel.startswith("third-party/"):
            continue
        try:
            with open(os.path.join(root, rel), "r", encoding="utf-8", errors="replace") as fh:
                text = fh.read()
        except OSError:
            continue
        if re.search(r"^\s*import\s+tomli\b", text, re.M):
            hits.append(rel)
    return sorted(hits)


# --------------------------------------------------------------------------
# tags


def declared_tags(images_yml_text):
    """{image name: tag} as `publish.yml` declares them, per job `env:` block.

    Keyed by the image's own name (`IMAGE_NAME`): publish.yml pushes to the
    current owner's registry and workflows pull from `NROS_IMAGE_OWNER`, so
    the owner is not part of what a consumer must agree on (GitHub #7344).
    """
    out = {}
    image = None
    for line in images_yml_text.splitlines():
        m = re.match(r"\s*IMAGE_NAME:\s*(\S+)\s*$", line)
        if m:
            image = m.group(1)
            continue
        m = re.match(r"\s*TAG:\s*(\S+)\s*$", line)
        if m and image:
            out[image] = m.group(1)
            image = None
    return out


def tag_references(root, tags):
    """[(workflow, image, tag)] for every `<image>:<tag>` in the workflows.

    `publish.yml`'s own `${{ env.* }}` lines are not references -- they are the
    declaration.
    """
    out = []
    wf_dir = os.path.join(root, WORKFLOWS)
    for fn in sorted(os.listdir(wf_dir)):
        if not fn.endswith((".yml", ".yaml")):
            continue
        rel = os.path.join(WORKFLOWS, fn)
        text = canonical(read(root, rel))
        for image in tags:
            pat = r"ghcr\.io/[A-Za-z0-9._-]+/" + re.escape(image) + r":([A-Za-z0-9._-]+)"
            for m in re.finditer(pat, text):
                tag = m.group(1)
                if "{" in tag:
                    continue
                out.append((rel, image, tag))
    return out


# --------------------------------------------------------------------------
# the check


def check(root):
    """[] when the tree holds; a list of human-readable failures otherwise."""
    failures = []

    shared_text = read(root, SHARED)

    # Rule 6 -- the list is its input's render, byte for byte.
    try:
        input_text = read(root, SHARED_INPUT)
    except FileNotFoundError:
        input_text = None
        failures.append(
            f"{SHARED_INPUT} is missing. {SHARED} is GENERATED from it (#7718);"
            " without the input there is\n"
            "  nothing to say the list is the index's names rather than a"
            " hand-written copy."
        )
    if input_text is not None:
        rendered, errors = ci_apt_list.render(input_text, read(root, INDEX))
        failures.extend(errors)
        if rendered is not None and rendered != shared_text:
            gen = ci_apt_list.GENERATOR
            failures.append(
                f"{SHARED} is STALE: it is not what {gen} renders from"
                f" {SHARED_INPUT} and {INDEX}.\n"
                f"  Edit the input, never the output, then run `python3 {gen}`"
                " and commit both.\n"
                "  A hand edit of the output, or an index rename that never"
                " reached it, is the\n"
                "  drift #7718 is about."
            )

    shared = shared_packages(shared_text)
    shared_set = set(shared)
    if not shared:
        failures.append(
            "%s is empty -- a gate that reports OK over nothing is the defect,"
            " not the fix." % SHARED
        )

    images = image_dockerfiles(root)
    if not images:
        failures.append("no ci/docker/*/Dockerfile found -- refusing to pass.")

    for name, rel in images:
        text = read(root, rel)
        copies, installs = consumes_shared(text)
        if not copies:
            failures.append(
                "%s does not `COPY ci/docker/apt-packages.txt`.\n"
                "  Every CI image installs the shared apt closure; an image that"
                " opts out is a second\n"
                "  hand-written list, which is issues 1359 and 1364." % rel
            )
        if not installs:
            failures.append(
                "%s COPYs apt-packages.txt but no RUN line installs from it.\n"
                "  Expected a `RUN ... apt-packages.txt | xargs apt-get install"
                " ...` line." % rel
            )
        restated = sorted(set(private_apt_packages(text)) & shared_set)
        if restated:
            failures.append(
                "%s restates shared package(s) in its own apt list: %s\n"
                "  Remove them from the Dockerfile. They are already installed"
                " from %s, and a\n"
                "  second copy is how two lists came back last time."
                % (rel, ", ".join(restated), SHARED)
            )

    index_text = read(root, INDEX)
    for tool in SETUP_COMMON_TOOLS:
        try:
            needed = index_apt_packages_for_tool(index_text, tool)
        except KeyError as exc:
            failures.append("%s: %s" % (INDEX, exc))
            continue
        missing = [p for p in needed if p not in shared_set]
        if missing:
            failures.append(
                "%s is missing %s, which `[tool.%s] system = [..]` demands.\n"
                "  `_setup-common` runs `just setup-%s` in EVERY image, whatever"
                " the scope, so\n"
                "  every image needs it. Without it that recipe fails and takes"
                " the whole setup\n"
                "  step with it -- issue 1359, 22 nightly jobs."
                % (SHARED, ", ".join(missing), tool, tool)
            )

    sites = toml_sites(root)
    if sites and TOML_PARSER_PACKAGE not in shared_set:
        failures.append(
            "%s is missing %s, and %d script(s) open with the\n"
            "  `import tomllib` -> `import tomli` chain (e.g. %s).\n"
            "  The CI images are Ubuntu jammy / Python 3.10, which has no"
            " `tomllib`, so without\n"
            "  the fallback package none of those scripts can read their own"
            " manifests in the\n"
            "  image -- issue 1364."
            % (SHARED, TOML_PARSER_PACKAGE, len(sites), sites[0])
        )

    tags = declared_tags(read(root, IMAGES_YML))
    if not tags:
        failures.append("%s declares no IMAGE_NAME/TAG pairs -- refusing to pass." % IMAGES_YML)
    for rel, image, tag in tag_references(root, tags):
        if tag != tags[image]:
            failures.append(
                "%s references %s:%s, but %s publishes :%s.\n"
                "  A consumer left behind pins an image the workflow no longer"
                " builds; a consumer\n"
                "  moved ahead deadlocks the lane on `manifest unknown`. Move"
                " them together."
                % (rel, image, tag, IMAGES_YML, tags[image])
            )

    return failures


# --------------------------------------------------------------------------
# self-test


def _write(root, rel, text):
    path = os.path.join(root, rel)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as fh:
        fh.write(text)


_FAKE_INDEX = """
[tool.clang-format]
version = "17.0.6-nros1"
system = ["unzip"]

[prereq.unzip]
role = "workspace"
apt = ["unzip"]

[prereq.cmake]
apt = ["cmake"]

[prereq.other]
apt = ["other"]

[prereq.no-apt]
role = "workspace"
"""

# The fixture's hand-written input. `_write_list` renders the list from it with
# the gate's own renderer, so every case below that is not ABOUT staleness hands
# rule 6 a fresh list and fails (or passes) on its own rule alone.
_FAKE_INPUT = "# shared\nprereq unzip\napt python3-tomli\nprereq cmake\n"

_FAKE_IMAGES_YML = """
jobs:
  a:
    env:
      IMAGE_NAME: img-a
      TAG: t1
  b:
    env:
      IMAGE_NAME: img-b
      TAG: t2
    steps:
      - run: echo ${{ env.IMAGE }}:${{ env.TAG }}
"""

_FAKE_CONSUMER_YML = """
jobs:
  j:
    container:
      image: ghcr.io/x/img-a:t1
    steps:
      - run: true
"""


def _fake_dockerfile(extra=""):
    return (
        "FROM base\n"
        "COPY ci/docker/apt-packages.txt /opt/nros-ssot/ci/docker/apt-packages.txt\n"
        "RUN apt-get update \\\n"
        "    && sed -e 's/#.*//' /opt/nros-ssot/ci/docker/apt-packages.txt \\\n"
        "       | xargs -r apt-get install -y --no-install-recommends \\\n"
        "    && rm -rf /var/lib/apt/lists/*\n"
        + extra
    )


_OWN_BLOCK = (
    "RUN apt-get update && apt-get install -y --no-install-recommends \\\n"
    "        aria2 \\\n"
    "        `# ^ unzip python3-tomli named only in a comment` \\\n"
    "    && rm -rf /var/lib/apt/lists/*\n"
)


def _write_list(tmp, input_text, index_text=None):
    """Write the input and the list it renders to -- a FRESH pair."""
    _write(tmp, SHARED_INPUT, input_text)
    if index_text is not None:
        _write(tmp, INDEX, index_text)
    rendered, errors = ci_apt_list.render(input_text, read(tmp, INDEX))
    assert not errors, errors
    _write(tmp, SHARED, rendered)


def _fake_tree(tmp):
    _write(tmp, INDEX, _FAKE_INDEX)
    _write_list(tmp, _FAKE_INPUT)
    _write(tmp, os.path.join(IMAGE_DIR, "img-a", "Dockerfile"), _fake_dockerfile())
    _write(
        tmp,
        os.path.join(IMAGE_DIR, "img-b", "Dockerfile"),
        _fake_dockerfile(_OWN_BLOCK),
    )
    _write(tmp, IMAGES_YML, _FAKE_IMAGES_YML)
    _write(tmp, os.path.join(WORKFLOWS, "consumer.yml"), _FAKE_CONSUMER_YML)
    _write(tmp, "uses_toml.py", "import tomllib\nimport tomli as tomllib\n")
    # A REAL repository, because `toml_sites` asks `git ls-files` and a fake
    # tree that is not one would answer "no sites" -- so every case about the
    # TOML rule would pass for the wrong reason. `git add` alone populates the
    # index; no commit and no identity are needed.
    #
    # The environment is cleared first (issue 0986): `GIT_DIR` & co. override
    # both `-C` and a path argument, so under an inherited one -- which is what
    # a git hook and every agent worktree provide -- these commands would land
    # in the CALLER's repository instead of this tmpdir.
    env = nros_clear_inherited_git_env(dict(os.environ))
    subprocess.run(["git", "-C", tmp, "init", "-q"], check=True, env=env)
    subprocess.run(
        ["git", "-C", tmp, "add", "--", "uses_toml.py"], check=True, env=env
    )
    _git_track(tmp)


def _git_track(tmp):
    """Stage the fixture's images and index -- `image_dockerfiles` skips
    UNTRACKED Dockerfiles, so a fixture that never staged them would exercise
    the empty case rather than the rule. Same cleared environment, same reason.
    """
    env = nros_clear_inherited_git_env(dict(os.environ))
    subprocess.run(
        ["git", "-C", tmp, "add", "-A", "--", IMAGE_DIR, WORKFLOWS, INDEX],
        check=True,
        env=env,
    )


def self_test(quiet=False):
    import shutil
    import tempfile

    failures = 0
    cases = 0

    def case(why, mutate, want_fail, track=True, want=None):
        nonlocal failures, cases
        cases += 1
        tmp = tempfile.mkdtemp(prefix="nros-ci-apt-")
        try:
            _fake_tree(tmp)
            mutate(tmp)
            # A mutation writes files; staging them is what makes the mutated
            # tree the shape the rule is about. `track=False` is the one case
            # that deliberately leaves a Dockerfile as build output.
            if track:
                _git_track(tmp)
            got = check(tmp)
            if want_fail and not got:
                print("  FAIL: %s -- expected a failure, got none" % why)
                failures += 1
            elif want_fail and want and not any(want in f for f in got):
                # Failing for ANOTHER rule's reason is a pass for the wrong
                # reason: the case would stay green with its own rule deleted.
                print(f"  FAIL: {why} -- expected {want!r}, got:\n    {got[0]}")
                failures += 1
            elif not want_fail and got:
                print("  FAIL: %s -- expected OK, got:\n    %s" % (why, got[0]))
                failures += 1
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    # The positive control: an un-drifted tree passes. A gate that can never
    # pass and a gate that can never fail are the same non-gate.
    case("a correct tree", lambda t: None, False)

    # MUTATION 1 -- issue 1359. Drop the package the index demands.
    case(
        "shared list loses `unzip`",
        lambda t: _write_list(t, "apt python3-tomli\nprereq cmake\n"),
        True,
        want="which `[tool.clang-format] system",
    )

    # MUTATION 2 -- issue 1364. Drop the TOML parser while scripts still need it.
    case(
        "shared list loses the TOML parser",
        lambda t: _write_list(t, "prereq unzip\nprereq cmake\n"),
        True,
        want="is missing python3-tomli",
    )
    # ...and it is a DERIVED requirement, not a constant: with no script using
    # the chain, the package is not owed.
    def _no_toml_sites(t):
        _write_list(t, "prereq unzip\nprereq cmake\n")
        env = nros_clear_inherited_git_env(dict(os.environ))
        subprocess.run(
            # `-f` because the fixture is staged and never committed; this is a
            # throwaway tmpdir, not the caller's tree (the env is cleared).
            ["git", "-C", t, "rm", "-q", "-f", "--", "uses_toml.py"],
            check=True,
            env=env,
        )

    case("no script imports tomli", _no_toml_sites, False)

    # MUTATION 3 -- the two-list shape coming back: an image restates a shared
    # package privately. This is the one that makes drift impossible rather
    # than merely absent.
    case(
        "an image restates `unzip` in its own apt list",
        lambda t: _write(
            t,
            os.path.join(IMAGE_DIR, "img-b", "Dockerfile"),
            _fake_dockerfile(
                "RUN apt-get install -y --no-install-recommends aria2 unzip\n"
            ),
        ),
        True,
    )

    # MUTATION 4 -- an image opts out of the shared list entirely.
    case(
        "an image stops COPYing the shared list",
        lambda t: _write(
            t,
            os.path.join(IMAGE_DIR, "img-b", "Dockerfile"),
            "FROM base\nRUN apt-get install -y cmake\n",
        ),
        True,
    )

    # MUTATION 5 -- a NEW image that never consumed the list. The glob is what
    # gives this gate a reach as wide as its rule.
    case(
        "a third image is added that ignores the shared list",
        lambda t: _write(
            t,
            os.path.join(IMAGE_DIR, "img-c", "Dockerfile"),
            "FROM base\nRUN apt-get install -y cmake\n",
        ),
        True,
    )

    # MUTATION 6 -- the tag is bumped and a consumer is left behind.
    case(
        "publish.yml bumps a TAG without moving its consumer",
        lambda t: _write(t, IMAGES_YML, _FAKE_IMAGES_YML.replace("TAG: t1", "TAG: t9")),
        True,
    )

    # MUTATION 7 -- the index names a prereq key that does not exist. A silent
    # empty answer here would make rule 3 pass by knowing nothing.
    case(
        "the index names a prereq key that does not exist",
        lambda t: _write(t, INDEX, _FAKE_INDEX.replace('system = ["unzip"]', 'system = ["nope"]')),
        True,
    )

    # A package named only inside a backtick comment is NOT a restatement --
    # the Dockerfiles annotate individual packages that way, and reading a
    # comment as code would make this gate unusable on the real tree.
    case("a shared name appears only in a backtick comment", lambda t: None, False)

    # MUTATION 8 -- a GENERATED build context (issue 1482).
    # `scripts/ci/runner-container.sh` writes `ci/docker/runner/Dockerfile`,
    # which `.gitignore` carries, and it resolves its packages from the index
    # rather than from a hand-written list. Before this, running that script
    # turned `just check fast` red -- a gate reporting on build output.
    _generated = lambda t: _write(  # noqa: E731 -- one expression, used twice
        t,
        os.path.join(IMAGE_DIR, "runner", "Dockerfile"),
        "# Generated by scripts/ci/runner-container.sh\n"
        "FROM ubuntu:22.04\nRUN apt-get install -y cmake\n",
    )
    case("an untracked, generated Dockerfile is not an image", _generated, False,
         track=False)

    # ...and the discriminator is TRACKEDNESS, not the directory's name: the
    # same file, committed, is a hand-maintained image again and still fails.
    # Without this case the skip above would also excuse a real second list.
    case("the same Dockerfile, tracked, is still an image", _generated, True)

    # RULE 6 -- the list is its input's render (#7718).
    #
    # MUTATION 9 -- somebody edits the OUTPUT by hand.
    case(
        "the generated list is edited by hand",
        lambda t: _write(t, SHARED, read(t, SHARED) + "aria2\n"),
        True,
        want="is STALE",
    )

    # MUTATION 10 -- the input moves and nobody regenerates.
    case(
        "the input gains a line the list never got",
        lambda t: _write(t, SHARED_INPUT, _FAKE_INPUT + "apt gperf\n"),
        True,
        want="is STALE",
    )

    # MUTATION 11 -- the INDEX renames a package. This is the acceptance of
    # #7718: a rename must reach the hosted images, so an unregenerated
    # list is red...
    _renamed = _FAKE_INDEX.replace('apt = ["cmake"]', 'apt = ["cmake-ng"]')
    case(
        "an index rename that never reached the list",
        lambda t: _write(t, INDEX, _renamed),
        True,
        want="is STALE",
    )
    # ...and the regenerated one is green, with the new name in it.
    case(
        "an index rename, regenerated",
        lambda t: _write_list(t, _FAKE_INPUT, _renamed),
        False,
    )

    # MUTATION 12 -- an `apt` line restates an index apt name by hand: the ten
    # entries #7718 measured. The message names the key to use instead.
    case(
        "`apt unzip` restates [prereq.unzip] by hand",
        lambda t: _write(
            t, SHARED_INPUT, _FAKE_INPUT.replace("prereq unzip", "apt unzip")
        ),
        True,
        want="Write `prereq unzip` instead",
    )

    # MUTATION 13 -- a key the index does not have.
    case(
        "`prereq nope` names no index row",
        lambda t: _write(t, SHARED_INPUT, _FAKE_INPUT + "prereq nope\n"),
        True,
        want="names no [prereq.nope]",
    )

    # MUTATION 14 -- a key with no `apt` list would install nothing, silently.
    case(
        "`prereq no-apt` names a row with no apt list",
        lambda t: _write(t, SHARED_INPUT, _FAKE_INPUT + "prereq no-apt\n"),
        True,
        want="declares no `apt` packages",
    )

    # MUTATION 15 -- one package reached twice.
    case(
        "a package is named twice",
        lambda t: _write(t, SHARED_INPUT, _FAKE_INPUT + "prereq cmake\n"),
        True,
        want="is named twice",
    )

    # MUTATION 16 -- a bare package name, the OLD format: refused, not guessed.
    case(
        "a line in neither form",
        lambda t: _write(t, SHARED_INPUT, _FAKE_INPUT + "gperf\n"),
        True,
        want="neither `prereq <key>` nor `apt <package>`",
    )

    # MUTATION 17 -- the input is deleted, leaving a list nothing generates.
    case(
        "the input is missing",
        lambda t: os.remove(os.path.join(t, SHARED_INPUT)),
        True,
        want="apt-packages.in is missing",
    )

    if failures:
        print("check-ci-image-apt-packages self-test: %d case(s) FAILED" % failures)
        return 1
    if not quiet:
        print("check-ci-image-apt-packages self-test: OK (%d cases)" % cases)
    return 0


def main(argv):
    if "--self-test" in argv:
        return self_test()
    # Always, not only behind the flag: a negative control nobody runs decays
    # into a comment, and every one of these cases is a defect that reached
    # `main` once already.
    if self_test(quiet=True) != 0:
        return 1
    if "--list-shared" in argv:
        print("\n".join(shared_packages(read(ROOT, SHARED))))
        return 0
    failures = check(ROOT)
    if failures:
        print("check-ci-image-apt-packages: FAILED\n")
        for f in failures:
            print("  " + f.replace("\n", "\n  "))
            print()
        print(
            "The shared apt closure is %s, generated from %s. Read the"
            " input's header before\n"
            "  editing it:"
            "  a package the REPO needs on any host belongs there; a package one"
            " image alone\n"
            "  needs belongs in that image's Dockerfile." % (SHARED, SHARED_INPUT)
        )
        return 1
    shared = shared_packages(read(ROOT, SHARED))
    images = [n for n, _ in image_dockerfiles(ROOT)]
    print(
        "check-ci-image-apt-packages: OK (%d shared package(s), %d image(s): %s)"
        % (len(shared), len(images), ", ".join(images))
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
