"""Who owns the CI container images a workflow names. GitHub #7344.

The images live in one account's GitHub Container Registry, and that account
is about to change (the repository moves to another organization). So no
workflow names the owner as a literal. There are exactly two spellings:

* PULL, a `container.image:` or a matrix value: the repository variable
  `NROS_IMAGE_OWNER`, defaulting to today's owner.

      ghcr.io/${{ vars.NROS_IMAGE_OWNER || '<owner>' }}/nano-ros-ci:humble

  Inside a larger expression (an event-routed image) the same thing is written
  `format('ghcr.io/{0}/nano-ros-ci:humble', vars.NROS_IMAGE_OWNER || '<owner>')`.
  The variable is unset today and in every fork, so a pull is unchanged; after
  the move one repository variable switches every pull at once. A pull does NOT
  follow `github.repository_owner`: a fork's CI pulls the canonical images, and
  `ghcr.io/<fork owner>/...` does not exist.

* PUSH, in a run step: `${GITHUB_REPOSITORY_OWNER,,}`, the current owner,
  lowercased (registry names are lowercase, account names need not be, and a
  GitHub expression has no lowercase function, so only a shell can do it).

`canonical()` rewrites both pull spellings to the default owner's literal
image, so the gates that map an image to the Dockerfile that builds it keep
reading one name. `violations()` is the rule `check-workflow-image-owner`
enforces.
"""
from __future__ import annotations

import re

# The one entry for the images. It is not repo_identity's: a container package
# stays with its account when a repository moves, so the two can differ.
DEFAULT_OWNER = "nano-ros-project"
PULL_OWNER = "${{ vars.NROS_IMAGE_OWNER || '" + DEFAULT_OWNER + "' }}"
PUSH_OWNER = "${GITHUB_REPOSITORY_OWNER,,}"

_PULL_OWNER = re.compile(
    r"\$\{\{\s*vars\.NROS_IMAGE_OWNER\s*\|\|\s*'" + DEFAULT_OWNER + r"'\s*\}\}")
_FORMAT = re.compile(
    r"format\(\s*'ghcr\.io/\{0\}/(?P<rest>[^']+)'\s*,\s*vars\.NROS_IMAGE_OWNER\s*"
    r"\|\|\s*'" + DEFAULT_OWNER + r"'\s*\)")
# `ghcr.io/` followed by an owner segment. A bare `ghcr.io` (a login's
# `registry:`) names no owner and is not a reference.
_REF = re.compile(r"ghcr\.io/")


def canonical(ref):
    """`ref` with the pull-owner spellings replaced by the default owner."""
    if not isinstance(ref, str):
        return ref
    ref = _FORMAT.sub(lambda m: "'ghcr.io/" + DEFAULT_OWNER + "/" + m.group("rest") + "'", ref)
    return _PULL_OWNER.sub(DEFAULT_OWNER, ref)


def image_name(ref):
    """The image's own name: no registry, owner, tag or digest."""
    return ref.split("@")[0].rsplit(":", 1)[0].rsplit("/", 1)[-1]


def violations(text):
    """[(line number, line)] of `ghcr.io/` references that name the owner
    any other way. Comment lines are prose and are not checked."""
    out = []
    for n, line in enumerate(text.splitlines(), 1):
        if line.lstrip().startswith("#"):
            continue
        for m in _REF.finditer(line):
            after = line[m.end():]
            if after.startswith(PUSH_OWNER + "/"):
                continue
            pull = _PULL_OWNER.match(after)
            if pull and after[pull.end():].startswith("/"):
                continue
            if after.startswith("{0}/") and any(
                    f.start() < m.start() < f.end() for f in _FORMAT.finditer(line)):
                continue
            out.append((n, line.strip()))
            break
    return out
