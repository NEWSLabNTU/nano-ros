#!/usr/bin/env python3
"""This repository's own `owner/name` is written once and derived elsewhere.

GitHub #7392. The repository moved to another organization, and its old owner
was a literal in about 130 files of code. One was in a self-test that compared
it with the derived remote, so the fast line went red on main.

The one entry is `[workspace.package] repository` in the root `Cargo.toml`
(`scripts/lib/repo_identity.py`, `scripts/lib/repo-identity.sh`). Two rules:

1. NO LITERAL IN CODE. Scripts, recipes, workflows, containers and sources do
   not spell the current owner/name, or the image registry path under this
   owner, comments included. `ALLOWED` lists the files that must, each with
   its reason; an entry that no longer matches anything is refused too.
2. NO STALE OWNER ANYWHERE. A GitHub URL to `<owner>/<this name>` names the
   current owner, in every tracked text file: book, docs, manifests and the
   allowed literals of rule 1. So after a move, changing the entry makes this
   gate print every literal that has to follow. History keeps its names
   (`HISTORY`), and a fixture uses a placeholder owner (`PLACEHOLDERS`).

Other repositories of either account are not this gate's subject: a fork that
did not move is correct as written.

Buildless. The self-test runs on the normal path.
"""
from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "scripts" / "lib"))
import git_grep  # noqa: E402
import repo_identity  # noqa: E402

# Code: rule 1's scope. Manifests, lockfiles and prose are rule 2's.
CODE = re.compile(
    r"^(?:justfile|activate\.\w+|(?:just|scripts|tests|\.github|ci|docker|cmake|zephyr|"
    r"integrations|packages)/.*)$")
CODE_EXT = {".py", ".sh", ".bash", ".fish", ".just", ".yml", ".yaml", ".rs", ".c", ".h", ".cpp",
            ".hpp", ".cmake", ".golden", ".awk", ".mjs", ".js"}

ALLOWED = {
    "scripts/install.sh": "fetched and run alone, with no checkout to read",
    "scripts/bootstrap.sh": "its messages are for someone whose checkout is missing or broken",
    "scripts/lib/ci_image_ref.py":
        "the images' own entry: a container package stays with its account when a repository moves",
    "ci/nano-ros-sdk/.github/workflows/build-tool.yml": "copied into the nano-ros-sdk repository",
    "ci/nano-ros-sdk/scripts/build-qemu.sh": "copied into the nano-ros-sdk repository",
    "packages/api/nros/src/lib.rs": "the crate's public documentation",
    "packages/api/nros/src/guide/getting_started.rs": "the crate's public documentation",
    "packages/cli/nros-cli-core/src/cmd/doctor.rs": "a test's image line, as a user's host prints it",
    "packages/cli/nros-cli-core/src/cmd/self_update.rs": "an install command shown to the user",
    "packages/cli/nros-cli-core/src/cmd/setup.rs":
        "a compiled-in raw-file URL, which no cargo variable holds",
    "packages/cli/nros-cli-core/src/orchestration/sdk_store.rs": "git's own error text, in a test",
    "packages/cli/nros-launcher/src/dispatch.rs": "an install command shown to the user",
    "packages/cli/nros-launcher/src/git_pin.rs": "the documented form of a git pin",
    "packages/cli/nros-launcher/src/launch.rs": "an install command shown to the user",
}
# The default of a workflow's image PULL. `check-workflow-image-owner` holds
# its form, and its value to `ci_image_ref.DEFAULT_OWNER`.
IMAGE_PULL = re.compile(r"vars\.NROS_IMAGE_OWNER \|\| '[\w.-]+'")

HISTORY = re.compile(r"^(?:docs/(?:[\w-]+/)*archived/|CHANGELOG\.md$|scripts/lib/issue_status\.py$)")
PLACEHOLDERS = {"some-org", "owner", "org", "someone", "you", "x", "o", "other", "acme"}


def is_code(rel: str) -> bool:
    return bool(CODE.match(rel)) and (rel == "justfile" or Path(rel).suffix in CODE_EXT
                                      or Path(rel).name == "Dockerfile")


def literal(owner: str, name: str) -> re.Pattern:
    o, n = re.escape(owner), re.escape(name)
    return re.compile(rf"(?<![\w.-]){o}/{n}(?![\w-])|ghcr\.io/{o}/|orgs/{o}/|['\"]{o}['\"]", re.I)


def url(name: str) -> re.Pattern:
    return re.compile(r"(?:github\.com[/:]|githubusercontent\.com/|api\.github\.com/repos/|"
                      rf"pkg:github/)([\w-][\w.-]*)/{re.escape(name)}(?![\w-])", re.I)


def judge(files: dict[str, str], owner: str, name: str, allowed: dict[str, str]) -> list[str]:
    """Every finding over `{path: text}`, for the repository `owner/name`."""
    lit, link = literal(owner, name), url(name)
    out, used = [], set()
    for rel, text in sorted(files.items()):
        for n, line in enumerate(text.splitlines(), 1):
            if is_code(rel) and lit.search(IMAGE_PULL.sub("", line)):
                if rel in allowed:
                    used.add(rel)
                else:
                    out.append(f"{rel}:{n}: names this repository as a literal: {line.strip()[:120]}")
            if HISTORY.match(rel):
                continue
            for m in link.finditer(line):
                if m.group(1).lower() not in {owner.lower(), *PLACEHOLDERS}:
                    out.append(f"{rel}:{n}: names {m.group(1)}/{name}; this repository is "
                               f"{owner}/{name}")
    out += [f"{rel}: is in ALLOWED and names this repository nowhere; remove the entry"
            for rel in sorted(set(allowed) - used)]
    return out


