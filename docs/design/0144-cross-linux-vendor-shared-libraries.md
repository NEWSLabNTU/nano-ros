---
rfc: 0144
title: "C and C++ nodes on a cross Linux board, linking a vendor's shared libraries"
status: Stable
area: boards
since: 2026-11
last-reviewed: 2026-11
implements-tracked-by: [phase-589]
supersedes: []
superseded-by: null
---

# RFC-0144 — C and C++ nodes on a cross Linux board, linking a vendor's shared libraries

**Status:** Stable. Ruled 2026-11-29 (Q1–Q4 as recommended; Q1 adds a
load-time symbol check, D5), then reviewed against the tree the same day
(the review fixed D1's resolver shape, D2's check and loader key, D3's row
kind and carriers, D4's run-plan channel and D5's search path). Work:
phase-589 W8.

## Summary

The `linux-aarch64-musl` board builds Rust images only. Its CMake module
refuses C and C++, because without a cross toolchain the configure would
build a program for the host and call it the board's. The next step is C
and C++ nodes that call an SoC vendor's SDK, for example a media library or
an NPU runtime. Such an SDK usually ships as musl SHARED objects, so a node
that links it cannot be a static image.

This RFC gives the board a cross C/C++ toolchain on the CMake road. It also
adds a per-image link mode (static by default, dynamic when the image says
so), and a sysroot the build and the on-host run both find through the one
locate ladder. Which libraries a node links, and from where, stays in that
node's own `CMakeLists.txt`. nano-ros adds no table for it.

## Background

- The Rust road: rustc targets `aarch64-unknown-linux-musl` with
  `+crt-static`, links with `rust-lld`, and compiles any C a build script
  needs with zig (`zig-cc --target=aarch64-linux-musl`). The result is a
  static ELF that needs nothing on the device.
