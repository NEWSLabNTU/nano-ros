---
id: 3141
title: "The interface search path the CLI computes names one source root: `--base-paths` and `package_paths` roots never reach `NROS_INTERFACE_SEARCH_PATH`"
status: resolved
resolved: 2026-12-07
resolved_in: "every writer of the interface search path renders one list of roots from the package resolver; a workspace with one root renders the text it always did"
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

## Resolution (2026-12-07)

One function, `ws::interface_search_roots(ws, base_paths)`, lists the
directories the search path names, in order:

1. `interface_search_root(ws)`, unchanged: canonical `<ws>/src`, or a
   standalone package's parent;
2. the other source roots of `package_roots` (`nros.toml` `package_paths`,
   or exactly the `--base-paths` roots), canonical, in resolver order;
3. the parent of every interface package more than one level below a root.
   Every reader looks one level down (`<entry>/*/package.xml`), so a nested
   message package (`src/<group>/<pkg>`) was invisible to the cmake and codegen
   readers. The parents come from the resolver's own walk (`scan_workspace`),
   which refuses one package name in two places, so the list never offers a
   reader the choice the resolver refuses.

The user's exported value is not in the list; each writer appends it as it
did. Every writer goes through the function and keeps its own spelling, and
with one root each renders the text it always did (a byte-identity test per
writer):

- the generated CMake root and west application
  (`cmake_root::interface_search_path_cmake`, now over a slice of relative
  roots; several get one `get_filename_component` each, `;`-joined ahead of
  `$ENV{NROS_INTERFACE_SEARCH_PATH}`);
- `configure::owned_interface_search_arg`, the owned west line's and the
  host census build's `-D` (canonical, `;`-joined);
- the metadata probe's `set()` (`probe_deps::workspace_interface_roots`, raw
  `<ws>/src` first);
- `nros dev ws env` (`:`-joined for POSIX shells, list items for fish);
- `configure::default_interface_search_path` and
  `interface_search_path_for`, the value sync is handed and the configure
  stamp digests. They take `--base-paths`; a reader that runs no configure
  digests with the stamp's recorded `base_paths`, so it agrees with the
  configure that wrote the stamp.
- `interface_index::load` (`nros interface`, the completion cache) reads the
  same extra roots.

The census build, the metadata probe and its table closure walk the flagless
root set (their own workspace discovery takes no `--base-paths`), so they get
the `package_paths` roots and nested parents, not `--base-paths` ones.

A workspace with `package_paths` or with nested message packages renders new
text and a new stamp digest, so it re-configures once. One with neither does
not.

Left as they were, for a follow-up: `interface_search_path_for` still lets an
exported value REPLACE the workspace roots where the generated roots
prepend them; the CMake codegen prefix still lets the environment win over the
cmake variable; and the west refusal that checks interface packages reads the
process environment instead of the computed path.

Tests: `ws::interface_search_roots_tests` (order, `--base-paths`, a duplicate
name never offered twice, the `ws env` lines), `cmake_root`'s
`interface_search_path_tests` (today's text pinned, several roots, a
`package_paths` and a `--base-paths` message package reaching the generated
text), the `configure` and `configure_stamp` tests for the default value, the
`-D` and the digest, and the probe's roots in `probe_deps`.
