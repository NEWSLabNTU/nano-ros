//! The C runtime a `#![no_std]` Rust image on a Linux host names itself.
//!
//! A board whose image is an ordinary Linux process but whose Rust entry is
//! `#![no_std]` (`entry_kind = "board-run"`: FreeRTOS's POSIX port, ThreadX's
//! Linux port) links no libstd. rustc links a `*-linux-gnu` target with
//! `-nodefaultlibs`, so what libstd's dependencies used to name on the link
//! line, nothing names any more. Two libraries are missed:
//!
//! - **libc** (`-lc`): the board's C port is C on glibc, and glibc's crt0 is
//!   what calls the entry's C-ABI `main`.
//! - **the unwinder** (`-lgcc_s`): the sysroot's prebuilt `liballoc` is
//!   compiled `panic = "unwind"`, so its landing pads call `_Unwind_Resume`
//!   even in an image built `panic = "abort"`. libstd's `unwind` crate names
//!   `gcc_s` on this target; a no_std image must name it itself.
//!
//! The unwinder is only VISIBLE as missing to some linkers. rust-lld (x86_64)
//! drops the reference with the garbage-collected section that holds it and
//! reports nothing. GNU ld (every other Linux host) resolves symbols before
//! it collects garbage: when the image also links a shared library that
//! itself needs `libgcc_s.so` (`libstdc++.so`, for Cyclone DDS's C++ backend),
//! GNU ld finds `_Unwind_Resume` there and refuses an indirect dependency
//! ("DSO missing from command line"). An image without such a library gets
//! away with it only because the reference is dead. Naming the unwinder makes
//! the link independent of both the linker and the RMW. It costs nothing
//! when unused: rustc links dynamic libraries `--as-needed`.
//!
//! The libraries are emitted by the BOARD, not by the crate whose C pulls in
//! a shared library, because "this image has no libstd" is the board's
//! entry shape, the same fact that already made it name libc.

/// Emit the `rustc-link-lib` lines for the C runtime of a `#![no_std]` image
/// on a Linux host: libc, and on a GNU environment its unwinder `gcc_s`, the
/// library libstd's `unwind` crate names there.
///
/// Call it from the board's build script, on the branch that links the
/// board's C port; a board building only its Rust shell needs neither.
// GitHub #6830.
pub fn link_no_std_host_runtime() {
    println!("cargo:rustc-link-lib=c");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        println!("cargo:rustc-link-lib=gcc_s");
    }
}