- The CMake road for cross boards: a board names a toolchain file in
  `[board.cmake] toolchain_file`. The file resolves a GCC-shaped compiler
  with `nros_cross_toolchain_resolve` (override variable, then the SDK
  store's pinned `<prefix>-gcc`, then `<prefix>-gcc` on PATH), and reports
  it with `nros_cross_toolchain_report`, which applies the GCC 11 floor to
  C++. `check-cross-toolchain-provenance` (R1-R6) holds every toolchain file
  to that pair, or to the licence-gated shape `nros_gated_toolchain_report`.
- The CMake road for `linux-aarch64-musl` refuses today
  (`cmake/board/nano-ros-board-linux-aarch64-musl.cmake`).
- A typical device: an embedded Linux userland with BusyBox and a musl
  older than zig's (the test sysroot carries 1.2.3). Its dynamic loader is
  `/lib/ld-musl-aarch64.so.1`. A vendor's libraries are usually built with a
  musl gcc of the vendor's; whether a user's SDK carries that gcc varies, which is
  why it is an override and not the default (Q1).

## Design

### D1 — A cross C/C++ toolchain for the board

The board's descriptor gains `[board.cmake] toolchain_file =
"cmake/toolchain/aarch64-linux-musl.cmake"`, and its CMake module stops
refusing. The toolchain file sets `CMAKE_SYSTEM_NAME Linux` and
`CMAKE_SYSTEM_PROCESSOR aarch64`, then takes the first of:

- **D1.1 — the override.** `NROS_LINUX_MUSL_TOOLCHAIN_PREFIX`, a vendor musl
  gcc's prefix, through `nros_cross_toolchain_resolve`'s override rung. The
  GCC 11 floor still applies to C++: a vendor gcc below it builds C, and a
  C++ entry is refused naming the floor (issue 1936's R5/R6). The vendor gcc's
  version is the user's, so the configure reports it rather than assumes it.
- **D1.2 — the provisioned zig.** A new zig shape in the helper,
  `nros_zig_toolchain_resolve` / `nros_zig_toolchain_report`. It resolves
  `[tool.zig]`'s pinned store path (`<store>/zig/<pin>/zig-cc`, `zig-c++`,
  `zig-ar`), passes `--target=aarch64-linux-musl`, and reports `zig version`,
  with no GCC floor. It has NO PATH rung. A stray `aarch64-linux-musl-gcc` on
  PATH must not win over the pin, and the GCC helper's PATH rung would let it.
  `check-cross-toolchain-provenance` gains the pair as a third accepted shape
  (R1, R2 as for GCC; R3 checks `TOOL zig` names `[tool.zig]`; R4 checks
  resolve and report agree).

The configure prints which of the two it chose and why, as the other cross
boards do.

The zig default has two caveats. The user ruled them acceptable, with D5 as
the guard:

- **Newer headers.** zig compiles against its OWN musl's headers, which are
  newer than a device's older musl (1.2.3 in the test sysroot). A function
  added to musl after the device's version compiles and links, then fails to
  resolve when the device loads the image.
  D5 catches it at build time when the sysroot carries the device's libc.
- **A different C++ ABI.** zig's C++ standard library is libc++. The
  vendor's libraries were built against libstdc++. No C++ type (a
  `std::string`, a `std::vector`, an exception) may cross into or out of a
  vendor library. Vendor media and NPU SDKs are commonly C APIs, where this
  costs nothing.
  A vendor library with a C++ API needs D1.1.

### D2 — The link mode is per image, static by default

`[image.<id>] link = "static" | "dynamic"`, default `static`. It is parsed
where the other nano-ros image keys are: `ImageBlock`, the `leaf_system`
walker, and `[image_defaults]` precedence. It is a nano-ros build fact, not
a SystemModel field.

- **static, Rust road:** today's image: `+crt-static`, `rust-lld`.
- **static, CMake road:** new, since this road refused before. The Rust
  runtime staticlib is built `+crt-static`, and the C++ driver links the
  executable `-static`.
- **dynamic, both roads together** (Q3), so one image never mixes.
  - **Rust road:** the board descriptor carries a second cargo overlay,
    applied in place of the static one's `[target]` table when the image is
    dynamic: `-C target-feature=-crt-static`, `linker` = the D1 C driver,
    `-C link-arg=--target=aarch64-linux-musl` (cc-rs's `CFLAGS_<triple>` never
    reaches the link), the dynamic loader below, and `--sysroot` (D3).
    `rust-lld` cannot do this link: in a dynamic build rustc hands a bare ld
    flavor no self-contained crt objects, no dynamic loader and no `libc.so`
    search path, which the C driver supplies.
  - **CMake road:** the C++ driver links dynamically. The Rust runtime
    staticlib is left as it is: its `+crt-static` puts only `-lc` and an
    unwinder archive on the link line, which a dynamic link resolves like any
    other (measured in W8.b), so building it `-crt-static` would change
    nothing the linked ELF shows.
  - **The loader is one board fact:** `[board.linux] dynamic_loader =
    "/lib/ld-musl-aarch64.so.1"`. Both roads read it, so no toolchain file or
    rustflag spells it. The Rust road appends it to the dynamic table's
    `rustflags`; the CMake road gets `NROS_LINK_MODE` and `NROS_DYNAMIC_LOADER`
    in the root `nros build` generates, before `project()`. The toolchain file
    sets the link flags as a normal variable on every configure, ahead of the
    user's cache value: `CMAKE_EXE_LINKER_FLAGS_INIT` seeds the cache once, so
    a tree whose image changed its mode kept the old link (measured).
  - **Measured in W8.b** (zig 0.17.1, `aarch64-unknown-linux-musl`):
    - zig's C driver refuses two spellings rustc's aarch64 target emits:
      `-Wl,--fix-cortex-a53-843419` and a whole-archive member as
      `-Wl,<path>.a`. Each has an equivalent zig takes (the compiler flag
      `-mfix-cortex-a53-843419`, the bare path), so the dynamic table names
      `${zig_link}`: a POSIX-sh driver `nros build` writes beside the
      settings, which rewrites those two and passes the rest through in order.
      The zig dist is unchanged.
    - zig links musl statically unless given `-dynamic`, on both roads; a GCC
      takes no such flag and gets none.
    - **The unwinder:** under `-crt-static`, rustc links std's unwinder as
      `-lgcc_s`. zig satisfies it with its own libunwind, linked into the
      image (`_Unwind_*` are local symbols of the ELF), so a dynamic image
      needs only the device's musl: `DT_NEEDED` is `libc.so` alone. A vendor
      GCC as the linker would resolve `-lgcc_s` against the device's
      `libgcc_s.so.1` instead. That case is unmeasured: no vendor GCC is on
      this machine, and the device run (W8.f) is dropped (user ruling
      2026-11-30).

  - **A dynamic image is position-independent on both roads** (found in
    W8.d). The Rust road's already was. The CMake road's was not: a non-PIE
    executable copy-relocates the C library's data objects (`stdout`,
    `environ`, `__stack_chk_guard`) into itself, with each one's address and
    size taken from the library it was linked against. zig links against its
    own stub `libc.so`, where every data object shares one of two addresses,
    so the image bound `__environ` and `__stack_chk_guard` to one slot and
    crashed in `getenv` before `main` under the musl 1.2.3 loader. The
    toolchain compiles a dynamic image `-fPIE` and links it `-pie`, whichever
    compiler, and the ELF check refuses a dynamic image that is not `ET_DYN`.

**The check is on the linked ELF**, after either road links. A static image
whose ELF has a `PT_INTERP` or any `DT_NEEDED` is refused, naming `link =
"dynamic"`. A configure-time scan of the link set cannot classify a bare name
like `target_link_libraries(n vendor_media)`, which is the common case here. A
dynamic image must name the board's loader as its interpreter; one that
needs nothing beyond the C library builds, with a note that a static image
would need nothing on the device. The check also catches a link the
statement did not cause: a `-DNROS_LINK_MODE` passed by hand, or a build tree
whose flags kept an older mode. The opposite rule (infer the mode, state
nothing) is in Alternatives.

### D3 — The sysroot is a user-provided located resource

A dynamic image needs the device's libraries at link time and the vendor's
headers at compile time, both under the vendor SDK's sysroot. It is a
located resource, `sysroot-linux-aarch64-musl`. The name uses dashes, since a
dotted name reads as nested TOML tables both in the index and as a
`[sources]` key. `nros locate sysroot-linux-aarch64-musl --why` names its rung.

- **A new index row kind, `[provided.<name>]`,** for a resource nobody can
  provision. Its fields are `env` (here `NROS_SYSROOT_LINUX_AARCH64_MUSL`)
  and a description. Its rungs are arg > env > project `[sources]`, with no
  store rung and no checkout rung. Its refusal names those three ways to
  state it, never `nros setup --source`, which would be a false remedy.
  `[source.<name>]` cannot hold it: that row requires a `version` and refuses
  unknown fields.
- **Carriers, per road** (each one's absence is a refusal, never a silent
  host build). The board names the resource (`[board.linux] sysroot =
  "sysroot-linux-aarch64-musl"`), and `nros build` locates it with the
  bringup as the project, since `[sources]` is read from the bringup's own
  file:
  - **`nros build`, CMake road:** the configure command gets
    `-DNROS_SYSROOT=<dir>`, which the toolchain file reads. It stays off the
    generated root, which is machine-independent. `NROS_LINK_MODE` and the
    loader come in the root (D2).
  - **A bare `cmake` of the leaf:** it states all three itself, with
    `-DNROS_LINK_MODE`, `-DNROS_DYNAMIC_LOADER` and `-DNROS_SYSROOT`, and the
    toolchain file refuses a dynamic link missing either of the last two. That
    is the ladder's arg rung. Asking `nros locate` and `nros dev image
    leaf-system` from the toolchain file, as first written here, was dropped
    in W8.c: a bare configure that states the link mode by hand can state the
    sysroot the same way.
  - **Cargo road:** the board's dynamic table names `${sysroot}`, which the
    settings writer fills in.
  - **How the sysroot reaches the link (measured in W8.c, zig 0.17.1):** not
    as `--sysroot`. zig puts the sysroot in front of EVERY `-L`, absolute ones
    included, and searches none of its directories by default, so a Rust link
    given `--sysroot` lost rustc's own archive directories (`unable to open
    library directory "<sysroot>/<abs path>"`). zig also keeps its own libc
    and headers whatever the sysroot holds. The sysroot is therefore the
    loader's own library directories, named whole: `-L<sysroot>/lib
    -L<sysroot>/usr/lib` on both roads, with the CMake road also putting it on
    `CMAKE_FIND_ROOT_PATH` so a node's `find_library` / `find_path` look
    there first. zig does not search the sysroot's headers either (a vendor
    header under `usr/include` was not found), so the CMake road compiles C
    and C++ with `-idirafter <sysroot>/usr/include`: after zig's own libc
    headers, never before them, so the C library a node compiles against
    stays one. An override GCC gets `CMAKE_SYSROOT`, which it reads as GCC
    does.
- **Search paths and include directories** for the vendor's libraries stay
  in the node's `CMakeLists.txt` (`target_include_directories`,
  `target_link_libraries(... vendor_media vendor_npu)`, `find_library` under
  `CMAKE_SYSROOT`). That is the acceptance line's "named only in its own
  CMake".
- **No sysroot:** a dynamic image refuses, naming the resource and the ways
  to state it. A static image never asks.
- **The host metadata probe** builds every C++ node for the host before the
  device configure, so a node linking a device-only library by bare name
  fails the probe. W8.c measured it and filed it as issue 3030. Until that is
  decided, a node guards such a link with `if(CMAKE_CROSSCOMPILING)`.

### D4 — Running a dynamic image on this machine

`nros run` under `qemu-user:aarch64` gives qemu the sysroot as its loader
prefix:

- The run plan carries it as `args["ld_prefix"]`, with its rung in
  `provenance`. `RunPlan` has no environment channel, and does not need one.
  It is the sysroot the BUILD located (the build records it on the image's
  plan), so `nros run` never locates it a second time. A static image, and
  any runner other than qemu-user, gets none.
- The runner passes it as qemu's `-L <dir>`, which means the same as
  `QEMU_LD_PREFIX`. `nros-runner.toml` is unchanged: its schema states verbs
  and the artifacts a runner needs, and has no field for an optional
  argument, so there is nothing for it to declare (W8.d).

qemu then finds `ld-musl-aarch64.so.1` and the vendor's libraries there.
This proves the image loads and links on the host. It is no evidence that
the vendor's media or NPU calls work, since those need the SoC. The device
run was dropped (user ruling 2026-11-30: the hardware is no longer
available), so this qemu-user run is the run acceptance. Deploying stays the
image's
`[image.<id>.run] command` (RFC-0118 D4b).

### D5 — The build checks the image's dynamic symbols against the sysroot

After a dynamic image links, `nros build` checks that the device can load
it, using only what the device's loader would see:

1. **The objects:** start at the image. Load each `DT_NEEDED` from the
   sysroot, searching musl's default path (`/lib`, `/usr/local/lib`,
   `/usr/lib`), the sysroot's `etc/ld-musl-aarch64.path` if present, and the
   object's own `DT_RUNPATH`, all under the sysroot. Repeat for each loaded
   library's own `DT_NEEDED`, to closure. The directories the node's CMake
   linked from are NOT searched: the device's loader never sees them.
2. **The symbols:** collect every non-weak undefined dynamic symbol of every
   loaded object. musl resolves each against all loaded objects, so each
   must be exported by one of them.
3. **The verdict:** a symbol nothing exports, or a needed library not found,
   refuses the build, naming the symbol (or library) and where it looked.

So a newer-musl function (D1's first caveat) is a build error rather than a
load failure on the device. musl has no symbol versioning, so the check is
by name. When the sysroot carries no `libc.so` (no device libc to check
against), the build says the check is not verified, never that it passed. A
static image has no dynamic symbols and skips the step.

Two things the loader does that the check does too (W8.e):

- musl's loader IS its C library, and answers to `libc.so`, its distribution
  names (`libc.musl-<arch>.so.1`) and `ld-musl-*` itself. A `DT_NEEDED` of
  any of them is the board's `dynamic_loader` file, not a search.
- A sysroot copied off a device keeps the device's ABSOLUTE symlinks (a
  merged-usr `/lib -> /usr/lib`), so every path is resolved component by
  component inside the sysroot, an absolute target re-rooted onto it and
  `..` never leaving it. Followed naively, such a link reaches this
  machine's own `/usr/lib`.

Measured against the Alpine 3.16.9 sysroot (musl 1.2.3): a dynamic Rust
talker resolves 148 symbols over 2 objects, and a C++ one linking a vendor
library from `usr/lib` resolves over 3. A node calling `statx` (in zig's
musl, not in 1.2.3) is refused naming it. A sysroot with no device libc is
"not verified" and the build goes on.

It is implemented with the `object` crate, already a `nros-cli-core`
dependency. `check-dist-runtime-deps.py` parses `DT_NEEDED` for another job:
the host-tool closure of an SDK dist, in another language and on another
lane. So the two are separate readers, and each is the only one on its own
side.

## Rulings (user, 2026-11-29)

- **Q1 — Default compiler for C/C++: zig or the vendor's gcc?** RULED:
  zig by default, the vendor musl gcc as the D1.1 override. Record the two
  caveats (D1), and check symbols at load time where feasible (D5).
  - **The libc caveat:** zig compiles against ITS musl's headers, which are
    newer than a device's older musl. A symbol added after the device's
    version links, then fails to resolve on the device at load time.
  - **The C++ caveat:** zig's libc++ is a different C++ ABI from the vendor's
    libstdc++, so no C++ type may cross into a vendor library. A vendor SDK
    with a C API is not affected.
  - **The alternative:** default to the vendor toolchain when its prefix is
    found. That is exact on both counts, but only exists where the SDK is
    installed.
- **Q2 — The link mode: stated (D2) or inferred?** RULED: stated per image,
  `link = "dynamic"`. A static image that links a shared library is
  refused. The image says what it is, and a mismatch is a refusal, not a
  different binary. The review moved the check from the configure to the
  linked ELF (D2): a configure cannot classify a bare library name.
- **Q3 — The Rust road in a dynamic image.** RULED: `link = "dynamic"`
  switches both roads (D2), so one image never mixes them.
- **Q4 — Where the sysroot is named.** RULED: a located resource,
  `sysroot.linux-aarch64-musl`, on the locate ladder (D3). The path is the
  user's machine, not the image. The review spelled it
  `sysroot-linux-aarch64-musl`, since a dotted name reads as nested TOML
  tables, and gave it a row kind of its own (D3).

## Acceptance (phase-589 W8)

A C++ node on `linux-aarch64-musl` that links a shared library named only in
its own CMake builds dynamically against the board's sysroot, with nothing
set by hand beyond stating the sysroot. D5 refuses a symbol the sysroot does
not export. The image starts under `nros run` with `QEMU_LD_PREFIX` set.
The original device-only line, "it runs on the device", is dropped (user
ruling 2026-11-30: the hardware is no longer available).

## Alternatives

- **Infer dynamic from the link set.** No statement to write, but the
  binary's shape changes silently when a dependency changes from `.a` to
  `.so`, and the Rust road cannot see a CMake link set at all.
- **A nano-ros table of vendor libraries** (`[image.<id>.link] libs = [...]`).
  Rejected: CMake already says this, and a second spelling of a link set is
  the drift class every carrier in this tree has had.
- **Ship the vendor's toolchain as an SDK dist.** It is the vendor's to
  distribute, not ours.
