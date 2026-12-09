---
id: 3146
title: "With `NROS_INTERFACE_SEARCH_PATH` exported, the codegen CLI misses the workspace's own message packages: three writers disagree on whether the exported value replaces or extends the workspace roots"
status: resolved
resolved: 2026-12-07
resolved_in: "every writer of the interface search path renders the workspace roots first, then each exported entry not already listed; nothing reads the variable from the process environment except configure's edge"
type: bug
severity: medium
area: [cli, configure, cmake, codegen]
related: [issue-3141, issue-2869, issue-2404]
found: 2026-12-07
---

## What happens

The interface search path is one fact with several writers, and they do not
agree on what an exported `NROS_INTERFACE_SEARCH_PATH` means. Found while
mapping every reader and writer of the variable for issue 3141 (file:line on
main `2b79dbda48`).

1. **The bug: codegen misses the workspace roots.** The generated CMake roots
   and the owned-entry `-D` line set the cmake variable to the workspace's
   roots followed by `$ENV{NROS_INTERFACE_SEARCH_PATH}`. But
   `nros_codegen_env_prefix` (`cmake/NanoRosCodegenCore.cmake:641`), which
   hands the path to the codegen CLI, lets the ENVIRONMENT win: it forwards the
   cmake variable only when the environment variable is unset. So as soon as a
   user exports the variable, the codegen CLI sees only the exported value,
   and a message package in the workspace's own `src/` that the CMake lookup
   found is missing when its code is generated. The ament witness beside it
   (`:696`) records the same environment-wins value.
2. **configure replaces where the build extends.**
   `cmd::configure::interface_search_path_for` (`configure.rs:1099`) is
   "the exported value, else the workspace root": an exported value REPLACES
   the workspace root. The generated roots and `owned_interface_search_arg`
   PREPEND the workspace root to it. The configure stamp digests
   `interface_search_path_for`'s answer, so configure and build disagree about
   the search path whenever the variable is exported.
3. **west reads the process environment.** `west_app.rs:484`
   (`runtime_interface_types_refusal`) reads the process's
   `NROS_INTERFACE_SEARCH_PATH`, not the path the CLI computed for the image,
   so its refusal can disagree with the build that follows.

## Direction

One answer, everywhere: the workspace's roots (issue 3141's
`ws::interface_search_roots`), then the user's exported value. Every writer
renders that list, `nros_codegen_env_prefix` forwards the merged cmake
variable rather than the environment, and the west refusal asks the same
function. Users who export the variable see their configure stamp's digest
change once; that goes in the changelog.

## Acceptance

- With `NROS_INTERFACE_SEARCH_PATH` exported to an unrelated directory, a
  workspace whose node depends on a message package under its own `src/`
  generates and builds on the cmake road and the west road.
- configure's recorded search path equals the one the build passes to codegen.

## Resolution (2026-12-07)

One answer for every writer: `ws::interface_search_roots` (issue 3141),
then each exported entry not already listed.

- Codegen's env prefix (`nros_codegen_search_path` in
  `cmake/NanoRosCodegenCore.cmake`) forwards the merged cmake variable,
  deduplicated, whenever it is set, so with an export the codegen CLI still
  sees the workspace roots; the ament witness records the same value.
- `configure::interface_search_path_for` and the owned-entry `-D` carry the
  merged value through `interface_search_path_with`, so an export extends
  the roots instead of replacing them, and the stamp digests that.
- West's runtime-interface refusal and the cargo road's facade
  (`orchestration/facade.rs`) ask `backend_link::workspace_interface_lookup`
  instead of reading the process environment.

With nothing exported, every rendered text and the stamp are byte-identical
(issue 3141's pins hold); a user who exports the variable re-configures
once. `just check interface-search-path-readers` keeps the class closed
across both cargo workspaces (it replaced this issue's nros-cli-core-only
Rust test in issue 3147),
and `just check codegen-search-path` (GL-0053) runs real configures against
a stand-in CLI and checks what codegen saw and the witness recorded.
