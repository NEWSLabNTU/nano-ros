---
id: 3075
title: "A `[[fixture]]` row that links XRCE but states no `rmw` sits in the zenoh lane"
status: resolved
type: bug
severity: medium
area: [testing, build, ci]
related: [issue-0482, issue-2978]
found: 2026-12-02
resolved: 2026-12-02
---

## What happens

`row_coord()` in `scripts/build/fixtures-manifest.py` gives a `[[fixture]]`
row without `rmw` the coordinate `(platform, lang, "zenoh")`. The coordinate
is what a lane-scoped fixture BUILD selects on, so a row whose image links a
different backend is built by the wrong lane and skipped by its own.

Measured on 2026-12-02 in a worktree at the issue 2978 follow-up:

- `scripts/build/fixtures-build.sh linux rust xrce` built none of the
  `stress-xrce` rows (`grep -c stress-xrce` on its log: 0).
- `cargo nextest run --test large_msg -E 'test(/xrce/)'` then failed 7 of 14
  cells with `[UNMET PRECONDITION] fixture not built: xrce-stress-test` (5)
  and `xrce-stress-test (large-buf)` (2), each in about 0.13 s.
- `fixtures-build.sh linux rust zenoh` built them (`stress-xrce` 68 s,
  `large-msg-xrce` 68 s), and the same run passed 14 of 14.

So an XRCE-narrowed lane reports seven XRCE cells red for a reason that has
nothing to do with XRCE, and a zenoh-narrowed lane pays for three XRCE
images it never runs.

## The class: every `[[fixture]]` row without `rmw`

`[[workspace_fixture]]` rows all state `rmw` (523 of 523), and
`[[compile_check_fixture]]` rows have no RMW axis. The class is the
`[[fixture]]` table: 23 of its 60 rows state no `rmw`. What each one
actually links was read from its `Cargo.toml` / `system.toml` / `prj.conf`
at main b489f2b76b:

| Row (`dir`, or `id` where it has one) | Links | Coordinate today | Right? |
| --- | --- | --- | --- |
| `nros-bench/stress-xrce` | `nros-rmw-xrce` | linux,rust,zenoh | **no** |
| `nros-bench/stress-xrce` + `NROS_XRCE_BUFFER_BYTES=8192` | `nros-rmw-xrce` | linux,rust,zenoh | **no** |
| `nros-bench/large-msg-xrce` (consumer: `tests/xrce.rs`) | `nros-rmw-xrce` | linux,rust,zenoh | **no** |
| `qos-override-pubsub` | `nros-rmw-zenoh` | linux,rust,zenoh | yes, by default |
| `nros-tests/bins/declarative-safety-listener` | `nros-rmw-zenoh` | linux,rust,zenoh | yes, by default |
| `nros-tests/bins/ros2-string-interop` | `nros-rmw-zenoh` | linux,rust,zenoh | yes, by default |
| `nros-tests/bins/param-chatter-talker` | `nros-rmw-zenoh` | linux,rust,zenoh | yes, by default |
| `log-arena-probe` | `system.toml` `rmw = "zenoh"` | linux,rust,zenoh | yes, by default |
| `nros-tests/bins/safety-chatter-talker` | `nros-rmw-zenoh` | linux,rust,zenoh | yes, by default |
| `nros-tests/bins/header-chatter-talker` | `nros-rmw-zenoh` | linux,rust,zenoh | yes, by default |
| `nros-tests/bins/safety-chatter-listener` | `nros-rmw-zenoh` | linux,rust,zenoh | yes, by default |
| `contract-monitor` | `nros-rmw-zenoh` | linux,rust,zenoh | yes, by default |
| `monitor-capacity` | `nros-rmw-zenoh` | linux,rust,zenoh | yes, by default |
| `nros-bench/stress-zenoh` (both rows) | `nros-rmw-zenoh` | linux,rust,zenoh | yes, by default |
| `nros-bench/executor-fairness` | `nros-rmw-zenoh` | linux,rust,zenoh | yes, by default |
| `examples/mps2-an385-baremetal/rust/listener` | `system.toml` `rmw = "zenoh"` | baremetal,rust,zenoh | yes, by default |
| `nros-tests/bins/logging-smoke-zephyr-native-sim` | `prj.conf` `NROS_RMW_ZENOH=y` | zephyr,rust,zenoh | yes, by default |
| `qemu-smoltcp-bridge` | no backend | baremetal,rust,zenoh | no backend to name |
| `nros-tests/bins/cdr-roundtrip-qemu` | no backend | baremetal,rust,zenoh | no backend to name |
| `nros-tests/bins/lan9118-qemu` | no backend | baremetal,rust,zenoh | no backend to name |
| `nros-tests/bins/logging-smoke-mps2-baremetal` | no backend | baremetal,rust,zenoh | no backend to name |
| `nros-bench/wcet-cycles-qemu` | no backend | baremetal,rust,zenoh | no backend to name |

