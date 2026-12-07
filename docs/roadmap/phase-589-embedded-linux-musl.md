# Phase 589 — Embedded Linux (musl) as a deployment target

**Status (2026-11-30). OPEN.** W1 to W4 and W6 to W8 are done; W5's stack
statement is open; W9 is open; W10 to W12 are blocked on the Nano. No item
waits on the proof-of-concept board any more: the user no longer has it, and
its device runs are dropped (user ruling 2026-11-30). W10
to W12 (the original Jetson Nano) are owned by nros 241; W2 to W9 by nros 175
(manager assignment 2026-11-24). Makes a hosted Linux image for an embedded SoC running musl a
supported target: provisioned, built from an in-tree board, and run on the
device, with no hand wiring.

## Why

nano-ros covers two kinds of target today: the RTOS boards, and the host
build (`native`, glibc Linux). An embedded Linux SoC is neither. It runs a
real Linux kernel, so the POSIX platform port and the hosted entry fit it, but
its userland is often musl and BusyBox, with no ROS 2, no package manager, and
no glibc. Cameras, gateways and vision boards look like this, and they are
where a small static ROS 2 node is worth most.

## Proof of concept

A downstream user built and ran one on an IP camera SoC:

| | |
| --- | --- |
| Board | HiSilicon Hi3519DV500: 2x Cortex-A55, Linux 5.10, musl 1.2.3, BusyBox |
| Image | Rust talker, zenoh in client mode to a router on a host; static, 1.3 MB |
| Idle cost | peak RSS 1.37 MB, about 0.1 % CPU at 1 Hz |
| Throughput | 100 kB strings at 30 Hz: 1950 of 1950 delivered, 23.6 Mbit/s, 4.8 % CPU |
| Timer, 100 Hz, SCHED_FIFO | p99 jitter about +/-80 us |
| Timer, 1 kHz | reaches only about 845 Hz |

It was built with an out-of-tree board (`NROS_EXTRA_BOARD_PATH`):

- `platform = "posix"`, `entry_kind = "hosted-main"`;
- target `aarch64-unknown-linux-musl`, `linker = "rust-lld"`,
  `-C target-feature=+crt-static`;
- C compiler `zig cc -target aarch64-linux-musl -fno-sanitize=all`, behind a
  wrapper that drops cc-rs's `--target=`;
- `NROS_BOARD_TYPE` set by hand;
- three source patches, now issue 2844.

Each piece of hand wiring is a work item below.

## Work items

### W1 — A musl target builds

