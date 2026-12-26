"""The JavaScript `nros view` embeds, read from its licence notice (GitHub #7850).

`nros_viewer` serves play_launch's vendored web stack from the binary
(RFC-0151 D10). That stack's `THIRD_PARTY_LICENSES` is the one statement of
what each file is: a block per library, headed

    ================================================================================
    preact v10.25.4
    https://github.com/preactjs/preact
    Files: preact.module.js, hooks.module.js
    ================================================================================

    <the licence text>

with several `name vX` on one line when one licence covers them. This module
reads those headers, and the licence text's first line names the licence.
The viewer's `build.rs` embeds the files a block names and nothing else, the
release SBOM lists each library from here (`gen-sbom.py --vendored-js`), and
`check-viewer-vendored-js.py` holds the three to the pinned notice.

A licence this module does not recognise, a header it cannot parse, or a file
named twice is refused, never guessed: a wrong SPDX expression in an SBOM is
worse than none.
"""

from __future__ import annotations

import re
from dataclasses import dataclass
from pathlib import Path

NOTICE = "THIRD_PARTY_LICENSES"

# The vendored stack, relative to the repository root: the directory
# `packages/tooling/nros_viewer/build.rs` names as `VENDOR`.
VENDOR_DIR = "packages/cli/third-party/play_launch/src/play_launch/src/web/assets/js/vendor"

# A licence text's first non-blank line -> its SPDX identifier.
LICENCES = (
    (re.compile(r"^The MIT License\b"), "MIT"),
    (re.compile(r"^Apache License$"), "Apache-2.0"),
    (re.compile(r"^Eclipse Public License - v 2\.0$"), "EPL-2.0"),
)

RULE = re.compile(r"^=+$")
NAME = re.compile(r"^(?P<name>(?:@[a-z0-9._-]+/)?[a-z0-9._-]+) v(?P<version>[0-9][0-9A-Za-z.+-]*)$")


class NoticeError(ValueError):
    """The notice does not say what this module needs, unambiguously."""


@dataclass(frozen=True)
class Library:
    name: str
    version: str
    url: str
    files: tuple[str, ...]
    spdx: str

    @property
    def purl(self) -> str:
        # purl-spec: an npm scope's `@` is percent-encoded.
        return f"pkg:npm/{self.name.replace('@', '%40')}@{self.version}"


def parse(text: str) -> list[Library]:
    """Every library the notice names, in the notice's order."""
    lines = text.splitlines()
    rules = [i for i, line in enumerate(lines) if RULE.match(line.strip())]
    if len(rules) % 2:
        raise NoticeError(f"{NOTICE}: {len(rules)} `=` rule lines; a header sits between two")
    libs: list[Library] = []
    seen: dict[str, str] = {}
    for k in range(0, len(rules), 2):
        start, end = rules[k], rules[k + 1]
        header = [line.strip() for line in lines[start + 1:end] if line.strip()]
        if len(header) != 3 or not header[2].startswith("Files:"):
            raise NoticeError(f"{NOTICE}:{start + 2}: a header is `<name vX[, ...]>`, a URL, "
                              f"`Files: ...`; found {header!r}")
        names, url, files_line = header
        if not url.startswith("https://"):
            raise NoticeError(f"{NOTICE}:{start + 3}: {url!r} is not a URL")
        files = tuple(f.strip() for f in files_line[len("Files:"):].split(",") if f.strip())
        if not files:
            raise NoticeError(f"{NOTICE}:{start + 4}: `Files:` names no file")
        body_end = rules[k + 2] if k + 2 < len(rules) else len(lines)
        first = next((line.strip() for line in lines[end + 1:body_end] if line.strip()), "")
        spdx = next((s for pat, s in LICENCES if pat.match(first)), None)
        if spdx is None:
            raise NoticeError(f"{NOTICE}: the licence of {names!r} begins {first!r}, which this "
                              f"module does not recognise; add it to LICENCES with its SPDX id")
        for f in files:
            if f in seen:
                raise NoticeError(f"{NOTICE}: {f} is named by both {seen[f]!r} and {names!r}")
            seen[f] = names
        for part in names.split(","):
            m = NAME.match(part.strip())
            if not m:
                raise NoticeError(f"{NOTICE}:{start + 2}: {part.strip()!r} is not `<name> v<version>`")
            libs.append(Library(m["name"], m["version"], url, files, spdx))
    if not libs:
        raise NoticeError(f"{NOTICE}: no library block")
    return libs


def load(vendor: Path) -> list[Library]:
    return parse((vendor / NOTICE).read_text(encoding="utf-8"))


def embedded_files(libs: list[Library]) -> list[str]:
    """What the viewer embeds: every named file, and the notice itself."""
    return sorted({f for lib in libs for f in lib.files} | {NOTICE})
