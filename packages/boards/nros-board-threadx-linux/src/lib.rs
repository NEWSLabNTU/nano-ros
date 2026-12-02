//! # nros-board-threadx-linux
//!
//! Board crate for running nros on Linux with ThreadX + NetX Duo.
//!
//! ThreadX runs as pthreads via its Linux simulation port, and NetX Duo
//! uses a raw-socket Linux driver for real Ethernet over TAP interfaces.
//! This mirrors the FreeRTOS board crate pattern but is simpler since the
//! host kernel provides POSIX sockets (NSOS shim) instead of a full
//! NetX-Duo TCP/IP stack.
//!
//! Users call [`run()`] with a closure that receives `&Config` and creates
//! an `Executor` for full API access (publishers, subscriptions, services,
//! actions, timers, callbacks).
//!
//! # `no_std`
//!
//! This crate is `no_std`. ThreadX-Linux runs in user space against
//! libc but does not pull `std`; the few libc entry points it needs
//! (`exit`, `fputs`) are declared as bare externs.

#![no_std]

mod config;
mod node;

pub use config::Config;
pub use node::init_hardware;

// Phase 313 W-threadx (#0243) — the legacy ~~`nros_board_common::board_init`~~
// family (`BoardInit`/`BoardPrint`/`BoardExit` + the free `run`) is RETIRED for
// this board; the live path is `nros_platform::board::{BoardInit, BoardEntry, …}`
// below, plus the no-session `run_bare` for logging fixtures. `ThreadxConfig`
// stays — a config trait the NEW family driver (`nros_board_threadx::run_*`)
// consumes, not part of ~~`board_init`~~.
use nros_board_common::ThreadxConfig;

/// Per-board marker for trait dispatch.
pub struct ThreadxLinux;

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
    fn interface(&self) -> Option<&str> {
        Some(self.interface)
    }
    fn locator(&self) -> &'static str {
        self.base.zenoh_locator
    }
    fn domain_id(&self) -> u32 {
        self.base.domain_id
    }
    /// `$NROS_ENTRY_SPIN_MS`, read at run time: this board is a host process,
    /// so a bounded observer can end a run the way it ends a linux one.
    fn entry_spin_ms(&self) -> Option<u64> {
        env_str(c"NROS_ENTRY_SPIN_MS")?.trim().parse().ok()
    }
}

// ── `nros_platform::board` trait impls + `BoardEntry` — the LIVE path ────
//
// The new 212.N.1 trait set (`BoardInit` parameterless, `BoardPrint`,
// `BoardExit`, plus the `BoardEntry` boot driver consumed via `nros::main!`).
// Phase 313 W-threadx (#0243) retired the legacy ~~`nros_board_common::board_init`~~
// counterparts that used to sit above these.

impl nros_platform::BoardInit for ThreadxLinux {
    // New 212.N.1 init is parameterless. The threadx-linux overlay's
    // pre-kernel init is a no-op (see `node::init_hardware` — actual
    // network bring-up runs in `tx_application_define()` after the
    // kernel starts), so calling through to it with the default
    // config is safe; the `_config: &Config` arg is ignored.
    fn init_hardware() {
        crate::node::init_hardware(&Config::default());
    }
}

impl nros_platform::BoardPrint for ThreadxLinux {
    fn println(args: core::fmt::Arguments<'_>) {
        // Stage into a fixed stack buffer + push NUL, then forward through the
        // shared C-side `nros_board_log` FFI (wired to libc `fputs(stdout)` in
        // `c/board_threadx_linux.c`). Drops the `std` `println!` dependency
        // without adding any new FFI surface.
        use core::fmt::Write;
        let mut buf = NulBuf::<512>::new();
        let _ = writeln!(buf, "{}", args);
        unsafe extern "C" {
            fn nros_board_log(s: *const u8);
        }
        unsafe { nros_board_log(buf.as_nul_terminated_ptr()) };
    }
}

impl nros_platform::BoardExit for ThreadxLinux {
    fn exit_success() -> ! {
        unsafe { libc_exit(0) }
    }

    fn exit_failure() -> ! {
        unsafe { libc_exit(1) }
    }
}

