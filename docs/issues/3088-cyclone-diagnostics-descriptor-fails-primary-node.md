---
id: 3088
title: "A Cyclone Zephyr image with contract monitors panics at boot: the `/diagnostics` publisher has no `DiagnosticArray` descriptor, and its failure fails the first node"
status: open
type: bug
severity: high
area: [rmw-cyclonedds, zephyr, contract]
related: [issue-1635, issue-1676]
found: 2026-12-02
---

## What happens

A Zephyr image on Cyclone DDS that arms contract monitors stops at boot when it
registers its first node. Seen on the RTSS safety island's `native_sim` image
(cmake/west road, `rmw = "cyclonedds"`, a contract with three executor levels):

```text
nros: scheduler core=0 levels=3 backing=336
<err> nros: nros_cpp_node_create: node mrm_comfortable_stop_operator could not be created
<err> nros: NodeError::Transport(Unsupported): transport error: operation not supported by this backend
<err> nros: setup of sched task `derived-mrm_comfortable_stop_operator` failed at node `mrm_comfortable_stop_operator` (rc=-16)
nros: level 2 (`derived-mrm_comfortable_stop_operator`) setup failed (rc=-16): failing the boot
<err> os: >>> ZEPHYR FATAL ERROR 4: Kernel panic on CPU 0
```

Reproduced on main b5f9db091a with a CLI built from that commit. The island
(simple-autoware-safety-island e9c1098) was built with the island repo's own
`zephyr-build` recipe and run with
`./build-zephyr/zephyr/zephyr.exe --stop_at=20`. The same output came from the
island's pin 7b81934ce6.

## The trigger

- Cyclone DDS, with
- contract monitors armed (the `/diagnostics` reporter), on
- a cmake or west image that links no `diagnostic_msgs` Cyclone descriptor.

`node_interfaces` is not part of it. The image fails the same way with
`node_interfaces = "none"` and with the stock node interfaces.

## The call path (main c6369fa3bf)

1. `packages/api/nros/src/contract.rs:322` `arm_reporter`. The monitors are
   armed before any node exists, so line 342 hands the open to the executor:
   `executor.open_on_primary_node(open_reporter, ctx, domain_id)`.
2. `packages/core/nros-node/src/executor/node_record.rs:549`. `build()` of the
   first node runs `run_primary_node_hook()` (`executor/spin.rs:3592`). On an
   error it clears the node table and returns that error.
3. `contract.rs:364` `open_reporter` calls `DiagSink::create` (`contract.rs:68`),
   which calls `Executor::create_executor_publisher` (`executor/spin.rs:3628`)
   for `/diagnostics`, `diagnostic_msgs/msg/DiagnosticArray`.
4. `packages/rmw/cyclonedds/nros-rmw-cyclonedds/src/publisher.cpp:141`.
   `find_descriptor("diagnostic_msgs::msg::dds_::DiagnosticArray_")` returns
   null, so the publisher returns `NROS_RMW_RET_UNSUPPORTED` (line 143). That
   becomes `NodeError::Transport(Unsupported)`.
5. `nros_cpp_node_create` reports the node as not created
   (`packages/api/nros-cpp/src/lib.rs`, `report_entity_refusal`). The level's
   setup fails and the boot panics.

## Evidence

- A gdb `dprintf` on `nros_rmw_cyclonedds::find_descriptor` in the failing
  run. The last lookups before the failure are:

  ```text
  find_descriptor(rmw_dds_common::msg::dds_::ParticipantEntitiesInfo_)
  find_descriptor(diagnostic_msgs::msg::dds_::DiagnosticArray_)
  find_descriptor(diagnostic_msgs::msg::dds_::DiagnosticArray_)
  ```

- `nm zephyr.exe | grep _desc$` lists the image's descriptors: the Autoware,
  `geometry_msgs`, `builtin_interfaces` and DDS built-in types. It lists no
  `diagnostic_msgs_msg_dds__DiagnosticArray__desc`. This holds for both the
  7b81934ce6 image and the main image. Nothing on this road generates that
  descriptor unless the application itself links `diagnostic_msgs`.

## Regression point

70f4c056a6, `feat(phase-554 W3): the reporter and remaps live on declared
nodes (slice B)`, 2026-11-16.

Before slice B (for example 3c2e8cf685, the island's previous pin),
`arm_reporter` created the reporter at once. When `DiagSink::create` failed, it
logged "contract monitors installed, but the /diagnostics publisher could not
be created (...); violations stay in the log only" and the image kept running.
Slice B defers the open to the primary node's registration, and a failure
there fails the registration. The same missing descriptor that used to cost
only the `/diagnostics` topic now stops the boot.

This was read from the code at 3c2e8cf685; that pin was not built.

## Fix options

- **(a) The class fix.** On the cmake and west roads, a Cyclone image that arms
  contract monitors gets the `diagnostic_msgs/DiagnosticArray` descriptor
  generated and linked, as the cargo road's type registration would. Failing
  that, the configure refuses the image and names the missing type, so the
  build says it rather than the boot.
- **(b) The containment.** When the deferred reporter open fails with
  `Transport(Unsupported)`, treat it as the eager path did: log it, keep the
  violations in the log, and register the node. At least, the error should
  name `/diagnostics` and the missing type rather than the node. The node
  itself was never the problem.

(a) makes `/diagnostics` work. (b) makes a missing descriptor stop costing the
image its boot. Neither depends on the other.
