---
id: 2528
title: "Which in-tree leaves commit their generated message tree, and does a committed tree over-assert the ROS edition?"
status: resolved
resolved: 2026-12-07
type: design-question
severity: low
area: [codegen, build]
related: [rfc-0067]
found: 2026-11-14
---

**Moved here from RFC-0067's open questions** when the RFC became Stable
(phase-555 W3, rule A1(a)): its decisions D1-D5 landed (phases 333, 335, 465),
and these two policy questions are what remained.

1. **Should every in-tree testing or bench leaf commit its `generated/` tree**,
   so it can build and commit a lock without a ROS host, or only the leaves that
   need offline reproducibility? A committed `generated/` is edition-pinned
   content in the tree; the alternative is a leaf that builds only after
   `nros configure`. Today the rule is the invariant `check-leaf-lockfiles`
   holds: a tracked lock requires no message deps or a committed `generated/`.
2. **Multi-edition.** A committed `generated/` is one ROS edition's field set.
   Cross-edition leaves pick an edition per build; confirm that the path-dep
   lock does not over-assert the edition.

## Resolution (2026-12-07)

Both questions are answered by measurement; neither needs a change.

**1. Which leaves commit `generated/`.** None. On main `f452b40a89`,
`git ls-tree -r origin/main | grep /generated/` lists only
`packages/interfaces/generated/humble/` (the six core `nros-` crates, the
named exception: core crates need them before any codegen runs). No testing,
bench or example leaf commits a `generated/` tree, and every tracked
`Cargo.lock` outside `packages/interfaces` belongs to a root with no message
dependency, which is what `just check leaf-lockfiles` holds. So the policy is
the invariant already in force: a leaf commits `generated/` only when it must
build and lock without a ROS host, and today none must. A leaf that builds
after `nros configure` commits neither.

**2. Does the committed tree over-assert the edition?** Not for any type both
editions carry. The core set was generated with the same CLI and the same
`just generate-interfaces` arguments twice, into scratch directories:

| edition | environment | `rcl_interfaces` package |
| --- | --- | --- |
| Humble | the `ros2` distrobox, Ubuntu 22.04, `/opt/ros/humble` | `ros-humble-rcl-interfaces` 1.2.3 |
| Jazzy | docker `ros:jazzy-ros-base`, Ubuntu 24.04, `/opt/ros/jazzy` | `ros-jazzy-rcl-interfaces` 2.0.4 |

- Every message and service source present in both trees is byte-identical,
  as is each type's entry in the size-bound record. The six `Cargo.toml`
  files differ only in `[package.metadata.nros] ament_version`, which no lock
  records.
- The lock cannot carry the edition: every generated crate is `0.0.0` with a
  path source and no checksum (`nros-rcl-interfaces` in the root
  `Cargo.lock`), so a Humble and a Jazzy build resolve the same lock.
- The only difference is additive: Jazzy's `rcl_interfaces` adds
  `msg/LoggerLevel`, `msg/SetLoggerLevelsResult`, `srv/GetLoggerLevels` and
  `srv/SetLoggerLevels` (13 messages and 8 services, against Humble's 11 and
  6). The committed Humble tree therefore lacks the logger-level types on a
  Jazzy build; it asserts nothing false about the types it has. Nothing in
  the runtime serves the logger-level services today. If it ever does, that
  is the point at which RFC-0067 section D5's second tree
  (`generated/jazzy/`) becomes necessary, and the packages/interfaces README
  already says so.

