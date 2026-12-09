---
id: 3101
title: "No probe track replays the nightly channel: the release-channels page's two install steps are unprobed"
status: migrated
type: tech-debt
severity: low
area: [book, release, testing]
related: [phase-595, issue-3073]
found: 2026-12-04
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5791
---

## What

`book/src/guide/build/release-channels.md` (phase-595 W6) shows two shell
steps a reader runs to move between channels:

- `curl -fsSL "$url" | sh -s -- --channel nightly` (Switch to nightly)
- `nros self update --channel stable` (Go back to stable)

The Book charter's Principle 14 wants every shell step behind a `probe=`
fence that a track replays on a pristine host. No track replays these two,
so they sit in `.config/book-charter-baseline.txt` under the existing
"probe coverage follow-up" category, naming this issue.

## Why no track covers them yet

Every installed-track probe (`scripts/probe/verify-installed-*.sh`) installs
the asset the branch under test builds (`build-release-asset.sh`), offline
from a local file. A channel step is different in kind: it resolves the
newest published nightly or stable release over the network, from the
GitHub release list. Replaying it needs a track that

- runs with network access to `api.github.com` and the release downloads;
- asserts against whatever nightly is newest that day (the date in the
  installer's output moves), so its `probe-expect` must match a pattern,
  not a literal tag;
- tolerates a night with no nightly: the newest dated nightly is never
  pruned (`prune-nightlies.py`), so one always exists once the first
  publishes, but the track must say so rather than read an empty list as a
  pass.

## What covers them today

- `tests/nros-installer-tests.sh` drives `install.sh --channel nightly`,
  the channel file and the pruned-pin message against a fake release server.
- A live install of `--channel nightly` was run by hand on 2026-12-04 and
  installed `nightly-2026-12-03`.

Neither is a probe: the first is not the published asset, the second is not
repeatable.

## Fix

Add a `nightly` probe track (a `probe-tracks.json` entry plus a
`verify-installed-channel.sh`) that runs both steps in a clean container
against the live release list, tag the two fences `probe=NN`, and delete the
baseline row in the same commit.
