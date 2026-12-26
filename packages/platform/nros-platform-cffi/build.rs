//! Build-time C compilation for the in-crate integration tests.
//!
//! Two mutually-exclusive features pull in a different platform-ABI
//! provider:
//!
//! - `c-stub-test` (Phase 121.4.a) — counter-bumping no-op stubs in
//!   `tests/c_stubs/platform_stubs.c`. Used to exercise the Rust
//!   extern declarations + macro emission without depending on real
//!   POSIX behaviour.
//! - `posix-c-port` (Phase 121.3.posix / 123.A.1.x.2) — the native C
//!   port living in `../nros-platform-posix/src/platform.c` (was
//!   `nros-platform-posix-c` until the Rust crate of the same name
//!   was deleted). Used by
//!   `tests/c_port_posix.rs` to verify the reference implementation
//!   round-trips through `CffiPlatform`.
//!
//! Both produce the same symbol set; enabling both at once would emit
//! duplicate `#[no_mangle]` definitions. The feature gate enforces
//! one or the other (or neither, for non-test consumers).
//!
//! A third, `chibios-helpers` (GitHub #7725), is not a provider: it compiles
//! the ChibiOS port's pure helpers for `tests/c_port_chibios_helpers.rs` and
//! defines no `nros_platform_*` symbol, so it combines with either.