/// The host-process setup every Rust threadx-linux entry does before
/// `tx_kernel_enter()` — the Rust mirror of `startup.c::main` for a C/C++
/// image, so the two languages' images are set up the same way.
fn pre_kernel_host_setup() {
    line_buffer_stdout();
    // Issue 1741 — a termination signal ENDS the image. Must run before kernel
    // entry: the ThreadX Linux port creates its timer thread inside
    // `tx_kernel_enter`, and only threads created AFTER the mask is set inherit
    // it. The rationale lives beside the C definition in
    // `c/board_threadx_linux.c`.
    unsafe extern "C" {
        fn nros_threadx_linux_install_termination_guard();
    }
    unsafe { nros_threadx_linux_install_termination_guard() }
}

/// Issue 0194 — line-buffer stdout before any output. The Rust Entry image's
/// `nros::main!` `fn main` overrides the board `startup.c` weak C `main` (which
/// carried the `setvbuf` fix), so when a test harness pipes stdout glibc
/// full-buffers it and the readiness banner never reaches the harness within
/// its gate window. Mirrors `startup.c` / the C examples' `_IOLBF` fix.
fn line_buffer_stdout() {
    unsafe extern "C" {
        fn setvbuf(
            stream: *mut core::ffi::c_void,
            buffer: *mut core::ffi::c_char,
            mode: core::ffi::c_int,
            size: usize,
        ) -> core::ffi::c_int;
        // glibc's stdout FILE* — hosted Linux only (this crate is the
        // ThreadX-on-Linux simulation board, so that is always true here).
        static mut stdout: *mut core::ffi::c_void;
    }
    const IOLBF: core::ffi::c_int = 1; // glibc _IOLBF
    unsafe {
        setvbuf(stdout, core::ptr::null_mut(), IOLBF, 0);
    }
}

