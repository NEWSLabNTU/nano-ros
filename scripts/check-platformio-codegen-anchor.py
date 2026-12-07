#!/usr/bin/env python3
"""The PlatformIO hook refuses a CLI its library's runtime cannot use.

RFC-0090 makes the codegen version the compatibility token. The cmake road
asks the cached CLI `--codegen-version` and refuses, at configure, a number
outside the range the tree's `codegen_version.range` declares
(`_nros_bootstrap_codegen_assert_accepted`). The PlatformIO hook
(`integrations/platformio/nros_codegen.py`) bakes with whatever `nros` it
finds, so it gets the same anchor, with the same contract: a side that cannot
answer is not a mismatch and the build continues -- with a printed line naming
what was not checked (GL-0052), never silently.

Nothing in any lane runs PlatformIO, so this drives the hook's plain functions
directly, with a fake `nros` and fake trees:

* in range, and both ends of it, are accepted;
* below and above are refused, naming the CLI, both numbers and the tree;
* a CLI that cannot answer `--codegen-version`, an absent range file, and no
  tree at all each continue with a note; a malformed range file is refused
  (issue 3148's contract);
* the installed layouts (a `lib_deps` clone, a toolchain's `share/nano-ros`)
  answer from the same relative path;
* this checkout's own range reads, and the hook judges every row of the shared
  case table (`packages/core/nros-core/tests/codegen_range_cases.tsv`) as the
  table says (GL-0050: one contract, every reader on one table);
* the hook asks before it bakes.
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import os
import re
import stat
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
HOOK = REPO / "integrations" / "platformio" / "nros_codegen.py"
RS = "packages/core/nros-core/src/codegen_version.range"
TABLE = REPO / "packages/core/nros-core/tests/codegen_range_cases.tsv"


def load_hook():
    spec = importlib.util.spec_from_file_location("nros_codegen_hook", HOOK)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def tree(root: Path, body: str | None) -> Path:
    if body is not None:
        f = root / RS
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(body)
    return root


RANGE_18_21 = "18 21\n"


def load_table(text: str) -> list[tuple[str, str | None, int | None, str]]:
    """The shared case table, read with the escapes its header documents."""
    rows = []
    for n, line in enumerate(text.splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) != 4:
            raise SystemExit(f"{TABLE.relative_to(REPO)}:{n}: want 4 tab-separated columns")
        name, content, emitted, want = cols
        if content == "<absent>":
            body = None
        elif content == "<empty>":
            body = ""
        else:
            body = (content.replace("\\n", "\n").replace("\\r", "\r")
                    .replace("\\t", "\t").replace("\\s", " ")
                    .replace("\\x3b", ";"))
        rows.append((name, body, None if emitted == "<none>" else int(emitted), want))
    return rows


def fake_cli(dirpath: Path, name: str, script: str) -> str:
    p = dirpath / name
    p.write_text("#!/bin/sh\n" + script + "\n")
    p.chmod(p.stat().st_mode | stat.S_IXUSR)
    return str(p)


def run(hook, nros, root):
    """(result, stderr) of the anchor; result is True/False, or 'refused'."""
    err = io.StringIO()
    with contextlib.redirect_stderr(err):
        try:
            res = hook.assert_codegen_accepted(nros, root)
        except SystemExit as e:
            res = "refused" if e.code else "exit0"
    return res, err.getvalue()


def self_test() -> int:
    """The planted cases: every row runs the hook's own check against a fake
    tree and CLI. This gate IS its self-test, so it runs on every invocation."""
    hook = load_hook()
    fails: list[str] = []

    def expect(cond, what):
        if not cond:
            fails.append(what)

    tmp_parent = os.environ.get("TMPDIR") or None
    with tempfile.TemporaryDirectory(prefix="pio-anchor-", dir=tmp_parent) as t:
        t = Path(t)
        bins = t / "bin"
        bins.mkdir()
        cli = {v: fake_cli(bins, f"nros{v}", f"echo {v}") for v in (17, 18, 20, 21, 22)}
        # clap's answer to a flag it does not define.
        old = fake_cli(bins, "nros-old",
                       "echo \"error: unexpected argument '--codegen-version' found\" >&2; exit 2")
        noisy = fake_cli(bins, "nros-noisy", "echo 'codegen version 20'")
        failing = fake_cli(bins, "nros-failing", "echo 22; exit 1")
        good = tree(t / "checkout", RANGE_18_21)

        # In range, and both ends inclusive.
        for v in (18, 20, 21):
            res, err = run(hook, cli[v], str(good))
            expect(res is True, f"emits {v} against 18..21 must be accepted, got {res!r}")
            expect(err == "", f"an accepted CLI must print nothing, printed {err!r}")

        # Below and above: refused, naming both sides and the remedy.
        for v in (17, 22):
            res, err = run(hook, cli[v], str(good))
            expect(res == "refused", f"emits {v} against 18..21 must be refused, got {res!r}")
            for part in (cli[v], f"it emits codegen:  {v}", "this tree accepts: 18..21",
                         str(good), "NROS_CLI="):
                expect(part in err, f"refusal of {v} must name {part!r}; got:\n{err}")

        # The CLI cannot answer: continue, with a note naming the binary.
        for bad in (old, noisy, failing, str(bins / "does-not-exist")):
            res, err = run(hook, bad, str(good))
            expect(res is False, f"{bad} cannot answer; must continue unchecked, got {res!r}")
            expect("not checked" in err and bad in err and "18..21" in err,
                   f"an unanswered `--codegen-version` must be named, printed {err!r}")

        # An absent range file: continue, with a note naming the file.
        res, err = run(hook, cli[22], str(tree(t / "no-range", None)))
        expect(res is False and "not checked" in err and RS.split("/")[-1] in err,
               f"an absent range must continue unchecked, named; got {res!r} {err!r}")

        # A malformed or unreadable range file: refused (issue 3148).
        cases = {
            "one number": tree(t / "one", "21\n"),
            "min > max": tree(t / "inverted", "21 18\n"),
            "non-digit": tree(t / "words", "eighteen 21\n"),
            "not utf-8": t / "binary",
        }
        f = t / "binary" / RS
        f.parent.mkdir(parents=True)
        f.write_bytes(b"\xff\xfe 18 21\n")
        if os.geteuid() != 0:
            cases["unreadable"] = tree(t / "unreadable", RANGE_18_21)
            (t / "unreadable" / RS).chmod(0)
        for label, root in cases.items():
            expect(hook.accepted_range(str(root)) == ("malformed", None),
                   f"{label}: the range must read as malformed, got {hook.accepted_range(str(root))!r}")
            res, err = run(hook, cli[20], str(root))
            expect(res == "refused" and "malformed" in err,
                   f"{label}: a malformed range must be refused, got {res!r} {err!r}")

        # Every row of the shared case table, judged by the hook as the table says.
        for name, body, emitted, want in load_table(TABLE.read_text(encoding="utf-8")):
            root = tree(t / "table" / name, body)
            nros = cli.get(emitted) if emitted is not None else old
            if emitted is not None and nros is None:
                nros = fake_cli(bins, f"nros-t{emitted}", f"echo {emitted}")
            res, err = run(hook, nros, str(root))
            got = {True: "accept", False: None, "refused": None}.get(res)
            if res is False:
                got = "unchecked-range" if "is absent" in err else "unchecked-cli"
            elif res == "refused":
                got = "malformed" if "malformed" in err else "refuse"
            expect(got == want, f"table row {name}: the hook says {got}, the table {want}")

        # No tree located at all: continue, with a note.
        res, err = run(hook, cli[22], None)
        expect(res is False and "not checked" in err,
               f"no library tree must continue with a note, got {res!r} {err!r}")

        # Installed layouts carry the range at the same relative path.
        for label, root in {
            "lib_deps clone": t / "proj" / ".pio" / "libdeps" / "esp32dev" / "nano-ros",
            "toolchain share/nano-ros": t / "store" / "nros" / "0.9.0" / "share" / "nano-ros",
        }.items():
            tree(root, RANGE_18_21)
            expect(hook.accepted_range(str(root)) == ("ok", (18, 21)),
                   f"{label}: range must read 18..21, got {hook.accepted_range(str(root))!r}")
            res, err = run(hook, cli[22], str(root))
            expect(res == "refused" and str(root) in err,
                   f"{label}: a mismatch must be refused naming the tree, got {res!r}")

    # This checkout's own declaration reads.
    status, real = hook.accepted_range(str(REPO))
    expect(status == "ok" and real is not None and real[0] <= real[1],
           f"{RS} in this checkout must declare a range, got {status} {real!r}")

    # The anchor runs before the bake.
    # (a CALL inside the PlatformIO block, not the `def` above it).
    src = HOOK.read_text()
    block = src.find("\nif _UNDER_SCONS:")
    ask = re.search(r"^[ \t]+assert_codegen_accepted\(", src[block:], re.M) if block >= 0 else None
    bake = src.find("subprocess.check_call(cmd)", max(block, 0))
    expect(ask is not None and 0 <= block + ask.start() < bake,
           "the hook must call assert_codegen_accepted() before the bake")

    if fails:
        print("check-platformio-codegen-anchor: FAILED (issue 2530, GL-0050/GL-0052)",
              file=sys.stderr)
        for f_ in fails:
            print(f"  - {f_}", file=sys.stderr)
        return 1
    print(f"check-platformio-codegen-anchor: OK (this tree accepts {real[0]}..{real[1]}; "
          "in range, below, above, unanswered CLI, absent and malformed range, the shared table, installed layouts)")
    return 0


def main() -> int:
    return self_test()


if __name__ == "__main__":
    sys.exit(main())
