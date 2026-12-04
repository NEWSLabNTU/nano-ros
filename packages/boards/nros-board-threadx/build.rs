//! Phase 152.2.B.3 (Option C) — generic ThreadX kernel +
//! `nros-platform-threadx` C-port build.
//!
//! Compiles two static archives every ThreadX overlay links
//! transitively:
//!
//! | Archive                       | Contents                            |
//! |-------------------------------|-------------------------------------|
//! | `libthreadx_kernel.a`         | kernel `common/src/*.c` + port C    |
//! | `libnros_platform_threadx.a`  | C port for `nros_platform_*` ABI    |
//!
//! NetX-Duo / NSOS, port `.S` assembly, board-specific drivers,
//! and the `tx_application_define` glue stay per-overlay
//! because the NetX variant choice (NSOS shim vs full
//! NetX-Duo + virtio-net) and arch ASM diverge too much for a
//! shared compile.
//!
//! Required env vars (read from the user's environment; the
//! repo's `.envrc` sets defaults; per-target justfile recipes
//! override for non-Linux ports):
//!
//! | Var                       | Purpose                                          |
//! |---------------------------|--------------------------------------------------|
//! | `THREADX_DIR`             | ThreadX kernel source root                       |
//! | `THREADX_PORT`            | Portable layer (e.g. `linux/gnu`, `risc-v64/gnu`)|
//! | `THREADX_CONFIG_DIR`      | Overlay dir with `tx_user.h`                     |
//! | `THREADX_EXTRA_INCLUDES`  | Colon-sep extra kernel includes; a relative one is inside the kernel tree |
//! | `THREADX_CFLAGS`          | Extra cflags (via `apply_threadx_cflags`)        |
//! | `NETX_DIR`                | NetX-Duo source root (required for platform-threadx)|
//! | `NETX_CONFIG_DIR`         | Overlay dir with `nx_user.h`                     |
//! | `NETX_EXTRA_INCLUDES`     | Colon-sep extra NetX includes (optional)         |
//!
//! Bare `cargo check -p nros-board-threadx` (no env vars) is a
//! no-op + warning so the crate's surface compiles standalone.

use std::{env, path::PathBuf};

// issue 0491 — the ONE path-input helper, reached through the build-helper
// crate this script already deps.
use nros_board_common::nros_build_paths;

