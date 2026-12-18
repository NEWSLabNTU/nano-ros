//! # nros-board-threadx-qemu-riscv64
//!
//! Board crate for running nros on QEMU RISC-V 64-bit virt with
//! ThreadX + NetX Duo + virtio-net.
//!
//! Handles board init (PLIC, UART, CLINT timer), ThreadX kernel startup,
//! NetX Duo IP stack (with virtio-net Ethernet), and spawns the
//! application thread that calls back into Rust.
//!
//! Users call [`run()`] with a closure that receives `&Config` and creates
//! an `Executor` for full API access (publishers, subscriptions, services,
//! actions, timers, callbacks).

#![no_std]

// Keep `nros-platform` linked for Rust allocator registration. The
// board's Cargo feature set enables `global-allocator`, which routes
// `alloc` through the ThreadX C platform byte pool.
extern crate nros_platform as _;

// Issue 0205 step 4 — the board carries the global `critical_section::Impl`
// (backed by the ThreadX `tx_interrupt_control` C port) so every consumer app
// gets it by depending on the board alone. Examples used to each carry their
// own `extern crate nros_platform_critical_section as _;` staticlib-DCE anchor.
extern crate nros_platform_critical_section as _;

mod config;
mod node;

// Boot entry point — placed in .text.init so the linker script puts it first.
// Must be in the binary crate's compilation unit (not a library) for LLD to
// place it before other .text sections.
// issue 0288 — RISC-V boot asm; gated so this crate compiles off-target for
// host-side tooling (the source-metadata probe host-builds any package that
// deps a board crate). `_start` has no meaning on the host and the linker
// script that places it is never used there.
#[cfg(target_arch = "riscv64")]
core::arch::global_asm!(
    r#"
.section .text.init
.align 4
.global _start
.extern main
.extern _sysstack_start
.extern _bss_start
.extern _bss_end
_start:
    csrr t0, mhartid
    bne  t0, zero, 1f
    li x1, 0
    li x2, 0
    li x3, 0
    li x4, 0
    li x5, 0
    li x6, 0
    li x7, 0
    li x8, 0
    li x9, 0
    li x10, 0
    li x11, 0
    li x12, 0
    li x13, 0
    li x14, 0
    li x15, 0
    li x16, 0
    li x17, 0
    li x18, 0
    li x19, 0
    li x20, 0
    li x21, 0
    li x22, 0
    li x23, 0
    li x24, 0
    li x25, 0
    li x26, 0
    li x27, 0
    li x28, 0
    li x29, 0
    li x30, 0
    li x31, 0
    la t0, _sysstack_start
    li t1, 0x1000
    add sp, t0, t1
    la  t0, _bss_start
    la  t1, _bss_end
2:
    bgeu t0, t1, 3f
    sb zero, 0(t0)
    addi t0, t0, 1
    j 2b
3:
    call main
1:
    wfi
    j 1b
"#
);

pub use config::Config;
pub use node::init_hardware;

// Phase 313 W-threadx (#0243) — the legacy ~~`nros_board_common::board_init`~~ family
// (`BoardInit`/`BoardPrint`/`BoardExit` + the free `node::run`) is RETIRED for
// this board; the live path is `nros_platform::board::{BoardInit, BoardEntry, …}`
// below, plus the no-session `run_bare` for logging fixtures. `ThreadxConfig`
// stays — a config trait the NEW family driver (`nros_board_threadx::run_*`)
// consumes, not part of ~~`board_init`~~.
use nros_board_common::ThreadxConfig;

/// Per-board marker for trait dispatch.
pub struct ThreadxQemuRiscv64;

impl ThreadxConfig for Config {
    fn mac(&self) -> &[u8; 6] {
        &self.base.mac
    }
    fn ip(&self) -> &[u8; 4] {
        &self.base.ip
    }
    fn netmask(&self) -> &[u8; 4] {
        &self.base.netmask
    }
    fn gateway(&self) -> &[u8; 4] {
        &self.base.gateway
    }
    // No host interface — bare-metal NetX-Duo + virtio-net.

    fn locator(&self) -> &'static str {
        self.base.zenoh_locator
    }
    fn domain_id(&self) -> u32 {
        self.base.domain_id
    }
}

