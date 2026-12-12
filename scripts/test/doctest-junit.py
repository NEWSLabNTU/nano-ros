#!/usr/bin/env python3
"""#5468 -- a junit from `cargo test --doc`'s own output, so the flake
quarantine reaches a doctest.

nextest does not run doctests (0.9.151, the pin), and libtest writes junit only
with `-Z unstable-options`, which a stable toolchain refuses unless
`RUSTC_BOOTSTRAP=1` is set for the whole build -- and that changes how every
crate in it compiles (build scripts probe for nightly features). So the junit is
read off libtest's plain format, which is stable:

    Doc-tests <crate>
    test <file> - <item> (line N) ... ok | FAILED | ignored
    ---- <file> - <item> (line N) stdout ----     (a failure's output)
    test result: ok|FAILED. P passed; F failed; ...

Each doctest is a <testcase classname="<crate>::doc" name="<file> - <item> (line N)">,
so a quarantine entry names `binary = "<crate>::doc"` and the test's name as
libtest prints it.

    doctest-junit.py <cargo output> <junit out>
        exit 0: every `Doc-tests` section reached its `test result:` line (the
                junit is complete; it may hold failures);
        exit 3: some section did not, or none ran -- a build failure, never a
                test result, and no junit is written.
    doctest-junit.py --self-test
"""
import re
import sys
import xml.etree.ElementTree as ET

SECTION = re.compile(r"^\s*Doc-tests (\S+)\s*$")
CASE = re.compile(r"^test (.+) \.\.\. (ok|FAILED|ignored)\b")
STDOUT = re.compile(r"^---- (.+) stdout ----$")
RESULT = re.compile(r"^test result: (ok|FAILED)\.")
# Lines that end a failure's captured output.
OUTPUT_END = re.compile(r"^(failures:|---- .+ stdout ----|test result: )")


def parse(text):
    """[(crate, [(name, status, output)], complete)] in run order."""
    sections = []
    cur = None
    capture = None  # (section, name, lines)
    for line in text.splitlines():
        m = SECTION.match(line)
        if m:
            cur = {"crate": m.group(1), "cases": {}, "order": [], "done": False, "out": {}}
            sections.append(cur)
            capture = None
            continue
        if cur is None:
            continue
        if capture is not None:
            if OUTPUT_END.match(line):
                cur["out"][capture[0]] = "\n".join(capture[1]).strip()
                capture = None
            else:
                capture[1].append(line)
                continue
        m = STDOUT.match(line)
        if m:
            capture = (m.group(1), [])
            continue
        m = CASE.match(line)
        if m and m.group(1) not in cur["cases"]:
            cur["cases"][m.group(1)] = m.group(2)
            cur["order"].append(m.group(1))
            continue
        if RESULT.match(line):
            cur["done"] = True
    if capture is not None and cur is not None:
        cur["out"][capture[0]] = "\n".join(capture[1]).strip()
    return [(s["crate"], [(n, s["cases"][n], s["out"].get(n, "")) for n in s["order"]], s["done"])
            for s in sections]


def junit(sections):
    root = ET.Element("testsuites")
    for crate, cases, _ in sections:
        suite = ET.SubElement(root, "testsuite", name=f"{crate}::doc", tests=str(len(cases)),
                              failures=str(sum(1 for _, s, _ in cases if s == "FAILED")))
        for name, status, out in cases:
            tc = ET.SubElement(suite, "testcase", classname=f"{crate}::doc", name=name)
            if status == "FAILED":
                f = ET.SubElement(tc, "failure", message="doctest failed")
                f.text = out
            elif status == "ignored":
                ET.SubElement(tc, "skipped")
    return ET.ElementTree(root)


def convert(text, out_path):
    sections = parse(text)
    if not sections or not all(done for _, _, done in sections):
        cut = [c for c, _, done in sections if not done]
        why = f"section(s) {', '.join(cut)} never reached `test result:`" if cut else "no `Doc-tests` section"
        print(f"doctest-junit: incomplete run ({why}): a build failure, not a test result",
              file=sys.stderr)
        return 3
    junit(sections).write(out_path, encoding="unicode", xml_declaration=True)
    n = sum(len(c) for _, c, _ in sections)
    bad = sum(1 for _, c, _ in sections for _, s, _ in c if s == "FAILED")
    print(f"doctest-junit: {n} doctest(s) in {len(sections)} crate(s), {bad} failed -> {out_path}")
    return 0


SAMPLE = """\
   Compiling nros-core v0.6.0
   Doc-tests nros_core

running 3 tests
test packages/core/nros-core/src/lib.rs - a (line 4) ... ok
test packages/core/nros-core/src/lib.rs - b (line 9) ... FAILED
test packages/core/nros-core/src/lib.rs - c (line 20) ... ignored

failures:

---- packages/core/nros-core/src/lib.rs - b (line 9) stdout ----
Test executable failed (exit status: 101).
assertion failed: 1 == 2

failures:
    packages/core/nros-core/src/lib.rs - b (line 9)

test result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out
   Doc-tests nros_params

running 1 test
test packages/core/nros-params/src/lib.rs - p (line 1) ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
"""


def self_test():
    import os
    import tempfile
    bad = []
    s = parse(SAMPLE)
    if [c for c, _, _ in s] != ["nros_core", "nros_params"] or not all(d for _, _, d in s):
        bad.append(f"sections: {[(c, d) for c, _, d in s]}")
    core = dict((n, (st, o)) for n, st, o in s[0][1])
    b = core.get("packages/core/nros-core/src/lib.rs - b (line 9)")
    if not b or b[0] != "FAILED" or "assertion failed" not in b[1]:
        bad.append(f"the failure and its output were not read: {b}")
    with tempfile.TemporaryDirectory() as t:
        out = os.path.join(t, "j.xml")
        if convert(SAMPLE, out) != 0:
            bad.append("a complete run did not convert")
        else:
            tree = ET.parse(out)
            fails = [(tc.get("classname"), tc.get("name")) for tc in tree.iter("testcase")
                     if tc.find("failure") is not None]
            if fails != [("nros_core::doc", "packages/core/nros-core/src/lib.rs - b (line 9)")]:
                bad.append(f"junit failures: {fails}")
            if sum(1 for tc in tree.iter("testcase") if tc.find("skipped") is not None) != 1:
                bad.append("an ignored doctest is not <skipped>")
        # Negative controls: a build that stopped mid-run is never a result.
        cut = SAMPLE.split("test result: ok.")[0]
        out2 = os.path.join(t, "k.xml")
        if convert(cut, out2) != 3 or os.path.exists(out2):
            bad.append("a run cut short read as complete")
        if convert("error[E0425]: cannot find value\nerror: could not compile `x`\n", out2) != 3:
            bad.append("a compile error read as a test result")
    if bad:
        print("doctest-junit self-test FAILED:\n  " + "\n  ".join(bad), file=sys.stderr)
        return 1
    print("doctest-junit self-test: OK")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test())
    # The negative controls on the normal path too (check-gate-selftests): a
    # reader that silently reads less is the failure this exists to prevent.
    import contextlib
    import io
    with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as err:
        st = self_test()
    if st != 0:
        print(err.getvalue(), file=sys.stderr, end="")
        sys.exit(2)
    if len(sys.argv) != 3:
        print("usage: doctest-junit.py <cargo output> <junit out> | --self-test", file=sys.stderr)
        sys.exit(2)
    with open(sys.argv[1], encoding="utf-8", errors="replace") as fh:
        sys.exit(convert(fh.read(), sys.argv[2]))
