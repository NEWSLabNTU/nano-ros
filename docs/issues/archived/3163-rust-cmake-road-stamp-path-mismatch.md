---
id: 3163
title: "A Rust row built on the cmake road is stamped under its build dir, but the staleness check looks under target/, so tier 2 nightly never reaches a cell"
status: resolved
type: bug
severity: high
area: [build, testing, threadx]
related: []
found: 2026-12-09
---

## Seen

Tier 2 nightly (pairwise cover) never runs a cell. `just ci matrix-nightly`
stops in its lane gate about 2 minutes in:

```
ERROR: 6 workspace fixture(s) are missing or stale:
  threadx-riscv64-rust-cyclonedds-talker (missing examples/rv-virt-threadx/rust/talker/target/.nros-workspace-fixture.threadx-riscv64-rust-cyclonedds-talker.inputsig)
  ... listener, service-server, service-client, action-server, action-client (same shape)
```

The same six rows failed in two consecutive runs: run-matrix 48068636267 (main
`cffca7e61a`) and 48001059811 (main `7f69fab59b`). The build step
(`just build tier2-nightly`) reported success both times. The stage log
`threadx_riscv64.log` shows all six rows built, for example
`built: examples/rv-virt-threadx/rust/listener/build/threadx-riscv64-cyclonedds-rv-virt-threadx-.../cmake/pkg/rv_virt_threadx_listener (owned entry)`,
with row times of 806 to 1244 s. This is not a flake: every nightly ends red
with no verdict.

## Why it fails

The builder and the staleness check pick the stamp directory by different
keys:

- `scripts/build/workspace-fixtures-build.sh` keys on the ROAD. A row with
  `road = cargo` stamps under `${target_dir:-target}`; any other road stamps
  under `$build_subdir`. The road comes from `nros_ws_row_road "$lang"
  "$builder"`.
- `scripts/test/workspace-fixture-stale.sh` (reached from
  `scripts/check-fixtures-stale.sh`) keys on the LANGUAGE. It looks under
  `${target_dir:-target}` for `lang = rust`, and under `$build_subdir`
  otherwise.

The six rows have `lang = "rust"` and `builder = "cmake"` in
`examples/fixtures.toml`. So the builder writes
`<dir>/<build_subdir>/.nros-workspace-fixture.<id>.inputsig` and the check
demands `<dir>/target/.nros-workspace-fixture.<id>.inputsig`. The check can
never be satisfied, however often the rows are rebuilt.

The two used to agree because, until recently, every Rust row went through
cargo.

## Fix direction

Compute the stamp directory in ONE place and use it from both scripts. Key it
on the road, because the road decides where the build output goes. A shared
helper beside `nros_ws_row_road` would do. Add a regression check: for every
`fixtures.toml` workspace row, the builder's stamp path and the checker's
stamp path must be equal. A Rust-on-cmake row is the case that catches it.

## Suspect commits

- `67fbe12c77` (2026-12-01) refactor(phase-531 W7): the nine remaining
  example leaves become one-package workspaces. This moved the
  `examples/rv-virt-threadx/rust/*` leaves onto the cmake owned-entry road.
- `fcd3ffb324` (2026-11-12) fix(scripts): a workspace row with no authored
  builder takes its road from its language. This is where the builder began
  keying on the road while the checker kept keying on the language.

## Resolution (2026-12-09)

Both scripts now find the stamp through one helper, `nros_ws_row_stamp_dir` in
`scripts/lib/fixture-road.sh`, keyed on the road through `nros_ws_row_road`:
cargo means the row's `target_dir` (default `target`), cmake means its
`build_subdir`. `workspace-fixtures-build.sh` writes the stamp there and
`workspace-fixture-stale.sh` reads it there; the stale script now reads the
record's 15th column, `builder`, which it used to drop.

`check-workspace-fixture-road` (the fast line) now also:

- holds the stamp dir to `row_artifact_root` for every manifest row (487 rows
  with `list-workspaces --for-probe`), which is where the test-side resolver
  reads it;
- checks a road x language table of 9 cases;
- refuses either script if it stops calling the helper;
- self-tests that a language-keyed reader, the defect's shape, is reported.

Measured: the old language rule disagreed with the road on exactly seven rows,
the six `threadx-riscv64-rust-cyclonedds-*` rows and
`threadx-riscv64-rust-zenoh-talker`. Changing the helper back to the language
rule fails the gate. Fed this checkout's record for
`threadx-riscv64-rust-cyclonedds-talker`, the stale script now looks in the
row's cmake build dir, not `target/`. The tier-2 nightly's first run after
the merge is the end-to-end check.

