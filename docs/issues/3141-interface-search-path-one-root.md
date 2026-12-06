---
id: 3141
title: "The interface search path the CLI computes names one source root: `--base-paths` and `package_paths` roots never reach `NROS_INTERFACE_SEARCH_PATH`"
status: open
type: bug
severity: low
area: [cli, configure, build, codegen]
related: [issue-3121]
found: 2026-12-06
---

## What happens

Issue 3121 made every package lookup the CLI makes read one source-root set
(`ws::package_roots`): `<ws>/src` plus the `nros.toml` `package_paths` roots,
or exactly the `--base-paths` roots. The interface search path the CLI hands
to CMake still names one directory, the workspace's `src/` (or a standalone
package's parent). So a message package under a `package_paths` root, or
under a `--base-paths` root outside the workspace, is found by `<depend>`
resolution and discovery but not by `find_package(<msg_pkg>)` in the build
that follows, which stops with "the message package `X` is on neither
NROS_INTERFACE_SEARCH_PATH nor AMENT_PREFIX_PATH" unless the user exports the
directory by hand.

The five sites that compute it, all single-valued (main after issue 3121
part (b)):

- `builder/cmake_root.rs`, the generated CMake root: `interface_search_path_cmake(src_rel)`
  renders `set(NROS_INTERFACE_SEARCH_PATH "${_nros_ws_src};$ENV{...}")`.
- `builder/west_app.rs`, the generated west application, same rendering.
- `orchestration/probe_deps.rs` `workspace_src`, which the census and the
  owned-entry west line put first on the path.
- `cmd/ws.rs` `interface_search_root`, behind `nros dev ws env` and
  configure's `interface_search_path_for`.
- `interface_index::load`.

## Why it is its own change

`NROS_INTERFACE_SEARCH_PATH` is a contract other roads read: the cmake
resolver (`NanoRosAmentSurface.cmake`), west, the census build, the
configure-time refusal when the value changed since configure (the stamp
compares it as text), and users who export it themselves. The variable is
already a `;`-list, so several roots fit, but the rendered text and the
stamp's recorded value change for every workspace that gains a root, and
the order of roots against the user's exported value is a decision. Issue
3121 left it single-valued on purpose so that change gets its own review.

## Acceptance

- The CLI's computed search path lists every root of the one source-root
  set, workspace roots first in resolver order, then the user's exported
  value.
- A workspace with no `package_paths` and no `--base-paths` renders the same
  text as today, so existing build dirs are not re-staled.
- A message package under a `package_paths` root, and one under a
  `--base-paths` root, is found by a cmake image and a west image with no
  exported variable.
