---
id: 3149
title: "The CLI source stamp watches an extension list, so a file a closure crate embeds outside `packages/cli` does not re-stale the CLI"
status: open
type: bug
severity: medium
area: [cli, build]
related: [issue-0627, issue-0604, issue-3148]
found: 2026-12-07
---

## What happens

The `nros` CLI's freshness stamp (`source_stamp.rs`) hashes the files of its
closure, the dirs `cli-source-dirs.txt` names plus `packages/cli`, but only
those `is_cli_input` accepts: `.rs`, `.jinja`, `Cargo.toml`, `Cargo.lock` and
a few files named one by one. A file the build reads through
`include_str!` / `include_bytes!` with any other extension is not a stamp
input, so editing it rebuilds nothing `setup-cli` would notice, and the CLI
keeps answering from the old content.

Found while closing issue 3148, whose new `codegen_version.range` had the
same blind spot (it was added by name). On main `318a414294` the closure
crates embed at least these files the stamp does not watch:

- `packages/core/nros-orchestration-ir/data/runtime-interface-types.json`
  (`runtime_interface_types.rs`);
- `packages/tooling/nros-knob-catalog/config-names.toml` and
  `config-exemptions.toml` (`naming.rs`, `exemptions.rs`);
- `packages/boards/nros-board-common/c/threadx_hooks.c`
  (`threadx_sources.rs`).

The test meant to catch this, `every_embedded_file_is_watched`, lists only
`packages/cli` (`git ls-files -- packages/cli`), so its reach is narrower
than the closure it guards (issue 0196's shape).

## Direction

Derive the watch set from what the compiler actually read, not from an
extension list: cargo's dep-info (`.d`) files name every source file,
including each `include_str!` / `include_bytes!` target, for every crate the
CLI compiles. Every in-repo path there is a stamp input, so a new embedded
file type cannot slip through again. Where the dep-info is not available
(the stamp must also answer before a first build), fall back to today's rule
and say so.

## Acceptance

- Editing any of the files above re-stales the CLI.
- The guard scans every crate in `cli-source-dirs.txt`, not only
  `packages/cli`, and its self-test plants an embedded file outside
  `packages/cli` that an extension filter would miss.
