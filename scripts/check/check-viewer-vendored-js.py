#!/usr/bin/env python3
"""check-viewer-vendored-js: the JavaScript `nros view` embeds is noticed and listed (GitHub #7850).

`nros_viewer` serves play_launch's vendored web stack from its own bytes
(RFC-0151 D10), reading the files from the pinned submodule, so a release
ships third-party code that no cargo tree sees. Three things must agree on
what that code is, and all three read play_launch's `THIRD_PARTY_LICENSES`:

  * the viewer's `build.rs` embeds the files the notice's `Files:` lines name,
    and the notice;
  * the release SBOM lists each library the notice names
    (`gen-sbom.py --vendored-js <dir>:nros_viewer`);
  * the release ships the notice beside the binary
    (`share/nros/packages/nros_viewer/THIRD_PARTY_LICENSES`).

This gate checks, offline and without a build, that at the pinned commit the
notice parses with a licence this repo can name for every block
(`scripts/lib/vendored_js.py`), that every file it names is in the directory,
that `build.rs` reads the same directory, and that `release-nros.yml` passes
that directory to the SBOM and copies the notice. A pin move that adds a
library under a licence nobody has named, or drops a file the notice still
names, fails here instead of in the release job.

Its self-test runs first, on synthetic trees: the good tree passes and each
broken one (a missing file, an unknown licence, a release without the SBOM
root, a release without the notice copy, a build.rs reading elsewhere) fails.

Usage: check-viewer-vendored-js.py [--self-test]
"""

from __future__ import annotations

import re
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import vendored_js  # noqa: E402

NAME = "check-viewer-vendored-js"
BUILD_RS = "packages/tooling/nros_viewer/build.rs"
RELEASE = ".github/workflows/release-nros.yml"
SHIPPED = "share/nros/packages/nros_viewer/THIRD_PARTY_LICENSES"


def problems(root: Path) -> list[str]:
    out: list[str] = []
    vendor = root / vendored_js.VENDOR_DIR
    try:
        libs = vendored_js.load(vendor)
    except (OSError, vendored_js.NoticeError) as e:
        return [f"{vendored_js.VENDOR_DIR}: {e}"]
    for name in vendored_js.embedded_files(libs):
        if not (vendor / name).is_file():
            out.append(f"{vendored_js.VENDOR_DIR}/{vendored_js.NOTICE} names {name}, "
                       "which is not in the directory")
    build = (root / BUILD_RS).read_text(encoding="utf-8")
    m = re.search(r'const VENDOR: &str = "([^"]+)";', build)
    if not m:
        out.append(f"{BUILD_RS}: no `const VENDOR` naming the vendored directory")
    else:
        resolved = (root / Path(BUILD_RS).parent / m[1]).resolve()
        if resolved != vendor.resolve():
            out.append(f"{BUILD_RS}: VENDOR is {m[1]!r}, which is not {vendored_js.VENDOR_DIR}")
    release = (root / RELEASE).read_text(encoding="utf-8")
    flag = f"--vendored-js {vendored_js.VENDOR_DIR}:nros_viewer"
    if flag not in release:
        out.append(f"{RELEASE}: the SBOM step does not pass `{flag}`, so the release SBOM "
                   "lists none of the JavaScript the viewer embeds")
    copy = re.compile(
        r"cp\s+" + re.escape(f"{vendored_js.VENDOR_DIR}/{vendored_js.NOTICE}")
        + r"\s*\\?\s*\n?\s*\"\$stage/" + re.escape(SHIPPED) + '"')
    if not copy.search(release):
        out.append(f"{RELEASE}: the notice is not copied to `$stage/{SHIPPED}`, so the "
                   "release ships the viewer's third-party JavaScript without its licences")
    return out


def _tree(tmp: Path, *, notice: str | None = None, drop: str | None = None,
          release: str | None = None, vendor_const: str | None = None) -> Path:
    root = tmp / "t"
    vendor = root / vendored_js.VENDOR_DIR
    vendor.mkdir(parents=True)
    text = notice if notice is not None else "\n".join([
        "=" * 8, "preact v10.25.4", "https://github.com/preactjs/preact",
        "Files: preact.module.js, hooks.module.js", "=" * 8, "", "The MIT License (MIT)", "",
        "=" * 8, "elkjs v0.10.0", "https://github.com/kieler/elkjs", "Files: elk.bundled.esm.js",
        "=" * 8, "", "Eclipse Public License - v 2.0", ""])
    (vendor / vendored_js.NOTICE).write_text(text)
    for f in ("preact.module.js", "hooks.module.js", "elk.bundled.esm.js"):
        if f != drop:
            (vendor / f).write_text("// x\n")
    b = root / BUILD_RS
    b.parent.mkdir(parents=True)
    const = vendor_const or "../../cli/third-party/play_launch/src/play_launch/src/web/assets/js/vendor"
    b.write_text(f'const VENDOR: &str = "{const}";\n')
    r = root / RELEASE
    r.parent.mkdir(parents=True)
    r.write_text(release if release is not None else (
        f"          cp {vendored_js.VENDOR_DIR}/{vendored_js.NOTICE} \\\n"
        f"              \"$stage/{SHIPPED}\"\n"
        f"              --vendored-js {vendored_js.VENDOR_DIR}:nros_viewer \\\n"))
    return root


def self_test() -> list[str]:
    fails: list[str] = []
    with tempfile.TemporaryDirectory() as d:
        good = _tree(Path(d))
        if problems(good):
            fails.append(f"the good tree was refused: {problems(good)}")
    cases = [
        ("a named file missing from the directory", {"drop": "hooks.module.js"}, "not in the directory"),
        ("a licence nobody named", {"notice": "\n".join(["=" * 8, "x v1.0.0", "https://e.org",
                                                         "Files: preact.module.js", "=" * 8, "",
                                                         "Some Licence"])}, "does not recognise"),
        ("a release without the SBOM root", {"release": f"cp {vendored_js.VENDOR_DIR}/"
                                             f"{vendored_js.NOTICE} \"$stage/{SHIPPED}\"\n"},
         "--vendored-js"),
        ("a release without the notice copy", {"release": f"--vendored-js "
                                               f"{vendored_js.VENDOR_DIR}:nros_viewer\n"},
         "without its licences"),
        ("a build.rs reading another directory", {"vendor_const": "../elsewhere"}, "VENDOR is"),
    ]
    for what, kw, needle in cases:
        with tempfile.TemporaryDirectory() as d:
            got = problems(_tree(Path(d), **kw))
            if not any(needle in p for p in got):
                fails.append(f"{what} was not refused (got {got})")
    return fails


def main(argv: list[str]) -> int:
    fails = self_test()
    if fails:
        print(f"{NAME} --self-test: FAIL\n  " + "\n  ".join(fails), file=sys.stderr)
        return 1
    if "--self-test" in argv:
        print(f"{NAME} --self-test: OK")
        return 0
    got = problems(ROOT)
    if got:
        print(f"{NAME}: FAIL\n  " + "\n  ".join(got), file=sys.stderr)
        return 1
    libs = vendored_js.load(ROOT / vendored_js.VENDOR_DIR)
    print(f"{NAME}: OK ({len(libs)} libraries, "
          f"{len(vendored_js.embedded_files(libs))} embedded files; "
          + ", ".join(f"{l.name} {l.version} {l.spdx}" for l in libs) + ")")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