// Phase 212.N.3 — 212.N.1 trait surface (`nros_platform::board::*`)
// + `BoardEntry` delegating to the family driver
// `nros_board_threadx::run_entry`. Additive to the legacy
// `nros-board-common` impls above; both shapes coexist during the
// 212.N migration.
//
// `BoardInit::init_hardware()` (212.N.1) is parameterless — the
// existing `node::init_hardware` already ignores its `&Config` arg, so
// the new impl just forwards through a default Config. `BoardPrint`
// / `BoardExit` mirror the legacy bodies. `BoardEntry::run` constructs
// `Config::default()` and hands it to `nros_board_threadx::run_entry`
// (which threads the closure through ThreadX kernel startup +
// `RuntimeCtx`).
impl nros_platform::BoardInit for ThreadxQemuRiscv64 {
    fn init_hardware() {
        let cfg = Config::default();
        node::init_hardware(&cfg);
    }
}

impl nros_platform::BoardPrint for ThreadxQemuRiscv64 {
    fn println(args: core::fmt::Arguments<'_>) {
        use core::fmt::Write;
        let mut w = UartWriter;
        let _ = writeln!(w, "{}", args);
    }
}

impl nros_platform::BoardExit for ThreadxQemuRiscv64 {
    fn exit_success() -> ! {
        exit_success()
    }

    fn exit_failure() -> ! {
        exit_failure()
    }
}

