---
id: 3030
title: "The host metadata probe builds a C++ node with its device-only vendor libraries, so a node that links one by bare name cannot be synced"
status: open
type: bug
severity: medium
area: [build, tooling]
related: [rfc-0144, phase-589]
found: 2026-11-29
---

## What happens

RFC-0144's case is a C++ node on `linux-aarch64-musl` that links a SoC
vendor's shared libraries, named only in its own CMake. Its common form is a
bare name:

```cmake
target_link_libraries(my_node_my_node_component PUBLIC ss_mpi svp_acl)
```

The library exists only in the device's sysroot. `nros build` locates that
sysroot (`[sources] sysroot-linux-aarch64-musl`) and hands it to the
device configure. Before that, though, `nros configure` runs the source-metadata
probe, which builds the node FOR THE HOST to read its census. The host link
cannot find the vendor's library, the probe fails, and so does the build:

```
sync: source metadata — probe FAILED for dctalker_node::dctalker_node:
/usr/bin/ld: cannot find -lvendor: No such file or directory
Error: 1 metadata probe(s) failed, so their components have no source
metadata and would be built on default sizes
```

Measured on 175 (2026-11-29) with a stand-in sysroot holding one
`libvendor.so` under `usr/lib`. The same node with the line guarded by
`if(CMAKE_CROSSCOMPILING)` probes, builds for the device, and its ELF needs
`libvendor.so`.

## Why it matters

Every RFC-0144 image links a vendor library, so none of them can be synced
without each node hiding its own link from the probe. That guard is a
workaround a user would have to discover, and it is also wrong: a node whose
census code calls into the vendor library cannot be probed on the host at
all.

## Possible directions (not decided)

- The probe states it is the probe (a CMake variable a node can test, such as
  `NROS_METADATA_PROBE`), and the docs say to guard device-only libraries
  with it.
- The probe links its host build with unresolved symbols allowed for
  libraries it cannot find, since it never runs the vendor code it links.
- The probe runs the node cross, under qemu-user, against the sysroot: the
  device build, measured, at the cost of a second cross build per sync.

The choice belongs with the probe's owner and RFC-0144's W8.f acceptance.
