---
id: 3103
title: "A CLI unit test's `cmake -P` script wrote `nros-find-stubs/` into the nros-cli-core source dir"
status: resolved
resolved: 2026-12-04
resolved_in: "scripts/check/runtime-interface-bundle-resolution.cmake points CMAKE_BINARY_DIR at build/check/ before loading the find module"
type: bug
area: [cli, cmake, testing]
severity: low
found: 2026-12-04
---

## What happened

After `just ci gate`, a gate worktree held an untracked, unignored directory
`packages/cli/nros-cli-core/nros-find-stubs/`. Nothing in the source tree
should be written by a test.

The test `runtime_interface_packages_resolve_from_the_opted_in_bundle`
(nros-cli-core, `orchestration::backend_link`) runs
`cmake -P scripts/check/runtime-interface-bundle-resolution.cmake` without a
working directory, so it inherits cargo's: the crate dir. The script includes
`cmake/find/_NrosFindRosMsgPackage.cmake`, whose load runs
`_nros_emit_workspace_find_stubs()`. With `NROS_INTERFACE_SEARCH_PATH` set
(the test's opt-in arm) that makes `${CMAKE_BINARY_DIR}/nros-find-stubs`, and
under `cmake -P` `CMAKE_BINARY_DIR` is the working directory.

The documented manual usage (`cmake -P …` from the checkout root) left the same
directory at the repo root.

## Why it matters

The directory was empty, so `git status` did not list it, but `git clean -nd`
did. It is the same class as a generated file that a branch has not yet
ignored: output written where a later gate reads the tree. A gate on a warm
worktree went red the same day for that reason (a generated book page left by
the previous gate).

## Fix

The script sets `CMAKE_BINARY_DIR` to
`build/check/runtime-interface-bundle-resolution` (under the ignored `/build/`)
before including the find module, so every caller is covered, not only the
test. The script is the only `cmake -P` user of `_NrosFindRosMsgPackage.cmake`
(`git grep -ln _NrosFindRosMsgPackage -- scripts tests`; the other two hits are
a shell test with its own work dir and a fixture input list).

Verified: running the script from `packages/cli/nros-cli-core` with the opt-in
set now leaves no directory there; the stubs land under `build/check/`.
