---
id: 3054
title: "The `nros new` role templates state different timers in C, C++ and Rust, so one contract cannot describe all three"
status: resolved
type: bug
severity: medium
area: [cli, scaffold, census]
related: []
found: 2026-11-30
resolved: 2026-11-30
resolved_in: "fix/flash-monitor-batch"
---

## What happens

The book's tutorial probes for C and C++ fail at the census step of the
another-target chapter. That chapter has one contract for its workspace, and
the contract is written for the Rust nodes:

```text
error missing-in-contract action_client_node timer 500ms
error missing-in-contract action_server_node timer 20ms
error period-mismatch client_node timer issue_call   (code 500 ms; contract `rate: 1Hz` declares 1000 ms)
```

The role templates (`packages/cli/cargo-nano-ros/templates/roles/`) had
drifted between languages:

| role | Rust | C component | C++ component |
| --- | --- | --- | --- |
| client | 1 s timer | 500 ms | 500 ms |
| action server | no timer | 20 ms | 500 ms |
| action client | no timer | 500 ms | 500 ms |

Nothing compared the templates across languages, so the drift went
unnoticed.

A fourth red in the same run (`param-phantom sensor_node param period_ms`) is
the chapter's own C/C++ code. It reads `period_ms` without declaring it, so
it is a book fix and is not covered here.

## Fix

- **Clients:** both run on a 1 s timer, matching the Rust client and the
  chapter's `rate: 1Hz`.
- **Action servers:** both run on a 500 ms timer.
- **Action clients:** both run on a 1 s timer.
- **The component-only action timers stay, deliberately.** The rclc and
  nros-cpp components do their action work from a timer tick, because the
  executor offers them no other periodic hook. The Rust declarative node does
  that work in its tick callback, which creates no timer entity. The periods
  are the same in both languages, so a contract needs one row for C and C++.
- **The class.**
  `node_role::tests::every_language_states_the_same_entities_and_periods`
  reads every role's Rust node, C and C++ components, and C and C++
  executables.
  - **Entities:** it asserts that all five shapes create the same ones.
  - **Timer periods:** it asserts that the components run the Rust node's
    timers, plus the stated component-only action timer, and that the two
    executables agree with each other.
  - **Mutation check:** changing one template's period turns it red.

The in-tree workspace examples these templates were copied from
(`examples/workspaces/{c,cpp}`) keep their own periods. Each has its own
contract and fixture rows, and those are consistent.
