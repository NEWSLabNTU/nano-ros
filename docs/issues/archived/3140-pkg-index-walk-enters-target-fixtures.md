---
id: 3140
title: "`build_pkg_index` walks into `target-fixtures/`, so a cargo dir vanishing mid-walk fails `nros::main!` — and the error hides the io cause"
status: resolved
resolved: 2026-12-06
type: bug
severity: low
area: [cli, build]
related: [issue-3121]
found: 2026-12-06
---

## What happens

A bare-metal fixture build failed one row in `nros::main!`, with no cause
beyond the workspace root:

```text
   Compiling baremetal_listener_serial_entry v0.0.0 (.../examples/workspaces/rust/build/bare-metal-zenoh/baremetal_listener_serial_entry)
error: nros::main!: build_pkg_index: walk workspace root `<worktree>/examples/workspaces/rust`
  --> src/main.rs:36:14
   |
36 |     launch = "pubsub_bringup:listener.launch.xml",
   |              ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
error: could not compile `baremetal_listener_serial_entry` (bin "baremetal_listener_serial_entry") due to 1 previous error
     row-time: workspace-rust-baremetal-listener-serial 129s
```

Seen in `just build qemu` on PR #5580's head merged onto main
`b976e1cd34` (a PR that touches no Rust). The row was
`workspace-rust-baremetal-listener-serial`, whose command is:

```sh
cd examples/workspaces/rust
nros build pubsub_bringup:baremetal_listener_serial --workspace . --offline -- \
    --profile nros-relwithdebinfo --target-dir target-fixtures/baremetal-listener-serial
```

**It does not reproduce solo.** That exact command, run twice on main
`99eb765b95` in a fresh worktree with that worktree's CLI, exited 0 both
times. The same row also built in two other full `just build qemu` runs the
same day (main `a7aace07ce`, and #5576 merged onto main).

## Why (from reading the code; the race has not been reproduced on demand)

`packages/cli/nros-pkg-index/src/lib.rs`, `build_pkg_index` (line 212), walks
the WHOLE workspace root with `walkdir`, looking for `package.xml`. The filter
prunes `SKIP_DIRS` (line 85: `target`, `build`, `.git`, `.cargo`,
`node_modules`, `__pycache__`, `.claude`) and any name starting `build-`
(line 231) — but **not `target-fixtures/`**, where the fixture build puts each
row's cargo target dir (`--target-dir target-fixtures/<row>`).

Then (line 242–244):

```rust
for entry in walker.filter_entry(filter) {
    let entry = entry
        .wrap_err_with(|| format!("walk workspace root `{}`", workspace_root.display()))?;
```

any walk error is fatal — including `ENOENT` for a directory that existed when
its parent was read and is gone by the time it is opened, which is exactly what
cargo's temporary and incremental directories do.

In the failing run, **12 rows of `examples/workspaces/rust` built
concurrently** (`row-time:` lines for `baremetal-{listener,talker}{,-rtic}`,
`-listener-serial`, `-talker-serial`, `-talker-xrce-serial`,
`-action-{server,client}-rtic`, `-levels-rtic`,
`-service-{server,client}-rtic`, finishing between 123 s and 173 s), each
writing its own `target-fixtures/<row>/`. Each row's `nros::main!` expansion
walks the same root while the others build under it.

Two defects, one shape:

1. **Reach.** The walk enters build output it can never find a package in.
   Besides the race, that is a large tree walked on every macro expansion.
2. **Diagnosis.** `wrap_err_with` adds the root as context, and the proc-macro
   prints only the outermost message, so the `walkdir::Error` (path + io kind)
   that names the vanished directory never reaches the user. The message reads
   like a bad workspace root, not a race.

## Where it gets fixed

Issue 3121's work (wtf) is changing this same lookup — the package / entry
search that reads `<ws>/src` and the workspace root — so the fix belongs there
rather than as a second edit to the same walk:

- prune `target-*` dirs (or, better, honour the ignore markers / derive "build
  output" from one rule rather than a name list that already missed one), and
- report the `walkdir::Error`'s path and io kind in the message (or tolerate a
  `NotFound` for an entry below the root, which is benign for a discovery walk).

Acceptance: a concurrent `just build qemu` of the rust workspace rows cannot
fail in `build_pkg_index`, and a forced walk error names the path that failed.

## Resolution

Fixed in `nros-pkg-index`:

- **One predicate for build output.** `nros_pkg_index::is_build_output_dir`
  (exact `target`, `build`, `generated`, `metadata`, `node_modules`, and the
  `target-` / `build-` prefixes) moved down from `nros-cli-core`, which now
  re-exports it, into the leaf crate every package walk can reach. The package
  index walk and the provider scan's prune both ask it, so `target-fixtures/`
  is no longer walked by either. Neither kept its own exact-name list.
- **An entry that vanishes mid-walk is skipped.** A walk error whose io kind is
  `NotFound` below the root, and a `package.xml` gone between the walk and its
  read, are treated as absent: what is not there holds no package. A missing
  root is still an error.
- **The io cause is in the message.** Any other walk error now reads
  "walk workspace root `<root>` at `<path>`: <io error>", so a caller that
  prints only the top line still says what failed.

Tests in `nros-pkg-index`: a directory created and one removed by a hook
during the walk (sorted, so the removal lands after the parent listed it)
leaves the walk green with the packages still there; a missing root is still
an error; a `target-fixtures/` tree holding a duplicate `package.xml` is not
walked; and the predicate's names. Each was checked to fail with its part of
the fix reverted.

Package walks still outside the predicate, because they look for a Cargo crate
or Rust sources, and a directory named `metadata` or `generated` can be source
there (`packages/rmw/metadata` is a crate): `builder/discover.rs`
`cargo_packages_by_walk`, `builder/knob_roads.rs`, `builder/owned_defines.rs`,
`builder/paths.rs`, `cmd/board_examples.rs`, `cmd/board_facts.rs` and
`cmd/build.rs` `find_package_named`. They are part of the source-root sweep
that follows.
