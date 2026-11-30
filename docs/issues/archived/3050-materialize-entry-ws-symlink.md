---
id: 3050
title: "`nros materialize zephyr` fails on the generated entry's `_ws` directory symlink"
status: resolved
type: bug
severity: low
area: [cli, zephyr]
related: [phase-578]
found: 2026-11-30
resolved: 2026-11-30
resolved_in: "fix/out-of-tree-board-zephyr"
---

## What happens

Measured by NXP 175, main 79cc597954, on a Zephyr image of an out-of-tree
board: the generated entry directory holds a `_ws -> ../../..` directory
symlink, and `nros materialize zephyr` refuses it:

```text
Error: copying .../build/zephyr-zenoh/zephyr_entry
Caused by: the source path is neither a regular file nor a symlink to a regular file
```

## Direction

The copy treats a symlink to a directory the entry generator itself wrote
as a link to keep (or to re-point inside the materialized tree), not as an
error. Check whether the board matters at all: the symlink comes from the
generator, so an in-tree Zephyr board likely hits it too.

## Acceptance

`nros materialize zephyr` succeeds on a generated Zephyr entry, and the
materialized project builds.

## Fix

The board did not matter: every generated Zephyr entry carries the link.
Three defects, fixed together:

- The copy skips `_ws`, and a manifest path through it is rebased via the
  workspace it names (`paths::rebase_relative`). The test that covered
  materialising used the pre-link manifest shape, which is why it passed;
  it now uses the real one.
- The copied west `CMakeLists.txt` kept paths relative to the generated
  depth, so the image's Kconfig fragment was never rendered and the
  configure aborted on undefined `NROS_*` symbols. `materialize` rebases
  them (`rebase_cmake_paths`).
- west refuses a build dir configured for the generated application. nros's
  own dir is now rebuilt `-p always` once, and says so. Under any pristine
  build the "these args are already cached" shortcut is off: `-p always`
  wipes that cache, so the configure had run with no arguments at all (a
  caller's own `-p always` hit this too).

- A C/C++ west entry (no `Cargo.toml`, only its `CMakeLists.txt` and
  `prj.conf`) was not found as a generated entry ("no generated entry"),
  and once materialised the build fell back to the bringup as the
  application, because the entry has no `package.xml`. `materialize` now
  takes any generated entry and runs its manifest half only when there is a
  manifest, and the build takes the entry at `src/<entry>` as the
  application (found by NXP 175's hardware run).

Measured on host 241, Rust and C++: new, build, materialise, build (exit 0
the first time), build again. On the MR-CANHUBK344 (NXP 175), the Rust
owned entry flashed and booted.