- **Status:** DONE (2026-11-23, PR #4643; issue 2844).
- **What:** the POSIX port takes `PTHREAD_STACK_MIN` from `<limits.h>`, and no
  build script names `-lpthread` / `-lrt` for a musl target
  (`nros_cc_flags::libc_libs`, read from `CARGO_CFG_TARGET_ENV`).
- **Acceptance:** met. The camera talker builds at the fix commit with no local
  patch: a static aarch64 ELF of 1,718,584 bytes, the same size as the patched
  proof of concept. `just ci gate` green.

### W2 — A board states its type

- **Owner:** nros 175.
- **Status:** DONE (2026-11-24, issue 2849)
- **Result:** every in-tree descriptor with a Rust entry states
  `[board.entry] type`, the entry's board crate follows it before the table,
  and the macro's refusal names it. A renamed copy of the Linux descriptor
  builds a talker out of tree with no `NROS_BOARD_TYPE`.
- **What:** every in-tree board descriptor states `[board.entry] type`, so an
  out-of-tree board copied from one needs no `NROS_BOARD_TYPE`.
- **Acceptance:** in the issue.

### W3 — A cross build needs no ROS 2 for the core messages

- **Owner:** nros 175.
- **Status:** DONE (2026-11-24, issue 2850). A dependency the bundled core
  interfaces satisfy no longer counts as a reason to require ament; the
  Linux talker builds with no ROS 2 in the environment. The musl half of the
  acceptance waits on W5's in-tree board (the check is target-independent).
- **What:** messages the tree's committed core interfaces satisfy do not
  require ament on the build host.
- **Acceptance:** in the issue.

### W4 — Setup builds the launch resolver

- **Owner:** nros 175.
- **Status:** DONE (2026-11-24, issue 2851). `just setup-cli` builds
  `nros-launch-resolve` whenever the play_launch submodule is initialised and
  the resolver is missing or stale, on the no-op path too; with the submodule
  absent it says what to run instead of skipping silently.
- **Acceptance:** in the issue.

### W5 — An in-tree musl board

- **Owner:** nros 175 (taken 2026-11-25).
- **Status:** OPEN (issue 2852). The board builds and runs under QEMU user
  mode (2026-11-25), which is its run acceptance; its stack statement is open.
  The device run is DROPPED (user ruling 2026-11-30: the hardware is no longer
  available, and nothing waits on an aarch64 musl device).
- **Issue:** [issue 2852](../issues/2852-musl-target-not-first-class.md)
- **What:** an aarch64 hosted musl board, its target in the SDK index and the
  toolchain, a provisioned C cross compiler with the flags cc-rs needs, the
  stack it states, and a `[board.run]` that deploys to and starts on a device.
- **Rulings (user, 2026-11-25):**
  - **The board.** A cross board, `linux-aarch64-musl`
    (`packages/boards/linux-aarch64-musl`, reusing `nros-board-linux`). The
    host-board invariant narrows to "posix, hosted, and NO target triple is
    the host board", in its gate, its test and the key tables together.
  - **The run.** A new emulator kind, `qemu-user:aarch64`
    ([RFC-0118 D4b](../design/0118-target-execution-model.md)), run by
    `nros_runner_qemu_user` with the host's `qemu-aarch64`. That is the
    on-host stage. A device deploy stays per image, through
    `[image.<id>.run] command`. ("Runs on the real SoC kernel" was an open,
    device-only acceptance line until the 2026-11-30 ruling dropped it.)
  - **The C compiler.** zig, as an SDK `[tool.zig]` dist. The board's cc
    config handles cc-rs's `--target=` if zig still rejects it. zig 0.17.1 does:
    `aarch64-unknown-linux-musl` is `UnknownOperatingSystem` to it, while
    `aarch64-linux-musl` builds, and the last `--target=` wins.
- **Follow-up: the store carries QEMU user mode (OPEN, nros 175).** The
  run needs `qemu-aarch64` 7.2 or later, and an LTS distro ships older
  (Ubuntu 22.04: 6.2), so a fresh x86_64 host could not run the board.
  - **The recipe:** `[tool.qemu.source.extra]` is a static
    `aarch64-linux-user` build from the same QEMU tree, into the same prefix,
    on x86_64 Linux only. An arm64 host runs the images natively, and macOS
    has no Linux user mode.
  - **Who builds it:** `nros setup` builds it from source, and nano-ros-sdk's
    `build-qemu.sh` puts it in the prebuilt from the same table.
  - **How nros finds it:** through the one QEMU ladder, then the host's
    `PATH`. The ladder is `QEMU_USER_AARCH64`, then the project prefix, then
    the store.
  - **Provisioning:** `[board.linux-aarch64-musl] packages` names `qemu`.
  - **Steps:** (1) this repo's half; (2) the build script's half, a PR on
    nano-ros-sdk; (3) the `qemu-11.0.0-nros9` release; (4) the index's pin
    and floors moved to it, after nros12 is cut.
  - **Done when:** on a fresh host, `nros setup linux-aarch64-musl`
    provisions it, and the board's 1 kHz talker runs under it in the
    975 Hz class.
  - **Waits on issue 3045:** the musl rows in CI stay build-only. Running
    them waits on 3045, since `nros run` on one host shares a router across
    runs.
- **Acceptance:** in the issue.

### W6 — Large messages without hand-set transport sizes

- **Owner:** nros 175.
- **Status:** DONE (2026-11-24, issue 2853)
- **Result:** on a hosted POSIX board the zenoh reassembly ceiling is derived
  from the image's receive class plus a measured header headroom (user
  ruling); embedded boards keep the refusal. A 100 kB message delivers with
  no knob at all: the probe no longer checks a buffer the image has not sized
  yet (issue 2942), and the refusal counts zenoh's headers (issue 2943).
- **What:** the zenoh fragment size is derived from the image's stated message
  sizes on POSIX, as the large-subscriber class already is.
