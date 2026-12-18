//! Build script for nros-board-mps3-an536-freertos (phase-385 W1).
//!
//! Per-board wiring only. phase-471 W2 — the recipe itself is
//! `nros_board_common::freertos_build::run_overlay`, the runner the FreeRTOS
//! family gained to match the one NuttX and ThreadX-RISCV have had since
//! phase-337; this file states only what is true of THIS board. Everything
//! generic (cflag resolution via the `[arch.cortex-r52]` profile, FreeRTOS/lwIP
//! include dirs, the `NROS_APP_CONFIG` emitter, newlib discovery for the right
//! multilib) lives there; the FreeRTOS kernel, lwIP, `nros-platform-freertos`
//! and the generic C glue are compiled by `nros-board-freertos/build.rs` and
//! propagate transitively.
//!
//! Kernel + port: the in-tree `GCC_ARM_CRX_NOGIC` (upstream's enum for
//! `portable/GCC/ARM_CRx_No_GIC`, phase-349 W3), with no override
//! expected. Unlike the S32Z270 sibling there is no licensing seam here —
//! that port needs a board-supplied tick and GIC, which is exactly what
//! `c/board_an536.c` provides, so a clean checkout is RUNNABLE, not merely
//! link-complete. `FREERTOS_DIR`/`FREERTOS_PORT` still honour the family
//! convention for anyone experimenting with another port.

use nros_board_common::freertos_build::{
    Overlay, OverlayEnv, add_freertos_includes, add_lwip_includes, configure_cflags, run_overlay,
};

fn main() {
    run_overlay(&Overlay {
        // #6203 — the LAN9118 lwIP netif driver `board_an536.c` calls into,
        // compiled here as on the mps2 board. CMake builds it as its own
        // `lan9118_lwip` target; the cargo road (a Rust image) had no producer,
        // so a Rust image failed at link on `lan9118_lwip_*`.
        extra_archives: Some(&|env: &OverlayEnv| {
            let lan9118_dir = nros_build_paths::nros_lan9118_lwip_dir();
            let mut lan9118 = cc::Build::new();
            configure_cflags(&mut lan9118);
            add_freertos_includes(
                &mut lan9118,
                &env.freertos_dir,
                &env.port_dir,
                &env.freertos_config_dir,
            );
            add_lwip_includes(&mut lan9118, &env.lwip_dir);
            lan9118.include(lan9118_dir.join("include"));
            lan9118.file(lan9118_dir.join("src/lan9118_lwip.c"));
            // issue 0478 — no clang-only frame-pointer flag for arm-none-eabi-gcc.
            nros_cc_flags::gcc_safe_frame_pointer(&mut lan9118);
            nros_cc_flags::header_deps::track_header_deps(&mut lan9118);
            nros_cc_flags::compile_commands::compile(&mut lan9118, "lan9118_lwip");
            // issue 1580 — watch what the compile opened, not the driver dir.
            nros_cc_flags::header_deps::emit_header_deps(&env.out_dir);
        }),
        // issue 1561 — `board_an536.c` includes `lan9118_lwip.h` for its strong
        // netif overrides. This overlay was copied from the S32Z270 one, whose
        // netif is consumer-side and which therefore adds no such include, so
        // the crate could not compile its own board C file from cargo at all.
        // `cmake/board/nano-ros-board-mps3-an536-freertos.cmake` has carried
        // the same include, with the same reason, since phase-385; the fact now
        // holds on both roads; the driver itself is compiled above.
        configure_glue: Some(&|_env: &OverlayEnv, build: &mut cc::Build| {
            build.include(nros_build_paths::nros_lan9118_lwip_dir().join("include"));
        }),
        // Only the archive compiled in THIS build script gets a link-lib line;
        // `nros-board-freertos`'s propagate through the dep chain.
        extra_link_libs: &["lan9118_lwip"],
        ..Overlay::new(
            "nros-board-mps3-an536-freertos",
            "an536.ld",
            "GCC_ARM_CRX_NOGIC",
            // GitHub #7062 -- the PL031 wall clock, its own (weak) object.
            &["c/board_an536.c", "c/board_an536_rtc.c"],
        )
    });
}
