#!/usr/bin/env python3
"""Render `ci/docker/apt-packages.txt` from `ci/docker/apt-packages.in`.

GitHub #7718. The CI images' shared apt list is generated: `prereq <key>` lines
expand to `[prereq.<key>].apt` in `nros-sdk-index.toml`, `apt <package>` lines
name a package the index has no row for. The rules and the renderer live in
`scripts/lib/ci_apt_list.py`, which `check-ci-image-apt-packages` also calls --
one implementation, so the gate cannot disagree with this script.

The output stays committed: the Dockerfiles COPY it, the image build has no
Python with a TOML parser to run this, and `publish.yml`'s content tag hashes it.

Usage::

    gen-ci-apt-packages.py           write the file
    gen-ci-apt-packages.py --check   exit 1 when the committed file is stale
"""

import difflib
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
import ci_apt_list


def _read(rel):
    with open(os.path.join(ROOT, rel), "r", encoding="utf-8") as fh:
        return fh.read()


def main(argv):
    check = "--check" in argv
    unknown = [a for a in argv if a != "--check"]
    if unknown:
        print("usage: gen-ci-apt-packages.py [--check]", file=sys.stderr)
        return 2
    text, errors = ci_apt_list.render(
        _read(ci_apt_list.INPUT), _read(ci_apt_list.INDEX)
    )
    if errors:
        print("gen-ci-apt-packages: REFUSED\n", file=sys.stderr)
        for e in errors:
            print("  " + e, file=sys.stderr)
        return 1
    out = os.path.join(ROOT, ci_apt_list.OUTPUT)
    try:
        with open(out, "r", encoding="utf-8") as fh:
            current = fh.read()
    except FileNotFoundError:
        current = ""
    if check:
        if current == text:
            print(f"gen-ci-apt-packages: OK ({ci_apt_list.OUTPUT} is current)")
            return 0
        sys.stdout.writelines(
            difflib.unified_diff(
                current.splitlines(True),
                text.splitlines(True),
                ci_apt_list.OUTPUT + " (committed)",
                ci_apt_list.OUTPUT + " (rendered)",
            )
        )
        print(
            f"\ngen-ci-apt-packages: STALE -- run `python3 {ci_apt_list.GENERATOR}`"
            " and commit the result."
        )
        return 1
    if current != text:
        with open(out, "w", encoding="utf-8") as fh:
            fh.write(text)
        print(f"gen-ci-apt-packages: wrote {ci_apt_list.OUTPUT}")
    else:
        print(f"gen-ci-apt-packages: {ci_apt_list.OUTPUT} already current")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
