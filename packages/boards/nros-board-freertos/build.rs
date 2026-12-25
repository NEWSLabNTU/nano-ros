//! Phase 152.1.B.4 — generic FreeRTOS + lwIP + nros-platform-freertos
//! build pipeline carved out of `nros-board-mps2-an385-freertos/build.rs`.
//!
//! Compiles four static archives that any FreeRTOS + lwIP overlay
//! links transitively:
//!
//! | Archive                  | Contents                                          |
//! |--------------------------|---------------------------------------------------|
//! | `libnros_freertos_kernel.a` | kernel core + port + the TLSF heap, `heap_tlsf.c` (`freertos_build::KERNEL_ARCHIVE`) |
//! | `liblwip.a`              | core + IPv4 + API + netif + ethernet + sys_arch   |
//! | `libnros_platform_freertos.a` | C port providing the `nros_platform_*` ABI   |
//! | `libfreertos_glue.a`     | `c/freertos_hooks.c` + `c/network_glue.c` + `c/freertos_task_glue.c` + `c/freertos_run_sched_tasks.c` + `../nros-board-common/c/nros_rtos_run_components.c` |
//!
//! `c/freertos_c_entry.c` is deliberately NOT in that list: it is the C/C++
//! lane's boot path (`main`), and on the cargo lane `main` is the Rust entry.
//! The CMake board overlay compiles it via `FREERTOS_STARTUP_SOURCE`
//! (phase-337 W5.b).
//!
//! Required env vars (read from the user's environment; the
//! per-board overlay's `.cargo/config.toml [env]` block typically
//! sets them):
//!
//! | Var | Purpose | Required |
//! |---|---|---|
//! | `FREERTOS_DIR`        | FreeRTOS kernel source root | yes |
//! | `FREERTOS_PORT`       | Upstream's port enum (e.g. `GCC_ARM_CM3`) | none (the board states it) |
//! | `LWIP_DIR`            | lwIP source root | yes |
//! | `FREERTOS_CONFIG_DIR` | Directory with `FreeRTOSConfig.h` + `lwipopts.h` | yes |
//! | `FREERTOS_CFLAGS`     | Space-separated cflags (`-mcpu=cortex-m3 -mthumb` etc.) | defaults to Cortex-M3 |
//!
//! The overlay's `build.rs` shrinks to: linker scripts into `OUT_DIR` +
//! board driver build (LAN9118 / STM ETH / NXP ENET / …) +
//! `c/board_<name>.c` (vector table + Reset + netif registration) + the
//! `NROS_APP_CONFIG` TU + libc/libgcc discovery +
//! `cargo:rustc-link-search`. The shared helpers it calls live in
//! `nros_board_build::freertos_build` (phase-337 W5.d).

use std::{env, path::PathBuf};

// phase-337 W5.d — cflags + include-dir setup are SHARED with the per-board
// overlays. Two copies had already drifted (the overlay hardcoded Cortex-M3
// while this crate resolved `[arch.*]`), so there is one spelling now.
use nros_board_build::freertos_build::{
    add_freertos_includes, add_lwip_includes, configure_cflags, port_dir,
};
// issue 0491 — the ONE path-input helper, reached through the build-helper
// crate this script already deps (no new edge in any leaf lockfile).
use nros_board_build::nros_build_paths;

