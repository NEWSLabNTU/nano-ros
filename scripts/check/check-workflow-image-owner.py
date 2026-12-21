#!/usr/bin/env python3
"""Every container image a workflow names takes its owner from one place.

GitHub #7344. The CI images are being re-published under a new owner when the
repository moves organization, and a literal owner in one `image:` line would
keep that job pulling the old image after every other job has moved. So each
`ghcr.io/<owner>/...` reference in `.github/workflows/` names the owner as
`${{ vars.NROS_IMAGE_OWNER || '<owner>' }}` (a pull; `format('ghcr.io/{0}/...',
vars.NROS_IMAGE_OWNER || '<owner>')` inside a larger expression) or as
`${GITHUB_REPOSITORY_OWNER,,}` in a run step (a push). The rule lives in
`scripts/lib/ci_image_ref.py`.

Buildless. Runs its self-test on the normal path, so a rule that can no longer
fire fails here rather than passing everything.
"""
from __future__ import annotations

import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "scripts" / "lib"))
from ci_image_ref import DEFAULT_OWNER, canonical, image_name, violations  # noqa: E402


def self_test() -> None:
    bad = [
        "      image: ghcr.io/@owner@/nano-ros-ci:humble",
        "      IMAGE: ghcr.io/@owner@/nano-ros-starter",
        "      image: ${{ !(github.event_name == 'schedule') && 'ghcr.io/@owner@/nano-ros-ci:humble' || '' }}",
        "      image: ghcr.io/${{ vars.OTHER || '@owner@' }}/nano-ros-ci:humble",
        "        run: echo IMAGE=ghcr.io/$GITHUB_REPOSITORY_OWNER/x >> $GITHUB_ENV",
        "          - ghcr.io/@owner@/nano-ros-zephyr-ci:humble-sdk0.16.9-r9",
    ]
    good = [
        "      image: ghcr.io/${{ vars.NROS_IMAGE_OWNER || '@owner@' }}/nano-ros-ci:humble",
        "      image: ${{ !(github.event_name == 'schedule') && format('ghcr.io/{0}/nano-ros-ci:humble', vars.NROS_IMAGE_OWNER || '@owner@') || '' }}",
        '        run: echo "IMAGE=ghcr.io/${GITHUB_REPOSITORY_OWNER,,}/$IMAGE_NAME" >> "$GITHUB_ENV"',
        "          registry: ghcr.io",
        "  # ghcr.io/@owner@/nano-ros-ci:humble is the image this comment is about",
    ]
    bad, good = ([line.replace("@owner@", DEFAULT_OWNER) for line in part] for part in (bad, good))
    for line in bad:
        assert violations(line), f"self-test: not refused: {line}"
    for line in good:
        assert not violations(line), f"self-test: refused: {line}"
    assert canonical(good[0].split("image: ")[1]) == f"ghcr.io/{DEFAULT_OWNER}/nano-ros-ci:humble"
    assert canonical(good[1].split("image: ")[1]) == (
        "${{ !(github.event_name == 'schedule') && 'ghcr.io/" + DEFAULT_OWNER + "/nano-ros-ci:humble' || '' }}")
    assert image_name("ghcr.io/some-org/nano-ros-ci:humble") == "nano-ros-ci"


def main() -> int:
    self_test()
    failures = []
    for path in sorted((REPO / ".github" / "workflows").glob("*.y*ml")):
        for n, line in violations(path.read_text()):
            failures.append(f"{path.relative_to(REPO)}:{n}: {line}")
    if failures:
        print("workflow-image-owner: a container image names its owner as a literal:",
              file=sys.stderr)
        for f in failures:
            print(f"  {f}", file=sys.stderr)
        print("  a pull reads ghcr.io/${{ vars.NROS_IMAGE_OWNER || '" + DEFAULT_OWNER + "' }}/<image> "
              "(or format('ghcr.io/{0}/<image>', vars.NROS_IMAGE_OWNER || '" + DEFAULT_OWNER + "') inside "
              "an expression); a push, in a run step, ghcr.io/${GITHUB_REPOSITORY_OWNER,,}/<image>",
              file=sys.stderr)
        return 1
    print("workflow-image-owner: every workflow image takes its owner from one place")
    return 0


if __name__ == "__main__":
    sys.exit(main())