impl nros_platform::BoardEntry for ThreadxQemuRiscv64 {
    fn run<F, E>(setup: F) -> Result<(), E>
    where
        F: FnOnce(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E>,
        E: core::fmt::Debug,
    {
        // Issue 1706 — the platform's log ABI is a fn-ptr slot this board fills
        // (`nros-platform-threadx`'s `nros_platform_log_write` is a no-op until a
        // writer is registered). Only `run_bare` registered it, so on every
        // SESSION entry each `nros_log` record — library diagnostics and the
        // parameter store's boot line included — and the panic text were dropped.
        // threadx-linux registers on all four of its entries; so does this now.
        node::register_log_writer_public();
        let cfg = Config::default();
        nros_board_threadx::run_entry::<ThreadxQemuRiscv64, Config, F, E>(cfg, None, setup)
    }

    /// Phase 245 B0 / issue 0048 — apply the `nros::main!()` deploy overlay
    /// (`[image.*]` in the leaf's `system.toml`: locator / ip /
    /// gateway / netmask / domain_id) onto `Config::default()` before boot, so the
    /// Entry pkg's deploy metadata stops being inert. Fields the deploy block omits
    /// keep the board default.
    ///
    /// Issue 0098 / RFC-0045 — also threads `deploy.boot_config` so the node name
    /// comes from the baked `.nros_boot_config`.
    fn run_with_deploy<F, E>(deploy: &nros_platform::DeployOverlay, setup: F) -> Result<(), E>
    where
        F: FnOnce(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E>,
        E: core::fmt::Debug,
    {
        node::register_log_writer_public();
        nros_board_threadx::run_entry::<ThreadxQemuRiscv64, Config, F, E>(
            config_with_overlay(deploy),
            deploy.boot_config,
            setup,
        )
    }
}

impl ThreadxQemuRiscv64 {
    /// Lightweight NO-SESSION entry for logging / init-only fixtures. Boots the
    /// ThreadX kernel + UART log writer and runs `setup` WITHOUT opening an
    /// `Executor` session (unlike [`nros_platform::board::BoardEntry::run`],
    /// which would fail `Transport(ConnectionFailed)` with no router). The
    /// new-family replacement for the no-session role the retired legacy
    /// `node::run(Config, closure)` served. Diverges internally (kernel entry →
    /// `exit_success`/`exit_failure`); the `Result` return mirrors the family
    /// driver signature.
    pub fn run_bare<F, E>(config: Config, setup: F) -> Result<(), E>
    where
        F: FnOnce() -> Result<(), E>,
        E: core::fmt::Debug,
    {
        node::register_log_writer_public();
        nros_board_threadx::run_bare::<ThreadxQemuRiscv64, Config, F, E>(config, setup)
    }

    /// Multi-sched-task entry. The `nros::main!()` macro emits
    /// `<ThreadxQemuRiscv64>::run_sched_tasks(&overlay, SCHED_TASKS, SCHED_TASK_BACKING, setup)`
    /// for a system with more than the synthesized single `default` sched task;
    /// routes to [`nros_board_threadx::run_sched_tasks_entry`] (one LEVEL per
    /// sched task over the core's one executor). Mirrors
    /// `ThreadxLinux::run_sched_tasks`.
    pub fn run_sched_tasks<F, E>(
        deploy: &nros_platform::DeployOverlay,
        sched_tasks: &'static [nros_platform::SchedTaskSpec<'static>],
        // issue 1571 — the spawned sched tasks' executor backing: the entry's
        // `.bss` `SchedTaskExecutorBacking`, emitted by `nros::main!`.
        sched_task_backing: &'static mut [nros_board_threadx::SchedTaskExecutorBackingSlot],
        setup: F,
    ) -> Result<(), E>
    where
        F: Fn(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E> + Copy,
        E: core::fmt::Debug,
    {
        node::register_log_writer_public();
        nros_board_threadx::run_sched_tasks_entry::<ThreadxQemuRiscv64, Config, F, E>(
            config_with_overlay(deploy),
            deploy.boot_config,
            sched_tasks,
            sched_task_backing,
            setup,
        )
    }
}

/// Bare-metal CycloneDDS app-thread entry.
///
/// The CMake/CycloneDDS firmware boots through a **C** `startup.c::main` that
/// calls `tx_kernel_enter()` itself and dispatches to the example's Rust
/// `app_main` *inside* the spawned ThreadX app thread — so the kernel is already
/// running when `app_main` is reached. `app_main` must NOT call
/// [`nros_platform::BoardEntry::run`] (that re-enters the kernel); it calls this,
/// which runs the post-kernel body (open executor + `setup` + spin) on
/// [`image_config`] — the identity the image's C `startup.c` brought NetX up
/// from, plus the locator `nros_threadx_rv64_rust_app` baked for THIS image. This
/// is the only path the six rust leaves take, for zenoh as well as Cyclone.
///
/// No `nros::main!()` macro emits a baked boot config for this path, so
/// `boot_config = None` (keeps the `"nros_app"` default).
pub fn run_app_thread<F, E>(setup: F) -> !
where
    F: FnOnce(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E>,
    E: core::fmt::Debug,
{
    // Issue 1706 — see `BoardEntry::run`: register the platform log writer.
    node::register_log_writer_public();
    nros_board_threadx::run_app_thread::<ThreadxQemuRiscv64, Config, F, E>(
        image_config(),
        None,
        setup,
    )
}

/// Issue 1557 — the CMake image's identity, read from the image rather than
/// from this crate's defaults.
///
/// `startup.c` configures NetX from `NROS_APP_CONFIG` before the kernel starts;
/// `nros_rv64_image_identity` (same TU) hands those bytes back, and the locator
/// the image's cmake helper baked. This used to be `Config::default()`, which
/// named a different network from the one NetX was on, so the image dialled a
/// router no launcher of this board provides and never got a session.
///
/// A NULL locator means the image baked none; [`Config::default`]'s then
/// stands. The domain is not in the C struct's contract here and keeps the
/// `NROS_ENTRY_DOMAIN_ID` bake `Config::default` reads.
fn image_config() -> Config {
    unsafe extern "C" {
        fn nros_rv64_image_identity(
            ip: *mut u8,
            netmask: *mut u8,
            gateway: *mut u8,
            mac: *mut u8,
        ) -> *const core::ffi::c_char;
    }
    let mut config = Config::default();
    let base = &mut config.base;
    // SAFETY: each pointer addresses an array of exactly the length the C
    // prototype names (4, 4, 4, 6); the function only writes through them.
    let locator = unsafe {
        nros_rv64_image_identity(
            base.ip.as_mut_ptr(),
            base.netmask.as_mut_ptr(),
            base.gateway.as_mut_ptr(),
            base.mac.as_mut_ptr(),
        )
    };
    if !locator.is_null() {
        // SAFETY: a non-NULL return is a C string LITERAL (a `-D` define on
        // `startup.c`), so it is NUL-terminated and lives for the image.
        let locator: &'static core::ffi::CStr = unsafe { core::ffi::CStr::from_ptr(locator) };
        if let Ok(s) = locator.to_str() {
            base.zenoh_locator = s;
        }
    }
    config
}

/// Issue 0205 step 2 — emit the C-ABI `app_main` entry for the CMake firmware
/// path, so app crates don't hand-write the `#[no_mangle]` FFI trampoline. The
/// C `startup.c::main` boots the ThreadX kernel and dispatches to `app_main`
/// inside the app thread; the expansion forwards to [`run_app_thread`] with the
/// given register fn (typically the `nros::node!()`-emitted `register`).
///
/// ```ignore
/// nros::node!(Talker);
/// nros_board_threadx_qemu_riscv64::app_main!(register);
/// ```
///
/// Was `app_main!` until phase-366 W7. Nothing in the expansion is
/// CycloneDDS — it is `run_app_thread($register)`, and the backend arrives the
/// way it always does, through cargo features and the linked RMW. The name
/// encoded an accident: Cyclone is a C++ CMake library with generated IDL
/// descriptors, so it is the one backend whose embedded build must be linked by
/// CMake rather than cargo, and this macro is what a CMake-linked image needs.
/// That is a BUILD-SYSTEM property, not an RMW one. nano-ros promises RMW
/// portability at the ABI, and an entry macro named for a backend contradicts
/// it: a second backend needing the CMake path would have to either misuse a
/// `cyclonedds_`-named macro or clone it.
///
/// The cargo path uses `src/main.rs`'s `nros::main!()` instead and never
/// compiles this symbol. Invoking the macro also keeps this board crate
/// (allocator + critical-section impl) linked into the staticlib — no separate
/// `extern crate` anchor needed.
#[macro_export]
macro_rules! app_main {
    // phase-369 W6 — saying nothing gets `platform`, matching what
    // `nros::main!` does and what ARCHITECTURE §2 says: the DEFAULT is the
    // library's to pick, the POLICY is not.
    ($register:path) => {
        $crate::app_main!($register, panic = platform);
    };

    ($register:path, panic = platform) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn app_main() -> ! {
            $crate::run_app_thread($register)
        }
        // The image's ending. This used to be a hand-written
        // `nros::panic_to_platform!()` beside every invocation — six copies of
        // one decision. Emitting it HERE keeps the choice at the image (the
        // caller still names it, or takes the default) without making the
        // caller restate the mechanism.
        //
        // NOTE this expands in the CALLER's crate, so `::nros` resolves against
        // the leaf's dependency graph. All six leaves depend on `nros`; a
        // consumer that does not must use the `panic = own` arm rather than
        // gain a dependency to satisfy a macro.
        ::nros::panic_to_platform!();
    };

    // The image brings its own `#[panic_handler]`. The macro emits NONE — this
    // arm is what makes the policy the image's rather than this library's
    // (issue 0618's complaint about a library choosing what it cannot know).
    //
    // UNTESTED BY CONSTRUCTION: no leaf uses it today, so its first user will
    // find its bugs. Said plainly rather than implied to be exercised.
    ($register:path, panic = own) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn app_main() -> ! {
            $crate::run_app_thread($register)
        }
    };
}

/// Phase 245 B0 — overlay the `nros::main!()` deploy block onto `Config::default()`.
/// Fields the deploy block omits keep the board default.
///
/// phase-337 W4.b — the field-by-field merge is
/// [`nros_board_common::ApplyOverlay::apply_overlay`], which four board crates
/// had each written out by hand. This board adds no fields of its own, so the
/// whole merge is that one call.
fn config_with_overlay(deploy: &nros_platform::DeployOverlay) -> Config {
    let mut config = Config::default();
    config.base.apply_overlay(deploy);
    config
}

/// Print to QEMU UART console.
///
/// Uses the 16550 UART at `0x10000000` (QEMU virt machine).
/// Calls the C `uart_puts()` function compiled by `build.rs`.
#[macro_export]
macro_rules! println {
    () => {
        $crate::uart_write_str("\n")
    };
    ($($arg:tt)*) => {{
        use core::fmt::Write;
        let mut buf = $crate::UartWriter;
        let _ = core::writeln!(buf, $($arg)*);
    }};
}

/// UART writer for `core::fmt::Write`.
pub struct UartWriter;

impl core::fmt::Write for UartWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        uart_write_str(s);
        Ok(())
    }
}

