---
id: 3150
title: "No gate checks that every build road gives an image a sizing descriptor stating its declared counts; proposed gate `census-road-coverage`"
status: open
type: tech-debt
severity: medium
area: [sizing, build, testing]
related: [issue-1378, issue-1407]
found: 2026-12-07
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
