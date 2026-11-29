---
id: 3042
title: "`nros setup <board>` never provisions ninja, which a C/C++ image's host builds need"
status: resolved
type: bug
severity: high
area: [cli, setup, cmake]
related: [1839, 3037, 2608]
found: 2026-11-30
resolved: 2026-11-30
resolved_in: "fix/census-host-tools"
---

## What happened

After issue 3037, `nros setup mps2-an385-freertos` installs Corrosion, but
`just probe tutorial-c` and `tutorial-cpp` on main 3263526148 (host 139)
stopped at `tutorial/run-a-talker.md:130`:

```text
this host cannot build it: missing `ninja` (for the host build of the image's
C and C++ nodes) (run: nros setup --tool ninja)
```

The book's install chapter installs no `ninja-build`, and nor does the
weekly probe image (`ubuntu-26.04`) or `ros:jazzy`. Only the Zephyr starters
apt-install it.

## Cause

Two halves of one class: the host builds of a C/C++ node (the entity
census's `cmake -G Ninja` build, and the metadata probe) need a set of host
tools, and that set was stated in one place only, the preflight
(`check_host_toolchain`). `nros setup` kept its own one-tool answer: issue
1839 added Corrosion for CMake-road boards, and issue 3037 extended it to West
boards. Ninja, the other store tool in the set, was never provisioned.

- Before 3037 only the census asked the preflight, and a census failure is
  judged by the bringup's `[census]` policy. The weekly run on 8e832439a6
  shows `tutorial-c`/`-cpp` green with three census refusals each at
  `another-target.md` (a degraded census), and no other track meeting it.
- 3037 made the metadata probe ask the same preflight before any C/C++
  probe. A failed probe has stopped `nros build` since issue 2608, so on main
  every C/C++ image on a host with no ninja refused at its first build.

The remedy the refusal printed did not work outside a contributor's shell.
`nros setup --tool ninja` installs the store's pinned ninja, but ninja has
no `front` link in `$NROS_HOME/bin`, and only `activate.sh` puts a store
`bin/` on `PATH` (`scripts/sdk-path-tools.txt`). The preflight asked `PATH`
alone, and the census ran ninja by bare name.

## Fix

- `preflight::HOST_BUILD_NEEDS` is the one declaration of what those host
  builds need: the host C and C++ compilers, cmake, the host Rust target,
  and the store tools ninja and Corrosion. The preflight checks exactly it.
- `nros setup <board>` provisions every store tool of the declaration
  (`road_build_tools`) for each board with any road for a C/C++ graph,
  CMake or West. The rule for which boards is unchanged from 3037.
- Ninja is found on `PATH` or as the store's pinned copy. When `PATH` has
  none, the census puts the store copy's directory on its cmake's `PATH`
  rather than passing `CMAKE_MAKE_PROGRAM`, a name a user's `cmake_args` may
  still set.

Tests: every shipped board with a C/C++ road plans a superset of the
declared store tools, and every other board plans none (it fails with setup
naming Corrosion alone: "linux lacks ninja"); ninja off `PATH` is satisfied by
the store's copy and refused, naming `nros setup --tool ninja`, without it.

Measured (175), with no `ninja` anywhere on `PATH`: a fresh C talker for
mps2-an385-freertos builds, and a clean census of the
`ament-census-port` leaf is taken, its cache naming the store's
`ninja/1.13.2/bin/ninja`. With a store lacking ninja (an `NROS_HOME`
symlink farm) the same build refuses with
`missing \`ninja\` ... (run: nros setup --tool ninja)`.

## nros12

0.6.0-nros12 has the census half only: the tutorial's `another-target.md`
step in C and C++ takes a degraded census on a host with no ninja. The
workaround the release owner records is the one measured there.