/// Write a string to the UART.
pub fn uart_write_str(s: &str) {
    unsafe extern "C" {
        fn uart_putc(c: u8);
    }
    for byte in s.bytes() {
        unsafe { uart_putc(byte) };
    }
}

/// Exit QEMU via test-finisher MMIO device.
///
/// QEMU virt machine `test-finisher` at `0x100000`:
/// write `0x5555` for success (PASS), `0x3333` for failure (FAIL).
pub fn exit_success() -> ! {
    unsafe {
        core::ptr::write_volatile(0x100000 as *mut u32, 0x5555);
    }
    #[allow(clippy::empty_loop)]
    loop {
        core::hint::spin_loop();
    }
}

/// Exit QEMU with failure status.
pub fn exit_failure() -> ! {
    unsafe {
        core::ptr::write_volatile(0x100000 as *mut u32, 0x3333);
    }
    #[allow(clippy::empty_loop)]
    loop {
        core::hint::spin_loop();
    }
}

/// The board's fatal behaviour — UART, then exit QEMU (phase-366 W5).
///
/// This is a STRONG `nros_platform_panic`, overriding the weak default in
/// `nros-platform-threadx` (which halts, the only thing true on a bare-metal
/// board it knows nothing about). Exiting QEMU is board knowledge: it is what
/// makes a panicking fixture report a failure to the harness instead of hanging
/// until a timeout.
///
/// It used to be a `#[panic_handler]`, and UNGATED — the one provider in the
/// tree that no feature could turn off, so an image linking this board plus
/// `nros-c` had two candidates for one lang item. Expressed through the ABI it
/// is reachable from C and C++ as well, and it stops competing for the lang
/// item, which belongs to the image (RFC-0077).
///
/// Not `pub`: `#[no_mangle]` exports the symbol whatever its Rust visibility,
/// every caller reaches it by that symbol, and a `pub` safe fn that
/// dereferences a raw argument is what clippy's `not_unsafe_ptr_arg_deref`
/// refuses (issue 1960).
#[unsafe(no_mangle)]
extern "C" fn nros_platform_panic(msg: *const u8, len: usize) -> ! {
    uart_write_str("PANIC: ");
    if !msg.is_null() && len > 0 {
        // SAFETY: the ABI contract is `len` readable bytes at `msg`.
        let bytes = unsafe { core::slice::from_raw_parts(msg, len) };
        uart_write_str(core::str::from_utf8(bytes).unwrap_or("<non-utf8>"));
    }
    uart_write_str("\n");
    exit_failure()
}

