//! `BoardEntry::run` shim for the FreeRTOS family.
//!
//! An entry point built on the trait set in `nros_platform::board`
//! (`BoardInit` parameterless, `BoardPrint`, `BoardExit`, `RuntimeCtx`).
//! Kernel-spawn shape: allocate the app task, hand it the user closure,
//! call `vTaskStartScheduler()`, never return — threading `RuntimeCtx`
//! through the user setup callback instead of an opaque `&Config`.
//!
//! ## Why a free fn (not a blanket `impl BoardEntry`)
//!
//! The new [`nros_platform::BoardEntry`] trait is
//!
//! ```ignore
//! fn run<F, E>(setup: F) -> Result<(), E>
//!     where F: FnOnce(&mut RuntimeCtx<'_>) -> Result<(), E>,
//!           E: core::fmt::Debug;
//! ```
//!
//! FreeRTOS bring-up needs a board [`Config`] (MAC / IP / netmask /
//! gateway / task priorities + stack sizes) — that lives outside
//! `RuntimeCtx` (codegen overlay knobs, not hardware config). The
//! per-board crate (`nros-board-mps2-an385-freertos`, …) owns the
//! `Config` source (TOML / `Config::default()`); it implements
//! `BoardEntry` directly and delegates here:
//!
//! ```ignore
//! impl BoardEntry for MyBoard {
//!     fn run<F, E>(setup: F) -> Result<(), E>
//!     where
//!         F: FnOnce(&mut RuntimeCtx<'_>) -> Result<(), E>,
//!         E: core::fmt::Debug,
//!     {
//!         let cfg = Config::default();
//!         nros_board_freertos::run_entry::<MyBoard, F, E>(cfg, setup)
//!     }
//! }
//! ```
//!
//! `nros-board-mps2-an385-freertos` is wired that way; this file just
//! provides the family-side helper.

use core::{
    ffi::c_void,
    sync::atomic::{AtomicUsize, Ordering},
};

use nros_platform::{BakedBootConfig, BoardExit, BoardInit, BoardPrint, RuntimeCtx, SchedTaskSpec};

use crate::Config;
// Only `init_network` returns these, and the POSIX port has no network init.
#[cfg(not(feature = "posix-port"))]
use crate::error::{Error, Result as FrResult};

unsafe extern "C" {
    fn nros_trace_scheduler_started();
    fn nros_trace_trigger_and_dump();

    // lwIP (`c/network_glue.c`) — not linked on the POSIX port.
    #[cfg(not(feature = "posix-port"))]
    fn nros_freertos_init_network(
        mac: *const u8,
        ip: *const u8,
        netmask: *const u8,
        gw: *const u8,
    ) -> i32;

    /// The one network drain loop (`c/network_glue.c`, issue 0917). Never returns.
    #[cfg(not(feature = "posix-port"))]
    fn nros_freertos_net_drain_loop(poll_ms: u32);
    fn nros_freertos_start_scheduler();

    fn nros_freertos_create_task(
        entry: unsafe extern "C" fn(*mut c_void),
        name: *const u8,
        stack_words: u32,
        arg: *mut c_void,
        priority: u32,
    ) -> i32;

    #[cfg(not(feature = "posix-port"))]
    fn nros_freertos_get_netif_state() -> i32;

    /// issue 1598 — `xTaskCreateStatic` over caller-owned stack + control
    /// block (the entry's `SchedTaskMemory`); refuses a control-block region
    /// smaller than `StaticTask_t`. `freertos_task_glue.c`.
    #[allow(clippy::too_many_arguments)]
    fn nros_freertos_create_task_static(
        entry: unsafe extern "C" fn(*mut c_void),
        name: *const u8,
        stack: *mut u8,
        stack_bytes: u32,
        arg: *mut c_void,
        priority: u32,
        tcb: *mut u8,
        tcb_bytes: u32,
    ) -> i32;

    /// Smallest number of bytes ever left unused on the CALLING task's stack
    /// (`uxTaskGetStackHighWaterMark(NULL)`, scaled to bytes), or `0` when the
    /// port does not instrument stacks. Declared here rather than reached
    /// through `nros_platform_api` because this crate already speaks to the
    /// FreeRTOS C port directly and the query is a bare `extern "C"` with no
    /// arguments.
    fn nros_platform_task_stack_unused_bytes() -> usize;

    fn nros_freertos_set_current_task_priority(priority: u32);

    /// The wall clock's boot point (`nros/platform_freertos.h`): resolves the
    /// image's clock source list once. Called from the app task after the
    /// network is up and the port's log writer is registered.
    fn nros_platform_freertos_clock_resolve_point();
}

/// Network polling task stack size in words (1 KB = 256 words).
#[cfg(not(feature = "posix-port"))]
const POLL_TASK_STACK: u32 = 256;

// #191 — `log`-crate sink for the entry runtime. The Node components
// (`freertos_rs_talker` etc.) emit their e2e markers (`Publishing:` /
// `I heard:`) via `log::info!`; the freertos board installed NO `log::Log`
// backend, so every record was silently dropped — images built, booted, and
// delivered while the harness (which counts the marker lines) reported
// "messages received: 0". Mirrors `nros-board-threadx`'s `install_uart_logger`
// (same fn-pointer indirection so the sink stays generic over `BoardPrint`).
static LOG_PRINT_FN: AtomicUsize = AtomicUsize::new(0);

struct UartLogger;

impl log::Log for UartLogger {
    // Issue 1949: nros-log's threshold for the record's target, not
    // `true` — `set_max_level(Trace)` below is the ceiling a later
    // `Logger::set_default_level` needs, not a filter.
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        nros_log::log_compat::admits(metadata)
    }

    fn log(&self, record: &log::Record<'_>) {
        // The `log` macros never call `enabled`.
        if !nros_log::log_compat::admits(record.metadata()) {
            return;
        }
        let p = LOG_PRINT_FN.load(Ordering::Relaxed);
        if p != 0 {
            // SAFETY: `p` is only ever set by `install_uart_logger` to a valid
            // `fn(core::fmt::Arguments)` cast to `usize`; 0 means unset (checked).
            let f: fn(core::fmt::Arguments<'_>) = unsafe { core::mem::transmute(p) };
            // Body verbatim, `[LEVEL]` in front — same contract as the
            // linux/nuttx/mps2/threadx sinks and `nros_log`'s (issue 0309).
            // `format_args!` is built in the call: its temporaries do not
            // outlive the enclosing expression, so it cannot be `let`-bound.
            f(format_args!("[{}] {}", record.level(), record.args()));
        }
    }

    fn flush(&self) {}
}

static UART_LOGGER: UartLogger = UartLogger;

