//! Build script for nros-board-threadx-linux
//!
//! Phase 152.2.B.3 (Option C) — kernel + `nros-platform-threadx`
//! compile lifted into the generic `nros-board-threadx` crate's
//! own `build.rs`. This overlay's build script now only owns the
//! Linux-specific bits:
//!
//!   - NSOS-netx BSD shim (`libnsos_netx.a`)
//!   - Board-specific glue + shared `threadx_hooks.c`
//!     (`libglue.a`)
//!   - `pthread` link line
//!   - Phase 212.M-F.10.3 — `NROS_APP_CONFIG` symbol emission. The
//!     shipped `<rclc/detail/app_config.h>` non-Zephyr branch declares the
//!     symbol `extern`; we emit the matching `const` definition into
//!     this board's staticlib so any TU (notably the board's
//!     `startup.c`) that pulls the header resolves it at link time.
//!     Same values as `src/config.rs`'s `Config::default()`: the
//!     resolved `[board.net]` and its `board_net::crate_locator`
//!     (issue 1793).
//!
//! The ThreadX and NetX Duo trees are LOCATED (`nros_build_paths::locate`,
//! RFC-0103 D4/D5: `THREADX_DIR` / `NETX_DIR` override, a local edit, the
//! store, the checkout) — never read from an exported variable.
//!
//! Environment variables (board facts, from the generated cargo config):
//!   `NSOS_NETX_DIR`      — nsos-netx shim source (first-party, defaulted)
//!   `THREADX_CONFIG_DIR` — overlay's `config/` for `tx_user.h`
//!   `NETX_CONFIG_DIR`    — overlay's `config/` for `nx_user.h`
//!
//! `THREADX_PORT` defaults to `linux/gnu` in the generic crate's
//! `build.rs`, so this overlay does not need to override it.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

// issue 0491 — the ONE path-input helper, reached through the build-helper
// crate this script already deps.
use nros_board_common::nros_build_paths;

