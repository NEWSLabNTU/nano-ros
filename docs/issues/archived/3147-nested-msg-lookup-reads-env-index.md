---
id: 3147
title: "cargo-nano-ros resolves nested message types through a process-wide index built from the environment, so a nested type from a workspace package gets no size bound"
status: migrated
type: bug
severity: medium
area: [cli, codegen, sizing]
related: [issue-3141, issue-3146, issue-2404]
found: 2026-12-07
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5793
---

## What happens

`cargo_nano_ros::shared_interface_index` (`packages/cli/cargo-nano-ros/src/lib.rs`,
about line 116) is a process-wide `OnceLock` filled by
`load_index_with_fallback`, which reads `NROS_INTERFACE_SEARCH_PATH` from the
process environment, then the ament index, then the bundled `interfaces/`
tree. `nested_msg_lookup` resolves every nested type through it, for both the
C and the C++ generation paths.

Most callers run in the `nros` codegen subprocess, whose environment is the
merged search path CMake forwards, so the index is right there. But
`nros-cli-core`'s message-bound seed (`message_bound_knobs.rs`, about line
1089) calls `generate_cpp_from_package_xml` IN PROCESS, handing it the
project's computed `interface_search_path`. That path finds the packages
being generated, but the nested-type lookup still reads the environment
index. `nros configure` never exports the variable, so a nested type
defined in one of the workspace's own message packages reads as unresolved,
and the seed prices the message with no bound for it, whatever the workspace
holds.

Issue 2404 fixed the same shape one level up: the seed's closure resolver
read the environment, and was given the search path as an argument. Issue
3146 made only configure's edge read the variable from the environment
inside `nros-cli-core`, and its guard covers that crate alone, which is why
it did not catch this site.

## Direction

- Build the nested-type index from the caller's search path
  (`config.interface_search_path`) when one is given, cached per search path
  rather than once per process; the environment form stays for the codegen
  subprocess, where the environment IS the merged path.
- Widen issue 3146's guard ("only the edge reads NROS_INTERFACE_SEARCH_PATH
  from the environment") to every crate that can read the variable, with a
  planted case in cargo-nano-ros, so the guard's reach matches its rule.

## Acceptance

- The message-bound seed of a workspace whose message nests a type from
  another of its own message packages bounds that type.
- The widened guard fails on a planted environment read in cargo-nano-ros.
