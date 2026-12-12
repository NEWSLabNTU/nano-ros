#!/usr/bin/env python3
"""Regenerate (or check) the interface corpus's expected type hashes.

The corpus is `docs/reference/editions/<edition>/interfaces/<pkg>/`:

    src/            the package's interface files, as ROS builds them
    expected.toml   every type the package defines, keyed `<kind>/<Name>`,
                    with the RIHS01 hash ROS computed for it

`expected.toml` is written from what ROS ITSELF produces: this script builds
`src/` with colcon inside the edition's pinned container (`[image] ref` in the
edition's `pins.toml`) and reads the type-description `.json` files rosidl
installs. Its keys are the type list; its header names the image it came
from, and `scripts/check-upstream-edition.py` refuses a header that disagrees
with the pin.

A package with an upstream (`[corpus.<pkg>] url`, `commit`, `path`) has its
`src/` re-copied from that commit first; an in-tree package (`source =
"in-tree"`) is authored here and only its `expected.toml` is rewritten.

The offline half (no ROS, no network) is the Rust test
`rosidl-bindgen/tests/interface_corpus.rs`: nano-ros's reader and hasher over
every `src/`, against every `expected.toml`.

    scripts/gen-interface-corpus.py --edition jazzy [--pkg idl_only_msgs]
    scripts/gen-interface-corpus.py --edition jazzy --check

`--check` rewrites nothing and exits 1 on any difference; it then leaves
ROS's `.json` for every differing type under
`tmp/interface-corpus/<edition>/<pkg>/ros/`, for a diff against the type
description nano-ros computes (the Rust test writes that beside it, under
`nros/`, when it fails).
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile

try:
    import tomllib  # Python 3.11+
except ModuleNotFoundError:  # pragma: no cover
    import tomli as tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402
EDITIONS_DIR = os.path.join(ROOT, "docs", "reference", "editions")
KINDS = ("msg", "srv", "action")


def die(msg):
    sys.stderr.write(f"gen-interface-corpus: {msg}\n")
    sys.exit(2)


def load_pins(edition):
    path = os.path.join(EDITIONS_DIR, edition, "pins.toml")
    if not os.path.exists(path):
        die(f"no {os.path.relpath(path, ROOT)}")
    with open(path, "rb") as fh:
        pins = tomllib.load(fh)
    image = pins.get("image", {}).get("ref")
    if not image or "@sha256:" not in image:
        die(f"{edition}/pins.toml: [image] ref must name an image by digest, got {image!r}")
    return image, pins.get("corpus", {})


def header(edition, pkg, image, row):
    lines = [
        f"# The types {pkg} defines and the RIHS01 hash ROS computes for each, read",
        f"# from the type descriptions rosidl installs. Generated; do not edit:",
        f"#   scripts/gen-interface-corpus.py --edition {edition} --pkg {pkg}",
        f"# image: {image}",
    ]
    if row.get("url"):
        lines.append(f"# corpus {pkg}: {row['url']} @ {row['commit']}")
    return "\n".join(lines) + "\n"


def render(edition, pkg, image, row, hashes):
    out = [header(edition, pkg, image, row)]
    for key in sorted(hashes):
        out.append(f'\n[type."{key}"]\nrihs01 = "{hashes[key]}"\n')
    return "".join(out)


def refresh_upstream(pkg, row, src):
    """Re-copy an upstream package's files at its pinned commit into `src`."""
    for k in ("url", "commit", "path"):
        if not row.get(k):
            die(f"[corpus.{pkg}] has a url but no {k}")
    # A git hook's GIT_DIR & co. would point these commands at the CALLER's
    # repository, not the scratch clone.
    nros_clear_inherited_git_env()
    with tempfile.TemporaryDirectory() as td:
        repo = os.path.join(td, "repo")
        run(["git", "init", "-q", repo])
        run(["git", "-C", repo, "fetch", "-q", "--depth", "1", row["url"], row["commit"]])
        run(["git", "-C", repo, "checkout", "-q", "FETCH_HEAD"])
        pkg_dir = os.path.join(repo, row["path"])
        if not os.path.exists(os.path.join(pkg_dir, "package.xml")):
            die(f"[corpus.{pkg}] path {row['path']!r} holds no package.xml at {row['commit']}")
        shutil.rmtree(src, ignore_errors=True)
        # The package as colcon builds it, less its prose: an upstream `.md`
        # (README, QUALITY_DECLARATION) links into its own repository, so in
        # this tree its relative links point nowhere and `check-markdown-links`
        # refuses them. No build reads one.
        shutil.copytree(pkg_dir, src, ignore=shutil.ignore_patterns(".git*", "*.md"))