fn main() {
    // phase-484 W4b (RFC-0103 D1) — the network identity defaults, ONCE: this
    // crate's `[board.net]` over the platform default. First, before any early
    // return, because `src/config.rs` `include!`s what it writes.
    let net = nros_board_common::board_net::emit_for_crate(
        nros_board_common::board_net::ResolvedNet::platform_default(),
    );
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let config_dir = manifest_dir.join("config");

    // issue 1558 — the marker walk, not a hop count (RFC-0101 D3).
    let workspace_root = nros_build_paths::repo_root();

    // Phase 212.M-F.10.3 — emit `const nros_app_config_t NROS_APP_CONFIG`
    // into a board-side TU. Must happen before the `glue` cc::Build below
    // so the emitted .c rides along in the same staticlib (single archive
    // search per link pass). See `emit_app_config_def` for the value
    // contract.
    // issue 1767 item 4 — through the one resolver, not a join of the root.
    let nros_c_include = nros_build_paths::nros_c_include();
    assert!(
        nros_c_include
            .join("rclc/detail/zephyr/app_config.h")
            .exists(),
        "nros-c shipped header not found at {} — expected the M-F.10.1 \
         `extern const` declaration. Is NROS_C_INCLUDE pointing elsewhere?",
        nros_c_include.display()
    );
    let app_config_def_c = emit_app_config_def(&net);

    // phase-484 W3c (RFC-0103 D4/D5) — both trees through the one ladder
    // (env override, local edit, store, checkout), never a raw variable.
    let threadx_dir = nros_build_paths::locate::source("threadx");
    let threadx_port_dir = threadx_dir.join("ports/linux/gnu");
    assert!(
        threadx_port_dir.join("inc").exists(),
        "ThreadX Linux port not found at {}",
        threadx_port_dir.display()
    );
    let netx_dir = nros_build_paths::locate::source("threadx-netxduo");
    assert!(
        netx_dir.join("common/inc").exists(),
        "NetX Duo common/inc/ not found at {} — run `just threadx_linux setup`",
        netx_dir.display()
    );

    // ---- Build nsos-netx (NetX BSD compatibility shim over POSIX) ----
    let nsos_netx_dir = env_path_or(
        "NSOS_NETX_DIR",
        workspace_root.join("packages/drivers/net/nsos-netx"),
    );
    let nsos_src = nsos_netx_dir.join("src/nsos_netx.c");
    assert!(
        nsos_src.exists(),
        "nsos-netx not found at {}",
        nsos_src.display()
    );

    let mut nsos = cc::Build::new();
    configure_linux(&mut nsos);
    nsos.include(nsos_netx_dir.join("include"));
    nsos.file(&nsos_src);
    // phase-521 W6 — the receive notification is a ThreadX thread, so it
    // compiles with the kernel's headers.
    add_threadx_includes(&mut nsos, &threadx_dir, &threadx_port_dir, &config_dir);
    nsos.file(nsos_netx_dir.join("src/nsos_rx_notify.c"));
    // `+whole-archive`, same reason as the platform/kernel archives in
    // `nros-board-threadx`: this shim's callers (`nros-platform-threadx`'s
    // `net.c`, which holds `U nx_bsd_recvfrom` &c) reach the linker from a
    // different archive, and demand-driven member selection dropped this one
    // before those references were seen. One `.c` file, so nothing to save by
    // being clever about it.
    nsos.link_lib_modifier("+whole-archive");
    nros_cc_flags::header_deps::track_header_deps(&mut nsos);
    nros_cc_flags::compile_commands::compile(&mut nsos, "nsos_netx");

    // ---- Build C glue (board-specific weak-hook impls + shared threadx_hooks) ----
    let mut glue = cc::Build::new();
    configure_linux(&mut glue);
    add_threadx_includes(&mut glue, &threadx_dir, &threadx_port_dir, &config_dir);
    // Issue 2624 — the byte pool is sized from the app thread's stack. Issue
    // 2800 — resolved on the knob ladder as the riscv64 board's is; this
    // board's default stays `threadx_hooks.c`'s 64 KiB.
    let app_stack =
        nros_board_common::threadx_qemu_riscv64_build::app_stack_bytes_from_build_env_or(64 * 1024);
    nros_board_common::threadx_sources::add_threadx_hooks_source(&mut glue, app_stack as usize);
    // Issue 2800 — the app thread runs on this stack now (the port's
    // `pthread_attr_setstack`), so it is stated for `nros build`'s stack-floor
    // check, as the riscv64 board states its own.
    nros_board_common::stack_stated::emit(
        &PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")),
        &[nros_board_common::stack_stated::Stated {
            role: "OPEN",
            root: "~app_task_entry_",
            bytes: app_stack,
            knob: "NROS_MEMORY_APP_STACK_BYTES={bytes_kib}",
        }],
    );
    glue.file(manifest_dir.join("c/board_threadx_linux.c"));
    // Phase 212.M-F.10.3 — pull the emitted NROS_APP_CONFIG TU into the
    // same `glue` staticlib. The emitted .c includes the shipped header
    // via `<rclc/detail/zephyr/app_config.h>` to get the `nros_app_config_t`
    // type definition (the include-root path resolves the same struct
    // shipped at the canonical location; the Zephyr Kconfig branch is
    // skipped because `__ZEPHYR__` is unset on a host build).
    glue.include(&nros_c_include);
    glue.file(&app_config_def_c);
    // `+whole-archive` — and here it is load-bearing in a way the net shim's is
    // not. `glue` holds the board's STRONG overrides of weak hooks. Under
    // demand-driven selection a member is pulled only if something already
    // references it, so an override that exists purely to BEAT a weak default is
    // never pulled: the link succeeds, the weak default wins, and the image runs
    // and quietly does nothing. That is not a link error you can read — the
    // logging smoke fixture printed its banner, called the Rust entry, exited 0,
    // and emitted no log lines at all.
    //
    // This archive used to be named a SECOND time as a bare
    // `cargo:rustc-link-lib=static=glue` below, and that duplicate position on
    // the link line is what happened to resolve it. Deleting the duplicate
    // without adding the modifier reintroduced the defect (issue 0582).
    glue.link_lib_modifier("+whole-archive");
    nros_cc_flags::header_deps::track_header_deps(&mut glue);
    nros_cc_flags::compile_commands::compile(&mut glue, "glue");

    // issue 1580 — the rebuild edge for both archives: every file the
    // compiler opened (nsos_netx.c + its headers, board_threadx_linux.c,
    // config/tx_user.h, the ThreadX + nros-c headers). It replaces per-file
    // lines for the two sources and tx_user.h plus a directory watch on the
    // nsos-netx tree, which together saw nothing the glue includes from
    // `packages/api/nros-c/include`. The two TUs this script WRITES into
    // OUT_DIR (the hooks copy, the app-config definition) are outputs and are
    // not declared — see `emit_header_deps`.
    nros_cc_flags::header_deps::emit_header_deps(&PathBuf::from(
        env::var("OUT_DIR").expect("OUT_DIR"),
    ));

    // ---- RFC-0132 D3: the CAN frame driver's `socketcan` backend ----
    // The same `nros-board-linux/c/can_socketcan.c` the linux board compiles:
    // this image is a Linux process, so its CAN device is a SocketCAN one.
    // Pulled on demand; an image that sends no frames links none of it. After
    // the emit above: the helper declares its own compile's headers.
    nros_board_common::can_socketcan::compile_socketcan_backend();

    // ---- Link order (reverse dependency) ----
    // `libnros_platform_threadx.a` + `libthreadx_kernel.a` come from the
    // generic `nros-board-threadx` crate's build.rs (152.2.B.3 lift).
    //
    // `glue` and `nsos_netx` are NOT re-emitted here: each `compile()` above
    // already emits its own `cargo:rustc-link-lib`, and naming a lib a second
    // time without its link modifier is a hard rustc error ("overriding linking
    // modifiers from command line is not supported"). The duplicate lines these
    // replace were an attempt to fix member selection by repeating the archive
    // later on the command line; `+whole-archive` fixes it at the source.
    println!("cargo:rustc-link-lib=pthread");
    // issue 1759 — and glibc itself. The port is C on glibc (pthreads, signals,
    // `setvbuf`, the BSD sockets NSOS forwards to) and the process starts in
    // glibc's crt0 (`__libc_start_main`). rustc links the gnu target with
    // `-nodefaultlibs`; a `std` image got `-lc` from libstd's `libc` crate, so
    // nothing here had to say it. A `#![no_std]` entry (`entry_kind =
    // "board-run"`) links no libstd, and the link failed on `__libc_start_main`,
    // `memcpy`, `socket`, … — the board's own C dependency, stated by the board.
    // GitHub #6830 -- with the unwinder the sysroot `liballoc` needs, which
    // the same missing libstd used to name.
    nros_board_common::hosted_runtime::link_no_std_host_runtime();

    // ---- Rerun triggers ----
    println!("cargo:rerun-if-changed=build.rs");
    // issue 0491 — `THREADX_DIR` / `NETX_DIR` / `NSOS_NETX_DIR` are PATHS and
    // are not fingerprinted as strings (cargo compares an env value textually,
    // and one directory has one spelling per leaf / per `just` / unset). Their
    // CONTENT is what the depfiles above declare.
}

