---
id: 3130
title: "The census host build sizes its tables at the crate defaults, so a component declaring more than 32 parameters cannot construct and the census fails"
status: resolved
type: bug
severity: high
area: [cli, census, params, cmake]
related: [issue-2235, issue-2640, issue-1969, issue-2901]
found: 2026-12-05
resolved: 2026-12-05
resolved_in: "GitHub #5569 (11afbd2283)"
---

## What happens

Building a cross image takes the census of its host sibling in a census HOST
build (`NROS_LEAF_CENSUS_HOST`). Since PR #5509 (issue 2235, `d42552e859`),
that build names no sizing descriptor to cargo
(`nros_sizing_descriptor_cargo_env` returns early), so that one runtime can be
shared across takes. The descriptor was what carried the image's derived
`[params] max_parameters` into the host runtime, so the runtime now takes the
crate default: a 32-slot parameter store.

The safety island's controller declares 150 parameters. Its census stops at
the 33rd declaration, and the cross image cannot be built:

```text
[ERROR] node "node index 0": parameter "enable_smooth_stop" not declared: the parameter store is full (32 slots, all nodes). Its launch/YAML value is not applied.
nros build: `controller_bringup:freertos-posix`: could not take its census (census run of .../linux_entry exited exit status: 250 and wrote nothing ...)
```

On the last good pin (`f9328488ab`, ASI run 47500986362) the same census host
printed `parameter store: 151 slots ... carved from the executor backing` and
recorded 188 parameters.

## Evidence

- ASI run 47532397506 (nano-ros at PR #5558's head): fails on all three
  lanes (FVP, AN536, FreeRTOS POSIX) at the census.
- ASI control run 47533968863 (nano-ros main `45ecb45e2a`, without #5558):
  fails the same way. So the regression is on main, between `f9328488ab` and
  `45ecb45e2a`, and #5509 is the commit that stopped naming the descriptor.
- #5509's measurement covered four `examples/templates` leaves, all declaring
  fewer than 32 parameters, so their censuses came out identical with and
  without the descriptor. Its gate checked the same leaves.

## Cause

#5509 holds that the census host build is "sizing-insensitive": it counts
registrations, so crate defaults are enough. That holds for a buffer that only
sizes, but not for a table whose overflow REFUSES a registration. Such a table
stops the constructor the census exists to run. The metadata probe met the
same thing twice and floors its own build (issue 1969: executor callbacks;
issue 2640: parameter slots). The census host build had no floor.

## Fix

The census host build carries the probe's construction floor as environment,
from one list (`metadata_probe_cmake::construction_capacity_env`, reached via
`entity_census::census_host_env`) used by both the probe and the census host.
The floor values are constants, so every census host build keeps one shared
cargo key, as #5509 intended.

The sweep, over every capacity a census host build could be stopped by:

| capacity | knob | refuses? | was carried by the descriptor? | verdict |
| --- | --- | --- | --- | --- |
| parameter slots | `NROS_PARAMS_MAX_PARAMETERS` | yes, `StorageFull` | yes | floor 1024 (the probe's) |
| parameter name bytes | `NROS_PARAMS_MAX_NAME_BYTES` | yes, `NameTooLong` | yes | floor 256 |
| executor callbacks | `NROS_EXECUTOR_MAX_CBS` | yes, `ExecutorFull` | no (the cmake entity carrier) | floor 64 (the probe's) |
| class instances | `NROS_RUNTIME_MAX_CLASS_INSTANCES` | yes, store full | yes (`[image] class_instances`) | floor 16 |
| cell entities per kind | `NROS_RUNTIME_MAX_CELL_ENTITIES` | yes, names the knob | yes (`[image] cell_entities`) | floor 64 |
| string/array value lengths | `NROS_DECLARED_MAX_*_LEN` | yes | no: a separate cmake carrier that still reaches the census build | unchanged |
| per-endpoint receive regions, wire bounds | descriptor `[[endpoint]]`, `[types]` | no, they size buffers | yes | default: the census exits before it receives anything |
| sched-task executor sizes | descriptor `sched_tasks` | no | yes | default: with no rows each task keeps the image's size |
| RMW pools (zenoh, XRCE, TL publishers, queryables) | `NROS_ZENOH_MAX_*`, XRCE endpoint rows | yes on a transport | yes (XRCE) | n/a: a census runs on the recording backend, which has no transport pools |

The probe's key gains the three new floors, so every probe sidecar is
re-probed once after this change.

Not in scope, and unchanged: executor monitors (`NROS_EXECUTOR_MAX_MONITORS`)
and shutdown callbacks, which no descriptor ever carried.

## Test

- `entity_census::tests::every_census_host_build_carries_one_constant_construction_floor`:
  two leaves with different components get the floor and the same
  environment and shared cargo root.
- `workspace-probe-seeds-census` row and
  `tests/probe_seeds_workspace.rs::the_census_host_build_holds_every_declared_parameter`:
  a FreeRTOS POSIX image whose census host runs two 41-parameter components.
  The bringup gains a `system.contract.yaml` (one timer per node), because a
  model with no contract takes no census.

Measured on host 175, `nros build seeds_bringup:freertos_posix` in
`probe_seeds_ws`:

- with the floor: `entity-census linux_entry: 2 node(s) ... 82 parameter(s)`,
  41 per node, build exit 0;
- negative control, the floor removed from `census_host_env` only:
  `node /seeds_c: parameter server not started: it asks for max_params = 41,
  and the image's parameter store holds 32 (all nodes)`, census exit 250,
  `could not take its census`, build exit 2.

## Resolution

Fixed by GitHub #5569 (`11afbd2283`), as the Fix section above describes: the
census host build carries the probe's construction floor from one list,
`census_host_env`. Checked against main (`227b1068b5`), not the PR:
`census_host_env` is there, and
`entity_census::tests::every_census_host_build_carries_one_constant_construction_floor`
passes. The fixture-backed test
`probe_seeds_workspace::the_census_host_build_holds_every_declared_parameter`
is on main; its measurement is the PR's (above), not re-run here.
