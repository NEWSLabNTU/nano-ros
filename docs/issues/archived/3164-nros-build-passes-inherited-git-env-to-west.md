---
id: 3164
title: "`nros build` hands its caller's GIT_DIR to cargo, cmake and west, so a Zephyr build under `git bisect run` or a git hook fails in west"
status: resolved
resolved: 2026-12-09
resolved_in: "every build-tool spawn in the CLI clears the repository-local git variables through issue 1659's helper, at the handoff and at each literal spawn, and check-hook-repo-side-effects refuses a bare one"
type: bug
severity: medium
area: [build, zephyr]
related: [issue-1659, issue-0986, issue-0988, issue-3159]
found: 2026-12-09
---

## Seen

Bisecting issue 3159 from a linked worktree, every step of
`git bisect run <script>` whose script ran
`nros build nucleo_serial --workspace examples/zephyr/c/talker` failed to
configure, at every commit tried (90 of 90, all marked skip):

```
CMake Error at …/zephyr/cmake/modules/zephyr_module.cmake:73 (message):
  ERROR: project zephyr (zephyr): cannot import contents of west.yml; do you
  need to run "west update"?
```

The same `nros build`, run by hand in the same worktree at the same commit,
configured and built. The shared Zephyr workspace was intact: its
`.west/config`, the zephyr project's `manifest-rev` and its HEAD reflog had not
moved since 2026-11-21.

## Cause (measured)

`git bisect run` exports `GIT_DIR`. Printed from inside a step:

```
GIT_DIR=/home/aeon/repos/nano-ros/.git/worktrees/r3159-good
GIT_PREFIX=
GIT_EDITOR=true
```

`nros build` passes its whole environment to the native build tool, so
`GIT_DIR` reaches cmake, then west. West imports the zephyr project's
`west.yml` with a `git show manifest-rev:west.yml` run in the Zephyr workspace;
`GIT_DIR` overrides that working directory, so the `git` reads the nano-ros
repository, finds no `manifest-rev`, and west reports a manifest problem that
does not exist. Clearing the variables `git rev-parse --local-env-vars` names
in the bisect step script made every step configure.

This is issue 1659's class one process further down. 1659 made every `git` the
CLI spawns ITSELF clear the inherited git environment
(`nros_build_paths::git_env::nros_clear_inherited_git_env`), but the build
tools the CLI hands over to are not `git`, so they still receive it, and every
`git` THEY spawn (west's, or a cmake `execute_process(git …)`) answers about
the caller's repository. The same environment comes
from any git hook in a linked worktree (CLAUDE.md, issues 0986/0988: a push
from a linked worktree sets `GIT_DIR`).

The error is the costly part: it names west and a manifest, not the
environment, so it reads as a broken shared workspace. It was first taken for
one here.

## Fix direction

Clear the inherited git environment at the process boundary where `nros build`
starts a build tool, with the existing helper, never a new spelling:

- `packages/cli/nros-cli-core/src/builder/handoff.rs`: `Handoff::command()`
  and `prepared()` build every cargo/cmake/west child the builder runs (both
  `exec` and `wait` go through `prepared()`). Each already applies one rule to
  every child (`apply_jobserver`); `nros_clear_inherited_git_env` belongs
  beside it.
- The other direct `Command::new("cmake")` sites in
  `nros-cli-core/src/orchestration/` (`backend_link.rs`,
  `metadata_probe_cmake.rs`) start the same tools outside the handoff and need
  the same call, or a shared constructor.

A Rust test that runs a handed-off child with `GIT_DIR` set to a scratch repo
and asserts the child does not see it covers the boundary; the sweep for
siblings is `git grep -n 'Command::new("\(cmake\|west\|cargo\)")'` under
`packages/cli`.

## Acceptance

`git bisect run` over a Zephyr `nros build` in a linked worktree configures, and
a test holds the handoff to clearing the inherited git environment.

## Resolution (2026-12-09)

The one helper, `nros_build_paths::git_env::nros_clear_inherited_git_env`
(issue 1659's), now runs at every build-tool spawn the CLI makes:

- `builder/handoff.rs` gains `build_tool_command(program)`, `Command::new`
  plus the clear. `Handoff::command()` and `prepared()` share one base, so
  `run_inherited`, the wait proxy and every `.command()` caller clear too;
  the clear runs before the handoff's own env, so a git variable a handoff
  sets on purpose survives.
- Every literal cmake, west, cargo, ninja and in-workspace bash spawn in
  nros-cli-core goes through it (the census, `nros setup`'s west init and
  update, update, ws, drift, the metadata build and cmake probe, the project
  lock, the Zephyr patch set), and cargo-nano-ros' `cargo build` clears too.
  Version probes, `cargo metadata`, built images, `nros` re-invoking itself
  and user-defined commands are left alone, each for a stated reason.
- `check-hook-repo-side-effects` refuses a literal build-tool
  `Command::new` in shipped CLI sources that does not clear on the same
  line, with a negative control.

Test: `a_build_tool_never_sees_the_callers_git_repository` sets `GIT_DIR`,
`GIT_WORK_TREE` and `GIT_INDEX_FILE` on a re-run of its own binary and
spawns through `command()`, `run_inherited` and `wait`: all three see none,
while a plain `Command` in the same child sees all three. Deleting the clear
fails it.
