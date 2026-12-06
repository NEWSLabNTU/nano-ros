---
id: 3001
title: "The live-peer host lane builds 97 workspace rows and its last green run used 39; the coordinate rule alone adds 47, of which 6 are used"
status: resolved
type: bug
severity: medium
area: [ci, testing, interop]
found: 2026-11-27
related: [2904, 1127]
resolved: 2026-11-28
resolved_in: "GitHub #4981 (83f8c6b46c)"
---

## What happens

Live-peer's host job builds only the workspace rows derived from the
recorded cells' tests (`check-interop-verdicts.py --list-passing --runner host
--host-workspace-fixtures`). Release blocker B16 capped that set at 100 rows,
because each row is a from-scratch build inside a 350-minute job. It is 97
today.

Recording the six lifecycle-pair cells, which pass live (issue 2904), would
take it to 116. Twelve of the 19 new rows come from the two XRCE cells and are
`workspace-{c,cpp}-native-{talker,listener,service-client,service-server,action-client,action-server}-xrce`.
`lifecycle_pair_interop` launches none of them.

## Measured

The evidence ledger of the last green live-peer run (45868139877, main
`52fcb58126`, artifact `live-peer-junit-host`) names every workspace row a
test resolved. Against the set derived from the same ledger:

| rule | derives | used |
| --- | --- | --- |
| a literal row id in the test or a helper | 14 | 14 |
| by coordinate: every Linux pair image of the cell's (lang, rmw) | 53 | 12 |
| a migrated leaf's directory, named | 36 | 19 |
| `linux_pair_image(...)` calls, named | 6 | 6 |
| **all** | **97** | **39** |

No resolved row was outside the derived set, so the lane is safe. It is
2.5 times larger than what it runs.

- **Coordinate rule:** 47 rows come from it alone, and 6 of those were used.
- **Leaf-name rule:** 30 rows come from it alone, and 13 were used.

## Why the coordinate rule is there

It stands in for the resolvers the name rule cannot read. The six used rows
it alone supplies are reached as:

- `linux_pair_image("c", case, FixtureRmw::Cyclonedds)` in `interop_e2e`.
  `_PAIR_CALL` accepts only an `Rmw::` path in the third argument, so a
  `FixtureRmw::` spelling falls through.
- `build_native_rust_example_rmw("action-client", "action-client", Rmw::Cyclonedds)`
  in `ros2_action_e2e`.
- rstest fixture arguments (`xrce_listener_binary`,
  `xrce_service_server_binary`, ...) in `xrce_ros2_interop`, defined in
  `nros_tests::fixtures`.

## What a fix needs

- Read those three resolver shapes by name, then retire the coordinate rule,
  as B16 already did for migrated leaves.
- A test that, for each recorded host test, the derived rows are a superset
  of the rows a committed evidence snapshot says it resolved, and that what
  each lifecycle-pair cell derives is exactly the six pair rows it launches.
- The ceiling then drops to what is used. Recording the lifecycle-pair cells
  adds 6 rows, not 19.

`--check-resolved` stays the backstop: a row a run resolves that was not
derived is refused after the run, never dropped silently.

## Fix (draft, held until after the nros12 dispatch)

`check-interop-verdicts.py`:

- The coordinate rule is gone. Pair images are derived only from resolver
  calls: `linux_pair_image(...)`, `build_native_<lang>_example_rmw(...)` and
  `build_example[_cmake]_rmw("linux/<lang>/<role>", ...)`. A qualified RMW path
  (`fixtures::Rmw::X`, `FixtureRmw::X`) and a trailing comma are accepted.
- The pair rule follows helpers transitively, as the leaf rule already did.
- The call graph is now call sites only: `name(` and not `.name(`, plus
  rstest `name: PathBuf` fixture parameters. It used every identifier, so
  helpers named `stop`, `create`, `value` or `main` linked every test to the
  whole fixture resolver.
- Whole-line comments are dropped before scanning, so an example directory
  named in a doc comment is not a resolve.

Against the evidence of three green runs (45868139877, 45820902343,
45753606904):

| | before | after |
| --- | --- | --- |
| rows derived | 97 | 58 |
| rows resolved that are derived | 39 of 39 | 39 of 39 |
| rows dropped | | 40, none of them resolved in any of the three runs |
| rows added | | 1, `workspace-c-native-talker-xrce`: `interop_e2e` calls `build_example_cmake_rmw("linux/c/talker", "c_talker", rmw)` with a variable RMW, which is a wildcard |
| each lifecycle-pair cell derives | 19 rows | its 6 rows |
| all 8 never-recorded cells recorded | 116 | 65 |

`--host-builds` (5) and `--host-compile-checks` (3) are unchanged.

The self-test now holds the derivation to
`.config/live-peer-resolved-rows.toml`: what each host test binary resolved in
those three runs. Every row must still be derived, per binary for a cell's
own test. Each lifecycle-pair cell must derive exactly its six rows. The
ceiling drops from 100 to 70.

Still to measure after it lands: the live-peer fixture step's time on its
first scheduled run.

## Resolution

Fixed by GitHub #4981 (`83f8c6b46c`, merged 2026-11-28), the change in the Fix
section above. The heading's "held until after the nros12 dispatch" and the
2026-12-05 Remaining line (removed here) were stale: no other PR carries this
fix. Checked against main (`227b1068b5`): `check-interop-verdicts.py
--self-test` passes, with `HOST_WORKSPACE_ROWS_CEILING = 70`.

The one item left to measure, the live-peer fixture step on its first
scheduled run, read from the runs' step times (`Build this shard's fixture
rows`, 4 shards):

| scheduled run | | longest shard | all shards |
| --- | --- | --- | --- |
| 45753606904, 2026-11-26 | before | 48.6 min | 166.2 min |
| 45938473951, 2026-11-27 | before | 48.6 min | 167.4 min |
| 46106246123, 2026-11-28 04:09Z | before (merge was 22:49Z) | 39.7 min | 121.5 min |
| 46223673526, 2026-11-29 | first after | 31.5 min | 104.5 min |
| 46351708137, 2026-11-30 | after | 34.0 min | 129.6 min |
| 46574394400, 2026-12-01 | after | 33.3 min | 125.2 min |

The 2026-11-28 run fell before the merge, so something else also moved the
time; this fix's share is not separated from it.
