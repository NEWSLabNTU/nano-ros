---
id: 3121
title: "`nros configure --base-paths` reaches the provider search only: the image stage's `<depend>` and `entry` lookups, and sync's layout check, still read `<ws>/src`"
status: resolved
resolved: 2026-12-07
type: bug
severity: low
area: [cli, configure, build]
related: [issue-3087, issue-3140, issue-3141]
found: 2026-12-05
---

## What happens

`nros configure --help` documents `--base-paths` as "the workspace's source
roots ... As in colcon, the roots are peers searched recursively". Only the
provider search honours it. Three other lookups read `<ws>/src` (or the
workspace root itself) whatever the flag says:

1. **Sync's layout check.** `ws.rs` refuses a workspace whose root has neither
   `src/<pkg>/package.xml` nor a root `package.xml`, before it reads the base
   paths. A colcon-style `nros configure --base-paths .` at a root that keeps
   its packages there, with no `src/`, stops at:

   ```text
   Error: sync: no `src/<pkg>/package.xml` and no `package.xml` at root under <ws> — expected colcon-style workspace or single-pkg dir
   ```

   The image stage has already planned the images at that point: the same run
   prints `configure: demo_bringup:zephyr_native_sim: no configure stamp
   recorded` first.

2. **The image stage's `<depend>` resolution.** Run in a bringup with
   `--base-paths ..`, where its sibling packages are, every sibling is still
   refused:

   ```text
   configure: demo_bringup:zephyr_native_sim: not configured — 2 <depend> name(s) resolve to nothing:   listener_pkg — declared by .../demo_bringup/package.xml   talker_pkg — ...
   ```

3. **The image stage's `entry` lookup** (`build.rs` `owned_entry_dir`), which
   searches `root.join("src")` only:

   ```text
   configure: zephyr: not configured — [image.zephyr] names entry `caller`, which is no package under .../alpha_pkg/src
   ```

All three were measured on main `55a08d3818` against
`packages/testing/nros-tests/fixtures/multi_pkg_workspace_zephyr` and
`zephyr_self_pkg/sibling`.

## Why it matters

A user who reaches for the flag the help offers gets a refusal that names
`src/`, which the flag was meant to replace. It is also why GitHub #5362's
west fixtures could not be fixed by passing `--base-paths`. That fix
restructured the fixtures into a `src/` layout instead.

## Scope

About 100 sites in `nros-cli-core` join `"src"` onto the workspace root
(`git grep -c 'join("src")' -- packages/cli/nros-cli-core/src`: `build.rs` 20,
`ws.rs` 17, `check_workspace.rs` 14, `configure_stamp.rs` 11,
`entity_census.rs` 11, ...). The fix is one source-root set
(`ws::source_roots`, which the provider search already builds) passed to every
package lookup, not a per-site patch. That is design-sized, so it is filed for
later rather than folded into the lane fix.

## Acceptance

- `nros configure --base-paths .` at a root with packages and no `src/`
  configures its images.
- Run in a bringup with `--base-paths ..`, sibling `<depend>`s and a sibling
  `entry` resolve.
- A gate holds the package lookups to one source-root set, so a new
  `join("src")` site cannot reopen this.

## Resolution

Fixed in three parts, each based on main after the previous one landed:

- **One resolver.** `ws::source_roots` is the one list of source roots, and
  `ws::package_roots(workspace, base_paths, home)` reads it for a caller's
  layout. Sync's layout check (`sync_layout`), the image stage's `<depend>`
  resolution and its `entry` lookup go through it, and configure forwards
  `--base-paths` to the image stage.
- **The class sweep.** Every other lookup of a workspace package or bringup
  that joined `src` onto the root (build's closures and hand-written entry,
  sync's bringup edition, `nros fix`, board facts, provider overrides, the
  metadata probe, materialize, the model gate, `Workspace::discover`,
  `probe_deps`, `nros new`) now asks the resolver. The remaining gaps closed
  with it: configure's ament decision scans the base paths; census take,
  materialize, the image adapter and the implicit configure take the flag;
  the configure stamp records it for readers that run no configure;
  `generated_outputs` finds a hand-written entry where the build does; and
  materialize refuses a `--base-paths` set that would hide the entry it
  writes. Issue 3140's deferred Cargo walks share the build-output predicate.
- **The gate.** `just check workspace-source-root-lookups` (GL-0050) refuses
  a `src` spelling in non-test Rust under `packages/cli` unless it carries
  `// source-root: <class>` from a closed list (writes, package-src,
  workspace-recognition, resolver-home, interface-search-path, build-output,
  message); a lookup routes through the resolver instead.

The interface search path the CLI hands to CMake and west still names one
root; that is an environment contract other build roads read, and is issue
3141.
