// RFC-0132 D3.

//! The `socketcan` backend of the CAN frame driver, compiled by every board
//! that is a Linux process.
//!
//! The source is ONE file, `packages/boards/nros-board-linux/c/can_socketcan.c`:
//! `nros-board-linux` owns it (the board layer is the only layer allowed to be
//! Linux-only), and `nros-board-freertos-posix` and `nros-board-threadx-linux`
//! compile the same file by its workspace path, with no Cargo dependency on
//! `nros-board-linux` (which would bring `nros-platform-posix` into a FreeRTOS
//! or ThreadX image).
//!
//! The archive is pulled on demand: an image that never calls
//! `nros_platform_can_*` links none of it.
//!
//! The rebuild edge is declared here, after this compile: `emit_header_deps`
//! consumes every depfile in `OUT_DIR`, so a caller that compiles other
//! sources calls this AFTER its own `emit_header_deps`.

use std::{env, path::PathBuf};

/// The backend source, by its workspace path.
pub fn socketcan_source() -> PathBuf {
    nros_build_paths::repo_root().join("packages/boards/nros-board-linux/c/can_socketcan.c")
}

// RFC-0132 D4.
/// The image-device store (`nros_board_can_image.c`): the board
/// hands the image's device to it at boot, and the backend's `open(NULL)`
/// reads it. Its own object in the archive, so the board's reference pulls in
/// the store and no backend.
pub fn can_image_source() -> PathBuf {
    nros_build_paths::repo_root().join("packages/boards/nros-board-common/c/nros_board_can_image.c")
}

// RFC-0132, phase-478 I53 amendment (A2).
/// The `udp` backend source, by its workspace path.
pub fn udp_source() -> PathBuf {
    nros_build_paths::repo_root().join("packages/boards/nros-board-common/c/can_udp.c")
}

/// Whether the image this build serves selects the `udp` backend: its
/// `NROS_IMAGE_NET` text (the cargo road's `[env]` row) carries a `udp` CAN
/// row. A text the codec cannot decode is a build defect and panics, naming
/// it, as the boot hand-off would.
fn image_selects_udp() -> bool {
    println!("cargo:rerun-if-env-changed=NROS_IMAGE_NET");
    let Ok(text) = env::var("NROS_IMAGE_NET") else {
        return false;
    };
    match crate::image_net::can(&text) {
        Ok(row) => row.is_some_and(|r| r.driver == crate::image_net::CanDriver::Udp),
        Err(e) => panic!("NROS_IMAGE_NET: {e}"),
    }
}

/// Compile the host board's CAN backend and the image-device store into
/// `libnros_can_socketcan.a` and link it: the SocketCAN backend, or the
/// `udp` backend when the image's `NROS_IMAGE_NET` selects it (the archive
/// keeps its name, so a board's link order is the same either way). Call
/// only for a Linux target: the SocketCAN backend includes `<linux/can.h>`.
pub fn compile_socketcan_backend() {
    let src = if image_selects_udp() {
        udp_source()
    } else {
        socketcan_source()
    };
    let store = can_image_source();
    println!("cargo:rerun-if-changed={}", src.display());
    println!("cargo:rerun-if-changed={}", store.display());
    let mut build = cc::Build::new();
    nros_cc_flags::strict_decls(&mut build);
    nros_cc_flags::header_deps::track_header_deps(&mut build);
    nros_cc_flags::compile_commands::compile(
        build
            .file(&src)
            .file(&store)
            .include(nros_build_paths::nros_platform_cffi_include())
            .include(store.parent().expect("the store has a directory"))
            .warnings_into_errors(true),
        "nros_can_socketcan",
    );
    nros_cc_flags::header_deps::emit_header_deps(&PathBuf::from(
        env::var("OUT_DIR").expect("OUT_DIR"),
    ));
}
