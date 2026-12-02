---
id: 3077
title: "Dropping a host image's census opt-in leaves the old sizing descriptor in place"
status: resolved
type: bug
severity: low
area: [sizing, build, cli]
related: [issue-2433, issue-2904]
found: 2026-12-02
resolved: 2026-12-03
resolved_in: \"fix/3077-retire-stale-sizing-descriptor\"
---

## What happens

The host census opt-in (`[system] entities = "census"`, PR #5231) sizes a
host image's owned entry from its census. With the opt-in on, the configure
writes `<build>/nros/sizing/<entry>.toml`. When the line is removed and the
image rebuilt, that file survives unchanged. It still states the census
numbers, while the program is rebuilt with the defaults.

Measured on 142 with `packages/testing/nros-tests/bins/ament-census-port` (PR
#5232):

| | opt-in on | opt-in removed, rebuilt |
| --- | --- | --- |
| generated root calls `nros_record_owned_entity_facts` | yes | no (root rewritten) |
| `cmake --build` re-configures | — | yes (`-- Configuring done`) |
| `nros/sizing/census_port_fanout.toml` | written, `callback_slots` 15 | **unchanged**, mtime from the opt-in build, still 15 |
| nros-node `MAX_CBS` | 15 | 4 (default) |

`scripts/check-ament-census-sizing.sh` reports it as a mismatch: "nros-node
built MAX_CBS = 4, the descriptor states 15".

## The missing edge

The opt-in is not missing as a configure input. Removing it changes the
generated cmake root. `nros build` skips its own `cmake -S -B` ("cmake
configure up to date"), but `cmake --build` sees the root move and
re-configures. The configure does run.

What is missing is retirement. The descriptor is written and replaced only by
its producers: `nros_sizing_descriptor_from_model` (the entry road) and
`nros_sizing_descriptor_from_leaf` (reached here through
`nros_record_owned_entity_facts`). An owned entry without the opt-in has no
model and no census call, so the configure reaches neither producer. Nothing
else deletes `<build>/nros/sizing/<entry>.toml`, so a file from an earlier
shape outlives the configure that no longer produces it.

That breaks RFC-0100's rule that a stale descriptor is deleted whichever
shape wrote it. The rule is enforced inside each writer, so it holds only
when some writer runs.

## Impact

- The compiled image is right: cargo was not handed the stale file, and
  `MAX_CBS` went back to 4.
- What lies are the readers of the descriptor: `nros dev image sizing-descriptor`,
  `nros dev image facts` consumers, and the sizing check script. They report
  census-sized pools the image does not have, which is the dangerous direction
  for anyone sizing a buffer from it.
- Toggling the opt-in is rare, so severity is low. The same shape applies to
  any owned entry whose configure stops reaching a producer: a dropped
  `[[component]] entities = "census"` row, or a removed `managed_nodes`
  declaration on the declared-only host road.

## Fix direction

Make retirement a property of the configure, not of a writer. A configure
that plans no descriptor for an entry deletes `<build>/nros/sizing/<entry>.toml`
(the cmake root knows the entry name in both arms). A regression test should
toggle the opt-in off on a built tree and assert the file is gone.

## Resolution

Retirement is now the configure's, by entry name. The generated cmake root
(`builder/cmake_root.rs`) records every owned entry its images build
(`owned_entries`). For each one that no sizing arm covers (neither the census
arm nor the declared-only arm), it calls the new
`nros_sizing_descriptor_retire(ENTRY <pkg>)` (cmake/NanoRosSizingRetire.cmake),
which deletes `<build>/nros/sizing/<pkg>.toml` and says so. It names exactly
the entries this configure owns, so it never touches a descriptor another road
wrote into a shared build dir.

Measured on `examples/linux/c/lifecycle-pair` (owned entry on the host,
declared-only arm). `nros build linux` with `[lifecycle] managed_nodes = 2`
wrote `nros/sizing/c_lifecycle_pair.toml`. With the line removed, the same
build printed `removed the sizing descriptor of c_lifecycle_pair` and the file
was gone. The census opt-in's shape goes through the same arm decision.
