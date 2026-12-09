---
id: 3154
title: "On the nros12 SDK, building an owned test entry on a census host stops at \"zenoh-pico source not provisioned\" until the sources are fetched by hand"
status: resolved
resolved: 2026-12-09
resolved_in: "issue 3109 (#5491) for the reported case; #5721 for images that take their board from [image_defaults] under nros setup --workspace"
type: bug
severity: medium
area: [setup, sdk, census, cli]
related: [3109, 3110, 2882]
found: 2026-12-07
reporter: "the safety island's session (asi 175)"
---
## What happened

The safety island moved its `nano-ros` line to 0.6.0-nros12 and ran its CI
with the release CLI from that SDK (run 47759610489, all three lanes green).
On the way, building an owned test entry on a census host failed with
`zenoh-pico source not provisioned`. An installed SDK tree has no zenoh-pico,
mbedtls or Cyclone DDS sources unless something asks for them. The island
got past it with

```bash
nros setup --source zenoh-pico mbedtls
```

which the error did not name.

## What main already has

Both remedies the report asks to choose between landed on `main` on
2026-12-04, after the nros12 cut, so the nros12 SDK has neither:

- issue 3109: `nros setup --workspace` plans the census host's board and RMW
  whenever an image is a cross image (`census_host_plan`), so the install
  provides zenoh-pico;
- issue 3110: a refusal reachable from an installed SDK names
  `nros setup --source <name>` first, and the submodule only as the checkout
  alternative.

So the decision is taken: the install provides the sources, and the error
names the command for whatever the plan still misses.

## What is still open

Whether main covers the island's exact case. `census_host_plan` keys on the
workspace's IMAGES (`[image.*]` boards whose platform is not `posix`). Two
things are unchecked:

1. an owned test entry, which is not an `[image.*]`, may reach the census
   build without any image making the workspace "take a census";
2. the report also names Cyclone DDS and mbedtls. The census host pair is
   `linux` with zenoh, so mbedtls comes in only if zenoh-pico's plan pulls
   it, and Cyclone only if the entry picks it.

## What closes this

The island's census build of an owned test entry runs from a fresh install of
the first release carrying 3109/3110 (nros13), with no `nros setup --source`
by hand. If it still refuses, the planner learns the test entries, and the
refusal names the exact `nros setup --source` line.

## Resolution (2026-12-09)

**The island's own failure is issue 3109's.** Asked after the fix below was
written, the reporter confirmed that their test-entry images state `board`
directly (`[image.freertos-posix] board = "freertos-posix"` and the like, each
with its own `entry`), that their CI never ran `nros setup --workspace`, and
that the failure was the census host build, which links zenoh whatever the
image's RMW. That is what issue 3109 fixed (after the nros12 cut, so nros13
carries it). A nightly cut after 3109 passes for them with
`nros setup <board> --rmw <rmw>` plus `nros setup linux --rmw zenoh` and no
`--source`. mbedtls was never needed: it was copied from an earlier fetch
list, and nothing on the island links it.

**The adjacent gap #5721 closes.** An owned test entry is an image,
`[image.<id>] entry = "<pkg>"` (RFC-0071 D19), and the shape every in-tree
linux bringup uses states only the entry and puts `board` (often `rmw` too)
in `[image_defaults]`. `nros setup --workspace`'s `deploy_targets` read `board`
and `rmw` off each `[image.*]` raw and never folded `[image_defaults]`, so such
a workspace planned nothing, issue 3109's `census_host_plan` never fired, and
the census build would have stopped at the same `zenoh-pico source not
provisioned`. The planner now reads images through the constructor
`nros build` uses (`build::image_set` + `plan::all_images`); a schema-refused
system.toml is a named problem, not a skipped workspace; and the board walk
uses the packages `nros build` discovers. A test plans a workspace whose only
image is an owned test entry under `[image_defaults] board = "freertos-posix"`
and asserts the census host's plan carries zenoh-pico; dropping the fold fails
it.

On sources: the linux census host takes mbedtls from pkg-config (the vendored
source is read only under `link-tls`), so the census needs zenoh-pico alone;
the plan still fetches mbedtls because `[rmw.zenoh]` lists it.

**What confirms it:** the island's install check against the nros13
candidate, run with no `nros setup --source`.