def run(cmd, **kw):
    r = subprocess.run(cmd, **kw)
    if r.returncode:
        die(f"`{' '.join(cmd)}` exited {r.returncode}")
    return r


def ros_hashes(pkg, src, image):
    """Build `src` with colcon in `image`; every `<kind>/<Name>` of `pkg` with
    its hash, and each type's JSON (keyed the same) for a later diff."""
    with tempfile.TemporaryDirectory() as td:
        ws = os.path.join(td, "ws")
        shutil.copytree(src, os.path.join(ws, "src", pkg))
        script = ("source /opt/ros/*/setup.bash && "
                  "colcon build --event-handlers console_direct- >/ws/build.log 2>&1 "
                  "|| { tail -40 /ws/build.log; exit 1; }")
        run(["docker", "run", "--rm", "-u", f"{os.getuid()}:{os.getgid()}",
             "-e", "HOME=/tmp", "-v", f"{ws}:/ws", "-w", "/ws", image,
             "bash", "-c", script])
        share = os.path.join(ws, "install", pkg, "share", pkg)
        hashes, docs = {}, {}
        for kind in KINDS:
            kdir = os.path.join(share, kind)
            if not os.path.isdir(kdir):
                continue
            for f in sorted(os.listdir(kdir)):
                if not f.endswith(".json"):
                    continue
                doc = json.load(open(os.path.join(kdir, f), encoding="utf-8"))
                for h in doc["type_hashes"]:
                    p, k, name = h["type_name"].split("/")
                    if p != pkg:
                        continue
                    key = f"{k}/{name}"
                    if hashes.get(key, h["hash_string"]) != h["hash_string"]:
                        die(f"{pkg}: ROS gives {key} two hashes")
                    hashes[key] = h["hash_string"]
                docs[f"{kind}/{f[:-len('.json')]}"] = doc
        if not hashes:
            die(f"{pkg}: ROS installed no type descriptions (is it an interface package?)")
        return hashes, docs


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--edition", required=True)
    ap.add_argument("--pkg", action="append", help="one corpus package (repeatable); default all")
    ap.add_argument("--check", action="store_true",
                    help="rewrite nothing; exit 1 when expected.toml differs from ROS")
    a = ap.parse_args(argv)

    image, corpus = load_pins(a.edition)
    idir = os.path.join(EDITIONS_DIR, a.edition, "interfaces")
    pkgs = a.pkg or sorted(corpus)
    differs = []
    for pkg in pkgs:
        row = corpus.get(pkg)
        if row is None:
            die(f"{a.edition}/pins.toml has no [corpus.{pkg}]")
        src = os.path.join(idir, pkg, "src")
        if row.get("url") and not a.check:
            refresh_upstream(pkg, row, src)
        elif row.get("source") != "in-tree" and not row.get("url"):
            die(f"[corpus.{pkg}] needs a url/commit/path or source = \"in-tree\"")
        if not os.path.isdir(src):
            die(f"{os.path.relpath(src, ROOT)} does not exist")
        hashes, docs = ros_hashes(pkg, src, image)
        want = render(a.edition, pkg, image, row, hashes)
        path = os.path.join(idir, pkg, "expected.toml")
        have = open(path, encoding="utf-8").read() if os.path.exists(path) else None
        if have == want:
            print(f"{pkg}: {len(hashes)} type(s), unchanged")
            continue
        if not a.check:
            open(path, "w", encoding="utf-8").write(want)
            print(f"{pkg}: {len(hashes)} type(s), written")
            continue
        old = tomllib.loads(have).get("type", {}) if have else {}
        out = os.path.join(ROOT, "tmp", "interface-corpus", a.edition, pkg, "ros")
        os.makedirs(out, exist_ok=True)
        for key in sorted(set(hashes) | set(old)):
            ours = old.get(key, {}).get("rihs01")
            if ours != hashes.get(key):
                differs.append(f"{pkg} {key}: expected.toml {ours or 'absent'}, "
                               f"ROS {hashes.get(key) or 'absent'}")
        for key, doc in docs.items():
            with open(os.path.join(out, key.replace("/", "__") + ".json"), "w") as fh:
                json.dump(doc, fh, indent=2)
        if have and not differs:
            differs.append(f"{pkg}: same hashes, different header (image or pin moved)")
    if differs:
        sys.stderr.write("gen-interface-corpus --check: expected.toml is not what ROS gives:\n")
        for d in differs:
            sys.stderr.write(f"  {d}\n")
        sys.stderr.write(f"  ROS's type descriptions: tmp/interface-corpus/{a.edition}/<pkg>/ros/\n")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