- **Acceptance:** in the issue.

### W7 — 1 kHz timers

- **Owner:** nros 175.
- **Status:** DONE (2026-11-30, issue 2854), on QEMU user-mode evidence. The
  board run is DROPPED (user ruling 2026-11-30).
- **Note:** the musl park fallback to whole milliseconds is fixed
  (2026-11-24). A static aarch64 musl image with a 1 kHz timer keeps
  975 Hz under QEMU user mode (debug build, `ppoll` linked), against 982 Hz on
  a glibc host, so the image loses no rate; what remained on the board was
  its kernel, which only the board could show.
- **What:** find why a 1 kHz timer reaches 845 Hz. The executor keeps its
  phase grid, so the cause is below it (sleep granularity, kernel preemption).
- **Acceptance:** in the issue.

### W8 — C and C++ nodes linking a vendor SDK

- **Owner:** nros 175.
- **Status:** DONE (2026-11-30, W8.f dropped)
- **Design:** designed, ruled and reviewed 2026-11-29:
  [RFC-0144](../design/0144-cross-linux-vendor-shared-libraries.md). W8.a to
  W8.e are done; W8.f is dropped.
- **Work items** (RFC-0144's decisions, in order):
  - **W8.a — the toolchain (D1).** DONE (2026-11-29): a static C++ talker
    from `nros new --lang cpp` builds and publishes under qemu-user. `cmake/toolchain/aarch64-linux-musl.cmake`:
    the override prefix, then the provisioned zig through a new zig resolver
    shape with no PATH rung, which `check-cross-toolchain-provenance` accepts
    as a third shape. The board names the file in `[board.cmake]
    toolchain_file`, and its CMake module stops refusing.
    Done when a static C++ talker builds on the CMake road and runs under
    qemu-user.
  - **W8.b — the link mode (D2).** DONE (2026-11-29): fresh `nros new` Rust
    and C++ images stating `link = "dynamic"` build with
    `/lib/ld-musl-aarch64.so.1` as their interpreter and `libc.so` as their
    only need; one C++ build tree flips static and back with its statement; a
    static image linked dynamic by hand is refused. The unwinder: zig links its
    own libunwind into the image, so the device needs only its musl (RFC-0144
    D2 "Measured in W8.b").
    `[image.<id>] link = "static" | "dynamic"`
    carried to both roads, with `[board.linux] dynamic_loader` as the one
    loader fact. The linked ELF of a static image may have no `PT_INTERP` or
    `DT_NEEDED`; one that does is refused, naming `link = "dynamic"`. Measure
    what std's unwinder needs under `-crt-static`. Done when a dynamic Rust image
    and a dynamic C++ image both build with `ld-musl-aarch64.so.1` as their
    interpreter.
  - **W8.c — the sysroot (D3).** DONE (2026-11-29). `nros locate
    sysroot-linux-aarch64-musl --why` names the `project` rung for a bringup
    `[sources]` row. With it, fresh dynamic Rust and C++ images build, and the
    C++ node links a vendor library from the sysroot by bare name (its ELF
    needs `libvendor.so`). Without it, both roads refuse, naming
    `[sources]` and the env variable. Measured: zig applies `--sysroot` to
    every `-L`, so the sysroot reaches the link as `-L<sysroot>/lib
    -L<sysroot>/usr/lib` (RFC-0144 D3). Open: the host metadata probe builds a
    node with its device-only libraries (issue 3030).
    A `[provided.*]` index row kind (arg >
    env > `[sources]`, no store or checkout rung, a refusal naming those three)
    and `sysroot-linux-aarch64-musl` on it. It reaches each road's carrier:
    `-D` on `nros build`'s configure, `nros locate --format cmake` from the
    toolchain file on a bare `cmake`, and the cargo overlay. A dynamic image
    with none refuses. Done when `nros locate sysroot-linux-aarch64-musl --why`
    names the rung.
  - **W8.d — the on-host run (D4).** DONE (2026-11-29). Against the Alpine
    3.16.9 aarch64 minirootfs as the sysroot (musl 1.2.3, the version the
    proof-of-concept board shipped),
    fresh dynamic Rust and C++ talkers start under `nros run` and publish;
    `--dry-run --why` names `ld_prefix` and its `project` rung; a static
    image's plan carries none and still runs. It found two bugs, both fixed:
    the CMake road's dynamic image was not a PIE, and zig's stub `libc.so`
    made its copy relocations bind `__environ` and `__stack_chk_guard` to one
    slot (RFC-0144 D2); and the header flags dropped `-fno-sanitize=all` on
    a first configure, so zig's UBSan runtime asked for `statx`, which musl
    1.2.3 lacks (W8.c). `cmake/NanoRosSysroot.cmake` is the one spelling of
    how a compile reads a sysroot's headers, for issue 3030's probe too.
    The run plan's `args["ld_prefix"]`,
    with provenance, becomes qemu's `-L <sysroot>`. Done when a dynamic image
    starts under qemu-user. Resolved, issue 3120: a dynamic image started by
    `qemu-aarch64-static -L` directly, rather than through `nros run`, failed
    its single zenoh connect attempt: Ubuntu 22.04's QEMU 6.2 has no
    `FUTEX_LOCK_PI`, and the POSIX port now names that instead of a bare -1.
  - **W8.e — the symbol check (D5).** DONE (2026-11-29): the negative
    control holds. Against the Alpine 3.16.9 sysroot (musl 1.2.3), a C++ node
    calling `statx`, which zig's musl has, is refused naming it. Dynamic Rust
    and C++ images resolve, the C++ one over 3 objects including a vendor
    library from the sysroot. A sysroot with no device libc is "not
    verified". After a dynamic link, `nros build`
    resolves every non-weak undefined symbol of the image and its needed
    libraries (to closure, on the device loader's search path under the
    sysroot). It refuses a missing one, and reports "not verified" when the
    sysroot has no device libc. Done with a negative control: a symbol only
    zig's newer musl has is refused against a 1.2.3 sysroot.
  - **W8.f — the device run.** DROPPED (user ruling 2026-11-30: the hardware
    is no longer available). There is no device acceptance; W8.d's qemu-user
    run against the test sysroot is the run evidence.
- **What:** C/C++ nodes that link an SoC vendor's SDK, for example a media
  library or an NPU runtime. A vendor SDK for an embedded Linux SoC usually
  ships as musl shared libraries, so the image links musl dynamically, and
  each image needs its own link libraries, search paths and include
  directories through CMake.
- **Acceptance:** a C++ node on the in-tree musl board links a shared library
  named only in its own CMake, builds dynamically against the board's sysroot,
  and starts under qemu-user against a test sysroot (W8.d). The device run in
  the original acceptance is dropped (W8.f).

### W9 — Message stamps from an external capture clock

- **Status:** OPEN (proposed; no issue yet).
- **What:** a camera stamps frames from its capture clock, not from the
  system clock. Find whether the board clock hook (the wall-clock source work)
  can supply a stamp source per image, and what a node needs to stamp with it.
- **Acceptance:** a design note naming the hook and its limits, then a node on
  the musl board stamping messages from a clock it supplies.

### W10 — An image for the original Jetson Nano

- **Owner:** nros 241.
- **Status:** BLOCKED (deferred until the board is attached) (user ruling 2026-11-26: the Nano is not attached yet). About 1 hour of board time, with the board on the LAN beside a host that has ROS 2; the image cross-builds on any host and installs nothing on the Nano. Runs first, in one slot with W12.
- **The board:** the original Jetson Nano Developer Kit (Tegra X1, 4x
  Cortex-A57, 128-core Maxwell GPU). This is not the Orin Nano. Its last
  software release is JetPack 4.6.6, L4T R32.7.6, which is final for JetPack 4:
  Ubuntu 18.04, kernel 4.9, CUDA 10.2, TensorRT 8.2. Ubuntu 18.04's glibc is
  2.27, below the 2.34 floor of our host dists, so neither the `nros` CLI nor a
  glibc image built on a current host runs there. A static musl aarch64 image
  (W1) depends on none of it.
- **Where the board lives:** in a user project, as an out-of-tree board found
  through `NROS_EXTRA_BOARD_PATH`, per the board-support ruling. It reuses
  `nros-board-linux`, with target `aarch64-unknown-linux-musl` and
  `+crt-static`. nano-ros takes what any such board would hit, in W2 to W5.
- **What:** the Linux talker and listener, built on a host with `nros build`,
  copied to the Nano, and run against a zenoh router on the host (W12).
- **Acceptance:** on a Nano running stock L4T R32.7.6, the static talker runs
  and the host receives it, with no package installed on the Nano. `file`
  reports a statically linked aarch64 ELF, and the out-of-tree board's
  descriptor is the only Nano-specific file.

### W11 — A real-time kernel on the Nano, measured

- **Owner:** nros 241.
- **Status:** BLOCKED (deferred until the board is attached) (user ruling 2026-11-26). About 1 hour of host CPU for the kernel cross-build, then about half a day of board time with console access: flash and boot, then `cyclictest` and the timer jitter, idle and loaded, on both kernels, keeping the stock kernel bootable. Runs after W10 and W12.
- **Why a kernel:** the Tegra X1 has no real-time co-processor a user can
  program. Its BPMP runs boot and power firmware, and there is no SPE as on
  Xavier and Orin, so the IVC co-processor work does not apply. Real time here
  means a PREEMPT_RT L4T kernel, plus the `SCHED_FIFO` tiers
  `nros-board-linux` already applies.
- **The kernel path:** the L4T R32.7.6 kernel source carries
  `scripts/rt-patch.sh apply-patches`. Build it with the Linaro GCC 7.3.1
  aarch64 toolchain NVIDIA names for R32, from `tegra_defconfig` with
  Fully Preemptible Kernel (RT) and 1000 Hz, then install `Image`, the DTBs
  and the modules. NVIDIA ships no prebuilt RT kernel package for the Nano on
  R32 (its `nvidia-l4t-rt-kernel` repository covered AGX Xavier only), and
  calls the patches evaluation-grade. Forum reports describe lockups on some
  R32.7 releases, so the stock kernel image stays bootable beside it.
- **Measurements, each on the stock and the RT kernel:**
  - `cyclictest -m -S -p 90 -i 1000 -D 10m`, idle and under `stress-ng` CPU
    and memory load: the maximum and the p99 latency;
  - the nano-ros timer jitter at 100 Hz and 1 kHz under `SCHED_FIFO`, the same
    measurement as the proof of concept's, including the rate the 1 kHz timer
    actually reaches (W7).
- **Acceptance:** a table of those numbers in this document, with the kernel
  build recorded (config delta and source release). The RT kernel's
  `cyclictest` maximum under load is below 100 us, or the measured value and
  its cause are recorded.

### W12 — ROS 2 interop through a router on a host

- **Owner:** nros 241.
- **Status:** BLOCKED (deferred until the board is attached) (user ruling 2026-11-26). About 1 hour, with the same setup as W10 and in the same slot.
- **Why a host:** ROS 2 Humble targets Ubuntu 22.04 and ships no 18.04
  packages, so no ROS 2 runs on the Nano. The Nano's nodes run in zenoh client
  mode against `rmw_zenohd` on a host with ROS 2, which is the proof of
  concept's topology.
- **Acceptance:** on the host, `ros2 topic echo` receives the Nano's talker,
  and a host `ros2 run demo_nodes_cpp talker` reaches the Nano's listener.
  `ros2 topic echo` also shows phase-574 W8's detections from the Nano.

### Not feasible: Genuino 101

The user's Genuino 101 (Intel Curie: a Quark SE core with 80 KB SRAM) was
judged not feasible on 2026-11-23, in the manager session's report to the
user. Its two reasons: no current Zephyr release supports the board, and 80 KB
of SRAM is below what a networked nano-ros image needs.

## Order

W1 first. W2 to W4 are small and independent. W5 depends on W1 and absorbs
the proof of concept's wrapper. W6 and W7 were to be measured on the device;
W7 closed on QEMU user-mode evidence instead (user ruling 2026-11-30). W8 and
W9 follow W5. W10 needs only W1, so it does not wait for W5; W11 and W12
follow W10, and W11 measures W7's 1 kHz case on a second device.

W10 to W12 wait for the board to be attached. When it is, they run as W10
and W12 in one slot, then W11, then phase-574 W8: about 1.5 to 2 days of
board time in all.