def self_test() -> None:
    def found(files, allowed=None):
        return judge(files, "acme-org", "thing", allowed or {})

    bad = {
        "a script's default": {"scripts/a.py": 'REPO = "acme-org/thing"'},
        "a comment": {"scripts/a.sh": "# see acme-org/thing"},
        "another case": {"scripts/a.py": 'R = "Acme-Org/Thing"'},
        "a clone URL": {"tests/a.sh": "git clone https://github.com/acme-org/thing.git"},
        "the bare owner": {"scripts/a.py": 'OWNER = "acme-org"'},
        "an image": {"ci/docker/x/Dockerfile": "# ghcr.io/acme-org/thing-ci:humble"},
        "a recipe": {"just/a.just": "    gh api repos/acme-org/thing"},
        "a Rust source": {"packages/a/src/lib.rs": 'const U: &str = "https://github.com/acme-org/thing";'},
        "a stale owner in the book": {"book/src/a.md": "https://github.com/old-lab/thing/issues"},
        "a stale owner in a manifest": {"packages/a/Cargo.toml": 'git = "https://github.com/old-lab/thing.git"'},
        "a stale raw URL": {"docs/a.md": "https://raw.githubusercontent.com/old-lab/thing/main/x"},
    }
    good = {
        "the entry itself": {"Cargo.toml": 'repository = "https://github.com/acme-org/thing"'},
        "the book": {"book/src/a.md": "https://github.com/acme-org/thing/issues"},
        "a longer name": {"scripts/a.py": 'R = "acme-org/thing-sdk"'},
        "another repository of the owner": {"scripts/a.py": 'R = "https://github.com/acme-org/other"'},
        "a fork left behind": {"scripts/a.py": 'R = "https://github.com/old-lab/zenoh-pico"'},
        "a fork whose name starts alike": {"book/src/a.md": "https://github.com/old-lab/thing-sdk"},
        "an image pull": {".github/workflows/a.yml":
                          "image: ghcr.io/${{ vars.NROS_IMAGE_OWNER || 'acme-org' }}/thing-ci:humble"},
        "history": {"docs/issues/archived/1.md": "https://github.com/old-lab/thing/issues/1"},
        "a placeholder owner": {"scripts/a.py": 'u = "https://github.com/some-org/thing"'},
    }
    for what, files in bad.items():
        assert found(files), f"self-test: not refused: {what}"
    for what, files in good.items():
        assert not found(files), f"self-test: refused: {what}: {found(files)}"
    one = {"scripts/a.py": 'REPO = "acme-org/thing"'}
    assert not found(one, {"scripts/a.py": "why"}), "self-test: an allowed file was refused"
    assert found({}, {"scripts/a.py": "why"}), "self-test: a stale ALLOWED entry passed"
    stale = {"scripts/a.py": 'U = "https://github.com/old-lab/thing"'}
    assert found(stale, {"scripts/a.py": "why"}), "self-test: an allowed file kept a stale owner"
    manifest = '[package]\nrepository = "https://github.com/no/no"\n' \
               '[workspace.package]\nrepository = "https://github.com/acme-org/thing"\n[x]\n'
    assert repo_identity.parse(manifest) == ("acme-org", "thing")


def shell_twin() -> str:
    """The shell helper's answer, which has to be the Python one's."""
    return subprocess.run(
        ["bash", "-c", ". scripts/lib/repo-identity.sh; nros_home_slug"],
        cwd=REPO, capture_output=True, text=True, check=True).stdout.strip()


def main() -> int:
    self_test()
    owner, name = repo_identity.home_slug().split("/")
    # One `git grep` for the name, then only the matching files are read.
    hits = git_grep.lines(["-I", "-l", "-i", "-F", "-e", f"/{name}", "-e", owner], cwd=REPO)
    files = {rel: (REPO / rel).read_text(errors="replace") for rel in hits if (REPO / rel).is_file()}
    out = judge(files, owner, name, ALLOWED)
    if shell_twin() != f"{owner}/{name}":
        out.append(f"scripts/lib/repo-identity.sh answers {shell_twin()!r}, "
                   f"repo_identity.py {owner}/{name!r}")
    if out:
        print("repo-identity: this repository's owner/name is written by hand:", file=sys.stderr)
        for line in out:
            print(f"  {line}", file=sys.stderr)
        print("  Python: `import repo_identity` (home_slug, home_url, api_slug); shell: "
              "`. scripts/lib/repo-identity.sh` (nros_home_slug, nros_api_slug); a workflow: "
              "${{ github.repository }}; Rust: env!(\"CARGO_PKG_REPOSITORY\"). A fixture uses "
              "`some-org`. A stale owner: write the current one.", file=sys.stderr)
        return 1
    print(f"repo-identity: OK ({owner}/{name}; {len(ALLOWED)} files hold a literal, each with a reason)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