/// Install the `log` sink, routing records through `B::println`. Idempotent:
/// re-arms the print fn each call and ignores a repeated `set_logger` (the
/// second returns `Err`). Call once per boot before the user setup runs.
fn install_uart_logger<B: BoardPrint>() {
    fn print_via_board<B: BoardPrint>(args: core::fmt::Arguments<'_>) {
        B::println(args);
    }
    // Cast through a fn pointer then a raw pointer — fn_item as usize directly
    // trips the `fn_to_numeric_cast` lint (`-D warnings`).
    let f: fn(core::fmt::Arguments<'_>) = print_via_board::<B>;
    LOG_PRINT_FN.store(f as *const () as usize, Ordering::Relaxed);
    let _ = log::set_logger(&UART_LOGGER);
    log::set_max_level(log::LevelFilter::Trace);
}

struct AppContext<F> {
    config: Config,
    /// Issue #98 / RFC-0045 — baked `.nros_boot_config` for node-name resolution.
    boot_config: Option<&'static BakedBootConfig>,
    closure: F,
}

#[cfg(not(feature = "posix-port"))]
static mut POLL_INTERVAL_MS: u32 = 5;

/// Say, once, how much of the task's stack the deepest point of bring-up
/// actually used (issue 1146).
///
/// The register pass is that point: `Executor::open` and the boot bringup are
/// both shallower, measured. Printing it is what makes `app_stack_bytes`
/// DERIVABLE — before this the only way to learn the number was to patch the
/// board, which is why three documents carried a figure nobody had measured
/// and the default sat six times above what any in-tree image needs.
///
/// Called ONCE per task, deliberately. `uxTaskGetStackHighWaterMark` walks the
/// unpainted region, so it costs O(unused bytes) per call — on a spin tick that
/// is tens of thousands of byte compares per iteration on an emulated
/// Cortex-M3, which is why the executor's `stack-headroom-runtime` rule is not
/// wired to it here.
///
/// `0` from the port means "not instrumented" (`INCLUDE_uxTaskGetStackHigh
/// WaterMark` off), not "no headroom" — say nothing rather than print a zero
/// that reads as an overflow.
fn report_stack_peak<B: BoardPrint>(what: &str, total_bytes: u32) {
    let unused = unsafe { nros_platform_task_stack_unused_bytes() };
    if unused == 0 || total_bytes as usize <= unused {
        return;
    }
    B::println(format_args!(
        "nros: {what} stack peak {} of {} bytes ({} free) \
         — raise with NROS_MEMORY_APP_STACK_BYTES / `[node.rt] app_stack_bytes`",
        total_bytes as usize - unused,
        total_bytes,
        unused
    ));
}

// ---- FreeRTOS heap peak reporter (issue 1197) ----
//
// The heap and the app stack are ONE budget on this port: heap_4 hands out the
// task stacks, so `configTOTAL_HEAP_SIZE` pays for `app_stack_bytes` once per
// TASK before lwIP or zenoh-pico allocate a byte. Issue 1146 lowered that stack
// and issue 1197 takes the executor backing out of the heap's demand list
// (phase-392 W6 moved it to `.bss`), and both reductions land on this one
// number — which is why they are derived together rather than one per PR.
//
// A WATCHER TASK rather than a call beside `report_stack_peak`, and the reason
// is not symmetry with the C carrier. The stack peak is reached by the register
// pass and never moves again (issue 1146 measured 90 s of spinning that did not
// touch it); the HEAP keeps allocating after registration — zenoh-pico sizes
// fragment and batch buffers on the wire it actually sees. Sampling at the
// register pass would report a boot-time floor as if it were the peak, which is
// the direction that silently under-sizes a default.
//
// It samples until the number STOPS MOVING rather than after a fixed delay:
// `xPortGetMinimumEverFreeHeapSize` is monotone (the least free ever seen), so a
// later sample can only be a better answer and a fixed delay is a guess a slow
// router turns into an under-report. Then it prints ONCE and deletes itself.
//
// Unlike the stack watermark this probe is O(1) — heap_4 maintains
// `xMinimumEverFreeBytesRemaining` as it allocates — so the cost here is the
// task's own stack and one line, both paid once at boot.

/// First sample: after the bringup's 2 s netif wait plus room for the session
/// handshake and the register pass.
const HEAP_PEAK_FIRST_MS: u32 = 6000;
const HEAP_PEAK_PERIOD_MS: u32 = 1000;
const HEAP_PEAK_STABLE_SAMPLES: u32 = 10;
const HEAP_PEAK_MAX_SAMPLES: u32 = 60;
/// Words. Matched to the C carrier's twin (`stack_peak_task_entry`), which
/// needed 1024 rather than 512: formatting one line through `core::fmt` (or
/// `snprintf` on that side) is not cheap, and a reporter that faults the image
/// it is measuring is worse than no reporter. Charged once, at boot.
const HEAP_PEAK_TASK_STACK: u32 = 1024;

unsafe extern "C" {
    /// heap_4's own high-water: the least free the heap has ever been. Declared
    /// here rather than reached through the platform ABI for the same reason
    /// `nros_platform_task_stack_unused_bytes` is not enough — that ABI's
    /// `nros_platform_heap_used_bytes` is the INSTANTANEOUS figure, and a
    /// default has to cover the peak.
    #[cfg(not(feature = "posix-port"))]
    fn xPortGetMinimumEverFreeHeapSize() -> usize;
    /// The instantaneous figure. phase-548 W1 — the POSIX port builds heap_3
    /// (host `malloc`), which keeps no high-water, so the reporter there samples
    /// this and keeps the maximum itself, as the C entry's `heap_peak_task` does.
    #[cfg(feature = "posix-port")]
    fn nros_platform_heap_used_bytes() -> usize;
    /// `configTOTAL_HEAP_SIZE`, which is a C macro and has no Rust spelling.
    fn nros_platform_heap_total_bytes() -> usize;
}

/// The heap's peak use so far, folding in `prev` (the last answer). heap_4
/// keeps its own monotone high-water; heap_3 is sampled and the maximum kept.
fn heap_peak_used(prev: usize) -> usize {
    #[cfg(not(feature = "posix-port"))]
    {
        let _ = prev;
        let total = unsafe { nros_platform_heap_total_bytes() };
        total.saturating_sub(unsafe { xPortGetMinimumEverFreeHeapSize() })
    }
    #[cfg(feature = "posix-port")]
    {
        prev.max(unsafe { nros_platform_heap_used_bytes() })
    }
}

unsafe extern "C" fn heap_peak_task_entry<B>(_arg: *mut c_void)
where
    B: BoardPrint,
{
    unsafe extern "C" {
        fn vTaskDelay(ticks: u32);
        fn vTaskDelete(task: *mut c_void);
    }

    unsafe { vTaskDelay(HEAP_PEAK_FIRST_MS) };

    let mut peak = heap_peak_used(0);
    let mut stable = 0u32;
    for _ in 0..HEAP_PEAK_MAX_SAMPLES {
        let now = heap_peak_used(peak);
        if now == peak {
            stable += 1;
            if stable >= HEAP_PEAK_STABLE_SAMPLES {
                break;
            }
        } else {
            stable = 0;
            peak = now;
        }
        unsafe { vTaskDelay(HEAP_PEAK_PERIOD_MS) };
    }

    let total = unsafe { nros_platform_heap_total_bytes() };
    let peak = heap_peak_used(peak);
    B::println(format_args!(
        "nros: heap peak {} of {} bytes ({} free) \
         — raise with NROS_MEMORY_HEAP_BYTES",
        peak,
        total,
        total.saturating_sub(peak)
    ));

    unsafe { vTaskDelete(core::ptr::null_mut()) };
    // `vTaskDelete(NULL)` never returns for the calling task. `loop {}` here
    // would be an empty spin clippy rightly refuses; this task is gone, so
    // park the (unreachable) fallthrough without burning the CPU.
    unreachable!("vTaskDelete(NULL) does not return");
}

/// FreeRTOS task entry for the application closure (212.N flavour —
/// hands the closure a `&mut RuntimeCtx<'_>` instead of `&Config`).
///
/// # Safety
/// `arg` must point to a valid `AppContext<F>` allocated on the
/// FreeRTOS heap by `run_entry()`, surviving until the scheduler
/// exits.
unsafe extern "C" fn app_task_entry_runtime<B, F, E>(arg: *mut c_void)
where
    B: BoardPrint + BoardExit,
    F: FnOnce(&mut RuntimeCtx<'_>) -> core::result::Result<(), E>,
    E: core::fmt::Debug,
{
    let ctx = unsafe { &mut *(arg as *mut AppContext<F>) };

    // Phase 228.E.2 — the boot bringup (network + RNG + poll task + zenoh task
    // config + netif wait) is shared with the per-sched-task app task.
    unsafe { freertos_boot_bringup::<B>(&ctx.config) };

    // #191 — wire `log::info!` (the Node components' marker lines) to the
    // board console BEFORE the user setup runs.
    install_uart_logger::<B>();

    // FnOnce — `core::ptr::read` because this task entry is only
    // called once by FreeRTOS.
    let closure = unsafe { core::ptr::read(&ctx.closure) };

    // Phase 212.N.7 step-3.5 — open the executor + wrap it in an
    // `ExecutorNodeRuntime` so the codegen-emitted
    // `run_plan(runtime)` body can register components against a
    // live RMW session. Locator + domain_id come from `Config` (the
    // FreeRTOS overlay's TOML / default), NOT env vars — embedded
    // libc `getenv` has no host trampoline on QEMU. After the
    // closure returns Ok, the app task drops into a spin loop; the
    // scheduler never lets `main` return so the loop runs for the
    // firmware lifetime.
    // Issue #98 / RFC-0045 — node name from the baked `.nros_boot_config`; locator
    // + domain unchanged from the board Config (NOT env vars — embedded getenv has
    // no host trampoline on QEMU).
    let baked = ctx
        .boot_config
        .map(::nros::BootConfig::from_baked)
        .unwrap_or_default();
    // Issue 1434 — ONE spelling of the board rung
    // (`BootConfig::over_board_defaults`). This was a hand-written struct
    // literal, six of them across four board crates, and every one wrote
    // `namespace: None` — so a launch-declared namespace reached the blob,
    // `from_baked` read it, and the board dropped it here. Identity (name,
    // namespace) comes from the bake; the locator and domain stay the
    // board's, unchanged, and issue 1050's `rmw` rides the bake as before.
    let exec_cfg = ::nros::ExecutorConfig::resolve(baked.over_board_defaults(
        ctx.config.base.zenoh_locator,
        ctx.config.base.domain_id,
        "nros_app",
    ));
    let executor = match ::nros::Executor::open(&exec_cfg) {
        Ok(e) => e,
        Err(err) => {
            unsafe {
                nros_trace_trigger_and_dump();
            }
            B::println(format_args!(""));
            B::println(format_args!("Executor::open failed: {:?}", err));
            B::exit_failure();
        }
    };
    let mut crt = ::nros::node_runtime::ExecutorNodeRuntime::from_executor(executor);
    // phase-436 — the single-executor entry parks like the sched task runners do.
    install_park(&mut crt);
    let mut runtime = RuntimeCtx::with_runtime(&mut crt);

    match closure(&mut runtime) {
        Ok(()) => {
            report_stack_peak::<B>("app task", ctx.config.app_stack_bytes);
            B::println(format_args!(""));
            B::println(format_args!(
                "Application setup complete — entering spin loop."
            ));
            // Embedded spin: the FreeRTOS scheduler never returns from
            // this task, so we loop forever. `spin_once` errors trip
            // the trace dump + exit_failure (a working bring-up never
            // gets here).
            loop {
                let budget_ms = ::nros_platform::NodeDispatchRuntime::entry_spin_budget_ms(&crt);
                if let Err(err) =
                    ::nros_platform::NodeDispatchRuntime::spin_once(&mut crt, budget_ms)
                {
                    unsafe {
                        nros_trace_trigger_and_dump();
                    }
                    B::println(format_args!(""));
                    B::println(format_args!("spin_once error: {:?}", err));
                    B::exit_failure();
                }
            }
        }
        Err(e) => {
            unsafe {
                nros_trace_trigger_and_dump();
            }
            B::println(format_args!(""));
            B::println(format_args!("Application error: {:?}", e));
            B::exit_failure();
        }
    }
}

/// Network task body. Runs the SAME drain loop as the C/C++ lane: until issue
/// 0917 this lane kept its own `vTaskDelay(interval)` loop, which never
/// registered as the RX wake target, so on a Rust image the NIC's interrupt
/// woke nobody and every burst waited out the full poll interval.
#[cfg(not(feature = "posix-port"))]
unsafe extern "C" fn poll_task_entry(_arg: *mut c_void) {
    let interval = unsafe { POLL_INTERVAL_MS };
    unsafe { nros_freertos_net_drain_loop(interval) }
}

// =============================================================================
// Phase 228.E.2 — per-sched-task multi-task entry (RFC-0032 §5, §8.2)
// =============================================================================

/// Shared boot bringup: network init, RNG seed, poll task, zenoh task config,
/// then the netif wait. Extracted from `app_task_entry_runtime` so the per-sched-task
/// app task reuses the exact same sequence.
///
/// # Safety
/// Runs inside a FreeRTOS task, pre-`Executor::open`. `config` must be valid.
unsafe fn freertos_boot_bringup<B>(config: &Config)
where
    B: BoardPrint + BoardExit,
{
    // phase-370 W4 (issue 0733) — run the static constructors FIRST.
    //
    // This flat bare-metal image has no crt0, so nothing walks `.init_array`
    // unless the board does. The Cyclone message-descriptor registration TUs
    // are `__attribute__((constructor))`, so without this every descriptor
    // lookup misses and publisher/subscriber create returns a bare `-1` naming
    // nothing. The C/C++ lane's `freertos_c_entry.c` does the same at the same
    // point; the walk itself is idempotent, and its bounds come from the shared
    // linker script's `.init_array` KEEP block.
    //
    // phase-548 W1 — the POSIX port is a host process: glibc's start-up code
    // walks `.init_array` before `main`, and the HOST owns the network
    // (`[board.net] stack = "host"`), so there is no lwIP to bring up.
    #[cfg(not(feature = "posix-port"))]
    {
        unsafe extern "C" {
            fn nros_board_freertos_run_init_array();
        }
        unsafe { nros_board_freertos_run_init_array() };

        if let Err(e) = init_network(config) {
            B::println(format_args!("Error initializing network: {:?}", e));
            B::exit_failure();
        }
        B::println(format_args!("Network ready."));
        B::println(format_args!(""));
    }

    // Seed the platform RNG so distinct sessions get distinct xorshift output.
    {
        let ip = &config.base.ip;
        let mac = &config.base.mac;
        let mut seed = ((ip[0] as u32) << 24)
            | ((ip[1] as u32) << 16)
            | ((ip[2] as u32) << 8)
            | (ip[3] as u32);
        seed = seed.wrapping_mul(2654435761);
        seed ^= ((mac[4] as u32) << 8) | (mac[5] as u32);
        if seed == 0 {
            seed = 1;
        }
        unsafe extern "C" {
            fn nros_platform_freertos_seed_rng(value: u32);
        }
        unsafe { nros_platform_freertos_seed_rng(seed) };
    }

    #[cfg(not(feature = "posix-port"))]
    let poll_pri = config.poll_priority as u32; // issue 0623 — already raw

    #[cfg(feature = "rmw-zenoh")]
    {
        // RFC-0110 D2 — the read task is zenoh-pico 1.10's executor thread,
        // which also runs the lease and keep-alive; there is no lease task.
        let read_pri = config.zenoh_read_priority as u32; // issue 0623 — already raw
        unsafe extern "C" {
            fn zpico_set_task_config(read_priority: u32, read_stack_bytes: u32);
        }
        unsafe {
            zpico_set_task_config(read_pri, config.zenoh_read_stack_bytes);
        }

        // Phase 248 C5a (#60 T4) — the board owns RMW selection. Register the
        // linked zenoh backend into the CFFI vtable here, before any
        // `Executor::open` (`app_task_entry_runtime` + `app_task_entry_sched_tasks`
        // both bring up through this fn). FreeRTOS is `target_os = "none"`
        // (linkme is a no-op + the flat image runs no `.init_array`), so without
        // this explicit, idempotent call `resolve_backend` finds no transport and
        // `Executor::open` fails with `Transport(ConnectionFailed)`. Replaces the
        // prior reliance on ~~`nros::__register_linked_rmw()`~~ via `nros/rmw-zenoh`.
        if let Err(err) = ::nros_rmw_zenoh::register() {
            B::println(format_args!(
                "nros: zenoh RMW backend register failed: {:?}",
                err
            ));
        }
    }

    unsafe {
        nros_trace_scheduler_started();
    }

    // The lwIP drain task. The POSIX port has no lwIP: the host kernel
    // receives, so there is nothing to drain (phase-548 W1).
    #[cfg(not(feature = "posix-port"))]
    {
        unsafe {
            POLL_INTERVAL_MS = config.poll_interval_ms;
        }
        let ret = unsafe {
            nros_freertos_create_task(
                poll_task_entry,
                c"net_poll".as_ptr().cast::<u8>(),
                POLL_TASK_STACK,
                core::ptr::null_mut(),
                poll_pri,
            )
        };
        if ret != 0 {
            B::println(format_args!("Error creating network poll task"));
            B::exit_failure();
        }
    }

    // issue 1197 — the one-shot heap high-water reporter. Priority 1, one above
    // the idle task and strictly below the app (3) and the transport band (4),
    // so it never takes the CPU from work that is running; it deletes itself
    // after its single line. Not 0: sharing slices with IDLE, whose hook is a
    // WFI, starved the C twin under QEMU icount for ~30 s a sample (issue 2111).
    // A failure to create it is NOT fatal: it is an instrument, and an image
    // that boots without it is still a working image.
    let heap_ret = unsafe {
        nros_freertos_create_task(
            heap_peak_task_entry::<B>,
            c"heappeak".as_ptr().cast(),
            HEAP_PEAK_TASK_STACK,
            core::ptr::null_mut(),
            1,
        )
    };
    if heap_ret != 0 {
        B::println(format_args!("nros: heap peak reporter not started"));
    }

    // Brief delay so the poll task flushes stale RX + the TAP settles, then
    // the netif check. Both are about lwIP; the POSIX port has none.
    #[cfg(not(feature = "posix-port"))]
    {
        unsafe {
            unsafe extern "C" {
                fn vTaskDelay(ticks: u32);
            }
            vTaskDelay(2000);
        }

        let netif_state = unsafe { nros_freertos_get_netif_state() };
        if netif_state & 0xF != 0xF {
            B::println(format_args!(
                "WARNING: lwIP netif not ready (default={} up={} link={} ip={})",
                netif_state & 1 != 0,
                netif_state & 2 != 0,
                netif_state & 4 != 0,
                netif_state & 8 != 0,
            ));
        }
    }

    // The wall clock's boot point (`nros/platform_freertos.h`), on both ports:
    // after the network is up and the lwIP drain task runs (a board clock
    // backed by an SNTP exchange needs both), and after the board registered
    // the port's log writer (before `run_entry`), so the verdict line is seen.
    // Earlier reads, such as the Cyclone constructors in the `.init_array`
    // walk above, read 0 and resolve nothing.
    unsafe { nros_platform_freertos_clock_resolve_point() };
}

// Task-context heap goes through the canonical platform ABI (RFC-0034 /
// phase-230 1e). On FreeRTOS boards `nros_platform_alloc` wraps `pvPortMalloc`
// (heap_4) — same heap, single funnel.
unsafe extern "C" {
    fn nros_platform_alloc(size: usize) -> *mut c_void;
    fn nros_platform_dealloc(ptr: *mut c_void);
}

/// Heap context for the boot (per-sched-task) app task.
struct AppContextSchedTasks<F> {
    config: Config,
    /// Issue #98 / RFC-0045 — baked `.nros_boot_config` for node-name resolution.
    boot_config: Option<&'static BakedBootConfig>,
    sched_tasks: &'static [SchedTaskSpec<'static>],
    /// issue 1571 — the spawned sched tasks' executor backing, the entry's `.bss`
    /// `SchedTaskExecutorBacking`; moved down the spawn chain one slot per sched task.
    sched_task_backing: &'static mut [::nros::SchedTaskExecutorBackingSlot],
    /// issue 1598 — the spawned sched tasks' task memory (stack + TCB), the entry's
    /// `.bss` `SchedTaskMemory` statics in spawn order; empty = `xTaskCreate`.
    task_memory: &'static [::nros::SchedTaskMemoryRaw],
    setup: F,
}

/// Heap context handed to each spawned (non-boot) level task.
struct SchedTaskCtx<F> {
    /// issue 2016 -- the core's level runtime, shared by every level.
    core: ::nros::levels::LevelCore,
    /// The whole table, which the levels are counted over.
    all: &'static [SchedTaskSpec<'static>],
    sched_task: SchedTaskSpec<'static>,
    /// This level's urgency order among `all` (0 the most urgent).
    level: u8,
    /// Sched tasks still to spawn AFTER this one — the chained-spawn tail
    /// (issue #144). This level spawns `rest[0]` (carrying `rest[1..]`) only
    /// after its own setup returns, so no two setups overlap.
    rest: &'static [SchedTaskSpec<'static>],
    /// issue 1598 — the task memory `rest` will take, one row each.
    rest_task_memory: &'static [::nros::SchedTaskMemoryRaw],
    /// The stack THIS task was created with, in bytes (what the peak report
    /// is judged against).
    stack_bytes: u32,
    /// Fallback stack (words) for a spawned sched task whose `stack_bytes == 0`,
    /// threaded down the chain since the sched tasks no longer see `Config`.
    app_stack_default_words: u32,
    setup: F,
}