/// A path variable with an in-repo default, canonicalised so every consumer
/// spells it the same way (issue 0491). Never fingerprinted as a string.
///
/// issue 1527 — `canonical(env::var(..))` canonicalises and does NOT apply
/// issue 1280's three-valued rule, so an inherited `THREADX_DIR` / `NETX_DIR`
/// from another checkout outranked this one. Being private and taking the name
/// as an ARGUMENT is what kept that invisible: no literal-matching probe can
/// tell which variables a helper like this resolves.
/// `nros_build_paths::env_path` canonicalises too, so nothing 0491 wanted is
/// traded away — it only adds the rule this was missing.
fn env_path_or(name: &str, default: PathBuf) -> PathBuf {
    nros_build_paths::env_path(name).unwrap_or_else(|| nros_build_paths::canonical(&default))
}

/// Phase 212.M-F.10.3 — Path C: emit the `NROS_APP_CONFIG` definition
/// matching the `extern` declaration shipped in
/// `<rclc/detail/zephyr/app_config.h>`'s non-Zephyr branch (the canonical
/// `nros_app_config_t` storage path on threadx-linux).
///
/// The `.network` block is the board's resolved `[board.net]` and the
/// locator is `board_net::crate_locator`, the same two values
/// `src/config.rs`'s `Config::default()` reads, so the Rust and C roads
/// on this board fall back to one router (issue 1793; the C copy said
/// `tcp/127.0.0.1:7555` while Rust said `tcp/192.0.3.1:7447`). Scheduling
/// fields stay zero — the board has its own ThreadX-thread plumbing and
/// doesn't expose scheduler knobs through `NROS_APP_CONFIG`.
///
/// Returns the absolute path of the emitted .c, ready to feed into a
/// `cc::Build`.
fn emit_app_config_def(net: &nros_board_common::board_net::ResolvedNet) -> PathBuf {
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let dst = out_dir.join("nros_app_config_def.c");

    // Phase 212.M-F.10.3 Path C; `[board.net]` is phase-484 W4b's, the
    // locator fallback issue 1793's.
    let body = format!(
        r#"/* Auto-generated by packages/boards/nros-board-threadx-linux/build.rs:
 * the board-side NROS_APP_CONFIG symbol definition (matches the
 * `extern const` declaration in the shipped
 * <rclc/detail/app_config.h> non-Zephyr branch).
 *
 * The `.network` block is the board's resolved `[board.net]` -- the same
 * value `Config::default()` reads, and so is the locator
 * (`board_net::default_locator`). Do NOT edit by hand.
 */

#include <stdint.h>
/* Canonical path — wrapper at nros-c/include/rclc/detail/app_config.h
 * re-includes rclc/detail/zephyr/app_config.h for the struct type. */
#include <rclc/detail/app_config.h>

const nros_app_config_t NROS_APP_CONFIG = {{
    .transport =
        {{
            .locator = "{locator}",
            .domain_id = 0,
        }},
    .network =
        {network},
    .scheduling = {{0, 0, 0, 0, 0, 0}},
}};
"#,
        network = net.c_network_initializer(),
        locator = nros_board_common::board_net::crate_locator(*net),
    );

    fs::write(&dst, body).expect("failed to write nros_app_config_def.c into OUT_DIR");
    dst
}

fn configure_linux(build: &mut cc::Build) {
    build
        .opt_level(2)
        .flag("-ffunction-sections")
        .flag("-fdata-sections")
        .flag("-Wno-unused-parameter")
        .flag("-Wno-sign-compare")
        .define("TX_INCLUDE_USER_DEFINE_FILE", None)
        .define("NX_INCLUDE_USER_DEFINE_FILE", None);
    build.warnings(false);
    // issue 0383 — implicit-function-declaration / int-conversion as errors
    // (`warnings(false)` only omits `-Wall`/`-Wextra`; cc-rs passes no `-w`).
    nros_cc_flags::strict_decls(build);
    nros_board_common::threadx_sources::apply_threadx_cflags(build);
}

fn add_threadx_includes(
    build: &mut cc::Build,
    threadx_dir: &Path,
    port_dir: &Path,
    config_dir: &Path,
) {
    build
        .include(config_dir)
        .include(threadx_dir.join("common/inc"))
        .include(port_dir.join("inc"));
}
