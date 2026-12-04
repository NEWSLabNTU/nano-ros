---
id: 3109
title: "An installed SDK cannot take the census of a cyclonedds-only workspace: the host census build links zenoh, which `nros setup --workspace` never planned"
status: resolved
resolved: 2026-12-04
resolved_in: "`nros setup --workspace` plans the census host's board and RMW whenever an image is a cross image"
type: bug
severity: high
area: [setup, sdk, census, cli]
related: [issue-2137, issue-1419]
found: 2026-12-04
---

## What happens

Reported by the NXP 175 session on the ASI workspace, with the
`nightly-2026-12-03` SDK (`3106e89f96`) installed by `install.sh` into a fresh
`NROS_HOME`:

```console
$ cd actuation_module        # 27452b4; every image is cyclonedds
$ nros setup --workspace .
$ nros build unit_test_bringup:freertos-posix
...
panicked at nros-zpico-build/src/runner.rs:2018:
zenoh-pico source not provisioned at
$NROS_HOME/sdk/nros/nightly-2026-12-03/share/nano-ros/packages/rmw/zenoh/zpico-sys/zenoh-pico
```

The panic comes from inside the census build's configure. `nros setup
--source zenoh-pico` works around it.

## Cause

`nros build` takes the census of every cross image (a board whose platform
is not `posix`) by building the image's program for the host and running it
in census mode. That host build configures with `-DNROS_LEAF_BOARD=linux` and
no `NROS_RMW`, so unless the leaf picks a backend it gets the root
`CMakeLists.txt` default, `zenoh`, and links zpico-sys. The census run never
uses that transport (it swaps in the recording backend), but the build still
needs zenoh-pico's source.

A checkout always has that source, as a submodule. An installed SDK fetches
sources only when a plan asks for them, and `nros setup --workspace` planned
only the images' own (board, RMW) pairs. A workspace whose every image is
cyclonedds therefore never planned zenoh-pico.

## Fix

The census host is stated once, in `entity_census.rs`: `CENSUS_HOST_BOARD`
(`linux`) and `CENSUS_HOST_RMW` (`zenoh`). A unit test holds the second to the
root CMakeLists default, which is what a leaf without its own choice gets.
`nros setup --workspace` adds that pair to its plan when any image is a cross
image and the pair is not already planned (`setup::census_host_plan`). The
zenoh router check still runs only over the images' own RMWs, so a
cyclonedds workspace is not told it needs `rmw_zenohd`.

The configure was deliberately left without `-DNROS_RMW`. Forcing it would
override a leaf whose own CMakeLists caches a different backend, changing
what such a leaf's census links today.

A workspace whose every leaf picks its own backend now fetches zenoh-pico it
does not use. That is one small source fetch, against a build that cannot
start.

## Evidence

- `setup::tests::a_cross_image_plans_the_census_host`: the ASI shape (a
  `freertos-posix` image on cyclonedds) plans `("linux", "zenoh")`, whose
  packages include `zenoh-pico`; a host-only cyclonedds workspace plans
  nothing extra; a workspace that already plans the host on zenoh adds no
  duplicate.
- `entity_census::tests::census_host_rmw_is_the_root_default`.

Not measured here: the ASI workspace itself on an installed SDK. That needs
the next nightly built from this change.
