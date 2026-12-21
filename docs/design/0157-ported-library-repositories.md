---
rfc: 0157
title: "Ported ROS libraries live in one repository per upstream repository"
status: Draft
since: 2026-12
last-reviewed: 2026-12
tracked-by: ["#7336"]
supersedes: []
superseded-by: null
---

# RFC-0157 — Ported library repositories

**Status:** Draft

## Summary

[RFC-0156](0156-ported-ros-libraries.md) fixes the shape of a ported ROS library:
carried upstream files pinned by hash, authored replacements only where upstream needs
what nano-ros lacks, and a `Find<pkg>.cmake` so `find_package(<pkg>)` works. This RFC
moves those libraries out of `packages/api/nros-<pkg>/`. Each goes into a repository in
the `nano-ros-project` organization, one repository per UPSTREAM repository and named
after it: the `geometry2` ports (`tf2`, `tf2_geometry_msgs`, `tf2_eigen`) together,
`angles`, and `cpp_polyfills` (`tl_expected`).

nano-ros consumes each repository at a pinned tag through the source rows it already
provisions from (`nros-sdk-index.toml`, the store, `nros setup`). A user's rosup or
colcon workspace reaches the same tags through a `.repos` file each nano-ros release
publishes and tests. The check that a port still behaves like upstream (the
upstream-parity gate) moves with the code. nano-ros keeps the checks only a consumer can
make.