fn main() {
    // Issue 1779 — ONE nros_platform_* provider per linked graph. Asked first,
    // so the answer does not depend on whether the ThreadX sources happen to be
    // initialised here: `cargo test --workspace` unifies the POSIX port into
    // this crate's host test binary, and the ThreadX port below (whole-archive)
    // then defined every symbol a second time.
    if nros_board_common::platform_port::defer_to_graph_provider("nros-board-threadx", "ThreadX") {
        println!("cargo:rerun-if-changed=build.rs");
        return;
    }

    // phase-484 W2c (RFC-0103 D4) — LOCATED, not read from an export:
    // `$THREADX_DIR` (re-rooted), else the store, else this checkout. Found
    // nowhere → skip with the ladder's own report.
    let threadx_dir = match nros_build_paths::locate::try_source("threadx") {
        Ok(d) => d,
        Err(why) => {
            println!(
                "cargo:warning=nros-board-threadx: skipping kernel + platform-threadx \
                 compile — {}",
                why.replace('\n', "; ")
            );
            println!("cargo:rerun-if-changed=build.rs");
            return;
        }
    };

    let port_subpath = env::var("THREADX_PORT").unwrap_or_else(|_| "linux/gnu".to_string());

    // issue 0288 — skip the C build when the selected PORT does not match the
    // target we are building for.
    //
    // The gate below already picks the cross COMPILER by triple, but the
    // sources are compiled either way, and the RISC-V port's C carries RISC-V
    // inline asm. Host-building it hands `csrrci`/`csrrs` to the host
    // assembler:
    //
    //     tx_trace_object_register.c:292: Error: no such instruction:
    //     `csrrci %rax,mstatus,0x08'
    //
    // which makes every package depping this board un-host-buildable — and the
    // source-metadata probe host-compiles exactly such packages to record their
    // callback slots (issue 0288).
    //
    // The triple ALONE cannot decide this: `threadx-linux` is a real ThreadX
    // board that builds for the HOST triple, whatever that is, so "skip when
    // the target is a host triple" would break it. The honest discriminator is
    // the PORT: a cross port selected while building for a host triple means we
    // are host-tooling, not building firmware.
    //
    // This used to say "whose target IS `x86_64-unknown-linux-gnu`". That was
    // true only on an x86 machine — the board pinned that literal until issue
    // 0582 removed it, since a literal triple is a host pin on one host and a
    // cross compile everywhere else. The logic below never depended on it (it
    // keys on the port, which is right); only the premise was wrong.
    {
        let target = env::var("TARGET").unwrap_or_default();
        let host = env::var("HOST").unwrap_or_default();

        // issue 1309 / phase-451 W4 — THIS GUARD USED TO ASK ONLY ONE OF THE TWO
        // QUESTIONS, and the unasked one is where both failures came from.
        //
        // It read: "is the port riscv64 while TARGET is not?" — and said of the
        // other case, verbatim, that "`linux/gnu` is host-native by definition".
        // Which is true of the PORT and says nothing about the TARGET. So a
        // cross build that inherited the default port compiled the POSIX
        // simulation layer for bare metal and died inside the vendored header
        // (`<semaphore.h>`, no such file) — measured on `thumbv7em-none-eabihf`
        // when membership put this crate in `check::workspace-embedded`, and
        // recorded again as issue 1355 for `threadx_riscv64`.
        //
        // Asked symmetrically: a host-native port needs a host TARGET, exactly
        // as a cross port needs its own.
        let port_arch: Option<&str> = if port_subpath.starts_with("risc-v64") {
            Some("riscv64")
        } else {
            None // `linux/gnu` — host-native, checked against HOST below
        };
        let mismatch = match port_arch {
            Some(arch) => (!target.starts_with(arch)).then(|| arch.to_string()),
            None => (!host.is_empty() && target != host).then(|| host.clone()),
        };
        if let Some(wanted) = mismatch {
            println!(
                // issue 0288.
                "cargo:warning=nros-board-threadx: THREADX_PORT={port_subpath} targets \
                 {wanted} but TARGET={target}; skipping the ThreadX C build. The crate still \
                 compiles as a Rust shell so host tooling can build packages that dep it \
."
            );
            // issue 1586 — the port NAME decided this skip, so it is an input
            // here too (TARGET is a different unit by construction).
            println!("cargo:rerun-if-env-changed=THREADX_PORT");
            println!("cargo:rerun-if-changed=build.rs");
            return;
        }

        // issue 1309 — AND A VARIABLE THAT RESOLVES IS NOT A TREE THAT EXISTS.
        // `activate.sh` exports `THREADX_DIR` unconditionally, so the guard at
        // the top of `main` passes in a checkout where
        // `third-party/threadx/kernel` was never initialised — the normal state
        // of `check-compile-smoke` and `check-test-targets`, which are on the
        // required `CI` context and check out no submodule but `play_launch`.
        // Membership is what made that reachable, and the panic below named the
        // port rather than the submodule:
        //
        //     ThreadX port `linux/gnu` not found at .../ports/linux/gnu
        //
        // Skipping rather than panicking, and it is the same answer
        // `nros-board-freertos` already carries for the same reason: a `cargo
        // check` of this crate's RUST is what membership is FOR and needs no
        // kernel, while an image that links the archive still fails — with this
        // warning in the same log, naming the command that fixes it.
        let port_inc = threadx_dir.join("ports").join(&port_subpath).join("inc");
        if !port_inc.is_dir() {
            println!(
                "cargo:warning=nros-board-threadx: THREADX_DIR is set but the port sources \
                 are absent ({} not found); skipping the ThreadX C build. Run `nros setup \
                 --source threadx` (in a nano-ros checkout, `git submodule update --init \
                 third-party/threadx/kernel`). A link of this board will fail until you do.",
                port_inc.display()
            );
            // issue 1586 — the absence is an INPUT: without an edge, the
            // submodule init this warning asks for leaves the script Fresh and
            // replays the cached warning. Watch the kernel root (an empty dir
            // while uninitialised) and this script.
            nros_build_paths::watch_skip_cause(&threadx_dir);
            println!("cargo:rerun-if-env-changed=THREADX_PORT");
            println!("cargo:rerun-if-changed=build.rs");
            return;
        }
    }
    // phase-484 W2b (RFC-0103 D1) — `tx_user.h`'s dir is a BOARD fact, stated
    // by the overlay's `nros-board.toml` and carried here by the generated
    // cargo config. With no board in the build there is no right answer: skip
    // the C compile, as for an absent submodule, rather than compile against
    // the one board `just/sdk-env.just` used to default it to.
    let Some(config_dir) = nros_build_paths::env_path("THREADX_CONFIG_DIR") else {
        println!(
            "cargo:warning=nros-board-threadx: no board stated THREADX_CONFIG_DIR (a \
             board's nros-board.toml supplies it); skipping the ThreadX C build. A link \
             of this board will fail until a board is selected."
        );
        // A NAME, not the path (issue 0491): every ThreadX board states
        // `THREADX_PORT` beside its config dir, so selecting one re-runs this.
        println!("cargo:rerun-if-env-changed=THREADX_PORT");
        println!("cargo:rerun-if-changed=build.rs");
        return;
    };
    // phase-471 W6 — a LIST is not exempt from issue 1280, and this file is
    // where that showed: `THREADX_DIR` two screens up goes through `env_path`,
    // while these elements were canonicalised and re-rooted nowhere. The
    // producer is `cmake/board/nano-ros-board-rv-virt-threadx.cmake`, which
    // writes `${THREADX_DIR}/ports/…/qemu_virt` from a bare `$ENV{THREADX_DIR}`
    // — so in a linked worktree the kernel SOURCES came from here and
    // `csr.h`/`plic.h`/`uart.h`/`hwtimer.h` came from the checkout the parent
    // shell had activated. Two trees in one `cc::Build`.
    //
    // phase-484 W3c (RFC-0103 D5) — a RELATIVE element is relative to the
    // located ThreadX tree, so a board descriptor names a directory INSIDE the
    // kernel (`ports/risc-v64/gnu/example_build/qemu_virt`) without spelling
    // where the kernel is — which may be the store copy, not the checkout.
    let extra_kernel_includes: Vec<PathBuf> =
        nros_build_paths::env_path_list("THREADX_EXTRA_INCLUDES")
            .into_iter()
            .map(|p| {
                if p.is_relative() {
                    threadx_dir.join(p)
                } else {
                    p
                }
            })
            .collect();

    let threadx_port_dir = threadx_dir.join("ports").join(&port_subpath);
    assert!(
        threadx_port_dir.join("inc").exists(),
        "ThreadX port `{}` not found at {}",
        port_subpath,
        threadx_port_dir.display()
    );

    // phase-337 W4.a — an in-tree ARCH-PORT OVERRIDE for this `THREADX_PORT`,
    // if one exists. `risc-v64/gnu` has one
    // (`nros-board-threadx-port-riscv64`) because upstream types `ULONG` as 8
    // bytes there and NetX Duo's packet code needs 4; `linux/gnu` has none
    // because upstream already types it as 4.
    //
    // Its `inc/` MUST precede the upstream port's `inc/`: the forked
    // `tx_port.h` shadows upstream's, and losing that precedence compiles
    // cleanly and corrupts packets at runtime. This is why the override is
    // NOT folded into `THREADX_EXTRA_INCLUDES`, which is appended after.
    let port_override_inc = port_override_inc_dir(&port_subpath);

    // ---- Build ThreadX kernel (C only — port `.S` stays per-overlay) ----
    let mut kernel = cc::Build::new();
    configure(&mut kernel);
    kernel.include(&config_dir);
    if let Some(inc) = &port_override_inc {
        kernel.include(inc);
    }
    kernel
        .include(threadx_dir.join("common/inc"))
        .include(threadx_port_dir.join("inc"));
    for p in &extra_kernel_includes {
        kernel.include(p);
    }
    nros_board_common::threadx_sources::add_threadx_kernel_sources(&mut kernel, &threadx_dir);
    nros_board_common::threadx_sources::add_threadx_port_sources(
        &mut kernel,
        &threadx_dir,
        &port_subpath,
    );
    // Same position-independence problem as the platform archive below, for the
    // kernel's own API: zpico's `c/platform/threadx/task.c` calls
    // `_txe_event_flags_delete` &c from inside the zpico-sys rlib, which lands
    // after this archive on the link line.
    //
    // Scoped to the HOSTED port on purpose. Whole-archiving the kernel pulls all
    // ~190 objects, which is free for a Linux simulation binary but is exactly
    // the kind of image growth that matters on the bare-metal RISC-V port — and
    // that port links fine as-is, so it keeps demand-driven member selection.
    if port_subpath.starts_with("linux") {
        kernel.link_lib_modifier("+whole-archive");
    }
    nros_cc_flags::header_deps::track_header_deps(&mut kernel);
    nros_cc_flags::compile_commands::compile(&mut kernel, "threadx_kernel");

    // ---- Build nros-platform-threadx C port ----
    // Needs threadx + netx includes. NETX_DIR is required because
    // `net.c` includes `nxd_bsd.h`. Bare-metal overlays without
    // NetX-Duo per-port dir simply leave `NETX_EXTRA_INCLUDES` empty.
    let netx_dir = nros_build_paths::locate::source("threadx-netxduo");
    // Same rule, same reason — see `THREADX_EXTRA_INCLUDES` above.
    let extra_netx_includes: Vec<PathBuf> = nros_build_paths::env_path_list("NETX_EXTRA_INCLUDES");

    let mut platform = cc::Build::new();
    configure(&mut platform);
    platform.include(&config_dir);
    if let Some(inc) = &port_override_inc {
        platform.include(inc);
    }
    platform
        .include(threadx_dir.join("common/inc"))
        .include(threadx_port_dir.join("inc"))
        .include(netx_dir.join("common/inc"))
        .include(netx_dir.join("addons/BSD"));
    // Auto-include the matching NetX port inc dir if it exists
    // (Linux uses `ports/linux/gnu/inc` for `nx_port.h`; bare-
    // metal RISC-V has no NetX port dir and uses its overlay's
    // `config_dir` instead).
    let netx_port_inc = netx_dir.join("ports").join(&port_subpath).join("inc");
    if netx_port_inc.exists() {
        platform.include(&netx_port_inc);
    }
    for p in &extra_kernel_includes {
        platform.include(p);
    }
    for p in &extra_netx_includes {
        platform.include(p);
    }
    nros_board_common::threadx_sources::add_nros_platform_threadx_build(&mut platform);
    // `+whole-archive` on the platform ABI: its only consumers are the RMW
    // shims (zpico's `platform_aliases.o` holds `U nros_platform_udp_open` &c),
    // and those objects arrive BUNDLED INSIDE the zpico-sys rlib rather than as
    // their own `-l`. That puts them after this archive on the link line, so a
    // plain static lib is scanned before anything references it, every member is
    // discarded as unused, and the link dies on ~20 undefined
    // `nros_platform_{tcp,udp}_*`. Pulling it in whole makes resolution
    // independent of position. 3 objects (platform/net/timer), so the size cost
    // is nil — same force-link class as the RMW backend's `#[no_mangle]`
    // exports (issues 0155/0163).
    //
    // Set on the cc::Build, NOT as a second `cargo:rustc-link-lib` line:
    // `compile()` emits its own directive, and two directives naming one lib
    // with different modifiers is a hard rustc error ("overriding linking
    // modifiers from command line is not supported").
    platform.link_lib_modifier("+whole-archive");
    nros_cc_flags::header_deps::track_header_deps(&mut platform);
    nros_cc_flags::compile_commands::compile(&mut platform, "nros_platform_threadx");

    // issue 1580 — the rebuild edge for BOTH archives: every file the compiler
    // opened (the kernel + port sources, tx_user.h / nx_user.h from the config
    // dir, the port-override tx_port.h, the NetX + platform-cffi headers, the
    // platform port's own sources). Before this the KERNEL had no source edge
    // at all — only `config_dir` and the extra include dirs were watched — so
    // an edit under `third-party/threadx/kernel` reused the old objects. One
    // call after the LAST compile: both builds share this OUT_DIR.
    nros_cc_flags::header_deps::emit_header_deps(&PathBuf::from(
        env::var("OUT_DIR").expect("OUT_DIR"),
    ));

    // Link order (reverse dependency): platform → kernel. BOTH halves are
    // emitted by their own `compile()` above, carrying whatever link modifier
    // was set on that `cc::Build`. Re-emitting either here as a bare
    // `cargo:rustc-link-lib=static=…` would name the same lib a second time
    // without the modifier, which rustc rejects outright ("overriding linking
    // modifiers from command line is not supported").

    // Rerun triggers
    println!("cargo:rerun-if-changed=build.rs");
    // The PORT is a NAME (`risc-v64/gnu`) — a different value really is a
    // different compile, so it stays fingerprinted.
    println!("cargo:rerun-if-env-changed=THREADX_PORT");
    // issue 0491 — every other variable here names a DIRECTORY, and a
    // directory has one spelling per example leaf (`relative = true` in the
    // leaf's `.cargo/config.toml`, resolved against THAT leaf), another from
    // `just`, and none at all from a bare build. Cargo compares the value as
    // text, so fingerprinting it made the six ThreadX rows sharing one
    // `--target-dir` invalidate each other forever. Their CONTENT — the
    // overlay `config/` headers (`tx_user.h`, `nx_user.h`), the extra include
    // dirs, both vendored kernels — is declared by the depfiles above, which
    // name exactly the files the compiler opened (issue 1580; this used to
    // be a `watch_path` per directory, blind to everything outside them).
}

