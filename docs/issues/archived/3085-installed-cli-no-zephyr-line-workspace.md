---
id: 3085
title: "An installed `nros` cannot create the Zephyr workspace for a board's line: the release ships no line manifest and no verb runs `west init`/`west update`"
status: resolved
resolved: 2026-12-06
type: limitation
severity: medium
area: [cli, zephyr, setup]
found: 2026-12-02
related: [2902, 2821]
---

## What happens

A user project on the installed CLI, with no nano-ros checkout, cannot get a
Zephyr workspace on the line its board declares. NXP 175's RTSS island is the
first: its setup called `just zephyr setup`, and a release root has no
justfile.

On a checkout, `just zephyr setup` does four things for a line:

1. provisions the RMW and host-tool sources;
2. creates the west workspace from the line's manifest (`west.yml` for 3.7,
   `west-4.4.yml` for 4.4) with `west init` and `west update`;
3. checks, or with `NROS_ZEPHYR_CREATE_VENV=1` creates, the 4.4 line's
   Python >= 3.12 venv at `<ws>/.venv312`;
4. applies the line's patch set.

The installed CLI covers 1, 3 and 4:

- `nros setup zephyr --rmw <rmw>` provisions the Zephyr SDK and the RMW
  sources.
- `nros setup board <board> --zephyr-workspace <ws>` applies
  `scripts/zephyr/patches/<line>.sh` from the release root (`share/nano-ros`).
  On the 4.4 line, that script also runs `provision-py312-venv.sh`, which
  checks the venv. With `NROS_ZEPHYR_CREATE_VENV=1`, it creates the venv with
  `uv`.

Nothing on the installed path does step 2. The release root also does not
ship the line manifests: `share/nano-ros/` (checked on `0.6.0-nros11`) has
`zephyr/west.yml` (the module's own manifest) and `scripts/zephyr/patches/
{3.7,4.4}.sh`, but no `west-4.4.yml` and no root `west.yml`. A user must
therefore write their own manifest and match, by hand, the pins nano-ros
tests:

- 4.4 line: `zephyr` `v4.4.0`, the `name-allowlist`, and `zephyr-lang-rust`
  `a763400f31e92994d5c5aa0836346e19048f5bde`.

`nros setup board` then refuses a mismatched line, because
`verify_zephyr_line` reads `<ws>/zephyr/VERSION`. So a wrong guess is caught,
but only after a full `west update`.

The book has a hand-written 3.7 manifest
(`guide/platforms/zephyr-west-app.md`) and none for 4.4.

## Expected

One installed-path command creates, or completes, a west workspace on the
board's line, from the same manifest the checkout and CI use. For example,
`nros setup board <board> --zephyr-workspace <ws> --init`, or `nros setup
zephyr --line 4.4 --workspace <ws>`. The release then ships the line
manifests (or one manifest it derives them from), so the pins have a single
source. The index's `[zephyr_module.*]` is already that source for the
allowlist.

The venv stays as it is: nano-ros checks it and names the remedy, and creates
it only on an explicit opt-in. This issue does not change that.

## Workaround today

```bash
nros setup zephyr --rmw zenoh
# write <ws>/manifest/west.yml by hand: zephyr v4.4.0 + zephyr-lang-rust a763400f…
west init -l <ws>/manifest && (cd <ws> && west update)
NROS_ZEPHYR_CREATE_VENV=1 nros setup board <board> --zephyr-workspace <ws>
```

The last command needs `uv` on PATH for the venv. Without
`NROS_ZEPHYR_CREATE_VENV=1`, it checks the venv and prints what is missing.

## Resolution

`nros setup board <board> --zephyr-workspace <ws> --init` creates the west
workspace on the line the board declares. It copies that line's manifest from
the SDK root into `<ws>/nros/`, checks the line's host preconditions
(`scripts/zephyr/line-preflight.sh`), then runs `west init -l --mf <manifest>`
and `west update`: the steps `scripts/zephyr/setup.sh` takes on a checkout.
A workspace that has `.west/` but no `zephyr/` is completed with `west update`;
one already holding `zephyr/` is used as it is, and the existing line check
reads its `zephyr/VERSION`. A workspace created from nano-ros's manifest for
another line is refused before anything is fetched.

The release now stages `west.yml` and `west-4.4.yml` into `share/nano-ros/`,
through `scripts/stage-sdk-root.sh`'s `git archive` of the tracked files, so
they are the files nano-ros's own builds and `check-zephyr-module-allowlist`
read, never copies. A unit test holds the staging list to
`ZEPHYR_MANIFEST_LINES`. This also gives an installed `nros build` the
manifest it reads the zephyr-lang-rust pin from, which it could not read
before.

The book's west-app chapter uses the option in place of its hand-written 3.7
manifest, which had already dropped two of the line's modules.

Measured from a root staged by `stage-sdk-root.sh`, with the CLI pointed at it:
`--init` for `mps2-an385-zephyr` into an empty directory created and updated a
3.7 workspace, applied the patch set, and the line check passed; a re-run
fetched nothing. With a 4.4 board, a fetched 3.7 tree was refused by the line
check, and a never-updated 3.7 workspace was refused by `--init` before any
fetch.
