//! Builds ChibiOS/RT + HAL for the Nucleo-H753ZI and links the image with
//! ChibiOS's own startup and linker script.
//!
//! * The ChibiOS tree comes from the one ladder (`[source.chibios]` in
//!   `nros-sdk-index.toml`): fetched into the store, never committed.
//! * WHICH files to compile, the include dirs and the linker-script dir are
//!   ChibiOS's facts, asked of its own make fragments through
//!   `chibios-sources.mk` -- never a list written here.
//! * The platform port (`nros-platform-chibios`) is compiled in the same
//!   build, against the same config.
//! * The kernel/HAL/MCU config is this board's `config/` (`chconf.h` mirrors a
//!   host flight firmware's kernel options; `c/board_chibios.c` refuses drift).

use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

struct Lists {
    csrc: Vec<PathBuf>,
    asm: Vec<PathBuf>,
    inc: Vec<PathBuf>,
    lddir: PathBuf,
}

fn chibios_lists(chibios: &Path, confdir: &Path, mk: &Path) -> Lists {
    let out = Command::new("make")
        .arg("-s")
        .arg("-f")
        .arg(mk)
        .arg(format!("CHIBIOS={}", chibios.display()))
        .arg(format!("CONFDIR={}", confdir.display()))
        .arg("print")
        .output()
        .unwrap_or_else(|e| panic!("nros-board-nucleo-h753zi-chibios: could not run make: {e}"));
    assert!(
        out.status.success(),
        "nros-board-nucleo-h753zi-chibios: `make -f {}` failed:\n{}",
        mk.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).expect("make printed UTF-8");
    let mut lists = Lists {
        csrc: Vec::new(),
        asm: Vec::new(),
        inc: Vec::new(),
        lddir: PathBuf::new(),
    };
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let key = words.next().unwrap_or_default();
        let paths = words.map(PathBuf::from);
        match key {
            "CSRC" => lists.csrc.extend(paths),
            "ASMXSRC" | "ASMSRC" => lists.asm.extend(paths),
            "INC" => lists.inc.extend(paths),
            "LDDIR" => lists.lddir = paths.last().unwrap_or_default(),
            _ => {}
        }
    }
    assert!(
        !lists.csrc.is_empty() && lists.lddir.is_dir(),
        "nros-board-nucleo-h753zi-chibios: ChibiOS's make fragments listed no sources \
         (is {} a ChibiOS 21.11 tree?)",
        chibios.display()
    );
    lists
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let confdir = manifest.join("config");
    let mk = manifest.join("chibios-sources.mk");
    let shim = manifest.join("c/board_chibios.c");
    for p in [&confdir, &mk, &shim] {
        println!("cargo:rerun-if-changed={}", p.display());
    }
    println!("cargo:rerun-if-changed=build.rs");

    // Host builds (a workspace `cargo check`, rustdoc) compile the Rust side
    // only; the C side is a Cortex-M7 build.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("none") {
        return;
    }

    let chibios = nros_build_paths::locate::source("chibios");
    let lists = chibios_lists(&chibios, &confdir, &mk);

    let mut build = cc::Build::new();
    build
        .compiler("arm-none-eabi-gcc")
        .include(&confdir)
        .includes(&lists.inc)
        .files(&lists.csrc)
        .files(&lists.asm)
        .file(&shim)
        .flag("-mcpu=cortex-m7")
        .flag("-mthumb")
        .flag("-mfloat-abi=hard")
        .flag("-mfpu=fpv5-d16")
        .flag("-ffunction-sections")
        .flag("-fdata-sections")
        .flag("-fomit-frame-pointer")
        .define("CORTEX_USE_FPU", "TRUE")
        .opt_level_str("2")
        .warnings(false);
    // The ChibiOS platform port (`nros-platform-chibios`), compiled against
    // this board's kernel config like the kernel itself.
    nros_board_build::chibios_sources::add_nros_platform_chibios_build(&mut build);
    build.compile("nros_board_chibios");
    nros_cc_flags::header_deps::emit_header_deps(&PathBuf::from(
        env::var("OUT_DIR").expect("cargo sets OUT_DIR"),
    ));

    // The script's INCLUDEs (rules_*.ld) resolve through this search dir. The
    // script itself, the stack sizes and the linker (ChibiOS's scripts use GNU
    // ld syntax rust-lld does not parse) are the board descriptor's
    // `cargo_config`: a dependency's `rustc-link-arg` never reaches the image.
    println!("cargo:rustc-link-search={}", lists.lddir.display());
}
