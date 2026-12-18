//! QEMU MPS3-AN536 (dual Cortex-R52) board crate for nros on FreeRTOS + lwIP.
//!
//! The emulated counterpart to `nros-board-s32z270-freertos`. Same CPU, same
//! kernel port, same toolchain — but this one RUNS: QEMU models a GICv3, the
//! ARM generic timer and a LAN9118, so `c/board_an536.c` implements the tick
//! seam and the netif that the S32Z270 bundle leaves as fail-loud weak stubs
//! for hardware. That makes this board the place where the ARMv8-R half of the
//! FreeRTOS platform is actually exercised.
//!
//! The C surface (startup, EL2→EL1 drop, GICv3, tick, netif) lives in
//! `c/board_an536.c`; the generic FreeRTOS family glue — including the
//! semihosting console — comes from `nros-board-freertos`. The Rust half is the
//! four `nros_platform` board traits on [`Mps3An536`], the same shape as
//! `nros-board-mps2-an385-freertos`, so a Rust component runs here as it does
//! on the Cortex-M3 board. The console and the exit both go through
//! semihosting in ARM state (`svc #0x123456`): `cortex-m-semihosting` traps
//! with the Thumb `bkpt #0xAB`, which an R-profile core in ARM state takes as
//! an abort rather than a semihosting call.

#![no_std]

// Board crates link the platform even when no Rust symbol is referenced —
// the staticlib DCE rule (issues 0155/0163).
extern crate nros_platform as _;

#[cfg(feature = "rmw-zenoh")]
extern crate zpico_sys;

pub use nros_board_freertos::{BaseConfig, Config};

/// Per-board marker for trait dispatch into the `nros_board_freertos::run_*`
/// family driver, mirroring `Mps2An385`.
pub struct Mps3An536;

unsafe extern "C" {
    /// The family console (`nros-board-freertos`'s `freertos_hooks.c`):
    /// semihosting `SYS_WRITE0`, trapping with the instruction for the TU's
    /// own instruction set — `svc #0x123456` in ARM state.
    fn nros_board_freertos_console_write(s: *const u8);
}

/// A fixed buffer that formats a line and hands C a NUL-terminated string.
/// Overlong output is truncated, never an error.
struct LineBuf {
    buf: [u8; 256],
    len: usize,
}

impl LineBuf {
    const fn new() -> Self {
        Self {
            buf: [0; 256],
            len: 0,
        }
    }

    fn write_out(&mut self) {
        let end = self.len.min(self.buf.len() - 1);
        self.buf[end] = 0;
        // SAFETY: `buf[..=end]` is NUL-terminated and outlives the call.
        unsafe { nros_board_freertos_console_write(self.buf.as_ptr()) };
    }
}

impl core::fmt::Write for LineBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let room = (self.buf.len() - 1).saturating_sub(self.len);
        // A NUL inside the text would end the C string early; it is replaced.
        for (dst, &b) in self.buf[self.len..]
            .iter_mut()
            .zip(s.as_bytes().iter().take(room))
        {
            *dst = if b == 0 { b'?' } else { b };
        }
        self.len += room.min(s.len());
        Ok(())
    }
}

/// Semihosting `SYS_EXIT_EXTENDED` (0x20) with `{ ADP_Stopped_ApplicationExit,
/// code }`: QEMU exits with `code`. The extended call, not `SYS_EXIT` (0x18),
/// because on A32 `SYS_EXIT` takes the reason itself in `r1` and QEMU would
/// read the block's address as the reason. Mirrors the family's C entry.
// #1770 is that defect in the C entry; #6203 gave this board its Rust road.
fn semihosting_exit(code: u32) -> ! {
    #[cfg(target_arch = "arm")]
    {
        let block: [u32; 2] = [0x20026, code];
        // SAFETY: the semihosting ABI reads the two-word block `r1` points at.
        unsafe {
            core::arch::asm!(
                "svc #0x123456",
                inout("r0") 0x20u32 => _,
                in("r1") block.as_ptr(),
                options(nostack),
            );
        }
    }
    #[cfg(not(target_arch = "arm"))]
    let _ = code;
    // Without a debugger attached the trap returns; park.
    #[allow(clippy::empty_loop)]
    loop {}
}

/// Register a semihosting writer with `nros-platform-freertos`'s log slot, so
/// `nros_log` records and `nros_platform_panic`'s message reach the console.
/// Called before any task spawns. Idempotent.
fn register_log_writer() {
    use core::fmt::Write as _;
    unsafe extern "C" fn writer(
        severity: u8,
        name_ptr: *const u8,
        name_len: usize,
        msg_ptr: *const u8,
        msg_len: usize,
    ) {
        let label = match severity {
            0 => "TRACE",
            1 => "DEBUG",
            2 => "INFO",
            3 => "WARN",
            4 => "ERROR",
            5 => "FATAL",
            _ => "?",
        };
        // SAFETY: the caller passes slices valid for the call; a null or empty
        // one collapses to an empty slice.
        let name: &[u8] = if name_ptr.is_null() || name_len == 0 {
            &[]
        } else {
            unsafe { core::slice::from_raw_parts(name_ptr, name_len) }
        };
        let msg: &[u8] = if msg_ptr.is_null() || msg_len == 0 {
            &[]
        } else {
            unsafe { core::slice::from_raw_parts(msg_ptr, msg_len) }
        };
        let name_str = core::str::from_utf8(name).unwrap_or("");
        let msg_str = core::str::from_utf8(msg).unwrap_or("");
        let mut line = LineBuf::new();
        if name_str.is_empty() {
            let _ = writeln!(line, "[{}] {}", label, msg_str);
        } else {
            let _ = writeln!(line, "[{}] {}: {}", label, name_str, msg_str);
        }
        line.write_out();
    }
    // SAFETY: the declaration matches `<nros/platform.h>`, and the writer
    // keeps its contract (slice validity, no panic).
    unsafe {
        nros_platform_cffi::nros_platform_register_log_writer(Some(writer), None);
    }
}