/// The level of sched task `index` among `all`: its urgency order, FreeRTOS's
/// bigger-is-urgent (the rule `NROS_ENTRY_LEVEL_OF_<node>` is generated by).
fn level_of_index(all: &[SchedTaskSpec<'_>], index: usize) -> u8 {
    ::nros::sched_task_level_by(all.len(), index, false, |i| all[i].priority).unwrap_or(0)
}

unsafe extern "C" {
    /// Print every task the kernel holds with its priority, once the image is
    /// up (`c/freertos_task_glue.c`).
    fn nros_board_freertos_report_task_census();
}

/// issue #144 — chained level spawn for FreeRTOS. `remaining.split_first()`
/// is the next sched task to bring up and the tail it carries; empty → `Ok`.
/// Spawns exactly ONE FreeRTOS task for `remaining[0]`, handing it
/// `remaining[1..]` as its own `rest` so the chain continues once its setup
/// completes. Serializing spawns behind each setup guarantees no two
/// `setup()` (entity declare) calls run concurrently on the shared zenoh-pico
/// session — the interest-handshake race that silently closes a losing
/// publisher's write filter. On alloc/spawn failure returns `Err(())`; the
/// caller decides whether that is fatal (boot) or merely logged (a spawned
/// level).
///
/// `remaining` is a contiguous run of `all` (the boot level is its last or
/// first row), so each spawned sched task's index, and so its level, is its offset
/// in `all`.
///
/// `app_stack_default_words` supplies the stack for a sched task whose
/// `stack_bytes == 0` (the sched tasks no longer capture `Config`).
fn spawn_next_sched_task<B, F, E>(
    core: ::nros::levels::LevelCore,
    all: &'static [SchedTaskSpec<'static>],
    remaining: &'static [SchedTaskSpec<'static>],
    task_memory: &'static [::nros::SchedTaskMemoryRaw],
    app_stack_default_words: u32,
    setup: F,
) -> core::result::Result<(), ()>
where
    B: BoardPrint + BoardExit,
    F: Fn(&mut RuntimeCtx<'_>) -> core::result::Result<(), E> + Copy,
    E: core::fmt::Debug,
{
    let Some((sched_task, rest)) = remaining.split_first() else {
        // The chain's end: every level is up, so the image's task set is
        // complete. Print it for the priority plan (`task census`).
        unsafe { nros_board_freertos_report_task_census() };
        return Ok(());
    };
    // SAFETY: `remaining` is a sub-slice of `all` (see above).
    let index = unsafe { remaining.as_ptr().offset_from(all.as_ptr()) }.max(0) as usize;
    // issue 1598 — this sched task's RTOS task memory, when the entry supplied it.
    let (memory, rest_task_memory) = match task_memory.split_first() {
        Some((m, rest_m)) => (Some(*m), rest_m),
        None => (None, task_memory),
    };
    let stack_words = match memory {
        Some(m) => (m.stack_bytes / 4) as u32,
        None if sched_task.stack_bytes == 0 => app_stack_default_words,
        None => (sched_task.stack_bytes / 4) as u32,
    };
    let sched_task_ctx = SchedTaskCtx::<F> {
        core,
        all,
        sched_task: *sched_task,
        level: level_of_index(all, index),
        rest,
        rest_task_memory,
        stack_bytes: stack_words.saturating_mul(4),
        app_stack_default_words,
        setup,
    };
    let size = core::mem::size_of::<SchedTaskCtx<F>>();
    let ptr = unsafe { nros_platform_alloc(size) as *mut SchedTaskCtx<F> };
    if ptr.is_null() {
        B::println(format_args!(
            "nros: sched task `{}` ctx alloc failed",
            sched_task.name
        ));
        return Err(());
    }
    unsafe { core::ptr::write(ptr, sched_task_ctx) };
    // Raw per-RTOS priority (the author wrote the FreeRTOS value directly).
    let prio = sched_task.priority.clamp(0, u32::MAX as i64) as u32;
    let ret = match memory {
        // issue 1598 — over the entry's `.bss` stack + TCB: no heap_4 block,
        // and stacks that do not fit RAM fail at LINK.
        Some(m) => unsafe {
            nros_freertos_create_task_static(
                sched_task_entry::<B, F, E>,
                c"nros_sched_task".as_ptr().cast::<u8>(),
                m.stack,
                m.stack_bytes as u32,
                ptr as *mut c_void,
                prio,
                m.tcb,
                m.tcb_bytes as u32,
            )
        },
        None => unsafe {
            nros_freertos_create_task(
                sched_task_entry::<B, F, E>,
                c"nros_sched_task".as_ptr().cast::<u8>(),
                stack_words,
                ptr as *mut c_void,
                prio,
            )
        },
    };
    if ret != 0 {
        B::println(format_args!(
            "nros: failed to spawn sched task `{}`",
            sched_task.name
        ));
        unsafe { nros_platform_dealloc(ptr as *mut c_void) };
        return Err(());
    }
    Ok(())
}

// issue 2016 -- the port's recursive mutex (a FreeRTOS recursive mutex, which
// inherits priority), the level runner's executor lock, and the running
// task's handle as its thread identity (`freertos_task_glue.c`).
unsafe extern "C" {
    fn nros_platform_mutex_rec_storage_size() -> usize;
    fn nros_platform_mutex_rec_init(m: *mut c_void) -> i8;
    fn nros_platform_mutex_rec_lock(m: *mut c_void) -> i8;
    fn nros_platform_mutex_rec_unlock(m: *mut c_void) -> i8;
    fn nros_freertos_current_task_id() -> usize;
}

unsafe extern "C" fn exec_thread_id() -> usize {
    // SAFETY: a bare query of the running task's handle.
    unsafe { nros_freertos_current_task_id() }
}

/// The core's executor lock, one per image: room for the port's handle (one
/// pointer), whose real size is checked at boot.
struct ExecMutex(core::cell::UnsafeCell<[u64; 4]>);
// SAFETY: handed to the kernel once, at boot, before any level task exists.
unsafe impl Sync for ExecMutex {}
static EXEC_MUTEX: ExecMutex = ExecMutex(core::cell::UnsafeCell::new([0; 4]));

// phase-436 C1 — FreeRTOS's park, and the tick period that is its real floor.
//
// FreeRTOS has no sub-tick wait (`xSemaphoreTake` counts ticks), so at the
// usual 1000 Hz this gains no resolution. What it changes is the executor's
// CLAIM: with nothing installed it assumes the `wake_wait_ms` ABI's
// millisecond, which over-claims at any coarser `configTICK_RATE_HZ` (issue
// 1242), and the park rounds a sub-tick request UP to a tick where
// `pdMS_TO_TICKS` used to truncate it to a non-blocking poll.
//
// `//` not `///`: rustdoc documents nothing on an extern block.
unsafe extern "C" {
    fn nros_platform_wake_park_until_us(w: *mut c_void, deadline_us: u64) -> i8;
    fn nros_platform_wake_park_granularity_us() -> u64;
}

/// Install the park on `crt`'s executor. Advisory: a build with no wake object
/// keeps the path it had.
fn install_park(crt: &mut ::nros::node_runtime::ExecutorNodeRuntime) {
    let granularity = unsafe { nros_platform_wake_park_granularity_us() };
    let _ = ::nros::port_park::install_port_park(
        crt.executor_mut(),
        nros_platform_wake_park_until_us,
        granularity,
    );
}

unsafe extern "C" {
    /// phase-575 W5 -- the port's sporadic server (`freertos_task_glue.c`),
    /// shared with the C runner: enforces a `real_time` sched task's budget on
    /// the CALLING task by priority. 1 when the port holds it. `level` is the
    /// task's level, which its budget events and overrun reports carry.
    fn nros_freertos_apply_current_budget(
        name: *const core::ffi::c_char,
        sched_task_class: *const core::ffi::c_char,
        budget_us: u64,
        period_us: u64,
        level: u32,
    ) -> i32;
}

/// Copy `s` into `buf` as a NUL-terminated C string, truncated to fit.
fn c_str_into<'b>(buf: &'b mut [u8], s: &str) -> &'b [u8] {
    let n = s.len().min(buf.len() - 1);
    buf[..n].copy_from_slice(&s.as_bytes()[..n]);
    buf[n] = 0;
    &buf[..=n]
}