fn main() {
    // phase-484 W4b-2 (RFC-0103 D10) — the network defaults of the board THIS
    // build is for (`NROS_BOARD_TOML`), ONCE and before any early return,
    // because `src/config.rs` `include!`s what it writes. A QEMU board lands on
    // QEMU's SLIRP network; no named board leaves the platform default.
    nros_board_build::board_net::emit_for_named_board(
        nros_board_build::board_net::ResolvedNet::platform_default(),
    );
    // issue 0288 — the FREERTOS_DIR guard below does NOT cover host tooling:
    // an example's `.cargo/config.toml [env]` sets that var for a host probe
    // just as for a firmware build, so the guard passes and the ARM flags reach
    // the host compiler (`cc: error: unrecognized command-line option
    // '-mthumb'`). Only the target says what we are building FOR.
    if nros_board_build::host_probe::skip_cross_build("nros-board-freertos", &["thumb", "arm"]) {
        return;
    }
    // Issue 1779 — one nros_platform_* provider per linked graph; this script
    // compiles `nros_platform_freertos` below.
    if nros_board_build::platform_port::defer_to_graph_provider("nros-board-freertos", "FreeRTOS") {
        // The C library still links here, where the board overlay used to link
        // it. GitHub #6926.
        nros_board_build::freertos_build::link_newlib();
        println!("cargo:rerun-if-changed=build.rs");
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());

    // phase-484 W2c (RFC-0103 D4) — the kernel tree is LOCATED, not read from
    // an export: `$FREERTOS_DIR` (re-rooted) when set, else the store, else
    // this checkout's submodule. A tree found nowhere skips the C compile with
    // the ladder's own report, so a bare `cargo check -p nros-board-freertos`
    // keeps working; an image that links the archive still fails, with this
    // warning three lines up.
    let freertos_dir = match nros_build_paths::locate::try_source("freertos-kernel") {
        Ok(d) => d,
        Err(why) => {
            println!(
                "cargo:warning=nros-board-freertos: skipping kernel / lwIP / glue \
                 compile — {}",
                why.replace('\n', "; ")
            );
            println!("cargo:rerun-if-changed=build.rs");
            return;
        }
    };

    // issue 1309 — A TREE THAT RESOLVES IS NOT A TREE THAT IS POPULATED: an
    // uninitialised submodule is an empty dir (the ladder already rejects
    // that), and a partial one has no `tasks.c`. `tasks.c` rather than the
    // directory, so the probe measures the file the compile needs.
    let freertos_probe = freertos_dir.join("tasks.c");
    if !freertos_probe.exists() {
        println!(
            "cargo:warning=nros-board-freertos: FREERTOS_DIR is set but its \
             kernel sources are absent ({} not found); skipping kernel / lwIP \
             / glue compile. Run `nros setup --source freertos-kernel` (in a \
             nano-ros checkout, `git submodule update --init \
             third-party/freertos/kernel`). A link of this board will fail until \
             you do.",
            freertos_probe.display()
        );
        // issue 1586 — the absence is an INPUT. Returning with no rerun line
        // left cargo watching only this package, so the `submodule update`
        // the warning asks for changed nothing cargo saw: the script stayed
        // Fresh, the cached warning replayed, and the link failed until a
        // `touch build.rs`. Watch the kernel root (an uninitialised submodule
        // is an empty dir; populating it moves its mtime) and this script.
        nros_build_paths::watch_skip_cause(&freertos_dir);
        println!("cargo:rerun-if-changed=build.rs");
        return;
    }

    // phase-484 W2b (RFC-0103 D1) — the port and `FreeRTOSConfig.h` dir are
    // BOARD facts: the overlay's `nros-board.toml` states them and the
    // generated cargo config carries them here. With no board in the build (a
    // workspace-wide `cargo check`/clippy of this crate's Rust) there is no
    // right answer, so skip the C compile exactly as for an absent submodule.
    // This used to default to `GCC/ARM_CM3` + whatever `just/sdk-env.just`
    // exported — one board's answer, compiled for every board.
    let have_port = env::var("FREERTOS_PORT").is_ok_and(|v| !v.is_empty());
    if !have_port || nros_build_paths::env_path("FREERTOS_CONFIG_DIR").is_none() {
        println!(
            "cargo:warning=nros-board-freertos: no board stated FREERTOS_PORT / \
             FREERTOS_CONFIG_DIR (a board's nros-board.toml supplies both); skipping \
             kernel / lwIP / glue compile. A link of this board will fail until a \
             board is selected."
        );
        println!("cargo:rerun-if-env-changed=FREERTOS_PORT");
        println!("cargo:rerun-if-changed=build.rs");
        return;
    }

    // Canonical, so the `rerun-if-changed` lines these feed at the bottom read
    // the same from every consumer (issue 0491).
    let freertos_port = env::var("FREERTOS_PORT").expect("checked above");
    let lwip_dir = nros_build_paths::locate::source("lwip");
    let freertos_config_dir = env_path("FREERTOS_CONFIG_DIR");
    let port_dir = port_dir("nros-board-freertos", &freertos_dir, &freertos_port);

    // --- Build FreeRTOS kernel ---
    let mut freertos = cc::Build::new();
    configure_cflags(&mut freertos);
    add_freertos_includes(
        &mut freertos,
        &freertos_dir,
        &port_dir,
        &freertos_config_dir,
    );
    // Phase 204.6 — right-size the FreeRTOS heap (heap_4 `ucHeap`, the dominant
    // bss). FreeRTOSConfig.h holds the defaults this crate does not pass —
    // its fallback, and the DDS one the CMAKE road selects by RMW
    // (`default_dds_heap_bytes` = 640 KiB, issue 1624). Two overrides,
    // env wins:
    //   1. explicit `NROS_MEMORY_HEAP_BYTES` build env (any value), else
    //   2. the `rmw-zenoh` feature (forwarded from the board) → the DERIVATION
    //      in `nros_board_facts::freertos_config::default_heap_bytes`. The
    //      FreeRTOS task stacks are allocated *from* this heap (heap_4), so the
    //      budget is a SUM of the things in it — app-sized task stacks (one per
    //      SCHED TASK), a spare-executor term (a sched-task boot's executors past the
    //      first USED to land here; since issues 1568/1571 both sched task roads
    //      take `.bss` from the entry, see `DEFAULT_HEAP_SPARE_EXECUTOR_BYTES`), and the
    //      lwIP + zenoh-pico working set — and each of those terms is measured
    //      on running images and documented where it is defined.
    //
    //      It was the literal `2048` until issue 1197, bisected in phase 204.6
    //      and never re-derived through either of the two reductions that
    //      landed under it: issue 1146 took the app stack 384 KiB -> 128 KiB
    //      (charged PER TASK), and phase-392 W6 moved the first executor's
    //      backing into the `.bss` static `EXECUTOR_BACKING`, so this heap
    //      stopped needing to hold it at all. Both had to move this ONE number,
    //      and doing them separately is how a subtraction gets applied twice.
    //      Now it follows the app stack automatically: lower that knob and this
    //      falls by three times as much, with no second edit to forget.
    //
    //      A build of this crate with no RMW feature takes `FreeRTOSConfig.h`'s
    //      fallback: this crate cannot know a Cyclone/XRCE image is one. The
    //      in-tree ones are C/C++ and come through cmake, which selects the
    //      measured `default_dds_heap_bytes` (issues 1557, 1624). Tune with
    //      the env, and read the image's own `nros: heap peak` boot line first —
    //      it is `xPortGetMinimumEverFreeHeapSize()` and it is what the terms
    //      above were derived from.
    // phase-400 W6 — the platform and board rungs sit UNDER the two overrides
    // this already had, and the env front-end still wins over all of them.
    //
    // The knob is BYTES (`memory.heap_bytes`, phase-581 W5) on every road, and
    // FreeRTOSConfig.h reads KiB, so this is the one place the cargo road
    // converts: `kib_of_heap_bytes` refuses a size that is not whole KiB.
    //
    // `app_stack_bytes` comes from the knob's ONE owner
    // (`freertos_build::app_stack_bytes_from_build_env`, which also emits the
    // `rerun-if-env-changed` line), never a second `env::var` here: a second
    // reader is not a fallback, it is a disagreement waiting to happen, and
    // `check-knob-single-reader` refuses one. An image that raises its stack
    // therefore raises the heap that hands it out, through one parse.
    let app_stack_bytes = nros_board_build::freertos_build::app_stack_bytes_from_build_env();
    // Issue 2812 -- plus the further parameter-serving nodes and lifecycle
    // machines the sizing descriptor counts: `default_heap_bytes` was measured
    // on one-node images, and each further node puts six servers' buffer pairs
    // on this heap. One node (or no descriptor) adds nothing.
    let zenoh_default_kb = (env::var("CARGO_FEATURE_RMW_ZENOH").is_ok()).then(|| {
        use nros_board_facts::freertos_config as fc;
        let extra = nros_board_build::service_heap::extra_bytes_from_build_env(
            fc::PARAM_NODE_REMAINDER_BYTES,
            fc::LIFECYCLE_MACHINE_REMAINDER_BYTES,
        );
        (fc::default_heap_bytes(app_stack_bytes) + extra) / 1024
    });
    let heap_kb = match nros_board_build::platform_config::BuildRungs::from_build_env() {
        Some(rungs) => {
            // No lane default means "leave FreeRTOSConfig.h's default alone",
            // which is not a number this can invent — so only ask the ladder
            // when something below it has an opinion.
            zenoh_default_kb.map(|kb| {
                nros_board_facts::freertos_config::kib_of_heap_bytes(
                    rungs.memory_value("heap_bytes", kb * 1024),
                )
            })
        }
        // phase-484 W5a — rung 1 through the registry, as the ladder arm above
        // reads it: every spelling, and two that disagree refused.
        None => nros_board_build::platform_config::knob_env(
            &|k| env::var(k).ok(),
            "NROS_MEMORY_HEAP_BYTES",
        )
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map(nros_board_facts::freertos_config::kib_of_heap_bytes)
        .or(zenoh_default_kb),
    };
    // issue 1197 — the define reaches EVERY TU that includes FreeRTOSConfig.h,
    // not just heap_4's. It used to reach only this one, on the reasoning that
    // heap_4 is "the only TU that sizes it" — true of the ARRAY and false of the
    // MACRO. `configTOTAL_HEAP_SIZE` is also read by
    // `nros-platform-freertos/src/platform.c`, whose
    // `nros_platform_heap_total_bytes()` / `nros_platform_heap_used_bytes()`
    // are the platform ABI's answer to "how big is the heap and how much of it
    // is gone". With the define on one TU those two disagreed by exactly
    // `3072 - 2048` KiB: every zenoh image reported a 3 MiB total it did not
    // have and a phantom 1,048,576 bytes already in use. MEASURED on
    // `mps2-an385-freertos/rust/talker` — `nm` says `ucHeap` is 0x200000 and the
    // ABI said 3,145,728 — which is the same class as issue 0135 (two TUs, one
    // generated config, one of them missing it), and it silently corrupts the
    // one instrument anybody sizing this knob would reach for.
    //
    // A closure rather than four call sites: the next `cc::Build` here gets it
    // by being handed to the same function, which is the property that was
    // missing.
    // Issue 2017 (RFC-0108 D6) -- a LEVEL image (the `level-image` feature,
    // which `nros build` turns on for a multi-sched-task schedule) gets a kernel
    // that does not time-slice: FreeRTOSConfig.h reads
    // `NROS_FREERTOS_LEVEL_IMAGE`. Same carrier as the heap, every TU.
    let level_image = env::var("CARGO_FEATURE_LEVEL_IMAGE").is_ok();
    // Issue 2507 -- `NROS_FREERTOS_TASK_STACK_GUARD=0` builds a kernel that
    // does not call the board's stack guard on a switch. Unset (or 1) keeps the
    // board's default from its FreeRTOSConfig.h. It reaches the kernel TUs,
    // which call the guard; the board's own C keeps the guard's code either
    // way, and with the kernel not calling it the guard is never armed.
    let task_stack_guard_off = match nros_board_build::platform_config::knob_env(
        &|k| env::var(k).ok(),
        "NROS_FREERTOS_TASK_STACK_GUARD",
    )
    .as_deref()
    .map(str::trim)
    {
        None | Some("") | Some("1") => false,
        Some("0") => true,
        Some(other) => panic!(
            "NROS_FREERTOS_TASK_STACK_GUARD={other:?}: expected 0 (no task stack guard) or 1 \
             (the board's default)"
        ),
    };
    nros_board_build::platform_config::watch_knob_env("NROS_FREERTOS_TASK_STACK_GUARD");
    let apply_heap_kb = |build: &mut cc::Build| {
        if let Some(kb) = heap_kb {
            build.define("NROS_FREERTOS_HEAP_KB", kb.to_string().as_str());
        }
        if level_image {
            build.define("NROS_FREERTOS_LEVEL_IMAGE", "1");
        }
        if task_stack_guard_off {
            build.define("NROS_BOARD_TASK_STACK_GUARD", "0");
        }
    };
    apply_heap_kb(&mut freertos);
    nros_board_build::platform_config::watch_knob_env("NROS_MEMORY_HEAP_BYTES");
    for src in &[
        "tasks.c",
        "queue.c",
        "list.c",
        "timers.c",
        "event_groups.c",
        "stream_buffer.c",
    ] {
        freertos.file(freertos_dir.join(src));
    }
    freertos.file(port_dir.join("port.c"));
    // The A/R-profile ports (`ARM_CRx_No_GIC` and upstream's other GCC
    // Cortex-R/Cortex-A ports) carry their context switch in assembly
    // (`portASM.S`): without it a Rust image links with
    // `FreeRTOS_IRQ_Handler` and the port's other entry points undefined. The CMake road globs the port's `.S` files for the same
    // reason (`nros_freertos_build_kernel`); this is that rule on the cargo
    // road. An M-profile port has none, so nothing changes there.
    // RFC-0135 D2 (phase-577 W8): the first Rust image on an R-profile port.
    let mut port_asm: Vec<_> = std::fs::read_dir(&port_dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "S"))
        .collect();
    port_asm.sort();
    for asm in &port_asm {
        println!("cargo:rerun-if-changed={}", asm.display());
        freertos.file(asm);
    }
    // GitHub #7706 -- the kernel's heap is nano-ros's TLSF arena, not heap_4:
    // the same `ucHeap`, but O(1) allocate and free, so the time the scheduler
    // stays suspended no longer grows with fragmentation. `platform.c` reads
    // `NROS_FREERTOS_HEAP_TLSF` (below) to use the arena's realloc and refusal
    // verdict; the cmake road sets the same define (`nros_freertos_build_kernel`).
    freertos.file(nros_build_paths::nros_platform_freertos_src().join("heap_tlsf.c"));
    // Issue 3034 -- the kernel states its static object sizes; every other
    // FreeRTOS archive this links (lwIP, platform, glue below, zenoh-pico in
    // zpico-sys) references the symbol for ITS sizes, so a TU that read a
    // different FreeRTOSConfig.h branch fails the link.
    nros_board_build::freertos_build::kernel_layout_definition(&mut freertos);
    // issue 0478 — cc-rs would hand arm-none-eabi-gcc the clang-only
    // `-mno-omit-leaf-frame-pointer`, which gcc REJECTS. These sites route
    // through neither shared helper, so the policy has to be named here.
    nros_cc_flags::gcc_safe_frame_pointer(&mut freertos);
    nros_cc_flags::header_deps::track_header_deps(&mut freertos);
    // GitHub #6795 -- the one kernel-archive name zpico-sys's link edge names.
    nros_cc_flags::compile_commands::compile(
        &mut freertos,
        nros_board_build::freertos_build::KERNEL_ARCHIVE,
    );

    // --- Build lwIP ---
    let mut lwip = cc::Build::new();
    configure_cflags(&mut lwip);
    add_freertos_includes(&mut lwip, &freertos_dir, &port_dir, &freertos_config_dir);
    add_lwip_includes(&mut lwip, &lwip_dir);
    apply_heap_kb(&mut lwip);
    for src in &[
        // Core
        "src/core/init.c",
        "src/core/def.c",
        "src/core/dns.c",
        "src/core/inet_chksum.c",
        "src/core/ip.c",
        "src/core/mem.c",
        "src/core/memp.c",
        "src/core/netif.c",
        "src/core/pbuf.c",
        "src/core/raw.c",
        "src/core/stats.c",
        "src/core/sys.c",
        "src/core/tcp.c",
        "src/core/tcp_in.c",
        "src/core/tcp_out.c",
        "src/core/timeouts.c",
        "src/core/udp.c",
        // IPv4 + IGMP for RTPS SPDP multicast
        "src/core/ipv4/etharp.c",
        "src/core/ipv4/icmp.c",
        "src/core/ipv4/ip4.c",
        "src/core/ipv4/ip4_addr.c",
        "src/core/ipv4/ip4_frag.c",
        "src/core/ipv4/igmp.c",
        // API (sockets)
        "src/api/api_lib.c",
        "src/api/api_msg.c",
        "src/api/err.c",
        "src/api/if_api.c",
        "src/api/netbuf.c",
        "src/api/netdb.c",
        "src/api/netifapi.c",
        "src/api/sockets.c",
        "src/api/tcpip.c",
        // Netif
        "src/netif/ethernet.c",
    ] {
        lwip.file(lwip_dir.join(src));
    }
    // FreeRTOS sys_arch: lwIP's own contrib file, compiled through the
    // family's wrapper, which moves lwIP's TLS slot off the port's and creates
    // its threads FPU-aware. The wrapper includes "sys_arch.c" from the
    // contrib directory.
    // GitHub #7104.
    lwip.include(lwip_dir.join("contrib/ports/freertos"));
    lwip.file(manifest_dir.join("c/nros_lwip_sys_arch.c"));
    // issue 0478 — cc-rs would hand arm-none-eabi-gcc the clang-only
    // `-mno-omit-leaf-frame-pointer`, which gcc REJECTS. These sites route
    // through neither shared helper, so the policy has to be named here.
    nros_cc_flags::gcc_safe_frame_pointer(&mut lwip);
    nros_cc_flags::header_deps::track_header_deps(&mut lwip);
    nros_board_build::freertos_build::require_kernel_layout(&mut lwip);
    nros_cc_flags::compile_commands::compile(&mut lwip, "lwip");

    // --- Build nros-platform-freertos C port ---
    // First-party sibling C source/headers. Resolved through the shared
    // path helper (issue 0491): env override first, otherwise the in-repo
    // default — the same answer `just/sdk-env.just` exports, so an unset
    // variable is no longer a panic. It WAS one, and that made
    // `logging-smoke-freertos-mps2` (the one FreeRTOS row with no `[env]`
    // block) unbuildable outside `just` — which `rust-fixture-stale.sh`, whose
    // stderr goes to /dev/null, read as "not stale" for a fixture whose build
    // could not even start.
    let nros_platform_freertos_dir = nros_build_paths::nros_platform_freertos_src();
    let nros_platform_cffi_include = nros_build_paths::nros_platform_cffi_include();
    let mut platform = cc::Build::new();
    configure_cflags(&mut platform);
    add_freertos_includes(
        &mut platform,
        &freertos_dir,
        &port_dir,
        &freertos_config_dir,
    );
    add_lwip_includes(&mut platform, &lwip_dir);
    platform.include(&nros_platform_cffi_include);
    apply_heap_kb(&mut platform);
    // GitHub #7706 -- the kernel above is built with `heap_tlsf.c`.
    platform.define("NROS_FREERTOS_HEAP_TLSF", "1");
    platform.file(nros_platform_freertos_dir.join("platform.c"));
    platform.file(nros_platform_freertos_dir.join("net.c"));
    platform.file(nros_platform_freertos_dir.join("timer.c"));
    // RFC-0141 D2 (phase-582 W1d) -- the image's `[knobs.clock]` list, as
    // defines, plus the selection-named TU when it names `board`, from the ONE
    // reader every copy of a port's clock code takes them from. The cmake road
    // compiles this same `platform.c` into `libnros_platform_freertos.a`
    // (`nros_clock_selection_apply`, NanoRosClockSelection.cmake), and an image
    // can link both: copies with different defines would make the wall clock
    // depend on which archive the linker scanned first.
    let clock = nros_zephyr_build::clock_selection::clock_selection();
    if let Some(sel) = &clock {
        for (name, value) in sel.c_defines() {
            platform.define(name, value.as_str());
        }
        if sel.board() {
            platform.file(nros_zephyr_build::clock_selection::board_tu(
                &nros_platform_cffi_include,
            ));
        }
    }
    // GitHub #7062 -- a bare-metal port keeps no wall clock of its own (the
    // POSIX port is another crate), so an image that does not select `board`
    // stamps nothing an epoch reader can use. Said at build time, as the boot
    // says it.
    if !clock.as_ref().is_some_and(|s| s.board()) {
        println!(
            "cargo:warning=nano-ros: this FreeRTOS image has no wall clock: the port keeps \
             none and `[knobs.clock] source` does not name `board`, so header.stamp reads 0. \
             For epoch stamps select `source = \"board\"` on a board that defines \
             `nros_board_wall_clock_ns` (mps3-an536-freertos: its PL031 RTC)."
        );
    }
    // issue 0478 — cc-rs would hand arm-none-eabi-gcc the clang-only
    // `-mno-omit-leaf-frame-pointer`, which gcc REJECTS. These sites route
    // through neither shared helper, so the policy has to be named here.
    nros_cc_flags::gcc_safe_frame_pointer(&mut platform);
    nros_cc_flags::header_deps::track_header_deps(&mut platform);
    nros_board_build::freertos_build::require_kernel_layout(&mut platform);
    nros_cc_flags::compile_commands::compile(
        &mut platform,
        nros_board_build::freertos_build::PLATFORM_ARCHIVE,
    );

    // --- Generic glue (freertos_hooks + network_glue + freertos_run_sched_tasks) ---
    // `c/freertos_hooks.c` provides the FreeRTOS task hooks +
    // semihosting helpers. `c/network_glue.c` provides the lwIP
    // init + FFI surface Rust calls; both invoke
    // `nros_board_*` weak hooks the overlay implements (152.1.B.2).
    // `c/freertos_run_sched_tasks.c` (Phase 274.W3) implements
    // `nros_board_freertos_run_sched_tasks` for embedded C/C++ multi-sched-task entries
    // (RFC-0015 Model 1): one FreeRTOS task per sched task over one shared session.
    // nros-cpp C FFI symbols are forward-declared and resolved at link time.
    let mut glue = cc::Build::new();
    configure_cflags(&mut glue);
    add_freertos_includes(&mut glue, &freertos_dir, &port_dir, &freertos_config_dir);
    add_lwip_includes(&mut glue, &lwip_dir);
    apply_heap_kb(&mut glue);
    glue.file(manifest_dir.join("c/freertos_hooks.c"));
    glue.file(manifest_dir.join("c/network_glue.c"));
    // phase-370 W1 — the kernel-only half of what `network_glue.c` used to be.
    // Split out so a board with no lwIP can compile it; this lane compiles both.
    glue.file(manifest_dir.join("c/freertos_task_glue.c"));
    // GitHub #7073 -- the trace ring's drain task, inert without the ring.
    glue.file(manifest_dir.join("c/freertos_trace_capture.c"));
    glue.file(manifest_dir.join("c/freertos_run_sched_tasks.c"));
    // phase-432 W3.1 — the C-ABI single-executor entry, the C twin of
    // `FreertosBoard::run_components`. SHARED with every other RTOS board
    // (`nros_board_rtos_run_components`): the single-executor path differs only
    // in a per-tick yield, so three copies would be three chances to drift.
    glue.file(manifest_dir.join("../nros-board-common/c/nros_rtos_run_components.c"));
    // issue 1753 — the never-exits C++ static-object ABI, shared with ThreadX.
    glue.file(manifest_dir.join("../nros-board-common/c/cxx_static_abi.c"));
    // issue 0478 — cc-rs would hand arm-none-eabi-gcc the clang-only
    // `-mno-omit-leaf-frame-pointer`, which gcc REJECTS. These sites route
    // through neither shared helper, so the policy has to be named here.
    nros_cc_flags::gcc_safe_frame_pointer(&mut glue);
    nros_cc_flags::header_deps::track_header_deps(&mut glue);
    nros_board_build::freertos_build::require_kernel_layout(&mut glue);
    nros_cc_flags::compile_commands::compile(&mut glue, "freertos_glue");

    // issue 1580 — the rebuild edge for all four archives above: every file
    // the compiler OPENED (sources, FreeRTOSConfig.h / lwipopts.h /
    // arch/cc.h, the kernel + lwIP + platform-cffi headers), replayed from its
    // `-MMD` depfiles. This replaces a hand list — four glue sources, three
    // config headers and directory watches on the kernel, lwIP, the platform
    // port and the cffi include dir — which was blind to any header outside
    // those paths and scanned two whole vendored trees on every build. One
    // call after the LAST compile: the four builds share this OUT_DIR and the
    // helper consumes every depfile it reads.
    nros_cc_flags::header_deps::emit_header_deps(&PathBuf::from(
        env::var("OUT_DIR").expect("OUT_DIR"),
    ));

    // --- Link order (link-lib propagates transitively to overlays + final binary) ---
    println!(
        "cargo:rustc-link-lib=static={}",
        nros_board_build::freertos_build::PLATFORM_ARCHIVE
    );
    println!("cargo:rustc-link-lib=static=freertos_glue");
    println!("cargo:rustc-link-lib=static=lwip");
    println!(
        "cargo:rustc-link-lib=static={}",
        nros_board_build::freertos_build::KERNEL_ARCHIVE
    );
    // Newlib and libgcc AFTER the archives above, so the platform object's
    // strong `__malloc_lock` / `__malloc_unlock` come first on the link line and
    // libc's do-nothing pair is never taken. GitHub #6926.
    nros_board_build::freertos_build::link_newlib();

    // --- Rerun triggers ---
    // Compiled inputs are declared by `emit_header_deps` above (issue 1580);
    // what is left here is what no compiler reads: this script, and the env
    // VALUES below.
    println!("cargo:rerun-if-changed=build.rs");
    // issue 0491 — `FREERTOS_DIR` / `LWIP_DIR` / `FREERTOS_CONFIG_DIR` /
    // `NROS_PLATFORM_*` are PATHS and are deliberately NOT fingerprinted as
    // strings: cargo compares an env value textually, and one directory has a
    // different spelling per example leaf (`relative = true`), from `just`
    // (absolute) and from a bare build (unset). Their CONTENT is watched
    // instead, through the depfiles above. `FREERTOS_PORT` (a port NAME) and
    // `FREERTOS_CFLAGS` (a value) stay — a change in either really is a
    // different compile.
    println!("cargo:rerun-if-env-changed=FREERTOS_PORT");
    println!("cargo:rerun-if-env-changed=FREERTOS_CFLAGS");
}

/// A REQUIRED path variable, canonicalised (issue 0491) — never fingerprinted
/// as a string. The three callers below sit behind the `FREERTOS_DIR` guard,
/// so "unset" is already handled as "not a FreeRTOS build".
///
/// issue 1527 — this used to be `canonical(env::var(name))`, which
/// canonicalises and does NOT apply issue 1280's three-valued rule. A private
/// helper NAMED like the shared one is the worst shape for that: it reads as
/// the sanctioned resolver at every call site, and because it takes the
/// variable name as an ARGUMENT no literal-matching probe can see which
/// variables lost the rule. `nros_build_paths::env_path` canonicalises too, so
/// 0491's reason for this helper is kept, not traded away.
fn env_path(name: &str) -> PathBuf {
    nros_build_paths::env_path(name).unwrap_or_else(|| {
        panic!(
            "{name} not set — overlays should set it via \
             `.cargo/config.toml [env]` or the user must export it"
        )
    })
}
