---
guideline: 44
title: Packages are self-contained, colcon-style
category: G
legacy:
- G2
status: active
source:
- rfc-0103
gate:
- template-copy-out
- example-cargo-dirs
nets:
- git grep -nE 'path *= *"\.\./' -- 'packages/**/Cargo.toml' 'examples/**/Cargo.toml' ':!*/generated/*'
- git grep -nE 'CMAKE_CURRENT_(LIST|SOURCE)_DIR\}/\.\./\.\.' -- cmake packages examples zephyr
- git grep -n 'CMAKE_SOURCE_DIR' -- cmake packages zephyr ':!*/generated/*'
incidents: []
since: 2026-12
---

# GL-0044 — Packages are self-contained, colcon-style

## Rule

A package builds from its own directory plus what its declared
dependencies export, wherever it sits. It reaches a dependency by name
through the build system, never by a path into another package, and never
assumes it is the top project.

## Why

A package that only builds in place cannot be copied out, moved, or built
with `--packages-select` against an installed underlay.

## How to apply

Flag a path into another package (`path = "../../../packages/…"`,
`${CMAKE_CURRENT_SOURCE_DIR}/../../<pkg>/include`, a `build.rs` walking
`CARGO_MANIFEST_DIR/..`); `CMAKE_SOURCE_DIR` where `PROJECT_SOURCE_DIR` /
`CMAKE_CURRENT_*` is meant; and a package that does not build when copied to
an empty directory with only its declared deps. A path to a dependency lives
in one place, the workspace root manifest or generated config.

Sanctioned walk-ups, not findings: the SDK-root ladder of RFC-0103 D6
(`nros_build_paths`, the `CHECKOUT_MARKER` walk), and a workspace inside a
checkout building that checkout. Most `path = "../` hits are in-repo crates
reaching siblings; judge each against the one-place rule.
