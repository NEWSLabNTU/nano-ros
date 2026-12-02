---
id: 3082
title: "The hosted `fast` lane must claim `rsync` once the CI image carries it, or `check shared-cache` stays NOT RUN there"
status: resolved
type: test-gap
severity: medium
area: [ci, testing]
related: [issue-1758]
found: 2026-12-02
resolved: 2026-12-03
resolved_in: "docs/rsync-fast-lane-claim"
---

**Owner:** nros 118 (#5202 / #5228).

## What happens

`check shared-cache` (#5228) drives real rsync against a local stand-in for the NAS. The hosted CI image had no
rsync, so on #5228 the hosted `check / fast` went red on 9 of the gate's 15 cases (run 46858023815). The fix
followed the zsh/fish precedent:

- `rsync` is a capability in `.config/gate-lanes.toml`, with a preflight probe and a remedy;
- the gate declares `[group('needs:rsync')]`;
- the developer lanes (`dev`, `ci`) claim it;
- `ci/docker/apt-packages.txt` carries it, so the next image publish has it.

The hosted `fast` lane does NOT claim `rsync` yet, because claiming it before the published image has rsync would
make every PR's `check / fast` red. So on the hosted runner the gate is listed as not run. That is honest, since it
is out of scope by name, but it means no merge-gating job runs it until this lands.

## Fix

Once an image built from `ci/docker/apt-packages.txt` with `rsync` is published, and `rsync --version` runs inside
`ghcr.io/newslabntu/nano-ros-ci:humble`, add `"rsync"` to `[lane.fast] claims` in `.config/gate-lanes.toml`. Do the
same for any other lane whose image now carries it.

## Acceptance

- A pull request's hosted `check / fast` runs `fast::check::shared-cache` and it passes.
- `just check gate-visibility` and `lane-contracts` still pass.
- The comment above the `shared-cache` recipe in `just/check/tools.just` no longer says the fast lane does not
  claim it.

## Resolution

The `publish` run at 9a4fbf5b7d (2026-12-02 13:50 UTC) built and pushed `ghcr.io/newslabntu/nano-ros-ci:humble`
from a tree whose `ci/docker/apt-packages.txt` carries rsync, and its build log installs
`rsync_3.2.8-0ubuntu0.22.04.1_amd64.deb`. So `[lane.fast]` and `[lane.build]`, which both run on that image, now
claim `rsync`, and the comment above the `shared-cache` recipe says so. The `merge` and `runner` lanes run other
images and keep not claiming it.