impl nros_platform::BoardInit for Mps3An536 {
    fn init_hardware() {
        // lwIP's `tcpip_init` needs the scheduler running, so all init happens
        // in the app task the family driver creates; the GIC, tick and netif
        // are `c/board_an536.c`'s. Nothing to do before the scheduler.
    }
}

impl nros_platform::BoardPrint for Mps3An536 {
    fn println(args: core::fmt::Arguments<'_>) {
        use core::fmt::Write as _;
        let mut line = LineBuf::new();
        let _ = writeln!(line, "{}", args);
        line.write_out();
    }
}

impl nros_platform::BoardExit for Mps3An536 {
    fn exit_success() -> ! {
        semihosting_exit(0)
    }

    fn exit_failure() -> ! {
        semihosting_exit(1)
    }
}

impl nros_platform::BoardEntry for Mps3An536 {
    fn run<F, E>(setup: F) -> Result<(), E>
    where
        F: FnOnce(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E>,
        E: core::fmt::Debug,
    {
        register_log_writer();
        nros_board_freertos::run_entry::<Mps3An536, F, E>(Config::default(), None, setup)
    }

    /// The `nros::main!()` deploy overlay (`[image.*]`: locator, ip, gateway,
    /// netmask, domain_id) onto `Config::default()`, plus the baked boot
    /// config, as on the mps2 board.
    fn run_with_deploy<F, E>(deploy: &nros_platform::DeployOverlay, setup: F) -> Result<(), E>
    where
        F: FnOnce(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E>,
        E: core::fmt::Debug,
    {
        register_log_writer();
        nros_board_freertos::run_entry::<Mps3An536, F, E>(
            config_with_overlay(deploy),
            deploy.boot_config,
            setup,
        )
    }
}

fn config_with_overlay(deploy: &nros_platform::DeployOverlay) -> Config {
    let mut config = Config::default();
    nros_board_common::ApplyOverlay::apply_overlay(&mut config.base, deploy);
    config
}

impl Mps3An536 {
    /// The no-session entry (logging / init-only images), as on the mps2 board.
    pub fn run_bare<F, E>(config: Config, setup: F) -> Result<(), E>
    where
        F: FnOnce(&Config) -> Result<(), E>,
        E: core::fmt::Debug,
    {
        register_log_writer();
        nros_board_freertos::run_bare::<Mps3An536, F, E>(config, setup)
    }

    /// The multi-sched-task entry `nros::main!` emits for a system with
    /// `[tasks.*]`; spawned sched tasks take heap stacks.
    pub fn run_sched_tasks<F, E>(
        deploy: &nros_platform::DeployOverlay,
        sched_tasks: &'static [nros_platform::SchedTaskSpec<'static>],
        sched_task_backing: &'static mut [nros_board_freertos::SchedTaskExecutorBackingSlot],
        setup: F,
    ) -> Result<(), E>
    where
        F: Fn(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E> + Copy,
        E: core::fmt::Debug,
    {
        register_log_writer();
        nros_board_freertos::run_sched_tasks_entry::<Mps3An536, F, E>(
            config_with_overlay(deploy),
            deploy.boot_config,
            sched_tasks,
            sched_task_backing,
            &[],
            setup,
        )
    }

    /// [`run_sched_tasks`](Self::run_sched_tasks) with each spawned sched
    /// task's task memory, the call `nros::main!` emits for a FreeRTOS deploy.
    // #1598: every spawned sched task is `xTaskCreateStatic`d over its row.
    pub fn run_sched_tasks_with_task_memory<F, E>(
        deploy: &nros_platform::DeployOverlay,
        sched_tasks: &'static [nros_platform::SchedTaskSpec<'static>],
        sched_task_backing: &'static mut [nros_board_freertos::SchedTaskExecutorBackingSlot],
        task_memory: &'static [nros_board_freertos::SchedTaskMemoryRaw],
        setup: F,
    ) -> Result<(), E>
    where
        F: Fn(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E> + Copy,
        E: core::fmt::Debug,
    {
        register_log_writer();
        nros_board_freertos::run_sched_tasks_entry::<Mps3An536, F, E>(
            config_with_overlay(deploy),
            deploy.boot_config,
            sched_tasks,
            sched_task_backing,
            task_memory,
            setup,
        )
    }
}
