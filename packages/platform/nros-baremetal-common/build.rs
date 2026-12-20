//! Issue 1640 — whether a heap refusal halts through the port's fatal hook.
//!
//! `NROS_HEAP_EXHAUSTION_IS_FATAL` (a switch, read by the knob registry's one
//! spelling table: `0`, `false`, `off`, `n` are off), defaulting to
//! `NROS_BOOT_REPORT`: an image that asked for the boot record expects to be
//! read after it stops, and one that did not is a development image where the
//! NULL-and-log it has always had is right. The same rule `nros-node`'s
//! `build.rs` applies to `NROS_ARENA_EXHAUSTION_IS_FATAL` and Zephyr's Kconfig
//! to `CONFIG_NROS_HEAP_EXHAUSTION_IS_FATAL`.
fn main() {
    println!("cargo:rustc-check-cfg=cfg(nros_heap_exhaustion_fatal)");
    // GitHub #7365: through each knob's ladder and the one spelling table.
    let boot_report = nros_zephyr_build::knob("NROS_BOOT_REPORT")
        .stated_switch()
        .unwrap_or(false);
    let fatal = nros_zephyr_build::knob("NROS_HEAP_EXHAUSTION_IS_FATAL")
        .stated_switch()
        .unwrap_or(boot_report);
    if fatal {
        println!("cargo:rustc-cfg=nros_heap_exhaustion_fatal");
    }
}