/// phase-575 W5 -- put the CALLING level task under the port's sporadic server
/// with its sched task's budget and period. `true` when the port holds the
/// budget; a sched task that declares none is untouched, and one the server
/// refuses says so on the console (the executor's budget then remains).
fn apply_port_budget(sched_task: &SchedTaskSpec<'_>, level: u8) -> bool {
    let (Some(class), Some(budget), Some(period)) =
        (sched_task.class, sched_task.budget_us, sched_task.period_us)
    else {
        return false;
    };
    let (mut name_buf, mut class_buf) = ([0u8; 32], [0u8; 32]);
    let name = c_str_into(&mut name_buf, sched_task.name);
    let class = c_str_into(&mut class_buf, class);
    // SAFETY: both are NUL-terminated and outlive the call; the server copies
    // the name.
    unsafe {
        nros_freertos_apply_current_budget(
            name.as_ptr().cast(),
            class.as_ptr().cast(),
            budget,
            period,
            u32::from(level),
        ) == 1
    }
}

/// phase-575 W5 (RFC-0052, issue 2018) -- lower a level's scheduling policy
/// onto the level's OWN context (`apply_level_sched_policy`), which what its
/// setup registers binds to: its budget (deferred to the port when `port` says
/// the port holds it, so one enforcer per level) and its deadline with the
/// policy a miss runs. Call it on the registering level, before its setup. The
/// Linux runner's `apply_level_sched`, with the port in the kernel's place.
fn apply_level_sched<B: BoardPrint>(
    crt: &mut ::nros::node_runtime::ExecutorNodeRuntime,
    sched_task: &SchedTaskSpec<'_>,
    port: bool,
) {
    let sc = crt.apply_level_sched_policy(
        sched_task.class,
        sched_task.period_us,
        sched_task.budget_us,
        sched_task.deadline_us,
        sched_task.deadline_policy,
        port,
    );
    if let (Some(_), Some(b), Some(p)) = (sc, sched_task.budget_us, sched_task.period_us) {
        B::println(format_args!(
            "nros: level budget sched_task=`{}` {b}us/{p}us enforced by the {}",
            sched_task.name,
            if port { "PORT" } else { "EXECUTOR" }
        ));
    }
}

