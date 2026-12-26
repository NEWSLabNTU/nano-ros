#!/usr/bin/env python3
"""GitHub #7726 -- no workflow step publishes a ChibiOS-linked image.

ChibiOS/RT is GPLv3. The maintainer ruling on #7694 (2026-12-25) allows ChibiOS
test images in CI only while they are never published: no CI artifact, no
release asset, no container image. This gate reads every workflow step that
publishes and fails when one can include ChibiOS output -- the build output of
a ChibiOS fixture row, of a ChibiOS board package, or anything that names
ChibiOS. Which paths those are is one helper's answer
(`scripts/lib/never_published.py`), derived from the fixture manifest and the
board descriptors, never listed here.

A step publishes when it:

* uses `actions/upload-artifact`, `actions/upload-pages-artifact`,
  `softprops/action-gh-release`, `ncipollo/release-action` or
  `docker/build-push-action` (`with.path` / `with.files` / `with.artifacts`);
* runs `gh release create` / `gh release upload` (its file arguments).

What a step packs into a file OUTSIDE the checkout before uploading it is the
packer's to refuse: `scripts/ci/fixture-shards.sh pack`, the one packer of
fixture output, calls the same helper, and this gate fails if that call is
gone.

Self-test first (`--self-test` alone runs only it): an added upload of the
conformance image's ELF must FAIL naming its step, an unrelated upload must
not, and a pack without the refusal must fail.
"""

from __future__ import annotations

import shlex
import sys
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
from never_published import may_include, roots  # noqa: E402

UPLOAD_ACTIONS = (
    "actions/upload-artifact",
    "actions/upload-pages-artifact",
    "softprops/action-gh-release",
    "ncipollo/release-action",
    "docker/build-push-action",
)
PATH_KEYS = ("path", "files", "artifacts")
# `gh release create|upload` options that take a value (the value is no file).
GH_VALUE_OPTS = {"--target", "--title", "-t", "--notes", "-n", "--notes-file", "-F",
                 "--repo", "-R", "--discussion-category", "--notes-start-tag"}

PACKER = ROOT / "scripts" / "ci" / "fixture-shards.sh"
PACKER_REFUSAL = 'never_published.py" refuse'


def _gh_release_paths(run: str) -> list[str]:
    """The file arguments of every `gh release create|upload` in `run`."""
    out: list[str] = []
    for line in run.replace("\\\n", " ").splitlines():
        try:
            words = shlex.split(line, comments=True)
        except ValueError:
            words = line.split()
        for i in range(len(words) - 2):
            if words[i] == "gh" and words[i + 1] == "release" and words[i + 2] in ("create", "upload"):
                rest = words[i + 4:]  # past the tag
                skip = False
                for w in rest:
                    if skip:
                        skip = False
                    elif w in GH_VALUE_OPTS:
                        skip = True
                    elif not w.startswith("-"):
                        out.append(w)
    return out


def publishing_steps(doc: dict):
    """(job, step name, [paths]) for every publishing step of a workflow."""
    for job_id, job in (doc.get("jobs") or {}).items():
        for n, step in enumerate((job or {}).get("steps") or []):
            if not isinstance(step, dict):
                continue
            name = step.get("name") or step.get("uses") or f"step {n + 1}"
            uses = str(step.get("uses") or "")
            paths: list[str] = []
            if uses.startswith(UPLOAD_ACTIONS):
                with_ = step.get("with") or {}
                for k in PATH_KEYS:
                    v = with_.get(k)
                    if isinstance(v, str):
                        paths += [p for p in v.splitlines() if p.strip()]
                if not paths:
                    paths = ["<no path stated>"]
            run = step.get("run")
            if isinstance(run, str):
                paths += _gh_release_paths(run)
            if paths:
                yield job_id, name, paths


def findings(workflows: dict[str, str], chibios_roots: list[str], packer_text: str) -> list[str]:
    out: list[str] = []
    for wf, text in sorted(workflows.items()):
        doc = yaml.safe_load(text) or {}
        for job, name, paths in publishing_steps(doc):
            for p in paths:
                if p == "<no path stated>":
                    continue
                why = may_include(p, chibios_roots)
                if why:
                    out.append(f"  {wf}: job `{job}`, step `{name}` publishes `{p.strip()}`: {why}")
    if PACKER_REFUSAL not in packer_text:
        out.append(
            f"  {PACKER.relative_to(ROOT)}: `pack` no longer calls `{PACKER_REFUSAL}`, so a "
            "packed (and uploaded) shard could carry a ChibiOS image"
        )
    return out


def live_workflows() -> dict[str, str]:
    return {
        str(p.relative_to(ROOT)): p.read_text()
        for p in sorted((ROOT / ".github" / "workflows").glob("*.yml"))
    }


def self_test(chibios_roots: list[str]) -> list[str]:
    errors: list[str] = []
    probe_root = "packages/testing/nros-tests/bins/chibios-platform-conformance"
    elf = f"{probe_root}/build/nucleo-h753zi-chibios/chibios-platform-conformance"
    roots_ = sorted(set(chibios_roots) | {probe_root})
    base = live_workflows()
    packer = PACKER.read_text()

    def wf(path: str) -> str:
        return (
            "on: push\njobs:\n  lane:\n    runs-on: x\n    steps:\n"
            "      - name: Upload the conformance image\n"
            "        uses: actions/upload-artifact@v4\n"
            f"        with:\n          name: x\n          path: {path}\n"
        )

    got = findings({**base, "mutant.yml": wf(elf)}, roots_, packer)
    if not any("Upload the conformance image" in f and elf in f for f in got):
        errors.append("an added upload of the conformance ELF did not fail naming its step")
    got = findings({**base, "mutant.yml": wf("target/nextest/default/junit.xml")}, roots_, packer)
    if any("mutant.yml" in f for f in got):
        errors.append("an upload of unrelated output was refused")
    rel = (
        "on: push\njobs:\n  rel:\n    runs-on: x\n    steps:\n      - name: Release\n"
        f"        run: gh release create v1 --title t {elf}\n"
    )
    got = findings({**base, "rel.yml": rel}, roots_, packer)
    if not any("rel.yml" in f and elf in f for f in got):
        errors.append("a release asset of the conformance ELF did not fail")
    got = findings(base, roots_, packer.replace(PACKER_REFUSAL, "true"))
    if not any("fixture-shards.sh" in f for f in got):
        errors.append("a pack without the refusal did not fail")
    return errors


def main(argv: list[str]) -> int:
    chibios_roots = roots()
    errors = self_test(chibios_roots)
    if errors:
        print("chibios-images-never-published: SELF-TEST FAILED", file=sys.stderr)
        for e in errors:
            print(f"  {e}", file=sys.stderr)
        return 1
    if argv == ["--self-test"]:
        print("chibios-images-never-published: self-test OK")
        return 0
    got = findings(live_workflows(), chibios_roots, PACKER.read_text())
    if got:
        print(
            "chibios-images-never-published: FAIL -- these steps can publish output that links "
            "ChibiOS (GPLv3; maintainer ruling: ChibiOS-linked images stay internal test results):",
            file=sys.stderr,
        )
        print("\n".join(got), file=sys.stderr)
        return 1
    print(
        f"chibios-images-never-published: OK ({len(chibios_roots)} ChibiOS root(s); "
        "self-test: an added upload of the conformance ELF fails, naming the step)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
