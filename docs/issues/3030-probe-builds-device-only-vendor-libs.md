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
target_link_libraries(my_node_my_node_component PUBLIC vendor_media vendor_npu)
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

## Possible directions (decided: see the Ruling below)

- The probe states it is the probe (a CMake variable a node can test, such as
  `NROS_METADATA_PROBE`), and the docs say to guard device-only libraries
  with it.
- The probe links its host build with unresolved symbols allowed for
  libraries it cannot find, since it never runs the vendor code it links.
- The probe runs the node cross, under qemu-user, against the sysroot: the
  device build, measured, at the cost of a second cross build per sync.

The choice belongs with the probe's owner and RFC-0144's acceptance.

## Ruling (2026-11-29)

The user ruled, relayed by the manager session, for a fourth direction:
1. **A device-library verb:** `nano_ros_device_link_libraries(<target> <lib>…
   [INCLUDE_DIRS <dir>…])`.
   - On the device build it is `target_link_libraries` plus the sysroot's
     include directory.
   - On the probe's host build it never links the device library, and the
     probe reports the component as "probed without its device libraries:
     <names>".
2. **A node that needs the vendor at construction is un-probeable,** not
   failed. It goes through the existing degrade path, the
   `<component>.json.unprobeable` marker the leaf readers already skip and
   report, naming why.
3. **The configure refuses a bare `-l<name>`** that resolves only in the
   located sysroot, naming the verb.
4. **Later, and opt-in:** a cross probe that builds the node for the device
   and runs it under `qemu-aarch64 -L <sysroot>`, for nodes the host probe
   cannot serve. Its cost is a second cross build per sync, so it is never the
   default.

Until the fix, the interim workaround is the vendor `#include` and the vendor
link, both guarded by `if(CMAKE_CROSSCOMPILING)`. (It was to be recorded in
phase-589 W8.f's device acceptance; W8.f is dropped, user ruling 2026-11-30,
and the issue stands for any vendor SDK.)

The fix's acceptance is the same node with the guard removed: it probes,
builds, and starts under qemu-user against a test sysroot.

### Correction to the design, from measurement

Measured on 175 (2026-11-29): the host probe fails COMPILING before it ever
links (`fatal error: vendor.h: No such file or directory`), because the probe
compiles the node's sources for the host. And "the probe links nothing" cannot
work for a node that really calls the vendor API: the linker resolves every
symbol an object references, callbacks included. The manager confirmed that
this implements the ruling rather than changing it. On the probe road the verb
does three things:
- **Headers.** It searches the sysroot's include directory with `-idirafter`,
  the placement W8.c uses on the device. It is searched last, so the host libc
  stays the one libc and only what the host lacks comes from the sysroot. The
  one spelling is `nros_sysroot_header_flags` (`cmake/NanoRosSysroot.cmake`,
  phase-589 W8.d, PR #5096).
- **Libraries.** It links a generated HOST STUB built from the sysroot
  library's dynamic symbol table:
  - each function is a trap that prints "vendor function <name> called
    during the metadata probe" and exits with a distinct code;
  - each data object is a zeroed object of its `st_size`;
  - symbol versions (`.gnu.version_d`) are kept, and weak symbols stay weak;
  - an IFUNC or TLS symbol is not stubbed, which makes the node un-probeable,
    naming the symbol.

  The probe then reports one of two outcomes. A link and run that succeed are
  "probed without its device libraries". A trap that fires means the node
  needs the vendor at construction, so it is un-probeable, named by function.
  That turns the ruled un-probeable case from a guess into something detected.
- **No mixed libcs.** The probe compiles with `-MD` and records every header
  resolved from the sysroot.
  - A header whose relative path is in the musl header set (the device
    toolchain's own musl tree, so the classification is mechanical) makes the
    node un-probeable, naming the header.
  - Other sysroot headers are listed in the "probed without" report.
  - The verb's optional `INCLUDE_DIRS` narrows the search to the vendor's own
    directory.

Facts from phase-589 W8.d that the verb has to respect:
- A dynamic CMake image must be PIE: the zig stub `libc.so` aliases its data
  objects, and non-PIE copy relocations corrupt `environ`.
- An image's `CMAKE_<LANG>_FLAGS` normal variable has to be based on the cache
  once that exists, and on `_INIT` before it, or a first configure drops
  `-fno-sanitize=all`.

It is built after the release owner lifts the hold on the probe area.

### Progress

Built in two pull requests (manager ruling, 2026-12-04): items 1 and 2 with
the correction's headers, stubs and trap first, then the correction's
header classification and item 3.

**Part 1 (items 1 and 2), landed:**
- `nano_ros_device_link_libraries` (`cmake/NanoRosDeviceLibraries.cmake`). On
  the probe road (`NROS_METADATA_PROBE`, set by the probe project) it adds the
  sysroot's headers through `nros_sysroot_header_flags` (or each
  `INCLUDE_DIRS` entry, `-idirafter`), and links a host stub per library.
- The stub is generated by `nros ws device-stub`
  (`orchestration/device_stub.rs`) from the library's dynamic symbol table:
  functions trap (`vendor function <name> called during the metadata probe`,
  exit 86), data objects are zeroed at `st_size`, versions (`@@`/`@`) and weak
  binding are kept, and an IFUNC or TLS export is listed instead.
- The sysroots are the ones the workspace's images locate (RFC-0144 D3,
  `link_check::dynamic_sysroot`), written to the probe project as
  `NROS_PROBE_SYSROOTS`.
- The runner maps a trap exit to `Unprobeable`, naming the function, and a
  configure-time reason (no sysroot, the library in none, an IFUNC or TLS
  export) to the same. Each writes the existing `.unprobeable` marker and is
  reported as a degrade, never a failure, on that sync and on every later one
  at the same source. A probe that ran over stubs is reported "probed without
  its device libraries: <names>".
- Live check: `just check device-libs-probe`
  (`packages/testing/nros-tests/fixtures/device_libs_ws`, a committed stand-in
  sysroot), daily in `nightly.yml`. Its negative control for item 2 is
  `dl_npu`, whose constructor calls the vendor: recorded un-probeable naming
  `vendor_media_open`, while `dl_cam`, which calls it from a timer, is probed.

**Part 2 (still open):** the `-MD` header classification against the musl
header set, and item 3, the configure's refusal of a bare `-l<name>` that
resolves only in the sysroot.