fn main() {
    println!("cargo:rerun-if-changed=tests/c_stubs/platform_stubs.c");
    println!("cargo:rerun-if-changed=tests/c_stubs/platform_stubs.h");
    // phase-364 W2 — the ABI HEADER is an input to every C file below, and was
    // not watched. Editing `<nros/platform.h>` therefore did not rebuild the
    // port, which is how a deliberately-broken `_Static_assert` bound went
    // undetected while being tested: cargo had nothing to rebuild. Same shape as
    // issue 0196 (a probe blind to one of its inputs).
    println!("cargo:rerun-if-changed=../nros-platform-api/include/nros/platform.h");
    println!("cargo:rerun-if-changed=../nros-platform-api/include/nros/platform_net.h");
    println!("cargo:rerun-if-changed=../nros-platform-api/include/nros/platform_timer.h");
    println!("cargo:rerun-if-changed=../nros-platform-api/include/nros/platform_can.h");
    println!("cargo:rerun-if-changed=../nros-platform-posix/src/platform.c");
    println!("cargo:rerun-if-changed=../nros-platform-posix/src/net.c");
    println!("cargo:rerun-if-changed=../nros-platform-posix/src/timer.c");
    println!("cargo:rerun-if-changed=../nros-platform-posix/src/termination.c");

    // Issue 1779 — say which `nros_platform_*` provider this crate compiled,
    // to every dependent's build script (`links = "nros_platform_cffi"` turns
    // this into `DEP_NROS_PLATFORM_CFFI_ABI_PROVIDER`). The two features below
    // are mutually exclusive inside THIS crate; the same rule across crates —
    // one provider per linked graph — is enforced by the board build scripts
    // that read this (`nros_board_build::platform_port`).
    let provider = if cfg!(feature = "posix-c-port") {
        "posix"
    } else if cfg!(feature = "c-stub-test") {
        "stubs"
    } else {
        "none"
    };
    println!("cargo:abi_provider={provider}");

    #[cfg(all(feature = "c-stub-test", feature = "posix-c-port"))]
    compile_error!(
        "features `c-stub-test` and `posix-c-port` are mutually exclusive — \
         both define the canonical `nros_platform_*` symbols"
    );

    #[cfg(feature = "c-stub-test")]
    // issue 0383 — implicit-function-declaration / int-conversion as errors.
    nros_cc_flags::compile_commands::compile(
        nros_cc_flags::header_deps::track_header_deps(nros_cc_flags::strict_decls(
            &mut cc::Build::new(),
        ))
        .file("tests/c_stubs/platform_stubs.c")
        .include("tests/c_stubs")
        // The stub's own header says it "defines every `nros_platform_*` symbol
        // declared in `<nros/platform.h>`" — but that header was never on the
        // include path, so the TU hand-declared each signature instead. Any type
        // added upstream was then simply unknown to it: phase-359 W10's
        // `nros_platform_task_attr_t` broke `c-stub-test` outright, and nothing
        // noticed because no default build enables the feature. Compiling
        // against the real declarations makes a signature change a compile
        // error here instead of a silent mirror drift.
        .include("../nros-platform-api/include")
        .warnings(true)
        .extra_warnings(true),
        "nros_platform_stubs",
    );
    #[cfg(feature = "c-stub-test")]
    // issue 1580 — declare every file the compiler OPENED (the `-MMD`
    // depfiles), not only the files this script can name by hand.
    nros_cc_flags::header_deps::emit_header_deps(std::path::Path::new(
        &std::env::var("OUT_DIR").expect("OUT_DIR"),
    ));

    // GitHub #7725 — the ChibiOS port's pure helpers, against the host
    // stand-in for `<ch.h>` in `tests/chibios_host`. No `nros_platform_*`
    // symbol is defined here, so this is not a provider and needs no
    // `abi_provider` line.
    #[cfg(feature = "chibios-helpers")]
    {
        println!("cargo:rerun-if-changed=tests/chibios_host/ch.h");
        println!("cargo:rerun-if-changed=tests/chibios_host/helpers_shim.c");
        println!("cargo:rerun-if-changed=../nros-platform-chibios/src/chibios_context.h");
        nros_cc_flags::compile_commands::compile(
            nros_cc_flags::header_deps::track_header_deps(nros_cc_flags::strict_decls(
                &mut cc::Build::new(),
            ))
            .file("tests/chibios_host/helpers_shim.c")
            .include("tests/chibios_host")
            .include("../nros-platform-chibios/src")
            .warnings(true)
            .extra_warnings(true)
            .flag_if_supported("-Wpedantic"),
            "nros_chibios_helpers",
        );
        nros_cc_flags::header_deps::emit_header_deps(std::path::Path::new(
            &std::env::var("OUT_DIR").expect("OUT_DIR"),
        ));
    }

    #[cfg(feature = "posix-c-port")]
    {
        // The port anchor, whole-archived AHEAD of the port's tail copy (link
        // order is the order of the link lines printed below). It is what lets
        // the crates this one depends on, which link AFTER the port
        // (`nros-log`'s clock, `nros-platform-api`'s task calls), resolve their
        // port symbols. Why, in `c/port_anchor.c`.
        println!("cargo:rerun-if-changed=c/port_anchor.c");
        nros_cc_flags::compile_commands::compile(
            nros_cc_flags::header_deps::track_header_deps(nros_cc_flags::strict_decls(
                &mut cc::Build::new(),
            ))
            .file("c/port_anchor.c")
            .include("../nros-platform-api/include")
            .warnings(true)
            .extra_warnings(true)
            .link_lib_modifier("+whole-archive"),
            "nros_platform_cffi_port_anchor",
        );
        // RFC-0141 D2 (phase-582 W1d) — the image's `[knobs.clock]` list, as
        // defines, plus the selection-named TU when it names `board`. Read
        // through the ONE helper `nros-rmw-xrce-cffi`'s copy of this port
        // reads too, so the two demand-driven copies stay identical.
        let clock = nros_zephyr_build::clock_selection::clock_selection();
        let board_tu = nros_zephyr_build::clock_selection::board_tu(std::path::Path::new(
            "../nros-platform-api/include",
        ));
        println!("cargo:rerun-if-changed={}", board_tu.display());
        // issue 0383 — implicit-function-declaration / int-conversion as errors.
        // Bundled, as cc emits it: that is what puts the port inside a
        // STATICLIB built from this graph (`libnros_c.a`), where the C linker
        // rescans one archive's members and order does not matter.
        let mut port = cc::Build::new();
        if let Some(sel) = &clock {
            for (name, value) in sel.c_defines() {
                port.define(name, value.as_str());
            }
            if sel.board() {
                port.file(&board_tu);
            }
        }
        let posix_dir = nros_cc_flags::compile_commands::compile(
            nros_cc_flags::header_deps::track_header_deps(nros_cc_flags::strict_decls(&mut port))
                .file("../nros-platform-posix/src/platform.c")
                .file("../nros-platform-posix/src/net.c")
                .file("../nros-platform-posix/src/timer.c")
                // issue 1776 — the termination guard is its own archive member.
                .file("../nros-platform-posix/src/termination.c")
                // phase-241 B.2 — the canonical `<nros/platform.h>` moved to
                // nros-platform-api; this crate's own include/ is now empty.
                .include("../nros-platform-api/include")
                .warnings(true)
                .extra_warnings(true)
                .flag_if_supported("-Wpedantic")
                .define("_POSIX_C_SOURCE", "200809L"),
            "nros_platform_posix",
        );
        // ...and a byte-identical TAIL copy, `-bundle`, for a Rust final link.
        // The bundled port sits INSIDE this crate's rlib, AHEAD of the
        // whole-archived anchor, so the anchor's reference arrives too late for
        // it. The tail gets its own `-l` right after the anchor, in the order
        // these lines are printed, and is pulled only for what is still
        // undefined there. Two demand-driven copies of identical members never
        // define one symbol twice, which is the same reason
        // `nros-rmw-xrce-cffi`'s copy coexists with this one (issue 1779). A
        // staticlib does not carry a `-bundle` lib, so it holds the port once.
        // The copy sits beside the original, in the compile's own object
        // directory, whose `rustc-link-search` cc-rs already printed.
        std::fs::copy(
            posix_dir.join("libnros_platform_posix.a"),
            posix_dir.join("libnros_platform_posix_tail.a"),
        )
        .expect("copy the POSIX port archive for the tail link");
        println!("cargo:rustc-link-lib=static:-bundle=nros_platform_posix_tail");
        // issue 1580 — declare every file the compiler OPENED (the `-MMD`
        // depfiles), not only the files this script can name by hand.
        nros_cc_flags::header_deps::emit_header_deps(std::path::Path::new(
            &std::env::var("OUT_DIR").expect("OUT_DIR"),
        ));
        // pthread for downstream test binaries. librt (timer_*) is a GLIBC
        // split, so it is linked only when the TARGET is Linux — phase-500
        // W1: the posix port's build config says only POSIX things, and a
        // Linux fact is derived from the target, never asserted for POSIX.
        // issue 2844 — and neither is named for a musl TARGET, whose libc.a
        // carries both and whose sysroot ships no libpthread.a / librt.a.
        let mut thread_libs = vec!["pthread"];
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
            thread_libs.push("rt");
        }
        nros_cc_flags::libc_libs::link_thread_libs(&thread_libs);
    }
}