/// phase-337 W4.a — the in-tree arch-port override for a `THREADX_PORT`
/// value, if there is one.
///
/// ONE table, keyed by the port subpath, so the family driver never grows a
/// second spelling of a port path. The path itself comes from the port
/// crate's own manifest dir, not from a relative walk.
fn port_override_inc_dir(port_subpath: &str) -> Option<PathBuf> {
    let dir = match port_subpath {
        "risc-v64/gnu" => nros_board_threadx_port_riscv64::inc_dir(),
        // `linux/gnu` and every other upstream port is used as shipped.
        _ => return None,
    };
    // Its `tx_port.h` is an included header, so the depfiles declare it.
    Some(dir)
}

fn configure(build: &mut cc::Build) {
    build
        .opt_level(2)
        .flag("-ffunction-sections")
        .flag("-fdata-sections")
        .flag("-Wno-unused-parameter")
        .flag("-Wno-sign-compare")
        .define("TX_INCLUDE_USER_DEFINE_FILE", None)
        .define("NX_INCLUDE_USER_DEFINE_FILE", None)
        .warnings(false);
    // issue 0383 — implicit-function-declaration / int-conversion as errors
    // (`warnings(false)` only omits `-Wall`/`-Wextra`; cc-rs passes no `-w`).
    nros_cc_flags::strict_decls(build);
    // RISC-V cross-compile env. Detect by target triple, NOT by
    // THREADX_PORT, so a host-tooled `cargo check` doesn't
    // accidentally pick up the cross compiler.
    if env::var("TARGET")
        .map(|t| t.starts_with("riscv64"))
        .unwrap_or(false)
    {
        // issue 1562 (RESOLVED) — the compiler, archiver, ISA/ABI flags and the
        // picolibc probe all come from `nros_board_common::arch_flags::riscv64`
        // now. The exemption marker that sat here named this issue; the copy it
        // exempted had already drifted from the original, and in the direction
        // issue 0678 fixed — this one fell back to a hardcoded
        // `/usr/lib/picolibc/riscv64-unknown-elf`, which is what paired the
        // xPack compiler with Debian's picolibc.
        nros_board_common::arch_flags::riscv64::configure(build);
        nros_board_common::arch_flags::riscv64::add_picolibc_include(build);
    }
    // THREADX_CFLAGS hook for further per-overlay extension.
    nros_board_common::threadx_sources::apply_threadx_cflags(build);
}
