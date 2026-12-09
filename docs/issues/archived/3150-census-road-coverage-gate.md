---
id: 3150
title: "No gate checks that every build road gives an image a sizing descriptor stating its declared counts; proposed gate `census-road-coverage`"
status: migrated
type: tech-debt
severity: medium
area: [sizing, build, testing]
related: [issue-1378, issue-1407]
found: 2026-12-07
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5794
---
## Seen

GL-0160 ("Every image is censused through the one census, whatever its
language or road") is a convention with no gate. Its record shows how each
past miss went:

- A model road stated one node for an image that registers three (issue 1407).
- A standalone leaf failed on a budget it never received (issue 1378).
- On 2026-12-05, one road stopped passing the descriptor to the census host
  build. The parameter store fell back to its 32-slot default and refused
  real declarations. PR #5569 fixed it.

Each time, the build succeeded. A runtime test or a downstream CI run found
the problem. Nothing checks, road by road, that an image gets a descriptor and
that the descriptor states what the image declares.

## Proposed gate: `census-road-coverage`

For every road in `scripts/nros-build-wiring.py`'s map (today Cargo, CMake
and West), and for each language the road builds (Rust, C, C++), take one
image. It must produce `<build>/nros/sizing/<entry>.toml`, read through
`nros-sizing-descriptor`, and for each entity count the image declares it
must do one of two things:

- state it, equal to the count the image declares; or
- refuse it, with a reason that names an issue.

The gate fails when:

- a road and language pair has no producer and no named refusal;
- a stated count differs from the declared count;
- a refusal names no issue.

The pairs come from the map and the `Driver` enum, never from a list written
in the gate, so a new road without coverage fails instead of being missed
(`check-build-wiring-roads` already ties `ROADS` to the enum).

## Current state, per road

Read from the build-wiring map, RFC-0100 (D4, "D4 revised" and D12) and
`scripts/check/check-knob-single-reader.py`. Nothing was rebuilt to write
this.

| Road | Producer (RFC-0100 "D4 revised") | Rust | C | C++ |
| --- | --- | --- | --- | --- |
| Cargo, single-package leaf | leaf, `write_for_leaf`, at `nros configure` | stated | (not this road) | (not this road) |
| Cargo, workspace image | model, `write_for_model`, at `nros build` stage 4 | stated | (not this road) | (not this road) |
| CMake, entry with a bringup | model, at `nano_ros_entry()` configure | (a Rust package in a mixed workspace) | stated | stated |
| CMake, standalone leaf | declaration, `--from-leaf`, via `nros_record_leaf_entity_facts` | (none) | producer present, no in-tree image found | producer present, no in-tree image found |
| Census host build (`[system] entities = "census"`, RFC-0120 D4) | the image's own program, run on the host | (none) | stated (PR #5569 measured the C case) | not measured |
| CMake, multi-entry configure | model over a list, the shared runtime descriptor (D12) | (none) | stated | stated |
| West | model, at `nano_ros_entry()` configure (issue 1407) | not measured | stated | stated |

Notes on the table:

- **Remaining carriers.** The only `NROS_DECLARED_*` carriers still KEPT in
  `check-knob-single-reader` are the four board capacities
  (`MAX_STRING_VALUE_LEN`, `MAX_ARRAY_LEN`, `MAX_STRING_ARRAY_LEN`,
  `MAX_BYTE_ARRAY_LEN`). RFC-0100 D1 keeps them out of the descriptor by
  design, so they are not entity counts and the gate does not ask about them.
- **Per-field refusals.** These still occur where a closure registered no
  bound table, or where no current probe sidecar matches an in-place
  subscription (issue 1594). Both name their reason, which the gate accepts.
- **Standalone leaf.** The twelve NuttX C/C++ leaves this producer was
  written for are now component images on the model road (each bringup has a
  `[[component]]` row and no `entities` list). I found no tracked
  `system.toml` that still authors a leaf entity list. The gate either finds
  an image for this road or shows that it has no users left; in that case,
  RFC-0100 and the map should say the road is retired.
- **West with Rust.** zephyr-lang-rust builds its own cargo command. Whether
  that image's descriptor states the counts is not recorded anywhere I could
  find. The gate's first run answers it.
- **Census host build.** It is the path PR #5569 fixed. The gate should
  include it explicitly: the descriptor the census host build reads is the
  one that went missing.

## Images that already exist as fixture rows

No new builds are needed. Each pair below already has a row in
`examples/fixtures.toml`.