The move happens after the nros13 release. nros13 ships the in-tree ports, and the
repositories are created in January 2027, after the organization move (#7334).

## Motivation / problem

- **A port's cadence is the distro's, not nano-ros's.** RFC-0156 D4 ties a ported
  library's version to the ROS distro nano-ros interoperates with. Upstream moves on its
  own schedule, which is unrelated to how often nano-ros changes. In-tree, every port
  bump is a nano-ros pull request through a merge queue sized for a 20-submodule
  embedded tree.
- **Parity needs a ROS install the nano-ros lanes do not carry.** The upstream-parity
  gate (`ported-upstream-parity`) builds a port's runtime test unchanged against the
  distro's own package. nano-ros's images carry `ros:humble-ros-base`, which holds
  `tf2`, `tf2_geometry_msgs` and `tf2_eigen` but not `angles` or `tl_expected`. So those
  two have been checked against upstream only by hand, and have no running gate (#7333).
  A port repository's CI installs exactly what its own packages need.
- **Upstream's release unit is the repository.** `geometry2` releases `tf2`,
  `tf2_eigen` and `tf2_geometry_msgs` together at one version (0.25.24 in Humble), so a
  distro bump moves all three at once. One port repository per upstream repository makes
  that one bump. One repository per package would split it three ways.

## Design

**D1 — Repository map.** One repository per upstream repository, with upstream's
repository name, under `nano-ros-project`. Each is a GitHub fork of its upstream
repository, and its patch branch is named after the distro (D10).

| Repository | Upstream repository (rosdistro humble) | Packages | Today |
|---|---|---|---|
| `nano-ros-project/geometry2` | `ros2/geometry2` | `tf2`, `tf2_geometry_msgs`, `tf2_eigen` | `packages/api/nros-tf2`, `nros-tf2-geometry-msgs`, `nros-tf2-eigen` |
| `nano-ros-project/angles` | `ros/angles` | `angles` | `packages/api/nros-angles` |
| `nano-ros-project/cpp_polyfills` | `PickNikRobotics/cpp_polyfills` | `tl_expected` | `packages/api/nros-tl-expected` |

A later port joins the repository of its upstream repository: `tf2_ros`, when it is
ported, goes into `geometry2`. A new upstream repository gets a new port repository.

Out of scope:
- **Eigen.** It is carried whole as an untouched upstream submodule, not ported
  (RFC-0156 D2, D9), so it has no port repository and stays where D9 put it.
- **`generate_parameter_library`.** A codegen backend inside the nano-ros CLI
  (RFC-0156 D8).
- **`diagnostic_updater`.** A nano-ros implementation with no carried upstream files,
  alongside nano-ros's rclcpp surface.

**D2 — Layout inside a port repository.** Upstream's package directories at upstream's
paths (`tf2/`, `tf2_geometry_msgs/`, `tf2_eigen/`), so a diff against upstream reads
path for path. Each package directory holds:

- its headers: carried and authored, under RFC-0156 D2 and D3 unchanged;
- its `UPSTREAM.toml` (RFC-0156 D2), unchanged;
- a `package.xml`;
- an ament-shaped `CMakeLists.txt` that defines the header-only INTERFACE target and
  installs a `<pkg>Config.cmake` exporting `<pkg>::<pkg>`.

The `package.xml` and `CMakeLists.txt` are what let colcon and rosup build the
repository as ordinary ROS packages.

Only the ported SUBSET is on the patch line, as RFC-0156 D2 carries a subset. A ported
package's `include/` holds exactly the headers its `UPSTREAM.toml` lists, carried or
authored, and the install list is that same set. The directory is held to it, not only
the install list, because nano-ros reads a port from its store copy and puts that
`include/` on a consumer's include path: an unported upstream header left there would
resolve, and the include would fail later on a target instead of failing to resolve.
Upstream headers the port does not carry are removed on the patch line and stay on
upstream's tags for diffing. The port's manifest check refuses a file under a ported
package's `include/` that the manifest does not list.

The tests move with the package: the runtime test, the freestanding probe, the
upstream call-site headers and the message stand-ins (under `test/` in the package).

The audience is nano-ros users only. ROS's package layout is kept so colcon and rosup
find the packages, but a plain ROS user not on nano-ros is not a supported consumer.
No guarantee beyond RFC-0156's is added. In particular, a port still refuses where
RFC-0156 D9 refuses Eigen, and still needs nano-ros's message packages.

**D3 — Version and tag scheme.** A release tag is `<upstream-version>-nros.<n>`, for
example `0.25.24-nros.1`. `<upstream-version>` is the version of the distro release whose
files are carried (RFC-0156 D4). `<n>` counts nano-ros's own releases on top of that one
upstream version, and a distro bump resets it. History is linear and never rewritten:
the vendored-fork rules in CLAUDE.md apply. A tag names the exact commit nano-ros pins.

**D4 — How nano-ros consumes a port.** One row per port repository in
`nros-sdk-index.toml`, of the same shape as every other source:

```toml
[source.geometry2]
version  = "0.25.24-nros.1"
location = "store"
git = "https://github.com/nano-ros-project/geometry2.git"
ref = "<commit the tag names>"
```

- **Provisioning.** `nros setup --source geometry2` provisions it into the store.
  `just setup-worktree` and a gate lane's `sources` claim provision the rows the gates
  read.
- **Resolution.** `_nros_ported_library` resolves the package directory with
  `nros_locate_source(<out> geometry2)` (cmake/NanoRosLocate.cmake), the ladder every
  store source already goes through. It never builds a path by hand. With no located
  tree it fails naming the `nros setup` command, as the in-tree module fails naming the
  missing directory today.
- **`Find<pkg>.cmake`.** Stays in nano-ros. It is what makes `find_package(<pkg>)` reach
  the port when nano-ros's CMake package is on the path, and it is how nano-ros attaches
  the message packages a port's headers include (RFC-0156 D6).
- **Submodule.** A developer working on a port may also check it out as a submodule.
  When one is present, `check-source-refs` holds the gitlink and the row's `ref` to one
  commit, as it does for every vendored fork.

**D5 — How a user's workspace consumes a port (rosup and colcon).** Each nano-ros release
publishes `nano-ros-ports.repos`, a `vcs`-format file naming each port repository at its
pinned tag. It is GENERATED from the D4 rows, never authored, so it cannot disagree with
what nano-ros was tested against.

- **rosup.** A rosup project adds the file as a source, by the URL of the release
  asset, so the user guide needs no download step:
  ```toml
  [[resolve.sources]]
  name     = "nano-ros-ports"
  repos    = "https://<the release's asset URL>/nano-ros-ports.repos"
  packages = ["tf2", "tf2_*", "angles", "tl_expected"]
  ```
  - `repos` also takes a local path. rosup caches a remote file for 24 hours
    (`rosup resolve --refresh` refreshes it at once), and with `--offline` it uses the
    cached copy.
  - `packages` scopes what the source may supply. The guide recommends it because,
    without it, a source supplies everything its repositories hold, so a port
    repository added in a later release could take over a package the user still
    gets from ROS. The list names this release's ports and grows with them; `tf2_*`
    already covers `tf2_ros` when it is ported into `geometry2`.
  - Then `tf2` resolves to the port ahead of the ament environment, rosdep and
    rosdistro, since registered sources come before all three in rosup's resolution
    order. `rosup resolve` prints each package it takes this way ("tf2 comes from
    nano-ros-ports, shadowing ros"), and `rosup.lock` records the repository and
    commit of each.
  - A ROS binary that depends on a shadowed package was built against the stock
    one. rosup rebuilds such a dependency from its rosdistro release, and warns
    for one already installed in the ament environment. The guide says so, since
    it is the cost of shadowing a package as widely used as `tf2`.
- **colcon.** Users run `vcs import < nano-ros-ports.repos`.

rosup is a supported front door. So the release workflow tests the file:
- it builds a fixture rosup project that names `tf2_eigen`, with the source declared as
  above;
- it asserts that `rosup.lock` records `tf2_eigen` with `repository = "nano-ros-ports"`
  and the `commit` the D4 row pins;
- it asserts that the project builds.

The fixture runs a rosup RELEASE pinned by version, never rosup's development branch,
so the test is reproducible and a rosup change reaches it as a deliberate bump:
`cargo install rosup --version 0.2.0 --locked`. 0.2.0 is the first release with the
scoped, URL-capable sources and the `repository` field in `rosup.lock`.

The user guide documents both routes.

**D6 — Upstream parity, per repository.** A port repository's CI runs each package's
runtime test twice:

1. against the port, in the repository;
2. unchanged against the distro's own package, in a `ros:<distro>-ros-base` image plus
   the apt packages that repository's packages need. `cpp_polyfills` installs
   `ros-humble-tl-expected`, `angles` installs `ros-humble-angles`.

This is nano-ros's `ported-upstream-parity` gate, moved:
- a committed CMake project reaches upstream with `find_package` +
  `ament_target_dependencies`;
- a compile line that reaches the port's own directory fails the job, since that run
  would check the port against itself.

It closes #7333 by construction: each repository's image carries its own upstream.

The freestanding probes (RFC-0156 D5) also run there. They need nano-ros's minimal C++
shims (`zephyr/cxx-compat`, the ThreadX board's `cxx-compat`), which live in nano-ros.
Port CI therefore pins a nano-ros RELEASE and reads the shims from it. The shims do not
get a repository of their own: two consumers do not justify a third repository. A
nano-ros release that changes a shim is followed by a pin bump in each port repository.

**D7 — What nano-ros keeps (consumer side).** nano-ros gates what only a consumer of the
pinned ports can check, against the pinned refs:
- **`find_package` resolution:** `cmake-ament-surface` cases 6b-6e: the target names,
  the include directories, the message packages carried once, and the refusals reached
  through Eigen.
- **The embedded compiles:** `eigen-embedded`'s `tf2_eigen` leg on the pinned
  arm-none-eabi-gcc.
- **A port in a real image:** a fixture nano-ros owns and its CI builds: a small node
  using `tf2` and `tf2_eigen`, with a `fixtures.toml` row, for one embedded board. No
  in-tree image uses a ported library today, so the fixture is new. It is never another
  project's lane (the L4 safety-island port, for one): nano-ros CI does not run that lane
  and cannot pin it.

A port-pin bump is a nano-ros pull request changing one D4 row, gated like any source
bump. The port repository's own CI has already answered parity for that tag.

**D8 — CI in a port repository.**
- **Runners:** GitHub-hosted only. A port repository needs no QEMU, no fixture and no
  embedded SDK, so no self-hosted runner.
- **Rules:** one required check aggregating the D6 jobs, and a ruleset requiring linear
  history and a pull request. No merge queue: the repositories are small enough that a
  hosted run takes minutes, and a queue's batching buys nothing at that rate.

**D9 — What moves out of nano-ros, and what stays.**

Moves to the port repositories:
- `packages/api/nros-{tf2,tf2-geometry-msgs,tf2-eigen,angles,tl-expected}`;
- their tests under `packages/api/nros-cpp/tests/compile/`: the `*_port_runtime.cpp`
  and `*_freestanding_probe.cpp` files, `tf2_upstream_call_sites.hpp`, the `tf2-msgs/`
  stand-ins and the `upstream-parity/` project;
- the `ported-upstream` (carried-hash) and `ported-upstream-parity` gates, which become
  each repository's CI;
- their `cpp-runtime` and freestanding blocks.

Stays in nano-ros:
- `_NrosPortedLibrary.cmake` and the `Find<pkg>.cmake` modules (D4);
- the cxx-compat shims (D6);
- Eigen (RFC-0156 D9);
- the consumer-side gates (D7);
- RFC-0156, whose D1, D6 and D7 this RFC amends: D1's location, D6's resolution through
  the store, and D7's acceptance split between the two repositories.

History: a port repository is a fork, so its history is UPSTREAM's (D10), which is
what a diff against upstream needs. The port's own history in nano-ros is not copied in.
Each package enters the patch branch as one import commit naming the nano-ros commit it
was taken from, and `UPSTREAM.toml` records the provenance of every carried file as
before.

**D10 — Each port repository is a fork of its upstream repository.** Created with
GitHub's fork, not as a new repository, so GitHub knows the relationship: a pull request
to upstream opens from it directly, and `compare` shows what the port changed.

- **Branches.** Upstream's branches are kept as upstream has them and are never
  committed to, so they mirror upstream. The patch line is `nros/<distro>`, for example
  `nros/humble`, branched from the upstream release tag whose files are carried (D3). It
  is the default branch, and the only branch the D3 tags and nano-ros's pins name. A
  distro bump starts a new `nros/<distro>` from that distro's release tag; the old one
  stays, for the nano-ros releases that pin it.
- **What is on the patch line.** Upstream's whole tree at that tag, plus nano-ros's
  changes as individual commits: the authored replacements (RFC-0156 D3), the
  `package.xml`/`CMakeLists.txt` changes D2 needs, and a `COLCON_IGNORE` in every
  package directory that is not ported (`tf2_ros` until it is, `tf2_py`, `test_tf2`,
  and the like), so `vcs import` plus `colcon build` builds only what nano-ros supports.
  `git diff <tag>..nros/<distro>` is then exactly the port. The patch commits are not
  squashed (the vendored-fork rules in CLAUDE.md).
- **Contributing upstream** is a separate line, as for every fork here: a topic branch
  from upstream's branch, opened as a pull request against upstream. It may differ in
  shape from the patch commit, and the patch line does not wait for it.
- **Access.** A `ports` team in the organization has write access to the port
  repositories; organization owners administer them. D8's ruleset applies to the patch
  branches.
- **Repositories** (D1's table): `geometry2` forks `ros2/geometry2`, `angles` forks
  `ros/angles`, and `cpp_polyfills` forks `PickNikRobotics/cpp_polyfills`. GitHub allows
  one fork of an upstream per organization, which one repository per upstream repository
  already is.

## Migration

The move happens after the nros13 release, which ships the in-tree ports. Each step is a
sub-issue of the tracking issue:

1. **Wait for the organization move** (#7334 steps 1-3), so the repositories are created
   at their final home.
2. **Create the three repositories** as forks (D10), with the `nros/<distro>` patch
   branch, D2's layout and D6/D8's CI. Each is green on its own before nano-ros reads
   it.
3. **Point nano-ros at them while the in-tree copies remain.**
   - Land the D4 rows and the `_nros_ported_library` change, which prefers the located
     store tree and falls back to the in-tree directory.
   - Run the D7 gates against the store copies.
   - Diff the store copies against the in-tree copies; they must be byte-identical.
4. **Publish and test `nano-ros-ports.repos`** (D5) in the release workflow and the user
   guide.
5. **Delete the in-tree copies and gates** (D9) in one pull request, after which a port
   change is a port-repository change plus a pin bump.

Steps 2-4 change nothing a user sees: the store copy is byte-identical to the in-tree one
it replaces, and a host that has not provisioned it still builds from the in-tree copy.
Step 5 removes that fallback, after which `nros setup` provisions the ports like any
other source.

## Alternatives considered

- **One repository per package.** It splits what upstream releases together, so one
  `geometry2` bump becomes three coordinated pin moves.
- **One `nano-ros-ports` monorepo.** It gives unrelated upstreams one cadence and one CI
  image: `angles` would wait on `geometry2`'s tests, and the image would carry every
  port's upstream.
- **Submodules only, no index row.** `nros setup` and the store cannot see a submodule,
  so an installed CLI with no checkout could not provision a port, and a rosup user would
  have no pinned list to resolve against.
- **Keep the ports in-tree.** This is the status quo. Parity for `angles` and
  `tl_expected` then needs both in nano-ros's own images (#7333), and every port bump
  stays a nano-ros merge-queue entry.
- **A separate repository for the cxx-compat shims.** Rejected for now (D6): two
  consumers, and the shims change rarely. Revisit if a third consumer appears.

## Open questions

None.

## Changelog

- 2026-12 — created. The user's rulings: the move happens after nros13; rosup is a
  supported front door; port CI pins a nano-ros release for the shims; the audience is
  nano-ros users only. D7's image gate is a nano-ros-owned fixture, never another
  project's lane.
- 2026-12 — D5 follows rosup's repository sources as implemented: `repos` takes the
  release asset's URL (cached 24 hours, usable with `--offline`); the guide
  recommends scoping the source with `packages`; and the release fixture asserts
  `tf2_eigen`'s repository and commit in `rosup.lock`, running a pinned rosup release
  (0.2.0, the first carrying these sources).
  It also states what shadowing a ROS package costs: rosup rebuilds the dependents
  that were built against the stock package.
- 2026-12 — D10: each port repository is a GitHub fork of its upstream repository (the
  user's ruling: the ports become standalone repositories in the organization). The
  patch line is `nros/<distro>`, upstream's branches mirror upstream, unported packages
  carry `COLCON_IGNORE`, and a `ports` team has write access. D1 names the fork, D9's
  history note and Migration step 2 follow: a repository is created by forking, not by
  extracting nano-ros's history. Timing is unchanged (after nros13).
- 2026-12 — D2: the patch line carries only the ported subset. A ported package's
  `include/` holds exactly its manifest's headers (the directory, not only the install
  list, since nano-ros reads the store copy's `include/` directly), and the port's
  manifest check refuses an unlisted file. geometry2 dropped 14 unported tf2 headers.