// phase-366 W5.d — the `#[panic_handler]` that used to live here is GONE.
//
// A library must not claim a singleton of the final artifact (RFC-0077). The
// BEHAVIOUR stays, above, as this board's strong `nros_platform_panic`; the lang
// item now belongs to the image, which writes `nros::panic_to_platform!()` (or
// its own handler) in the entry package.
//
// This was the provider that could not be turned off at all — ungated, so an
// image linking this board and `nros-c` had two candidates for one lang item.

/// Bare-metal `__assert_func` override.
///
/// newlib's `assert()` expands to `__assert_func`, whose default implementation
/// does `fprintf(stderr, …)` + `abort()`. On this bare-metal RISC-V image there
/// is no `stderr`, so pulling newlib's version (as registering the zenoh backend
/// does — zenoh-pico/zpico C code contains `assert()` calls) fails the link with
/// `undefined symbol: stderr`. Providing this strong definition satisfies every
/// `__assert_func` reference from the board's own object, so the linker never
/// pulls the stderr-dependent archive member. Routes to the UART + QEMU failure
/// exit instead, matching the panic handler.
///
/// # Safety
/// Called by C `assert()`; the four pointers are newlib-supplied NUL-terminated
/// C strings (`file`, `func`, `failedexpr`) or null. We only read them to print.
// Issue 2932 -- bare metal only: the crate also compiles as a host shell (so
// host tooling can build what depends on it), and there a `no_mangle`
// `__assert_func` would replace glibc's for that whole process.
#[cfg(target_os = "none")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __assert_func(
    file: *const core::ffi::c_char,
    line: core::ffi::c_int,
    func: *const core::ffi::c_char,
    failedexpr: *const core::ffi::c_char,
) -> ! {
    unsafe fn puts_cstr(p: *const core::ffi::c_char) {
        if p.is_null() {
            return;
        }
        // Bounded walk so a corrupt/unterminated pointer can't loop forever.
        let mut i = 0usize;
        let mut buf = [0u8; 256];
        while i < buf.len() - 1 {
            // Read as `u8`: `c_char` is `u8` on RISC-V and `i8` elsewhere, so
            // an `as u8` cast is a no-op here and a conversion there.
            let b = unsafe { *p.cast::<u8>().add(i) };
            if b == 0 {
                break;
            }
            buf[i] = b;
            i += 1;
        }
        if let Ok(s) = core::str::from_utf8(&buf[..i]) {
            uart_write_str(s);
        }
    }
    uart_write_str("ASSERT: ");
    unsafe { puts_cstr(failedexpr) };
    uart_write_str(" at ");
    unsafe { puts_cstr(file) };
    uart_write_str(":");
    {
        use core::fmt::Write;
        let mut buf = UartWriter;
        let _ = write!(buf, "{}", line);
    }
    uart_write_str(" (");
    unsafe { puts_cstr(func) };
    uart_write_str(")\n");
    exit_failure()
}