No row links Cyclone without stating it. Three rows are wrong. Fifteen are
right only because zenoh is the default. Five link no backend at all, and
the zenoh coordinate is an accident of the default for them too.

The field's own documentation in `examples/fixtures.toml` already states the
rule ("naming a DIFFERENT backend and omitting it puts the row in the wrong
lane"). Nothing checks it, so it holds only as far as whoever added the row
read that line.

## Proposed fix (as filed)

1. State `rmw = "xrce"` on the three XRCE rows. That is the defect.
2. A gate, on the fast line, that refuses a `[[fixture]]` row whose image
   links a backend other than the one its coordinate names. It must READ
   the link, not the row's name or dir (a `-xrce` suffix is a convention,
   not a fact). The backend comes from the resolved dependency graph of the
   row's build (`cargo metadata` of the leaf: which `nros-rmw-*` crate is
   reached, under the row's features and env), and for cmake/west rows from
   the `NROS_RMW` / `CONFIG_NROS_RMW_*` the build resolves. If any part of
   that cannot be read offline, the gate reports it as NOT VERIFIED (the
   `nros_check_skip` ledger), never as OK.
3. Decide whether a row may still omit `rmw` at all. Two options:
   - make `rmw` required, which turns the 15 rows that are right by default
     into stated facts; or
   - keep the default for zenoh rows, and let the gate carry the rule.

   The five backend-free rows need a coordinate value meaning "no backend",
   or an explicit exemption with a reason. Giving them `zenoh` states
   something false. Pick that word with the matrix cross-check
   (`matrix_fixture_coverage.rs`), which matches cells on the same
   coordinate.

Acceptance: `fixtures-build.sh linux rust xrce` builds both `stress-xrce`
rows and `large-msg-xrce`, and `large_msg` XRCE runs 14 of 14 after building
only that lane. The gate refuses a mutation that drops `rmw = "xrce"` from
one of those three rows.

## Resolution

- The three rows state `rmw = "xrce"`. A linux/rust/xrce fixture coordinate
  already existed, so `matrix_fixture_coverage` models them with no new cell
  (12 of 12 pass).
- The two `stress-xrce` test locators select
  `FixtureVariant::platform_rmw(Rmw::Xrce)` in the same commit. A `plain()`
  selector names `rmw = ""`, and with the rows restated every XRCE stress cell
  failed closed (`no [[fixture]] row ... with Selector { rmw: "" ... }`) until
  it moved.
- `just check fixture-row-rmw` (fast line,
  `scripts/check/check-fixture-row-rmw.py`) reads the inputs a row's build
  takes its backend from: the leaf's dependency edges into
  `packages/rmw/<backend>/`, its `system.toml` image `rmw` (`image` or
  `west_image`), and a west leaf's `CONFIG_NROS_RMW_*`. A cmake row and every
  C / C++ row passes `rmw` as `NROS_RMW`, so a stated coordinate there is the
  build's input. What it cannot read is NOT VERIFIED. A full `cargo metadata`
  resolve was rejected as the input: it failed for 6 of 7 sampled rows in a
  provisioned worktree and wrote a `Cargo.lock` into the leaf.
- Question 3, both halves: `rmw` stays optional with the zenoh default, and
  the five backend-free rows keep it with no new word and no exemption list.
  A word such as `none` is an unmapped coordinate to `matrix_fixture_coverage`
  (its `rmw_from_str` knows three backends); requiring `rmw` would make those
  rows state a backend they do not link. The gate passes them because they
  link nothing to disagree with.

Measured on the fix: the gate passes all 60 rows and, on the manifest from
before it, reports exactly the three. `fixtures-build.sh linux rust xrce`
builds both `stress-xrce` rows and `large-msg-xrce`; with the
`large-msg-probe-xrce` workspace row built as well, `large_msg` XRCE runs 12 of
12 and `xrce::test_xrce_large_message_publish` passes.