impl nros_platform::BoardEntry for ThreadxLinux {
    fn run<F, E>(setup: F) -> Result<(), E>
    where
        F: FnOnce(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E>,
        E: core::fmt::Debug,
    {
        // Refresh the platform log slot before kernel entry (mirrors
        // the legacy `node::run` wrapper). The ThreadX-Linux kernel
        // bring-up resets some C static state, so `node::run` also
        // re-registers from inside the app thread; here we just seed
        // the slot for any pre-kernel logging.
        pre_kernel_host_setup();
        crate::node::register_log_writer_public();
        // The process environment is applied over this by the shared entry
        // (`nros_board_threadx`'s `resolve_boot`, through `nros::env`).
        nros_board_threadx::run_entry::<ThreadxLinux, Config, F, E>(Config::default(), None, setup)
    }

    /// Issue 0048 cause 1 / Phase 244 E5 — apply the `nros::main!()` deploy overlay
    /// (`[image.*]` in the leaf's `system.toml`: locator / ip / gateway /
    /// netmask / domain_id) onto `Config::default()` before boot, so the firmware
    /// dials the deploy-named endpoint instead of the inert compiled-in default.
    /// Fields the deploy block omits keep the board default. (NSOS routes through
    /// the host kernel, so `locator`/`domain_id` are the load-bearing fields here.)
    ///
    /// Issue 0098 / RFC-0045 — also threads `deploy.boot_config` so the node name
    /// comes from the baked `.nros_boot_config`.
    fn run_with_deploy<F, E>(deploy: &nros_platform::DeployOverlay, setup: F) -> Result<(), E>
    where
        F: FnOnce(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E>,
        E: core::fmt::Debug,
    {
        pre_kernel_host_setup();
        crate::node::register_log_writer_public();
        nros_board_threadx::run_entry::<ThreadxLinux, Config, F, E>(
            config_with_overlay(deploy),
            deploy.boot_config,
            setup,
        )
    }
}

impl ThreadxLinux {
    /// Lightweight NO-SESSION entry for logging / init-only fixtures. Boots the
    /// ThreadX kernel + platform log writer and runs `setup` WITHOUT opening an
    /// `Executor` session (unlike [`nros_platform::board::BoardEntry::run`],
    /// which would fail `Transport(ConnectionFailed)` with no router). The
    /// new-family replacement for the no-session role the retired legacy
    /// `run(Config, closure)` served.
    pub fn run_bare<F, E>(setup: F) -> Result<(), E>
    where
        F: FnOnce() -> Result<(), E>,
        E: core::fmt::Debug,
    {
        pre_kernel_host_setup();
        crate::node::register_log_writer_public();
        nros_board_threadx::run_bare::<ThreadxLinux, Config, F, E>(Config::default(), setup)
    }

    /// Multi-sched-task entry. The `nros::main!()` macro emits
    /// `<ThreadxLinux>::run_sched_tasks(&overlay, SCHED_TASKS, SCHED_TASK_BACKING, setup)`
    /// whenever a system declares more than the synthesized single `default`
    /// sched task; this routes to
    /// [`nros_board_threadx::run_sched_tasks_entry`], which runs one LEVEL per
    /// sched task over the core's one executor. Mirrors
    /// `Mps2An385::run_sched_tasks` (the FreeRTOS analogue).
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
        pre_kernel_host_setup();
        crate::node::register_log_writer_public();
        nros_board_threadx::run_sched_tasks_entry::<ThreadxLinux, Config, F, E>(
            config_with_overlay(deploy),
            deploy.boot_config,
            sched_tasks,
            sched_task_backing,
            setup,
        )
    }
}

/// RFC-0132 D4 (phase-560 W9.e) -- the image's CAN frame device, from the
/// `can` row of its baked network text to the store the `socketcan` backend's
/// `open(NULL)` reads (`nros-board-common/c/nros_board_can_image.c`, compiled
/// into this board's `nros_can_socketcan` archive). Every entry funnel builds
/// its `Config` through [`config_with_overlay`], so the hand-off rides it.
fn hand_off_can_device(deploy: &nros_platform::DeployOverlay) {
    unsafe extern "C" {
        fn nros_board_can_set_image_device(name: *const core::ffi::c_char, len: usize) -> i8;
    }
    if let Some(dev) = nros_board_common::can_image::boot_device(deploy.net) {
        // SAFETY: `dev` is `dev.len()` readable bytes; the store copies them.
        let rc = unsafe { nros_board_can_set_image_device(dev.as_ptr().cast(), dev.len()) };
        assert!(
            rc == 0,
            "NROS_IMAGE_NET: CAN device `{dev}` does not fit the board's store"
        );
    }
}

/// Phase 244 E5 — overlay the `nros::main!()` deploy block onto `Config::default()`.
/// Fields the deploy block omits keep the board default.
///
/// phase-337 W4.c — the field-by-field merge is
/// [`nros_board_common::BaseConfig::apply_overlay`]. `interface` is NOT
/// overlaid: `DeployOverlay` carries no such field, and it never did — the
/// hand-written copy this replaces did not touch it either.
fn config_with_overlay(deploy: &nros_platform::DeployOverlay) -> Config {
    hand_off_can_device(deploy);
    let mut config = Config::default();
    config.base.apply_overlay(deploy);
    config
}

/// `getenv(name)` as a `&'static str`, or `None` when unset, empty or not
/// UTF-8. The pointer is into the process environment, which nothing in this
/// image modifies after start, so it lives for the rest of the process.
fn env_str(name: &core::ffi::CStr) -> Option<&'static str> {
    unsafe extern "C" {
        fn getenv(name: *const core::ffi::c_char) -> *const core::ffi::c_char;
    }
    // SAFETY: `name` is NUL-terminated. A non-null result points at a
    // NUL-terminated string in the environment block (see above).
    let value = unsafe {
        let p = getenv(name.as_ptr());
        if p.is_null() {
            return None;
        }
        core::ffi::CStr::from_ptr(p)
    };
    value.to_str().ok().filter(|s| !s.is_empty())
}

unsafe fn libc_exit(code: i32) -> ! {
    unsafe extern "C" {
        fn exit(status: i32) -> !;
    }
    unsafe { exit(code) }
}

/// Stack buffer that yields a NUL-terminated `*const u8` for libc
/// consumers. Truncates on overflow rather than allocating.
pub(crate) struct NulBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> NulBuf<N> {
    pub(crate) const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    /// Returns a pointer to a NUL-terminated copy of the written
    /// bytes. The final byte is always NUL — overflow truncates
    /// the message, not the terminator.
    pub(crate) fn as_nul_terminated_ptr(&mut self) -> *const u8 {
        if self.len < N {
            self.buf[self.len] = 0;
        } else {
            self.buf[N - 1] = 0;
        }
        self.buf.as_ptr()
    }
}

impl<const N: usize> core::fmt::Write for NulBuf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        // Reserve 1 byte for NUL.
        let avail = N.saturating_sub(self.len + 1);
        let take = bytes.len().min(avail);
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        Ok(())
    }
}
