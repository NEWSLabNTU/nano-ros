# Release channels: stable and nightly

<!-- type: how-to · level: 3 -->

**Needs first:** [Install](../../start/install.md)

There are two release channels. **Stable is the default**: the plain install
in [Install](../../start/install.md), `nros self update` and the newest release on the
[releases page](https://github.com/nano-ros-project/nano-ros/releases) are all
stable. A **nightly** is opt-in. It is built from `main` on a night when two
checks passed at one commit: the merge queue's `ci gate` (compile and unit
tests) and the installed-CLI probe (this book's install and first project, run
on a clean host). A nightly is NOT measured by the release lanes, the board
and interop sweeps a stable release must pass, so a regression they would catch
can be in it. Take one to try a fix the morning after it lands on `main`.

## Which one to take

| | Stable | Nightly |
| --- | --- | --- |
| Published | monthly, on an announced day | each night `main` passes both checks |
| Tested by | `ci gate`, the installed probe and the release lanes | `ci gate` and the installed probe |
| Fixes reach it | at the next monthly release, or a patch for security, data loss or a regression that blocks you | the morning after they land |
| Kept | every release stays installable | about 30 days |

Stay on stable for anything you ship. Take a nightly to check that a fix
works for you before the next release, then go back.

## Switch to nightly

Install the newest nightly:

```sh
url=https://raw.githubusercontent.com/nano-ros-project/nano-ros/main/scripts/install.sh
curl -fsSL "$url" | sh -s -- --channel nightly
```

The installer names the nightly by its date and records the channel:

```text
nros-install: installed nightly-2026-12-03
nros-install:   /home/you/.nros/sdk/nros/nightly-2026-12-03
nros-install:   /home/you/.nros/bin/nros -> /home/you/.nros/sdk/nros/nightly-2026-12-03/bin/nros
```

The channel is kept in `~/.nros/channel`, so `nros self update`, and a plain
re-run of the installer, stay on nightly. `cat ~/.nros/channel` prints it, and
`nros version` prints the release it runs.

## Go back to stable

`--channel stable` records the stable channel again and installs the newest
stable release:

```sh
nros self update --channel stable
```

## Pin a project to a nightly

A nightly is a release like any other to a project: `nros pin
nightly-2026-12-03` pins it. Nightlies are kept about 30 days and then
deleted; a project pinned to one that is gone is told so when `nros` fetches
it, with the newest nightly and the newest stable release to move the pin to.

To install a release by number, pin a project or work offline, see
[Install options](install-options.md).