/// Spawned level task: a worker over the core's one executor. It opens its
/// level, runs the image's setup on the shared runtime with its groups active
/// (what registers is this level's), spawns the NEXT level once its own setup
/// returns (issue #144 chained spawn — a downstream spawn failure is logged,
/// not fatal), then loops on its band's passes at the sched task's period.
///
/// # Safety
/// `arg` is an `nros_platform_alloc`-allocated `SchedTaskCtx<F>` from
/// [`spawn_next_sched_task`]; this task consumes + frees it.
unsafe extern "C" fn sched_task_entry<B, F, E>(arg: *mut c_void)
where
    B: BoardPrint + BoardExit,
    F: Fn(&mut RuntimeCtx<'_>) -> core::result::Result<(), E> + Copy,
    E: core::fmt::Debug,
{
    let SchedTaskCtx {
        core,
        all,
        sched_task,
        level,
        rest,
        rest_task_memory,
        stack_bytes,
        app_stack_default_words,
        setup,
    } = unsafe { core::ptr::read(arg as *mut SchedTaskCtx<F>) };
    unsafe { nros_platform_dealloc(arg) };

    // phase-575 W5 -- the port's server on this task, which already holds its
    // declared priority from task creation (the priority the server restores).
    let port = apply_port_budget(&sched_task, level);
    // SAFETY: once, on this level's own task.
    let worker = match unsafe { core.open_level(level) } {
        Ok(w) => w,
        Err(e) => {
            B::println(format_args!(
                "nros: sched task `{}` did not open as level {} ({:?}): failing the boot",
                sched_task.name, level, e
            ));
            B::exit_failure();
        }
    };
    // SAFETY: the runtime reference lives inside the closure only.
    let rc = unsafe {
        core.with_runtime(|crt| {
            // issue 1172 — `Err` means the filter did not fit, and
            // `set_active_groups` has already cleared it and left filtering
            // ON, so this level registers NOTHING rather than registering on
            // a quietly narrower set.
            let _ = crt.executor_mut().set_active_groups(sched_task.groups);
            apply_level_sched::<B>(crt, &sched_task, port);
            let mut runtime = RuntimeCtx::with_runtime(crt);
            (setup)(&mut runtime)
        })
    };
    if let Err(e) = rc {
        // The chain is serialized (issue #144): this level spawns the next
        // only after its own setup returns Ok, so a failure here HALTS the
        // chain, and the boot fails, loudly.
        B::println(format_args!(
            "nros: sched task `{}` setup failed: {:?} — {} downstream sched task(s) will NOT start",
            sched_task.name,
            e,
            rest.len()
        ));
        B::exit_failure();
    }
    // The stack this task was CREATED with (issue 1598: the entry's declared
    // size when it supplied the memory).
    report_stack_peak::<B>(sched_task.name, stack_bytes);
    // issue #144 — this level's setup is done, so bringing up the next one
    // can no longer race our declares. A failed DOWNSTREAM spawn must NOT
    // stop this level spinning its own work, so warn + continue.
    if spawn_next_sched_task::<B, F, E>(
        core,
        all,
        rest,
        rest_task_memory,
        app_stack_default_words,
        setup,
    )
    .is_err()
    {
        B::println(format_args!(
            "nros: sched task `{}` failed to spawn next sched task; continuing",
            sched_task.name
        ));
    }
    // Issue 2967 -- the park ends at the band's next deadline or an arrival,
    // so it is bounded by the entry budget, not the period (Linux's
    // phase-521 W6 shape). The period truncated to whole milliseconds was a
    // second, coarser bound.
    // SAFETY: on this level's own task, after its setup.
    let period = unsafe { core.entry_spin_budget() };
    // issue 0636 option 3 — every iteration reaches a scheduling point. A
    // task that never blocks never lets a lower-priority level run. Costs
    // nothing while the passes do block.
    let mut gap = ::nros_platform::SchedTaskSpinGap::new(sched_task.spin_period_us);
    loop {
        let iter = gap.mark();
        // SAFETY: `worker` is this task's, from `open_level`.
        unsafe { core.spin_level_once(worker, period) };
        gap.after_spin(iter);
    }
}

/// Boot app task for the level model: bring up the network, open the one
/// session, make its executor the core's level runtime (issue 2016,
/// `nros::levels::LevelCore`), run the boot level's setup, then CHAIN-spawn
/// the remaining levels as worker tasks over the same executor — each spawns
/// the next only after its own setup returns (issue #144) — and finally run
/// the boot level (the LEAST urgent sched task, issue 0636) on this task. Chaining
/// keeps setup order total so no two levels' entity declares race the shared
/// session's interest handshake; the boot level's declares run before any
/// spawn.
///
/// # Safety
/// `arg` is an `nros_platform_alloc`-allocated `AppContextSchedTasks<F>` from
/// `run_sched_tasks_entry`, surviving until the scheduler exits.
unsafe extern "C" fn app_task_entry_sched_tasks<B, F, E>(arg: *mut c_void)
where
    B: BoardPrint + BoardExit,
    F: Fn(&mut RuntimeCtx<'_>) -> core::result::Result<(), E> + Copy,
    E: core::fmt::Debug,
{
    let ctx = unsafe { &mut *(arg as *mut AppContextSchedTasks<F>) };
    unsafe { freertos_boot_bringup::<B>(&ctx.config) };

    // #191 — same `log` sink wiring as the single-task entry above.
    install_uart_logger::<B>();

    if ctx.sched_tasks.is_empty() {
        B::println(format_args!(
            "nros: run_sched_tasks called with no sched tasks"
        ));
        B::exit_failure();
    }

    // The boot task was created at the generic `app_priority`, but from here
    // on it IS sched_tasks[0] (the highest sched task: session open, sched task setup, then the
    // sched task spin loop, forever). Spawned sched tasks are born at their declared
    // priority (see `spawn_next_sched_task`); without this the boot sched task silently
    // ran at the app default (normalized 12, FreeRTOS 3) regardless of what
    // the system declared, so "high sched task" priority ablations did not change
    // the boot sched task at all. Assume the declared priority now, before the
    // session opens. Same raw-units conversion as `spawn_next_sched_task`; the C
    // helper clamps to configMAX_PRIORITIES - 1.
    //
    // issue 0636 — and it is the LEAST urgent sched task, not `sched_tasks[0]`.
    //
    // `resolve_sched_tasks` orders by raw number DESCENDING without inverting per
    // kernel, and FreeRTOS is bigger-number-wins, so `sched_tasks[0]` was the MOST
    // urgent sched task here. An owner that outranks its peers and then spins starves
    // them: FreeRTOS runs the highest-priority READY task, and a spin loop does
    // not reliably stop being ready. `17666723d` fixed exactly this on the Rust
    // NuttX/Linux arms and left `freertos` behind; this is that half.
    //
    // The least urgent sched task is the LAST element of a descending table, which
    // also keeps the remaining sched tasks CONTIGUOUS — required, because the chain
    // hands each sched task a `rest` SLICE and skipping an interior index would
    // change that protocol. Hence not `nros_platform::boot_sched_task_index`, which
    // the non-chaining arms call: same rule, different mechanics.
    //
    // CHECKED, not assumed: a table that is not non-increasing means the
    // emitter's contract changed, and the alternative failure is silent
    // starvation seconds after boot on one platform.
    let boot_index = if ctx
        .sched_tasks
        .windows(2)
        .any(|w| w[1].priority > w[0].priority)
    {
        // issue 0636
        B::println(format_args!(
            "nros: sched task table is not sorted highest-priority-first — \
             boot sched task falls back to index 0"
        ));
        0
    } else {
        ctx.sched_tasks.len() - 1
    };
    let boot_prio = ctx.sched_tasks[boot_index]
        .priority
        .clamp(0, u32::MAX as i64) as u32;
    unsafe { nros_freertos_set_current_task_priority(boot_prio) };

    // Open the one session on the boot task, then move it into its final
    // location (`crt`) BEFORE handing out `SessionHandle`s — the handle aliases
    // `crt`'s owned session, and `crt` never moves again (the boot spin loop
    // below never returns), so the spawned tasks' pointers stay valid.
    // Issue #98 / RFC-0045 — node name from the baked `.nros_boot_config`.
    let baked = ctx
        .boot_config
        .map(::nros::BootConfig::from_baked)
        .unwrap_or_default();
    // Issue 1434 — ONE spelling of the board rung
    // (`BootConfig::over_board_defaults`). This was a hand-written struct
    // literal, six of them across four board crates, and every one wrote
    // `namespace: None` — so a launch-declared namespace reached the blob,
    // `from_baked` read it, and the board dropped it here. Identity (name,
    // namespace) comes from the bake; the locator and domain stay the
    // board's, unchanged, and issue 1050's `rmw` rides the bake as before.
    let exec_cfg = ::nros::ExecutorConfig::resolve(baked.over_board_defaults(
        ctx.config.base.zenoh_locator,
        ctx.config.base.domain_id,
        "nros_app",
    ));
    let boot_exec = match ::nros::Executor::open(&exec_cfg) {
        Ok(e) => e,
        Err(err) => {
            unsafe {
                nros_trace_trigger_and_dump();
            }
            B::println(format_args!("Executor::open failed: {:?}", err));
            B::exit_failure();
        }
    };
    let mut crt = ::nros::node_runtime::ExecutorNodeRuntime::from_executor(boot_exec);

    // issue #144 — boot-level setup FIRST, level spawn after. Entity declares
    // carry an interest handshake, and concurrent declares from two threads
    // race it — the losing publisher's write filter stays closed and every
    // put is silently dropped. Running boot's declares before ANY spawn, then
    // CHAINING the remaining spawns (boot spawns the next level only; each
    // level spawns the next after its own setup returns), makes setup order
    // total so no two declares overlap. Passes still overlap the next level's
    // setup, which is SAFE — a pass exchanges keepalives/data, not declares.
    //
    // issue 2016 (RFC-0108 "As built in P10") — every sched task is one LEVEL over
    // the core's ONE executor (`nros::levels::LevelCore`), the shape the C
    // runner (`nros_board_freertos_run_levels_in`) and the Zephyr and ThreadX
    // Rust runners have. The entry's sched task executor backing (issue 1571) was
    // checked against the table, but one executor serves every level: the
    // slots go unused.
    let _ = core::mem::take(&mut ctx.sched_task_backing);
    let boot_sched_task = ctx.sched_tasks[boot_index];
    if ctx.sched_tasks.len() > ::nros::MAX_LEVELS {
        B::println(format_args!(
            "nros: {} sched tasks is past the {} levels a core holds",
            ctx.sched_tasks.len(),
            ::nros::MAX_LEVELS
        ));
        B::exit_failure();
    }
    // issue 1172 — `Err` means the filter did not fit, and
    // `set_active_groups` has already cleared it and left filtering ON,
    // so this level registers NOTHING rather than registering on a
    // quietly narrower set.
    let _ = crt.executor_mut().set_active_groups(boot_sched_task.groups);
    install_park(&mut crt);
    // phase-575 W5 / issue 2018 -- the boot level owns the session and drives
    // the transport, so the port's server never throttles it; its budget, if
    // any, is the executor's, gating its callbacks only.
    apply_level_sched::<B>(&mut crt, &boot_sched_task, false);
    // The core's level runtime: the port's recursive mutex as the executor's
    // lock, before any second task can reach it (one level needs none).
    let mutex = EXEC_MUTEX.0.get() as *mut c_void;
    if ctx.sched_tasks.len() > 1
        && (unsafe { nros_platform_mutex_rec_storage_size() } > core::mem::size_of::<[u64; 4]>()
            || unsafe { nros_platform_mutex_rec_init(mutex) } != 0)
    {
        B::println(format_args!(
            "nros: freertos run_levels: the executor lock was not installed; refused"
        ));
        B::exit_failure();
    }
    let n_levels = u8::try_from(ctx.sched_tasks.len()).unwrap_or(u8::MAX);
    // SAFETY: no second task exists yet; the mutex is a static the kernel
    // initialised above; the running task's handle names the calling task.
    let core = match unsafe {
        ::nros::levels::LevelCore::new(
            crt,
            n_levels,
            level_of_index(ctx.sched_tasks, boot_index),
            mutex,
            nros_platform_mutex_rec_lock,
            nros_platform_mutex_rec_unlock,
            exec_thread_id,
        )
    } {
        Ok(c) => c,
        Err(e) => {
            B::println(format_args!(
                "nros: freertos run_levels: the level runtime refused: {:?}",
                e
            ));
            B::exit_failure();
        }
    };
    let setup = ctx.setup;
    // SAFETY: the runtime reference lives inside the closure only.
    let rc = unsafe {
        core.with_runtime(|crt| {
            let mut runtime = RuntimeCtx::with_runtime(crt);
            (setup)(&mut runtime)
        })
    };
    if let Err(e) = rc {
        unsafe {
            nros_trace_trigger_and_dump();
        }
        B::println(format_args!("Application error: {:?}", e));
        B::exit_failure();
    }

    // Kick off the chain with everything except the boot level, which runs on
    // this task. Both arrangements leave a contiguous run (issue 0636): the
    // boot sched task is the last element, or index 0 on the unsorted fallback.
    // A boot-side spawn failure is fatal (exit_failure) — unlike a downstream
    // level's.
    report_stack_peak::<B>("boot sched task", ctx.config.app_stack_bytes);
    let rest = if boot_index == 0 {
        &ctx.sched_tasks[1..]
    } else {
        &ctx.sched_tasks[..ctx.sched_tasks.len() - 1]
    };
    let app_stack_default_words = ctx.config.app_stack_bytes / 4;
    // issue 1598 — the entry's task memory is in spawn order for a boot sched task
    // that is the LAST of the table (`SchedTaskMemory::stacks`, BootSchedTask::Last);
    // the unsorted fallback above boots index 0 instead, which would hand each
    // sched task its neighbour's stack, so that case is refused rather than run.
    if !ctx.task_memory.is_empty() && boot_index != ctx.sched_tasks.len() - 1 {
        B::println(format_args!(
            "nros: the entry's sched task memory assumes the LAST sched task boots, but this \
             table boots index 0 — refused; sort the sched task table highest-priority-first \
             and regenerate the entry"
        ));
        B::exit_failure();
    }
    if spawn_next_sched_task::<B, F, E>(
        core,
        ctx.sched_tasks,
        rest,
        ctx.task_memory,
        app_stack_default_words,
        setup,
    )
    .is_err()
    {
        B::exit_failure();
    }

    B::println(format_args!(""));
    B::println(format_args!(
        "nros: multi-level run — {} level(s) over one executor",
        ctx.sched_tasks.len()
    ));
    // Issue 2017 (RFC-0108 D6) -- say what the kernel was built with: a level
    // image's kernel does not time-slice (the `level-image` feature).
    unsafe extern "C" {
        fn nros_freertos_kernel_time_slicing() -> i32;
    }
    // SAFETY: a bare read of a compile-time constant in the board's C seam.
    B::println(format_args!(
        "nros: kernel time slicing {}",
        if unsafe { nros_freertos_kernel_time_slicing() } != 0 {
            "ON"
        } else {
            "OFF"
        }
    ));
    B::println(format_args!(
        "Multi-sched-task setup complete — entering boot-sched-task spin loop."
    ));
    // Issue 2967 -- the boot level's pass judges release jitter against a
    // grid: declare its period in microseconds, then bound each park by the
    // entry budget, as the spawned levels do.
    // SAFETY: on the boot level's own task, after every level's setup.
    unsafe { core.set_boot_cadence_us(boot_sched_task.spin_period_us) };
    // SAFETY: as above.
    let period = unsafe { core.entry_spin_budget() };
    // issue 0636 option 3 — every iteration reaches a scheduling point. A
    // task that never blocks never lets a lower-priority level run. Costs
    // nothing while the passes do block.
    let mut gap = ::nros_platform::SchedTaskSpinGap::new(boot_sched_task.spin_period_us);
    loop {
        let iter = gap.mark();
        // SAFETY: this is the boot level's task.
        unsafe { core.spin_boot_once(period) };
        gap.after_spin(iter);
    }
}

/// Per-sched-task FreeRTOS entry. The `nros::main!()` macro emits
/// `<Board>::run_sched_tasks(SCHED_TASKS, SCHED_TASK_BACKING, run_plan)`; the
/// board ZST routes here. Mirrors [`run_entry`] but runs one FreeRTOS task per
/// priority sched task, each a LEVEL worker over the core's one executor, the
/// non-boot levels CHAIN-spawned so their setups serialize (MT=1 is the default
/// on FreeRTOS). `sched_tasks` are the macro-baked `&'static [SchedTaskSpec]`;
/// `setup` is the register-only `run_plan` (invoked once per sched task, hence
/// `Fn + Copy`).
///
/// `boot_config` — the baked `.nros_boot_config` static, supplied by the
/// per-board `run_sched_tasks`. `None` keeps `"nros_app"`.
pub fn run_sched_tasks_entry<B, F, E>(
    config: Config,
    boot_config: Option<&'static BakedBootConfig>,
    sched_tasks: &'static [SchedTaskSpec<'static>],
    sched_task_backing: &'static mut [::nros::SchedTaskExecutorBackingSlot],
    task_memory: &'static [::nros::SchedTaskMemoryRaw],
    setup: F,
) -> core::result::Result<(), E>
where
    B: BoardInit + BoardPrint + BoardExit,
    F: Fn(&mut RuntimeCtx<'_>) -> core::result::Result<(), E> + Copy,
    E: core::fmt::Debug,
{
    B::println(format_args!(""));
    B::println(format_args!("========================================"));
    B::println(format_args!("  nros FreeRTOS Platform (multi-sched-task)"));
    B::println(format_args!("========================================"));
    B::println(format_args!(""));

    B::init_hardware();
    // Wire the default nros_log sink (platform console) at the boot funnel,
    // as the linux/zephyr run_sched_tasks do — idempotent; without it Node-pkg
    // `log_info!` output is silently dropped on multi-sched-task entries.
    ::nros_platform_cffi::log::init_default();

    report_sched_tasks_above_transport::<B>(&config, sched_tasks);

    // issue 1571 — the one refusal, before the scheduler starts: every spawned
    // sched task needs a slot of the entry's `.bss` backing.
    if let Err(short) =
        ::nros::check_sched_task_executor_backing(sched_tasks.len(), sched_task_backing)
    {
        B::println(format_args!("nros: {}", short));
        B::exit_failure();
    }
    // issue 1598 — the same refusal for the task memory: none (every sched task is
    // `xTaskCreate`d, the pre-1598 shape) or exactly one row per spawned sched task.
    if !task_memory.is_empty() && task_memory.len() != sched_tasks.len().saturating_sub(1) {
        B::println(format_args!(
            "nros: sched task memory holds {} row(s) but {} sched task(s) are spawned — the entry \
             was generated for a different sched task table; regenerate it with `nros build`",
            task_memory.len(),
            sched_tasks.len().saturating_sub(1)
        ));
        B::exit_failure();
    }

    let app_pri = config.app_priority as u32; // issue 0623 — already raw
    let app_stack_words = config.app_stack_bytes / 4;

    let ctx_ptr = unsafe {
        let size = core::mem::size_of::<AppContextSchedTasks<F>>();
        let ptr = nros_platform_alloc(size) as *mut AppContextSchedTasks<F>;
        assert!(!ptr.is_null(), "Failed to allocate AppContextSchedTasks");
        core::ptr::write(
            ptr,
            AppContextSchedTasks {
                config,
                boot_config,
                sched_tasks,
                sched_task_backing,
                task_memory,
                setup,
            },
        );
        ptr
    };

    let ret = unsafe {
        nros_freertos_create_task(
            app_task_entry_sched_tasks::<B, F, E>,
            c"nros_app".as_ptr().cast::<u8>(),
            app_stack_words,
            ctx_ptr as *mut c_void,
            app_pri,
        )
    };
    if ret != 0 {
        B::println(format_args!("Error creating application task"));
        B::exit_failure();
    }

    unsafe {
        nros_freertos_start_scheduler();
    }

    B::exit_failure()
}

/// Report sched tasks that will PREEMPT the transport band, naming both numbers in
/// FreeRTOS units (issue 0623).
///
/// Sched task and transport priorities now share ONE vocabulary — raw FreeRTOS — so
/// this compares two numbers written in the same units (issue 0623). It used to
/// have to explain a mapping: a sched task priority was authored RAW while the
/// transport knobs were on a normalised 0–31 band that the board mapped down
/// (`zenoh_read_priority = 16` became FreeRTOS **4**), so an author who wrote 5
/// against a transport that read "16" got a sched task ABOVE the transport band,
/// having reasonably concluded the opposite.
///
/// That is not a hypothetical. `nano-ros-rt-eval` ran sched tasks at 5/4/2 for
/// exactly this reason; the starved RX drain dropped frames, every publisher
/// stalled on lwIP retransmission timeouts, and the island froze for 1–3 s at a
/// time. Its `system.toml` now runs 3/2/1 with a comment explaining the mapping
/// — knowledge that lived in one consumer's config file and nowhere in nano-ros.
///
/// Deliberately a REPORT, not an error. A sched task that must preempt transport is a
/// legitimate design (hard-RT control that would rather lose packets than a
/// deadline); what is not legitimate is choosing it by accident. Both effective
/// values are printed so the comparison needs no arithmetic from the reader.
fn report_sched_tasks_above_transport<B: BoardPrint>(
    config: &Config,
    sched_tasks: &'static [SchedTaskSpec<'static>],
) {
    // The band's FLOOR: the lowest-priority transport task is the first to be
    // starved, so it decides whether transport makes progress at all.
    // RFC-0110 D2 — the band is `{executor, poll}`: zenoh-pico 1.10's read
    // task is its executor thread, and the lease runs on it.
    let read = config.zenoh_read_priority as u32;
    let poll = config.poll_priority as u32;
    let floor = read.min(poll);

    let mut offenders = 0usize;
    for sched_task in sched_tasks {
        let prio = sched_task.priority.clamp(0, u32::MAX as i64) as u32;
        if prio >= floor {
            if offenders == 0 {
                B::println(format_args!(
                    "nros: sched task priority meets the transport band (FreeRTOS units):"
                ));
                B::println(format_args!(
                    "  transport: zenoh_read {read}, net_poll {poll} (floor {floor})"
                ));
            }
            offenders += 1;
            B::println(format_args!(
                "  sched task `{}` at {prio} >= {floor} — this sched task PREEMPTS transport I/O",
                sched_task.name
            ));
        }
    }
    // issues 0506, 0623: the RX-drain starvation this warns of.
    if offenders > 0 {
        B::println(format_args!(
            "  Intended? then nothing to do. Both numbers above are RAW FreeRTOS \
             units, the same ones a `[tasks.<name>.freertos] priority` is written in. \
             If NOT intended: starving the RX drain stalls publishers on lwIP \
             retransmission, which costs far more than the deadline it was meant to \
             protect."
        ));
    }
}

#[cfg(not(feature = "posix-port"))]
fn init_network(config: &Config) -> FrResult<()> {
    let ret = unsafe {
        nros_freertos_init_network(
            config.base.mac.as_ptr(),
            config.base.ip.as_ptr(),
            config.base.netmask.as_ptr(),
            config.base.gateway.as_ptr(),
        )
    };
    if ret != 0 {
        return Err(Error::NetworkInit);
    }
    Ok(())
}

/// Family-driver entry point for FreeRTOS boards.
///
/// Allocates an app task on the FreeRTOS heap, hands it the user
/// closure, calls `vTaskStartScheduler()`, never returns — routing
/// through the `nros_platform::board` trait set + [`RuntimeCtx`].
///
/// Per-board crates (e.g. `nros-board-mps2-an385-freertos`) wire this
/// into their `impl BoardEntry for Self::run` body:
///
/// ```ignore
/// impl nros_platform::board::BoardEntry for MyBoard {
///     fn run<F, E>(setup: F) -> Result<(), E>
///     where
///         F: FnOnce(&mut RuntimeCtx<'_>) -> Result<(), E>,
///         E: core::fmt::Debug,
///     {
///         let cfg = Config::default();
///         nros_board_freertos::run_entry::<MyBoard, F, E>(cfg, None, setup)
///     }
/// }
/// ```
///
/// # Type parameters
///
/// - `B: BoardInit + BoardPrint + BoardExit` — per-board glue pulled
///   from `nros_platform::board`.
/// - `F: FnOnce(&mut RuntimeCtx<'_>) -> Result<(), E>` — user
///   closure receiving the runtime context.
/// - `E: core::fmt::Debug` — closure error type.
///
/// # Return
///
/// The signature is `Result<(), E>` to satisfy the
/// [`nros_platform::BoardEntry::run`] trait contract, but in
/// practice the kernel-spawn flow never returns to the caller —
/// either the scheduler runs forever and the app task drives
/// `exit_success` / `exit_failure`, or scheduler startup itself
/// fails and we `exit_failure` defensively. The `Ok(())` arm exists
/// only so the function signature lines up with the trait; it is
/// unreachable in a working build.
///
/// `boot_config` — the baked `.nros_boot_config` static, passed from the
/// per-board `run_with_deploy`. `None` keeps the historical `"nros_app"`
/// node-name default.
pub fn run_entry<B, F, E>(
    config: Config,
    boot_config: Option<&'static BakedBootConfig>,
    setup: F,
) -> core::result::Result<(), E>
where
    B: BoardInit + BoardPrint + BoardExit,
    F: FnOnce(&mut RuntimeCtx<'_>) -> core::result::Result<(), E>,
    E: core::fmt::Debug,
{
    // issue 0708 — publish the nros_log sink list at the boot funnel.
    // A record raised inside a LIBRARY (the zenoh session-pool diagnostic of
    // issue 0589, for one) is dropped until a sink list exists, and its author
    // cannot know whether the board published one. Idempotent.
    ::nros_platform_cffi::log::init_default();
    B::println(format_args!(""));
    B::println(format_args!("========================================"));
    B::println(format_args!("  nros FreeRTOS Platform"));
    B::println(format_args!("========================================"));
    B::println(format_args!(""));

    #[cfg(not(feature = "posix-port"))]
    B::println(format_args!("Initializing LAN9118 + lwIP..."));
    // The POSIX port uses the host's interfaces, so these would name an
    // address nothing is configured with.
    #[cfg(feature = "posix-port")]
    B::println(format_args!(
        "FreeRTOS POSIX port (host process, host network)"
    ));
    #[cfg(not(feature = "posix-port"))]
    {
        B::println(format_args!(
            "  MAC: {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            config.base.mac[0],
            config.base.mac[1],
            config.base.mac[2],
            config.base.mac[3],
            config.base.mac[4],
            config.base.mac[5],
        ));
        B::println(format_args!(
            "  IP:  {}.{}.{}.{}",
            config.base.ip[0], config.base.ip[1], config.base.ip[2], config.base.ip[3],
        ));
    }

    // Per-board pre-scheduler init. New 212.N.1 `BoardInit::init_hardware`
    // is parameterless — board crates read any needed config off their
    // own `pub const` / `pub static` rather than a passed-in arg.
    B::init_hardware();

    let app_pri = config.app_priority as u32; // issue 0623 — already raw
    let app_stack_words = config.app_stack_bytes / 4;

    // Heap-allocate the app context. Pre-scheduler MSP stack is
    // reclaimed by FreeRTOS when `vPortStartFirstTask()` resets MSP
    // to `_estack`, so locals would be clobbered by the next
    // exception that stacks on MSP. (Same rationale as legacy `run`.)
    // `nros_platform_alloc` is declared at module scope (heap_4 funnel).
    let ctx_ptr = unsafe {
        let size = core::mem::size_of::<AppContext<F>>();
        let ptr = nros_platform_alloc(size) as *mut AppContext<F>;
        assert!(!ptr.is_null(), "Failed to allocate AppContext");
        core::ptr::write(
            ptr,
            AppContext {
                config,
                boot_config,
                closure: setup,
            },
        );
        ptr
    };

    let ret = unsafe {
        nros_freertos_create_task(
            app_task_entry_runtime::<B, F, E>,
            c"nros_app".as_ptr().cast::<u8>(),
            app_stack_words,
            ctx_ptr as *mut c_void,
            app_pri,
        )
    };
    if ret != 0 {
        B::println(format_args!("Error creating application task"));
        B::exit_failure();
    }

    unsafe {
        nros_freertos_start_scheduler();
    }

    // Unreachable — scheduler never returns. `exit_failure()`
    // diverges (`-> !`), so this satisfies the `Result<(), E>`
    // signature without an explicit `Ok` arm.
    B::exit_failure()
}

/// Lightweight NO-SESSION FreeRTOS entry for logging / init-only fixtures AND
/// no-session apps that manage their own executor (e.g. the
/// `wake-latency-cortex-m3` bench, which opens its own `Executor::open`). Boots
/// the scheduler + shared bringup (network, RNG, poll task, netif wait) then
/// runs `setup(&Config)` WITHOUT the board opening an `Executor` session (unlike
/// [`run_entry`], which would fail `Transport(ConnectionFailed)` with no
/// router). The `&Config` mirrors the legacy `node::run(Config, closure)` this
/// replaces (and the direct-exec `run_bare`), so config-reading apps keep
/// working; logging fixtures that don't need it take `|_cfg|`.
pub fn run_bare<B, F, E>(config: Config, setup: F) -> core::result::Result<(), E>
where
    B: BoardInit + BoardPrint + BoardExit,
    F: FnOnce(&Config) -> core::result::Result<(), E>,
    E: core::fmt::Debug,
{
    // issue 0708 — publish the nros_log sink list at the boot funnel.
    // A record raised inside a LIBRARY (the zenoh session-pool diagnostic of
    // issue 0589, for one) is dropped until a sink list exists, and its author
    // cannot know whether the board published one. Idempotent.
    ::nros_platform_cffi::log::init_default();
    B::println(format_args!(""));
    B::println(format_args!("========================================"));
    B::println(format_args!("  nros FreeRTOS Platform (bare)"));
    B::println(format_args!("========================================"));
    B::println(format_args!(""));

    B::init_hardware();

    let app_pri = config.app_priority as u32; // issue 0623 — already raw
    let app_stack_words = config.app_stack_bytes / 4;

    // Heap-allocate the app context (same MSP-reclaim rationale as `run_entry`).
    // `boot_config` is unused on the no-session path.
    let ctx_ptr = unsafe {
        let size = core::mem::size_of::<AppContext<F>>();
        let ptr = nros_platform_alloc(size) as *mut AppContext<F>;
        assert!(!ptr.is_null(), "Failed to allocate AppContext");
        core::ptr::write(
            ptr,
            AppContext {
                config,
                boot_config: None,
                closure: setup,
            },
        );
        ptr
    };

    let ret = unsafe {
        nros_freertos_create_task(
            app_task_entry_bare::<B, F, E>,
            c"nros_app".as_ptr().cast::<u8>(),
            app_stack_words,
            ctx_ptr as *mut c_void,
            app_pri,
        )
    };
    if ret != 0 {
        B::println(format_args!("Error creating application task"));
        B::exit_failure();
    }

    unsafe {
        nros_freertos_start_scheduler();
    }

    B::exit_failure()
}

/// FreeRTOS task entry for the NO-SESSION [`run_bare`] path — runs the shared
/// boot bringup then the nullary closure with NO `Executor::open`. The `Ok` arm
/// prints "Application completed successfully." (the completion banner logging
/// fixtures grep for) before `exit_success`.
///
/// # Safety
/// `arg` must point to a valid `AppContext<F>` allocated on the FreeRTOS heap by
/// [`run_bare`], surviving until the scheduler exits.
unsafe extern "C" fn app_task_entry_bare<B, F, E>(arg: *mut c_void)
where
    B: BoardPrint + BoardExit,
    F: FnOnce(&Config) -> core::result::Result<(), E>,
    E: core::fmt::Debug,
{
    let ctx = unsafe { &mut *(arg as *mut AppContext<F>) };

    unsafe { freertos_boot_bringup::<B>(&ctx.config) };
    install_uart_logger::<B>();

    // FnOnce — `core::ptr::read` because this task entry runs once.
    let closure = unsafe { core::ptr::read(&ctx.closure) };

    match closure(&ctx.config) {
        Ok(()) => {
            unsafe {
                nros_trace_trigger_and_dump();
            }
            B::println(format_args!(""));
            B::println(format_args!("Application completed successfully."));
            B::exit_success();
        }
        Err(e) => {
            unsafe {
                nros_trace_trigger_and_dump();
            }
            B::println(format_args!(""));
            B::println(format_args!("Application error: {:?}", e));
            B::exit_failure();
        }
    }
}