| Road | Rust | C | C++ |
| --- | --- | --- | --- |
| Cargo leaf | `native-rust-talker` | (none) | (none) |
| Cargo workspace / CMake model | `workspace-rust-native` | `workspace-c-native` | `workspace-cpp-native` |
| CMake, mixed workspace (Rust package inside CMake) | `workspace-mixed-native` | `workspace-mixed-native` | `workspace-mixed-native` |
| CMake, linux leaf with a bringup | (none) | `linux-c-zenoh-talker` | `linux-cpp-zenoh-talker` |
| Model road on NuttX | `nuttx-rust-zenoh-talker` | `nuttx-c-zenoh-talker` | `nuttx-cpp-zenoh-talker` |
| Census host build | (none) | `workspace-probe-seeds-census`; West: `zephyr-cortex-m-c-idle-wake-zenoh` | (none) |
| CMake, standalone leaf | (none) | none found | none found |
| West | `zephyr-rust-talker-zenoh` | `zephyr-c-talker-zenoh` | `zephyr-cpp-talker-zenoh` |

Other census images that could serve:
- `west_owned_entry_census_flat` and `west_owned_entry_census_nested` cover
  the West census, and either could stand in for the West C row.
- `packages/testing/nros-tests/bins/ament-census-port` is a Linux census image
  (a ported ament package, `entities = "census"`). It has no fixture row: it is
  built by `scripts/check-ament-census-sizing.sh`.

No C++ census host image was found. That pair needs a row before the gate can
pass, unless it is refused with a named issue.

## Fix

1. Write the gate as a test over built fixtures, in the lane that builds them.
   It reads each row's descriptor and its declared counts. The declared side
   comes from the image's own census or plan, never from a number written in
   the test.
2. Derive the road and language pairs from `nros-build-wiring.py --json` and
   the `Driver` enum. A pair with no row fails, naming the pair.
3. Change GL-0160's `gate:` from `convention` to `census-road-coverage`, and
   drop its "Proposed gate" item.

## Notes (2026-12-09): the gate, before its first run on built images

Both halves are written. Nothing was built to write them.

- **Static half**: `just check census-road-coverage`
  (`scripts/check-census-road-coverage.py`). The roads are `ROADS` in
  `scripts/nros-build-wiring.py`, and each road now states the `languages` it
  builds there, following `driver_for`. The gate reads
  `config/census-road-coverage.toml` against those pairs, in both
  directions. Each pair needs an `[[image]]` row or a `[[refusal]]` that names
  an open issue. Each row must exist in `examples/fixtures.toml` and be built
  on the pair's road and in its language. The row's road follows
  `driver_for`'s three arms, and the gate checks that those arms are still in
  `plan.rs`. Today the 7 pairs are covered by 14 rows and need no refusal.
- **Runtime half**: `nros-tests`' `census_road_coverage`. It covers each row
  in the run's lane and builds nothing. It reads the descriptor through
  `nros-sizing-descriptor`. For a row with a bringup, it finds the descriptor
  with `nros image show --derived`. For a standalone leaf, it uses the one
  file under the leaf's build dir. Each `[image]` entity count must be stated
  or refused with a reason that names an issue. A count that is absent fails.
  A stated count must equal what the image declares:
  - a host image: the census its built program writes when run with
    `$NROS_CENSUS_OUT`, every count;
  - a standalone leaf: the census its configure read, every count;
  - a cross image, which cannot run here: the nodes its plan starts
    (`nros image show --nodes`).

  The parameter and lifecycle services the entry registers for every node are
  not counted as declared. The test uses the census reader's own rule, by
  interface package (`is_infra_interface` in `entity_census.rs`).
- **First run, 2026-12-09, linux lane (7 rows built).** Five rows were
  checked and all agreed: `native-rust-talker`, `workspace-rust-native`,
  `workspace-mixed-native`, `workspace-c-native` and `workspace-cpp-native`.
  Each compared node, subscription, timer, service and action counts with the
  program's census. A census has no guard-condition array, so that count is
  held to stated only. When the declared node count of `workspace-c-native`
  was made one too high, the test failed.
- **Host images that run their own entry package are not covering images.**
  `linux-c-zenoh-talker` and `linux-cpp-zenoh-talker` are host images whose
  bringup declares no component. Such an image is the census's producer and
  is sized only by what its bringup declares (issue 2904). Its build wrote no
  `nros/sizing/linux_entry.toml`, though `nros image show --derived` names
  that path, and it took no census. Its `nros/entity_inventory.cmake` is
  still the placeholder ("no entity inventory composed yet"). Both rows are
  out of the table, and the CMake C and C++ pairs stay covered by the
  workspace rows. Whether a host image of this kind should get a descriptor
  is open.
- **The standalone CMake leaf road still has users.** `fixtures-manifest.py
  census-leaves` lists 8 C++ port templates (4 FreeRTOS, 4 Zephyr). Each
  states no `entities`, so RFC-0120 D4 counts it by its census through
  `--from-leaf`. `freertos-cpp-port-ament-workspace` is the CMake row in the
  table. The road is not retired. These leaves are also the C++ census host
  builds the table above did not find. No C standalone leaf was found, and the
  C pair is covered by model-road rows.
- GL-0160 is in draft PR #5693, not on main. Whichever of that PR and this
  change lands second sets its `gate:` to `census-road-coverage` and drops
  its "Proposed gate" item. It also changes the recipe's `# guideline:` line
  from `none` to `GL-0160`.
