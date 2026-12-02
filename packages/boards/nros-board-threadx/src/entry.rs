//! `BoardEntry::run` shim for the ThreadX family.
//!
//! An entry point built on the trait set in `nros_platform::board`
//! (`BoardInit` parameterless, `BoardPrint`, `BoardExit`,
//! `RuntimeCtx`). Kernel-spawn shape: stash the user closure into
//! static storage, push the network config + app callback through the C
//! glue (`nros_threadx_set_config` + `nros_threadx_set_app_callback`),
//! call `tx_kernel_enter()`, never return — threading `RuntimeCtx`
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
//! ThreadX bring-up needs a board `Config` (MAC / IP / netmask /
//! gateway / interface) — that lives outside `RuntimeCtx` (codegen
//! overlay knobs, not hardware config). The per-board crate
//! (`nros-board-threadx-linux`, `nros-board-threadx-qemu-riscv64`)
//! owns the `Config` source (TOML / `Config::default()`); it
//! implements `BoardEntry` directly and delegates here:
//!
//! ```ignore
//! impl BoardEntry for MyBoard {
//!     fn run<F, E>(setup: F) -> Result<(), E>
//!     where
//!         F: FnOnce(&mut RuntimeCtx<'_>) -> Result<(), E>,
//!         E: core::fmt::Debug,
//!     {
//!         let cfg = Config::default();
//!         nros_board_threadx::run_entry::<MyBoard, Config, F, E>(cfg, setup)
//!     }
//! }
//! ```
//!
//! `nros-board-threadx-linux` and `nros-board-threadx-qemu-riscv64`
//! are wired that way; this file just provides the family-side helper.

use core::{
    ffi::c_void,
    sync::atomic::{AtomicUsize, Ordering},
};

use nros_board_common::ThreadxConfig;
use nros_platform::{BakedBootConfig, BoardExit, BoardInit, BoardPrint, RuntimeCtx, SchedTaskSpec};

// #131 — no_std `log` sink routing to the board's UART. The concrete print path
// depends on the board type `B`, which a `static` logger can't name, so the
// logger reads a function pointer set (once, monomorphised for `B`) by
// `install_uart_logger::<B>()`. `log::info!` from the examples then reaches the
// console; without a registered logger the `log` facade silently drops records
// (bare-metal has no default stdout), so the harness never sees `Publishing:` /
// `I heard:`. Mirrors the nuttx board's stdout logger (which can use `std`).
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
            // The examples bake the full human line into the message, so the
            // BODY goes through verbatim; the `[LEVEL]` prefix rides in front
            // of it, matching the linux/nuttx/mps2 sinks and `nros_log`'s own
            // (issue 0309 made the logging proof assert the tag on the marker
            // line, so a sink that drops it renders every `log::` record as
            // the bare-`printf` bypass that proof exists to catch).
            //
            // `format_args!` can't be bound to a `let` — its temporaries live
            // only for the enclosing expression — so it is built in the call.
            f(format_args!("[{}] {}", record.level(), record.args()));
        }
    }

    fn flush(&self) {}
}

static UART_LOGGER: UartLogger = UartLogger;

// phase-436 W7 — ThreadX's park, and the tick period that is its real floor.
//
// ThreadX has no sub-tick wait: `tx_semaphore_get` counts ticks and
// `TX_TIMER_TICKS_PER_SECOND` is 100 on both shipped boards, so the floor is
// 10 ms — an order of magnitude coarser than the millisecond the ABI
// signature suggests. Installing this does not gain resolution; it makes the
// executor stop CLAIMING resolution it never had (issue 1242).
//
// `//` not `///`: rustdoc does not generate documentation for an extern block,
// so a doc comment here documents nothing and `unused_doc_comments` says so.
unsafe extern "C" {
    /// Print every thread the kernel holds with its priority, once the image
    /// is up (`nros-board-common/c/threadx_hooks.c`).
    fn nros_board_threadx_report_task_census();
}

unsafe extern "C" {
    fn nros_platform_wake_park_until_us(w: *mut core::ffi::c_void, deadline_us: u64) -> i8;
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

/// Install the UART `log` sink, routing records through `B::println`. Idempotent:
/// re-arms the print fn each call and ignores a repeated `set_logger` (the second
/// returns `Err`). Safe to call once per boot before the spin loop.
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

unsafe extern "C" {
    fn nros_threadx_set_config(
        ip: *const u8,
        netmask: *const u8,
        gateway: *const u8,
        mac: *const u8,
        interface_name: *const u8,
    );

    fn nros_threadx_set_app_callback(entry: unsafe extern "C" fn(*mut c_void), arg: *mut c_void);

    /// Phase 297 W2/W4 (RFC-0053) — the shared ThreadX thread-creation backend
    /// (`nros_board_common`'s `threadx_hooks.c`). Mirrors the FreeRTOS
    /// `nros_freertos_create_task` shape; the single spawn path `run_sched_tasks`
    /// (W4) and any C/C++ entry both call. `entry`/`arg` are POINTER-WIDTH
    /// (`void(*)(void*)` / `void*`), NOT ThreadX ULONG: the x86_64 linux port
    /// defines ULONG as `unsigned int` (32-bit), so a pointer through the
    /// thread input truncates and SEGVs (found at first W5 boot). The shim
    /// parks {entry, arg} in a slot table and passes only the slot index
    /// through the ULONG input to a C trampoline. `stack_bytes` (0 ⇒ the
    /// overlay's app-stack size) is `tx_byte_allocate`d from the shared byte
    /// pool (same as the boot app thread). `preempt_threshold < 0` ⇒
    /// `= priority` (no threshold); `>= 0` is the native non_preempt_scope
    /// value. Returns 0 on success, -1 on failure.
    /// `time_slice_us` (#0266): 0 ⇒ `TX_NO_TIME_SLICE` (FIFO-until-block, the
    /// ThreadX default); nonzero requests round-robin among same-priority sched tasks
    /// (converted µs→ticks in the C shim where the tick constant lives).
    fn nros_threadx_create_task(
        name: *const u8,
        entry: unsafe extern "C" fn(*mut c_void),
        arg: *mut c_void,
        stack_bytes: core::ffi::c_ulong,
        priority: core::ffi::c_uint,
        preempt_threshold: core::ffi::c_int,
        time_slice_us: core::ffi::c_ulong,
    ) -> core::ffi::c_int;

    /// Re-prioritize the CALLING thread to a sched task's sched values (W5). The
    /// boot sched task runs on the app thread, created at the fixed
    /// `nros_board_app_priority()` — without this, a boot sched task whose declared
    /// priority is numerically above a spawned sched task's silently inverts the
    /// sched tasks (the W5 e2e caught exactly that: app@4 starved `high`@5).
    /// `preempt_threshold < 0` ⇒ `= priority`. Returns 0 on success.
    fn nros_threadx_set_current_priority(
        priority: core::ffi::c_uint,
        preempt_threshold: core::ffi::c_int,
    ) -> core::ffi::c_int;

    /// phase-296 W5.13 — self-apply the CALLING thread's SMP core pin (the
    /// placement dim) via `tx_thread_smp_core_exclude`. `core_plus1` is the
    /// `core + 1` encoding (0 = unpinned). Returns 1 when the kernel accepted
    /// the pin, 0 otherwise (no `core` / no TX_THREAD_SMP / rejection — the
    /// Rust caller prints the accept marker or the loud fallback).
    fn nros_threadx_apply_current_core_exclude(core_plus1: core::ffi::c_uint) -> core::ffi::c_int;

    /// phase-296 #0266 — self-apply the CALLING (boot) thread's round-robin time
    /// slice via `tx_thread_time_slice_change`. `time_slice_us` 0 ⇒ no slice.
    /// Returns 1 when a slice was set, 0 otherwise (unrequested / rejection).
    fn nros_threadx_apply_current_time_slice(time_slice_us: core::ffi::c_ulong)
    -> core::ffi::c_int;

    /// Allocate `bytes` from the shared ThreadX byte pool (W4 — per-sched-task heap
    /// context). Mirrors the FreeRTOS `nros_platform_alloc`. NULL on failure.
    fn nros_threadx_alloc(bytes: core::ffi::c_ulong) -> *mut c_void;

    /// Free a block from [`nros_threadx_alloc`].
    fn nros_threadx_free(ptr: *mut c_void);

    #[link_name = "_tx_initialize_kernel_enter"]
    fn tx_kernel_enter();

}

// ---- ThreadX byte-pool peak reporter (issue 1145) ----
//
// The byte pool is the WHOLE allocator on this port: it hands out the boot app
// thread's stack, every sched task stack, zenoh-pico's buffers and nano-ros's own
// allocations, plus NetX's packet pool and stacks on the boards that have one.
// ~~`BYTE_POOL_BASE_SIZE`~~ in `threadx_hooks.c` was 4 MiB and nothing derived it —
// the SUBTRAHEND paired against the `.bss` executor backing is carefully
// derived (issue 1171), the BASE it is subtracted from is a literal.
//
// So every image prints its own number, which is what issue 1146 did for the
// FreeRTOS app stack after a bisected 384 KiB survived three phases unmeasured.
//
// A WATCHER THREAD rather than a call at the end of the register pass, for the
// reason the FreeRTOS twin documents: the pool keeps being drawn from after
// registration, because zenoh-pico sizes fragment and batch buffers on the wire
// it actually sees. Sampling once at the register pass reports a boot-time
// floor as if it were the peak — the direction that silently under-sizes.
//
// It samples until the number STOPS MOVING rather than after a fixed delay.
// `nros_platform_threadx_pool_min_ever_free_bytes` is monotone (it only ever
// falls), so a later sample can only be a better answer, and a fixed delay is a
// guess that a slow router turns into an under-report.
//
// UNLIKE the FreeRTOS twin this probe is not O(1): heap_4 maintains
// `xMinimumEverFreeBytesRemaining` as it allocates, whereas ThreadX keeps no
// minimum at all, so `nros-platform-threadx` maintains one by re-reading the
// pool after every allocation. That cost is paid by the ALLOCATOR, not here;
// this thread only reads the maintained value.
//
// The watcher's own stack comes out of the pool it is measuring, so the peak it
// prints INCLUDES it. That is the honest figure for "what this image needs",
// since the reporter ships in the image, but it is not the figure for an image
// built without one.
//
// FIRST NUMBERS, threadx-linux on x86_64 against a live `rmw_zenohd`
// (2026-09-18), 35 s per image:
//
//     talker     181,144 of 4,194,304 bytes   (4.3 %)
//     listener   180,824 of 4,194,304 bytes   (4.3 %)
//
// and here is what those DO NOT establish, which is most of the question:
//
//   * They were taken with `backing_bytes = 0` — the executor backing declined
//     and therefore drawn FROM this pool — because the board's stated 4,494 is
//     below the default sizing and no ThreadX image compiles with it (issue
//     1388). A build with the static taken would move those bytes out.
//   * Two roles of six. `service-client` and `action-server` died on
//     `Transport(ConnectionFailed)` about a second in, before the first sample
//     at 6 s, so the HEAVIEST role by backing is unmeasured.
//   * This board is the wrong one to size the base from. `nros_board_init_eth`
//     is a no-op on the Linux overlay, so NetX Duo's packet pool, IP/ARP and
//     BSD stacks — which `threadx_hooks.c` names as the pool's other consumers
//     — allocate NOTHING here. The RISC-V board runs the full NetX setup and is
//     where the base has to be judged.
//
// So the pool was not sized from these. Issue 2624 sized it from the RISC-V
// board's peaks, every role on zenoh and Cyclone, with the static backing:
// `nros_board_common::threadx_pool` holds the numbers.

/// After the netif is up, the session handshake, and the register pass.
/// MILLISECONDS — `nros_threadx_sleep_ms` converts with the kernel's own
/// `TX_TIMER_TICKS_PER_SECOND`, so the tick rate is not mirrored here.
const POOL_PEAK_FIRST_MS: u32 = 6000;
const POOL_PEAK_PERIOD_MS: u32 = 1000;
const POOL_PEAK_STABLE_SAMPLES: u32 = 10;
const POOL_PEAK_MAX_SAMPLES: u32 = 60;
/// Bytes. One `core::fmt` line is not cheap, and a reporter that faults the
/// image it is measuring is worse than no reporter.
const POOL_PEAK_STACK_BYTES: core::ffi::c_ulong = 8192;
/// Lowest useful priority: this thread must never preempt the work it measures.
const POOL_PEAK_PRIORITY: core::ffi::c_uint = 30;

unsafe extern "C" {
    /// Sleep the calling thread. A C shim, because `tx_thread_sleep` is a
    /// ThreadX macro with no linkable symbol of that name (measured: it links
    /// with `undefined symbol: tx_thread_sleep`), and because the ms->ticks
    /// conversion belongs where `TX_TIMER_TICKS_PER_SECOND` is visible.
    fn nros_threadx_sleep_ms(ms: core::ffi::c_ulong);
    /// The least the byte pool has ever had available. Monotone. Maintained in
    /// `nros-platform-threadx` because ThreadX itself keeps no such figure —
    /// the ABI's `nros_platform_heap_used_bytes` is INSTANTANEOUS, and a pool
    /// size has to cover the peak.
    fn nros_platform_threadx_pool_min_ever_free_bytes() -> usize;
    /// `BYTE_POOL_SIZE`, which is a C macro and has no Rust spelling.
    fn nros_platform_heap_total_bytes() -> usize;
}

unsafe extern "C" fn pool_peak_task_entry<B>(_arg: *mut c_void)
where
    B: BoardPrint,
{
    unsafe { nros_threadx_sleep_ms(POOL_PEAK_FIRST_MS as core::ffi::c_ulong) };

    let mut prev = usize::MAX;
    let mut stable = 0u32;
    for _ in 0..POOL_PEAK_MAX_SAMPLES {
        let free = unsafe { nros_platform_threadx_pool_min_ever_free_bytes() };
        if free == prev {
            stable += 1;
            if stable >= POOL_PEAK_STABLE_SAMPLES {
                break;
            }
        } else {
            stable = 0;
            prev = free;
        }
        unsafe { nros_threadx_sleep_ms(POOL_PEAK_PERIOD_MS as core::ffi::c_ulong) };
    }

    let total = unsafe { nros_platform_heap_total_bytes() };
    let free = unsafe { nros_platform_threadx_pool_min_ever_free_bytes() };
    // issue 1145: the pool base a board raises from this line.
    B::println(format_args!(
        "nros: byte pool peak {} of {} bytes ({} free) \
         — its size is `[image.<id>.knobs.threadx] byte_pool_bytes` (NROS_THREADX_BYTE_POOL_BYTES)",
        total.saturating_sub(free),
        total,
        free
    ));

    // No `tx_thread_delete(self)` counterpart to FreeRTOS's `vTaskDelete(NULL)`:
    // ThreadX refuses to delete a thread that is not terminated, and a thread
    // terminates by RETURNING from its entry. Returning also leaves the stack
    // allocated, which is true of every thread on this port — nothing here frees
    // a sched task stack either.
}

/// Spawn the byte-pool peak reporter. Failure is reported and never fatal: a
/// missing measurement must not cost the image its run.
fn start_pool_peak_reporter<B: BoardPrint>() {
    let rc = unsafe {
        nros_threadx_create_task(
            c"nros_pool_peak".as_ptr().cast(),
            pool_peak_task_entry::<B>,
            core::ptr::null_mut(),
            POOL_PEAK_STACK_BYTES,
            POOL_PEAK_PRIORITY,
            -1,
            0,
        )
    };
    if rc != 0 {
        B::println(format_args!("nros: byte pool peak reporter not started"));
    }
}

// ============================================================================
// Phase 297 W4 (RFC-0053) — ThreadX multi-sched-task `run_sched_tasks`.
//
// phase-509 P10 (RFC-0108 "As built in P9b"): each sched task is one LEVEL over the
// core's ONE executor (`nros::levels::LevelCore`), locked by the port's
// recursive TX_INHERIT mutex with `tx_thread_identify` as the thread id. The boot sched task (`sched_tasks[0]` — the numerically-largest =
// LOWEST ThreadX priority; the sort does not invert per RTOS direction,
// issue 0251) runs on the
// `tx_application_define` app thread; each remaining sched task is spawned via the
// W2 `nros_threadx_create_task` shim (byte-pool stack). Spawns are CHAINED —
// a sched task spawns the next only after its own `setup` returns — so no two
// sched tasks' entity declares race the shared zenoh-pico session's interest
// handshake (issue 0144). Each spawned sched task calls `apply_sched_task_sched_policy`
// (the common backend, W1) on its own executor.
// ============================================================================

/// Boot context for the multi-sched-task path, written into `CTX_STORAGE` by
/// [`run_sched_tasks_entry`] and read once on the app thread.
struct SchedTasksContext<C, F> {
    config: C,
    boot_config: Option<&'static BakedBootConfig>,
    sched_tasks: &'static [SchedTaskSpec<'static>],
    /// issue 1571 — the spawned sched tasks' executor backing, the entry's `.bss`
    /// `SchedTaskExecutorBacking`; moved down the spawn chain one slot per sched task.
    sched_task_backing: &'static mut [::nros::SchedTaskExecutorBackingSlot],
    setup: F,
}

/// Byte-pool context handed to each spawned (non-boot) level thread.
/// Allocated with [`nros_threadx_alloc`], read + freed by [`level_task_entry`].
struct LevelTaskCtx<F> {
    core: ::nros::levels::LevelCore,
    sched_task: SchedTaskSpec<'static>,
    /// Levels still to spawn AFTER this one — the chained-spawn tail (#144).
    rest: &'static [SchedTaskSpec<'static>],
    /// The whole table, which the levels are counted over.
    all: &'static [SchedTaskSpec<'static>],
    setup: F,
}

/// The level of `remaining[0]` among `all`: its urgency order, ThreadX's
/// smaller-is-urgent.
fn level_of_suffix(all: &[SchedTaskSpec<'_>], remaining: &[SchedTaskSpec<'_>]) -> u8 {
    ::nros::sched_task_level_by(
        all.len(),
        all.len().saturating_sub(remaining.len()),
        true,
        |i| all[i].priority,
    )
    .unwrap_or(0)
}

unsafe extern "C" {
    fn nros_threadx_exec_lock_size() -> usize;
    fn nros_threadx_thread_id() -> usize;
    fn nros_platform_mutex_rec_init(m: *mut c_void) -> i8;
    fn nros_platform_mutex_rec_lock(m: *mut c_void) -> i8;
    fn nros_platform_mutex_rec_unlock(m: *mut c_void) -> i8;
}

unsafe extern "C" fn exec_thread_id() -> usize {
    unsafe { nros_threadx_thread_id() }
}

/// The core's executor lock, one per image: room for a `TX_MUTEX`, whose real
/// size is checked at boot.
struct ExecMutex(core::cell::UnsafeCell<[u64; 32]>);
// SAFETY: handed to the kernel once, at boot, before any level thread exists.
unsafe impl Sync for ExecMutex {}
static EXEC_MUTEX: ExecMutex = ExecMutex(core::cell::UnsafeCell::new([0; 32]));

/// Lower a `SchedTaskSpec` onto the executor runtime: the active-groups filter + the
/// common-backend `apply_sched_task_sched_policy` (W1). Shared by the boot sched task and
/// every spawned sched task so the lowering never diverges.
fn apply_sched_task(
    crt: &mut ::nros::node_runtime::ExecutorNodeRuntime,
    sched_task: &SchedTaskSpec<'static>,
) {
    // issue 1172 — `Err` means the filter did not fit, and
    // `set_active_groups` has already cleared it and left filtering ON,
    // so this sched task registers NOTHING rather than registering on a
    // quietly narrower set. Nothing here can return an error (the sched task
    // runner is `-> ()`), so the fail-closed state IS the report.
    let _ = crt.executor_mut().set_active_groups(sched_task.groups);
    // phase-436 W7 — one site, shared by the boot sched task and every spawned sched task,
    // so the park never diverges from the rest of the lowering.
    install_park(crt);
    crt.apply_sched_task_sched_policy(
        sched_task.class,
        sched_task.period_us,
        sched_task.budget_us,
        sched_task.deadline_us,
        sched_task.deadline_policy,
    );
}

/// phase-296 W5.13 — the placement dim: self-pin the CALLING sched task thread to its
/// declared `core` via `tx_thread_smp_core_exclude` (no-op when the sched task
/// declares no core). Never silently drops: on a non-SMP ThreadX build the
/// shim returns 0 and the loud fallback note fires. Called from BOTH the boot
/// and every spawned sched task so the placement lowering never diverges.
fn apply_sched_task_core_exclude<B: BoardPrint>(sched_task: &SchedTaskSpec<'static>) {
    let Some(core) = sched_task.core else {
        return;
    };
    let core_plus1 = core.saturating_add(1) as core::ffi::c_uint;
    // SAFETY: FFI to the board-common ThreadX shim; no aliasing, no allocation.
    let accepted = unsafe { nros_threadx_apply_current_core_exclude(core_plus1) };
    if accepted == 1 {
        // Literal mirrors `nros_tests::output::THREADX_CORE_PIN_MARKER`.
        B::println(format_args!(
            "nros: core pin sched_task=`{}` cpu={}",
            sched_task.name, core
        ));
    } else {
        // Literal mirrors `nros_tests::output::THREADX_CORE_PIN_FALLBACK_MARKER`.
        B::println(format_args!(
            "nros: core pin FAILED sched_task=`{}` cpu={} — ThreadX build lacks TX_THREAD_SMP, \
             sched task runs unpinned",
            sched_task.name, core
        ));
    }
}

/// issue 0144 — chained level spawn. Spawns exactly ONE ThreadX thread for
/// `remaining[0]`, handing it `remaining[1..]` as its own `rest` so the chain
/// continues once that level's setup completes. Empty `remaining` → `Ok`.
/// `Err(())` on ctx-alloc or spawn failure; the caller fails the boot.
fn spawn_next_level<B, C, F, E>(
    core: ::nros::levels::LevelCore,
    all: &'static [SchedTaskSpec<'static>],
    remaining: &'static [SchedTaskSpec<'static>],
    setup: F,
) -> core::result::Result<(), ()>
where
    B: BoardPrint + BoardExit,
    C: ThreadxConfig,
    F: Fn(&mut RuntimeCtx<'_>) -> core::result::Result<(), E> + Copy,
    E: core::fmt::Debug,
{
    let Some((sched_task, rest)) = remaining.split_first() else {
        // The chain's end: every level is up, so the image's thread set is
        // complete. Print it for the priority plan (`task census`).
        unsafe { nros_board_threadx_report_task_census() };
        return Ok(());
    };
    let size = core::mem::size_of::<LevelTaskCtx<F>>();
    let ptr = unsafe { nros_threadx_alloc(size as core::ffi::c_ulong) as *mut LevelTaskCtx<F> };
    if ptr.is_null() {
        B::println(format_args!(
            "nros: level `{}` ctx alloc failed",
            sched_task.name
        ));
        return Err(());
    }
    unsafe {
        core::ptr::write(
            ptr,
            LevelTaskCtx::<F> {
                core,
                sched_task: *sched_task,
                rest,
                all,
                setup,
            },
        );
    }
    // Raw per-RTOS priority; `preempt_threshold` < 0 sentinel ⇒ = priority.
    let prio = sched_task.priority.clamp(0, u32::MAX as i64) as core::ffi::c_uint;
    let pt: core::ffi::c_int = match sched_task.preempt_threshold {
        Some(v) => v.clamp(0, u32::MAX as i64) as core::ffi::c_int,
        None => -1,
    };
    let stack_bytes = sched_task.stack_bytes as core::ffi::c_ulong;
    // #0266 — round-robin time slice (0 ⇒ TX_NO_TIME_SLICE = FIFO).
    let time_slice_us = sched_task.time_slice_us.unwrap_or(0) as core::ffi::c_ulong;
    let rc = unsafe {
        nros_threadx_create_task(
            c"nros_level".as_ptr().cast(),
            level_task_entry::<B, C, F, E>,
            ptr as *mut c_void,
            stack_bytes,
            prio,
            pt,
            time_slice_us,
        )
    };
    if rc != 0 {
        B::println(format_args!(
            "nros: failed to spawn level `{}`",
            sched_task.name
        ));
        unsafe { nros_threadx_free(ptr as *mut c_void) };
        return Err(());
    }
    if sched_task.preempt_threshold.is_some() {
        // phase-296 W5.10 — non_preempt_scope trace marker. Literal mirrors
        // `nros_tests::output::THREADX_PREEMPT_MARKER`.
        B::println(format_args!(
            "nros: preempt threshold set sched_task=`{}` {}",
            sched_task.name, pt
        ));
    }
    if let Some(ts) = sched_task.time_slice_us {
        // phase-296 #0266 — literal mirrors
        // `nros_tests::output::THREADX_TIME_SLICE_MARKER`.
        B::println(format_args!(
            "nros: time slice set sched_task=`{}` {}us",
            sched_task.name, ts
        ));
    }
    Ok(())
}

/// Spawned-level thread body, reached through the shim's slot-table
/// trampoline (pointer-width `input` — NEVER ThreadX ULONG, which is 32-bit
/// on the x86_64 linux port). A WORKER over the core's one executor: it opens
/// its level, runs the image's setup on the shared runtime with its groups
/// active (what registers is this level's), chain-spawns the next level once
/// its own setup returns (#144), then loops on its band's passes. A level
/// that does not open, whose setup fails or whose successor cannot be spawned
/// fails the boot.
///
/// # Safety
/// `input` must be a `nros_threadx_alloc`-allocated `LevelTaskCtx<F>` from
/// [`spawn_next_level`]; this thread consumes + frees it.
unsafe extern "C" fn level_task_entry<B, C, F, E>(input: *mut c_void)
where
    B: BoardPrint + BoardExit,
    C: ThreadxConfig,
    F: Fn(&mut RuntimeCtx<'_>) -> core::result::Result<(), E> + Copy,
    E: core::fmt::Debug,
{
    let arg = input as *mut LevelTaskCtx<F>;
    let LevelTaskCtx {
        core,
        sched_task,
        rest,
        all,
        setup,
    } = unsafe { core::ptr::read(arg) };
    unsafe { nros_threadx_free(arg as *mut c_void) };
    B::println(format_args!(
        "nros: sched task `{}` thread up",
        sched_task.name
    ));
    apply_sched_task_core_exclude::<B>(&sched_task);
    // This level's row is the one before `rest` in `all`.
    let level = level_of_suffix(all, &all[all.len().saturating_sub(rest.len() + 1)..]);
    // SAFETY: once, on this level's own thread.
    let worker = match unsafe { core.open_level(level) } {
        Ok(w) => w,
        Err(e) => {
            B::println(format_args!(
                "nros: level `{}` did not open ({:?}): failing the boot",
                sched_task.name, e
            ));
            B::exit_failure();
        }
    };
    // SAFETY: the runtime reference lives inside the closure only.
    let rc = unsafe {
        core.with_runtime(|crt| {
            let _ = crt.executor_mut().set_active_groups(sched_task.groups);
            let mut runtime = RuntimeCtx::with_runtime(crt);
            (setup)(&mut runtime)
        })
    };
    if let Err(e) = rc {
        B::println(format_args!(
            "nros: level `{}` setup failed: {:?}: failing the boot",
            sched_task.name, e
        ));
        B::exit_failure();
    }
    if spawn_next_level::<B, C, F, E>(core, all, rest, setup).is_err() {
        B::println(format_args!(
            "nros: level `{}` could not spawn the next level: failing the boot",
            sched_task.name
        ));
        B::exit_failure();
    }
    B::println(format_args!(
        "nros: sched task `{}` setup complete — period {} us",
        sched_task.name, sched_task.spin_period_us
    ));
    // Issue 2967 -- the park ends at the band's next deadline or an arrival,
    // so it is bounded by the entry budget, not the period (Linux's
    // phase-521 W6 shape). The period truncated to whole milliseconds was a
    // second, coarser bound.
    // SAFETY: on this level's own task, after its setup.
    let period = unsafe { core.entry_spin_budget() };
    // issue 0636 option 3 — every iteration reaches a scheduling point.
    let mut gap = ::nros_platform::SchedTaskSpinGap::new(sched_task.spin_period_us);
    loop {
        let iter = gap.mark();
        // SAFETY: `worker` is this thread's, from `open_level`.
        unsafe { core.spin_level_once(worker, period) };
        gap.after_spin(iter);
    }
}

/// App-thread body for the multi-sched-task path (mirrors [`run_app_thread`] but per
/// sched task). Boots the one session, runs `sched_tasks[0]` (boot sched task) setup, CHAIN-spawns
/// `sched_tasks[1..]`, then spins the boot sched task forever. Diverges.
///
/// # Safety
/// `arg` must point at a valid `SchedTasksContext<C, F>` in `CTX_STORAGE` from
/// [`run_sched_tasks_entry`], living until the kernel terminates.
unsafe extern "C" fn app_task_entry_sched_tasks<B, C, F, E>(arg: *mut c_void) -> !
where
    B: BoardPrint + BoardExit,
    C: ThreadxConfig,
    F: Fn(&mut RuntimeCtx<'_>) -> core::result::Result<(), E> + Copy,
    E: core::fmt::Debug,
{
    let ctx = unsafe { &mut *(arg as *mut SchedTasksContext<C, F>) };
    let config = unsafe { core::ptr::read(&ctx.config) };
    let boot_config = ctx.boot_config;
    let sched_tasks = ctx.sched_tasks;
    let spin_ms = config.entry_spin_ms();
    // issue 1571 — MOVED out, so exactly one owner of the slots ever exists.
    let sched_task_backing = core::mem::take(&mut ctx.sched_task_backing);
    let setup = ctx.setup;

    if sched_tasks.is_empty() {
        B::println(format_args!(
            "nros: run_sched_tasks called with no sched tasks"
        ));
        B::exit_failure();
    }

    // Issue 0484 — the 2 s "network stabilisation" sleep that used to be here is
    // GONE. See `run_app_thread` below for the measurement.

    let baked = boot_config
        .map(::nros::BootConfig::from_baked)
        .unwrap_or_default();
    // Issue 1434 — ONE spelling of the board rung
    // (`BootConfig::over_board_defaults`). This was a hand-written struct
    // literal, six of them across four board crates, and every one wrote
    // `namespace: None` — so a launch-declared namespace reached the blob,
    // `from_baked` read it, and the board dropped it here. Identity (name,
    // namespace) comes from the bake; the locator and domain stay the
    // board's, unchanged, and issue 1050's `rmw` rides the bake as before.
    let exec_cfg =
        resolve_boot(baked.over_board_defaults(config.locator(), config.domain_id(), "nros_app"));

    // #131 — register the linked zenoh CFFI backend before `Executor::open`.
    #[cfg(feature = "rmw-zenoh")]
    if let Err(err) = ::nros_rmw_zenoh::register() {
        B::println(format_args!(
            "nros: zenoh RMW backend register failed: {:?}",
            err
        ));
    }

    let executor = match ::nros::Executor::open(&exec_cfg) {
        Ok(e) => e,
        Err(err) => {
            B::println(format_args!("Executor::open failed: {:?}", err));
            B::exit_failure();
        }
    };
    install_uart_logger::<B>();
    B::println(format_args!("nros entry ready"));

    let mut crt = ::nros::node_runtime::ExecutorNodeRuntime::from_executor(executor);

    // Boot sched task = sched_tasks[0]. NOTE `resolve_sched_tasks` sorts descending by RAW
    // priority number without per-RTOS inversion, so on ThreadX (lower =
    // higher) sched_tasks[0] is the numerically-largest = LOWEST-priority sched task.
    // Its declares still run FIRST, before any spawn (#144), so no
    // concurrent declare can race the handshake.
    let boot_sched_task = &sched_tasks[0];
    // W5 — adopt the boot sched task's ThreadX priority: the app thread was
    // created at the fixed `nros_board_app_priority()`; keeping that would
    // let the boot sched task outrank every spawned sched task regardless of the
    // declared numbers (the e2e's app@4 starved the spawned high@5 to zero
    // publishes). Non-fatal on error: the sched tasks still run, mis-ranked.
    let boot_prio = boot_sched_task.priority.clamp(0, u32::MAX as i64) as core::ffi::c_uint;
    let boot_pt: core::ffi::c_int = match boot_sched_task.preempt_threshold {
        Some(v) => v.clamp(0, u32::MAX as i64) as core::ffi::c_int,
        None => -1,
    };
    if unsafe { nros_threadx_set_current_priority(boot_prio, boot_pt) } != 0 {
        B::println(format_args!(
            "nros: boot sched task `{}` priority change failed; sched tasks may be mis-ranked",
            boot_sched_task.name
        ));
    } else if boot_sched_task.preempt_threshold.is_some() {
        // phase-296 W5.10 — the non_preempt_scope dim, trace-confirmed: the
        // kernel accepted the preemption threshold (printed ONLY on success,
        // the W5.5 marker discipline). Literal mirrors
        // `nros_tests::output::THREADX_PREEMPT_MARKER`.
        B::println(format_args!(
            "nros: preempt threshold set sched_task=`{}` {}",
            boot_sched_task.name, boot_pt
        ));
    }
    apply_sched_task(&mut crt, boot_sched_task);
    apply_sched_task_core_exclude::<B>(boot_sched_task);
    if let Some(ts) = boot_sched_task.time_slice_us {
        if unsafe { nros_threadx_apply_current_time_slice(ts as core::ffi::c_ulong) } == 1 {
            B::println(format_args!(
                "nros: time slice set sched_task=`{}` {}us",
                boot_sched_task.name, ts
            ));
        }
    }
    // phase-509 P10 -- the core's level runtime: the port's recursive
    // TX_INHERIT mutex as the executor's lock, before any second thread can
    // reach it (one level needs none).
    if sched_tasks.len() > ::nros::MAX_LEVELS {
        B::println(format_args!(
            "nros: {} sched tasks is past the {} levels a core holds",
            sched_tasks.len(),
            ::nros::MAX_LEVELS
        ));
        B::exit_failure();
    }
    let mutex = EXEC_MUTEX.0.get() as *mut c_void;
    if sched_tasks.len() > 1
        && (unsafe { nros_threadx_exec_lock_size() } > core::mem::size_of::<[u64; 32]>()
            || unsafe { nros_platform_mutex_rec_init(mutex) } != 0)
    {
        B::println(format_args!(
            "nros: threadx run_levels: the executor lock was not installed; refused"
        ));
        B::exit_failure();
    }
    let n_levels = u8::try_from(sched_tasks.len()).unwrap_or(u8::MAX);
    // SAFETY: no second thread exists yet; the mutex is a static the kernel
    // initialised above; `tx_thread_identify` names the calling thread.
    let core = match unsafe {
        ::nros::levels::LevelCore::new(
            crt,
            n_levels,
            level_of_suffix(sched_tasks, sched_tasks),
            mutex,
            nros_platform_mutex_rec_lock,
            nros_platform_mutex_rec_unlock,
            exec_thread_id,
        )
    } {
        Ok(c) => c,
        Err(e) => {
            B::println(format_args!(
                "nros: threadx run_levels: the level runtime refused: {:?}",
                e
            ));
            B::exit_failure();
        }
    };
    // SAFETY: the runtime reference lives inside the closure only.
    let rc = unsafe {
        core.with_runtime(|crt| {
            let mut runtime = RuntimeCtx::with_runtime(crt);
            setup(&mut runtime)
        })
    };
    if let Err(e) = rc {
        B::println(format_args!("Application error (boot sched task): {:?}", e));
        B::exit_failure();
    }
    // The boot level's executor backing is the session's own; one executor
    // serves every level, so the spawned sched tasks' slots go unused.
    let _ = sched_task_backing;

    if spawn_next_level::<B, C, F, E>(core, sched_tasks, &sched_tasks[1..], setup).is_err() {
        B::exit_failure();
    }

    B::println(format_args!(
        "nros: multi-level run — {} level(s) over one executor",
        sched_tasks.len()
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
    let mut gap = ::nros_platform::SchedTaskSpinGap::new(boot_sched_task.spin_period_us);
    let deadline = SpinDeadline::from_ms(spin_ms);
    loop {
        let iter = gap.mark();
        // SAFETY: this is the boot level's thread.
        unsafe { core.spin_boot_once(period) };
        gap.after_spin(iter);
        deadline.finish_if_passed::<B>();
    }
}

struct SpinDeadline(Option<u64>);

impl SpinDeadline {
    fn from_ms(ms: Option<u64>) -> Self {
        Self(
            ms.filter(|&ms| ms > 0)
                .map(|ms| Self::now_ns().saturating_add(ms.saturating_mul(1_000_000))),
        )
    }

    fn now_ns() -> u64 {
        // SAFETY: a plain clock read with no preconditions once the platform
        // is up, which it is by the time any entry spins.
        unsafe { ::nros_platform_cffi::nros_platform_clock_ns() }
    }

    /// phase-521 W6 — this turn's spin budget: the runtime's entry budget, or
    /// less when the bounded run ends first.
    fn budget_ms(&self, entry_ms: u32) -> u32 {
        match self.0 {
            None => entry_ms,
            Some(end) => {
                let left_ms = end
                    .saturating_sub(Self::now_ns())
                    .div_ceil(1_000_000)
                    .max(1);
                left_ms.min(u64::from(entry_ms)) as u32
            }
        }
    }

    /// Print the completion marker and exit 0 once the deadline has passed —
    /// the linux board's bounded-run ending, so an observer reads the same
    /// line from either board.
    fn finish_if_passed<B: BoardPrint + BoardExit>(&self) {
        let Some(end) = self.0 else { return };
        if Self::now_ns() >= end {
            B::println(format_args!("nros: application complete"));
            B::exit_success();
        }
    }
}

/// Multi-sched-task entry for the ThreadX family. The `nros::main!` macro emits
/// `<Board>::run_sched_tasks(&overlay, SCHED_TASKS, SCHED_TASK_BACKING, setup)`
/// whenever a system declares more than the synthesized single `default` sched
/// task; the per-board ZST routes here. Mirrors [`run_entry`] (build the boot
/// context into `CTX_STORAGE`, push the network config + app callback through
/// the C glue, `tx_kernel_enter()`) but runs one LEVEL per sched task over the
/// core's one executor (see `app_task_entry_sched_tasks`).
///
/// `sched_tasks` is the macro-baked `&'static [SchedTaskSpec]`; `setup` is the
/// register-only closure (invoked once per sched task — `Fn + Copy`).
pub fn run_sched_tasks_entry<B, C, F, E>(
    config: C,
    boot_config: Option<&'static BakedBootConfig>,
    sched_tasks: &'static [SchedTaskSpec<'static>],
    sched_task_backing: &'static mut [::nros::SchedTaskExecutorBackingSlot],
    setup: F,
) -> core::result::Result<(), E>
where
    B: BoardInit + BoardPrint + BoardExit,
    C: ThreadxConfig,
    F: Fn(&mut RuntimeCtx<'_>) -> core::result::Result<(), E> + Copy,
    E: core::fmt::Debug,
{
    // issue 0708 — publish the nros_log sink list at the boot funnel.
    //
    // The board also installs a `log`-crate logger below, and that is a
    // DIFFERENT facade: an `log_error!` raised inside a LIBRARY (the zenoh
    // session-pool diagnostic of issue 0589, for one) dispatches through
    // nros_log, which drops every record until a sink list is published.
    // Measured before the fix: the threadx-linux logging fixture with its own
    // `init` removed booted fully and emitted 0 of 6 records.
    //
    // At the FUNNEL, not next to `install_uart_logger`/`install_stdout_logger`:
    // those live in inner helpers, and a first attempt that patched them left
    // `run_bare` — the funnel the fixture actually boots through — still
    // silent. Idempotent, so nesting funnels may each call it.
    ::nros_platform_cffi::log::init_default();
    B::println(format_args!(""));
    B::println(format_args!("========================================"));
    B::println(format_args!("  nros ThreadX Platform (multi-sched-task)"));
    B::println(format_args!("========================================"));
    B::init_hardware();

    // issue 1571 — the one refusal, before the kernel starts: every spawned
    // sched task needs a slot of the entry's `.bss` backing.
    if let Err(short) =
        ::nros::check_sched_task_executor_backing(sched_tasks.len(), sched_task_backing)
    {
        B::println(format_args!("nros: {}", short));
        B::exit_failure();
    }

    // Boot context into the shared static storage (single-threaded here —
    // pre-kernel-enter). Reuses `CTX_STORAGE` (run_entry vs run_sched_tasks are
    // mutually exclusive per image).
    let ctx_ptr = unsafe {
        let size = core::mem::size_of::<SchedTasksContext<C, F>>();
        let align = core::mem::align_of::<SchedTasksContext<C, F>>();
        assert!(
            size <= CTX_STORAGE_SIZE,
            "SchedTasksContext too large for CTX_STORAGE — bump CTX_STORAGE_SIZE"
        );
        let storage_ptr = core::ptr::addr_of_mut!(CTX_STORAGE) as *mut u8;
        let addr = storage_ptr as usize;
        let aligned = (addr + align - 1) & !(align - 1);
        let offset = aligned - addr;
        assert!(
            offset + size <= CTX_STORAGE_SIZE,
            "SchedTasksContext alignment + size exceeds CTX_STORAGE"
        );
        let ptr = storage_ptr.add(offset) as *mut SchedTasksContext<C, F>;
        core::ptr::write(
            ptr,
            SchedTasksContext {
                config,
                boot_config,
                sched_tasks,
                sched_task_backing,
                setup,
            },
        );
        ptr
    };

    let iface_ptr: *const u8 = unsafe {
        let cfg = &(*ctx_ptr).config;
        match cfg.interface() {
            Some(iface) => {
                let buf_ptr = core::ptr::addr_of_mut!(IFACE_BUF) as *mut u8;
                let bytes = iface.as_bytes();
                let n = bytes.len().min(IFACE_BUF_SIZE - 1);
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), buf_ptr, n);
                *buf_ptr.add(n) = 0;
                buf_ptr as *const u8
            }
            None => core::ptr::null(),
        }
    };

    unsafe {
        let cfg = &(*ctx_ptr).config;
        nros_threadx_set_config(
            cfg.ip().as_ptr(),
            cfg.netmask().as_ptr(),
            cfg.gateway().as_ptr(),
            cfg.mac().as_ptr(),
            iface_ptr,
        );
        // The multi-sched-task app callback runs `app_task_entry_sched_tasks` (which
        // diverges); the `void(*)(void*)` app-callback shape is preserved.
        nros_threadx_set_app_callback(
            app_task_entry_sched_tasks_trampoline::<B, C, F, E>,
            ctx_ptr as *mut c_void,
        );
        tx_kernel_enter();
    }

    B::exit_failure()
}

/// `nros_threadx_set_app_callback` wants `extern "C" fn(*mut c_void)` (a
/// non-diverging signature); [`app_task_entry_sched_tasks`] diverges (`-> !`). This
/// thin trampoline bridges the two.
///
/// # Safety
/// Same contract as [`app_task_entry_sched_tasks`].
unsafe extern "C" fn app_task_entry_sched_tasks_trampoline<B, C, F, E>(arg: *mut c_void)
where
    B: BoardPrint + BoardExit,
    C: ThreadxConfig,
    F: Fn(&mut RuntimeCtx<'_>) -> core::result::Result<(), E> + Copy,
    E: core::fmt::Debug,
{
    unsafe { app_task_entry_sched_tasks::<B, C, F, E>(arg) }
}

/// Wrapper passed through the ThreadX thread `void *` arg.
struct AppContext<C, F> {
    config: C,
    /// Issue 0098 / RFC-0045 — baked `.nros_boot_config` for node-name resolution.
    boot_config: Option<&'static BakedBootConfig>,
    closure: F,
}

/// Static storage for the 212.N.2 path's `AppContext`. Distinct from
/// the legacy `node::run`'s `CTX_STORAGE` so both entry points can
/// coexist during the 212.N migration; per-board overlays only ever
/// link one path at a time, but keeping the statics separate avoids a
/// type / generic-parameter clash if a future overlay accidentally
/// pulls both. Sized for typical closure captures (Executor handle +
/// a handful of node handles); asserted at runtime in `run_entry()`
/// so overflow is caught loudly instead of corrupting adjacent
/// memory.
// Phase 214.H.1 — both constants live in the crate-level `sizes` module
// (`lib.rs`); see there for the rationale + bump procedure.
use crate::sizes::{CTX_STORAGE_SIZE, IFACE_BUF_SIZE};

static mut CTX_STORAGE: [u8; CTX_STORAGE_SIZE] = [0u8; CTX_STORAGE_SIZE];

/// Static interface-name buffer for the C FFI's `interface_name`
/// argument. Linux overlay copies its `Config::interface` here +
/// appends NUL; bare-metal overlays leave it empty and pass `NULL`.
static mut IFACE_BUF: [u8; IFACE_BUF_SIZE] = [0u8; IFACE_BUF_SIZE];

/// ThreadX task entry for the application closure (212.N flavour —
/// hands the closure a `&mut RuntimeCtx<'_>` instead of `&Config`).
///
/// # Safety
/// `arg` must point to a valid `AppContext<C, F>` written into
/// `CTX_STORAGE` by `run_entry()`, surviving until the ThreadX
/// kernel terminates.
unsafe extern "C" fn app_task_entry_runtime<B, C, F, E>(arg: *mut c_void)
where
    B: BoardPrint + BoardExit,
    C: ThreadxConfig,
    F: FnOnce(&mut RuntimeCtx<'_>) -> core::result::Result<(), E>,
    E: core::fmt::Debug,
{
    let ctx = unsafe { &*(arg as *const AppContext<C, F>) };

    // FnOnce / by-value config — `core::ptr::read` because this task
    // entry runs once and `run_app_thread` consumes both.
    let closure = unsafe { core::ptr::read(&ctx.closure) };
    let config = unsafe { core::ptr::read(&ctx.config) };
    let boot_config = ctx.boot_config;

    run_app_thread::<B, C, F, E>(config, boot_config, closure)
}

/// The post-kernel app-thread body, factored out of `app_task_entry_runtime` so
/// the **bare-metal CycloneDDS path** can reuse it.
///
/// The cargo/zenoh path enters via [`run_entry`] (which calls `tx_kernel_enter`
/// and registers `app_task_entry_runtime` as the app callback). The
/// CMake/CycloneDDS firmware instead has a **C** `startup.c::main` that calls
/// `tx_kernel_enter` itself and dispatches to a Rust `app_main` — so by the time
/// `app_main` runs, **the kernel is already entered**. `app_main` must therefore
/// NOT call [`run_entry`] (double kernel-enter); it calls this directly.
///
/// Body: network-stabilisation sleep, open the executor (locator/domain from the
/// board `ThreadxConfig` — CycloneDDS ignores the locator, no router), wrap it in
/// an `ExecutorNodeRuntime`, run the user `setup` (the `nros::node!()`-emitted
/// `register`), then spin for the firmware lifetime. Diverges (`-> !`): the
/// ThreadX scheduler never lets the app thread exit.
///
/// `boot_config` — the baked `.nros_boot_config` static. Pass `None` for the
/// bare-metal CycloneDDS path (no macro, no baked config).
pub fn run_app_thread<B, C, F, E>(
    config: C,
    boot_config: Option<&'static BakedBootConfig>,
    setup: F,
) -> !
where
    B: BoardPrint + BoardExit,
    C: ThreadxConfig,
    F: FnOnce(&mut RuntimeCtx<'_>) -> core::result::Result<(), E>,
    E: core::fmt::Debug,
{
    let spin_ms = config.entry_spin_ms();
    // issue 0708 — publish the nros_log sink list at the boot funnel.
    //
    // The board also installs a `log`-crate logger below, and that is a
    // DIFFERENT facade: an `log_error!` raised inside a LIBRARY (the zenoh
    // session-pool diagnostic of issue 0589, for one) dispatches through
    // nros_log, which drops every record until a sink list is published.
    // Measured before the fix: the threadx-linux logging fixture with its own
    // `init` removed booted fully and emitted 0 of 6 records.
    //
    // At the FUNNEL, not next to `install_uart_logger`/`install_stdout_logger`:
    // those live in inner helpers, and a first attempt that patched them left
    // `run_bare` — the funnel the fixture actually boots through — still
    // silent. Idempotent, so nesting funnels may each call it.
    ::nros_platform_cffi::log::init_default();
    // Issue 0214 — echo the effective identity/domain so a two-node QEMU
    // pair failure is diagnosable from the console (the `run_entry` path
    // prints an equivalent banner; this path had none).
    {
        let mac = config.mac();
        let ip = config.ip();
        B::println(format_args!(
            "[app] MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}  IP {}.{}.{}.{}  domain {}",
            mac[0],
            mac[1],
            mac[2],
            mac[3],
            mac[4],
            mac[5],
            ip[0],
            ip[1],
            ip[2],
            ip[3],
            config.domain_id()
        ));
    }

    // Issue 0484 — a `tx_thread_sleep(200)` "network stabilisation delay" used to
    // sit here. At TX_TIMER_TICKS_PER_SECOND = 100 that is exactly 2 s, and it
    // was inherited ("matching the legacy per-overlay wait in
    // `node::app_task_entry`") rather than derived from a measurement.
    //
    // It was costing every RUST ThreadX image 2 s that the C and C++ images
    // never paid, because their `main` calls the nros-c API directly and never
    // passes through this entry. Same board, same platform, same RMW — and the
    // C/C++ API is a thin wrapper over this same Rust API, so the asymmetry was
    // the bug, not just the duration.
    //
    // Measured on rv-virt-threadx, CycloneDDS, listener-ready then delivery:
    //
    //     cell    before          after
    //     c       1.35 s          1.40 s
    //     cpp     1.45 s          1.35 s
    //     rust    5.31 s          1.40 s      <- was 2.11 s just to subscribe
    //
    // The condition it was approximating is already met before this code runs:
    // the board prints `[virtio] enable: link UP` at 0.07 s and the app thread
    // starts at 0.08 s. There is nothing left to stabilise for.
    //
    // If a board ever does need to wait here, wait for the LINK, not for a
    // duration — a fixed delay does not just cost its time, it hides the
    // distribution underneath it (phase-342 W8).

    // Issue 1145 — start the byte-pool peak reporter before the executor and
    // the session are built, so its samples span every allocation this image
    // makes rather than only what is left standing at the end.
    start_pool_peak_reporter::<B>();

    // Issue 0098 / RFC-0045 — node name from the baked `.nros_boot_config`
    // (a launch that names the node overrides the board default); locator +
    // domain_id come from the per-board `ThreadxConfig`, with the process
    // environment on top on a Linux host (`resolve_boot`).
    let baked = boot_config
        .map(::nros::BootConfig::from_baked)
        .unwrap_or_default();
    // Issue 1434 — ONE spelling of the board rung
    // (`BootConfig::over_board_defaults`). This was a hand-written struct
    // literal, six of them across four board crates, and every one wrote
    // `namespace: None` — so a launch-declared namespace reached the blob,
    // `from_baked` read it, and the board dropped it here. Identity (name,
    // namespace) comes from the bake; the locator and domain stay the
    // board's, unchanged, and issue 1050's `rmw` rides the bake as before.
    let exec_cfg =
        resolve_boot(baked.over_board_defaults(config.locator(), config.domain_id(), "nros_app"));

    // #131 — register the linked zenoh CFFI backend before `Executor::open`.
    // ThreadX is `target_os = "none"`: the `nros_rmw_register_backend!`
    // `.init_array` ctor is a no-op and the flat image runs no static ctors, so
    // without this explicit, idempotent call `resolve_backend` finds NoBackend
    // and `Executor::open` returns `Transport(ConnectionFailed)` before any wire
    // I/O (empty pcap — the observed threadx-riscv64 rust-lane failure). Mirrors
    // the nuttx / freertos / mps2 boot paths (the sanctioned embedded path per
    // nros/src/lib.rs: "embedded boards perform the explicit <backend>::register()
    // in their boot path"). Gated by the overlay-forwarded `rmw-zenoh` feature →
    // cyclonedds builds omit it.
    #[cfg(feature = "rmw-zenoh")]
    if let Err(err) = ::nros_rmw_zenoh::register() {
        B::println(format_args!(
            "nros: zenoh RMW backend register failed: {:?}",
            err
        ));
    }

    let executor = match ::nros::Executor::open(&exec_cfg) {
        Ok(e) => e,
        Err(err) => {
            B::println(format_args!(""));
            B::println(format_args!("Executor::open failed: {:?}", err));
            B::exit_failure();
        }
    };
    // #131 — install the UART `log` sink so the examples' `log::info!` lines
    // (`Publishing: '...'` / `I heard: [...]`) reach the console, then emit the
    // cross-RTOS readiness marker the e2e harness gates on (mirrors nuttx's
    // `run_entry`). Both come AFTER `Executor::open` so the marker means "session
    // up". `install_uart_logger` is idempotent (a second `set_logger` is a no-op).
    install_uart_logger::<B>();
    B::println(format_args!("nros entry ready"));

    let mut crt = ::nros::node_runtime::ExecutorNodeRuntime::from_executor(executor);
    // phase-436 — the single-executor entry parks like the sched task runners do.
    install_park(&mut crt);
    let mut runtime = RuntimeCtx::with_runtime(&mut crt);

    match setup(&mut runtime) {
        Ok(()) => {
            B::println(format_args!(""));
            B::println(format_args!(
                "Application setup complete — entering spin loop."
            ));
            // Embedded spin: the ThreadX scheduler never returns from
            // this thread, so we loop forever — unless the overlay states a
            // bounded run (`entry_spin_ms`). `spin_once` errors trip
            // exit_failure (a working bring-up never gets here).
            let deadline = SpinDeadline::from_ms(spin_ms);
            loop {
                let budget_ms = deadline.budget_ms(
                    ::nros_platform::NodeDispatchRuntime::entry_spin_budget_ms(&crt),
                );
                if let Err(err) =
                    ::nros_platform::NodeDispatchRuntime::spin_once(&mut crt, budget_ms)
                {
                    B::println(format_args!(""));
                    B::println(format_args!("spin_once error: {:?}", err));
                    B::exit_failure();
                }
                deadline.finish_if_passed::<B>();
            }
        }
        Err(e) => {
            B::println(format_args!(""));
            B::println(format_args!("Application error: {:?}", e));
            B::exit_failure();
        }
    }
}

/// Family-driver entry point for ThreadX boards.
///
/// Stashes the user closure into static storage, registers the network
/// config + app callback through the unified ThreadX C glue, calls
/// `tx_kernel_enter()`, never returns — routing through the
/// `nros_platform::board` trait set + [`RuntimeCtx`].
///
/// Per-board crates (e.g. `nros-board-threadx-linux`,
/// `nros-board-threadx-qemu-riscv64`) wire this into their
/// `impl BoardEntry for Self::run` body:
///
/// ```ignore
/// impl nros_platform::board::BoardEntry for MyBoard {
///     fn run<F, E>(setup: F) -> Result<(), E>
///     where
///         F: FnOnce(&mut RuntimeCtx<'_>) -> Result<(), E>,
///         E: core::fmt::Debug,
///     {
///         let cfg = Config::default();
///         nros_board_threadx::run_entry::<MyBoard, Config, F, E>(cfg, None, setup)
///     }
/// }
/// ```
///
/// # Type parameters
///
/// - `B: BoardInit + BoardPrint + BoardExit` — per-board glue pulled
///   from `nros_platform::board`.
/// - `C: ThreadxConfig` — board's config type, exposing
///   `mac/ip/netmask/gateway/interface()` accessors. Stays as a
///   separate generic (rather than folded onto `B::Config`) so the
///   per-board overlay can keep its existing concrete `Config` struct
///   unchanged.
/// - `F: FnOnce(&mut RuntimeCtx<'_>) -> Result<(), E>` — user closure
///   receiving the runtime context.
/// - `E: core::fmt::Debug` — closure error type.
///
/// # Return
///
/// The signature is `Result<(), E>` to satisfy the
/// [`nros_platform::BoardEntry::run`] trait contract, but in practice
/// the kernel-spawn flow never returns to the caller — either
/// `tx_kernel_enter()` runs forever and the app thread drives
/// `exit_success` / `exit_failure`, or kernel entry itself returns
/// (e.g. on the Linux ThreadX-sim port after a clean shutdown) and we
/// `exit_failure` defensively. The `Ok(())` arm exists only so the
/// function signature lines up with the trait; it is unreachable in
/// a working build.
///
/// `boot_config` — the baked `.nros_boot_config` static, passed from
/// the per-board `run_with_deploy`. `None` keeps the historical
/// `"nros_app"` node-name default.
pub fn run_entry<B, C, F, E>(
    config: C,
    boot_config: Option<&'static BakedBootConfig>,
    setup: F,
) -> core::result::Result<(), E>
where
    B: BoardInit + BoardPrint + BoardExit,
    C: ThreadxConfig,
    F: FnOnce(&mut RuntimeCtx<'_>) -> core::result::Result<(), E>,
    E: core::fmt::Debug,
{
    // issue 0708 — publish the nros_log sink list at the boot funnel.
    //
    // The board also installs a `log`-crate logger below, and that is a
    // DIFFERENT facade: an `log_error!` raised inside a LIBRARY (the zenoh
    // session-pool diagnostic of issue 0589, for one) dispatches through
    // nros_log, which drops every record until a sink list is published.
    // Measured before the fix: the threadx-linux logging fixture with its own
    // `init` removed booted fully and emitted 0 of 6 records.
    //
    // At the FUNNEL, not next to `install_uart_logger`/`install_stdout_logger`:
    // those live in inner helpers, and a first attempt that patched them left
    // `run_bare` — the funnel the fixture actually boots through — still
    // silent. Idempotent, so nesting funnels may each call it.
    ::nros_platform_cffi::log::init_default();
    B::println(format_args!(""));
    B::println(format_args!("========================================"));
    B::println(format_args!("  nros ThreadX Platform"));
    B::println(format_args!("========================================"));
    B::println(format_args!(""));

    let mac = config.mac();
    let ip = config.ip();
    B::println(format_args!("Initializing ThreadX + NetX..."));
    B::println(format_args!(
        "  MAC: {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    ));
    B::println(format_args!(
        "  IP:  {}.{}.{}.{}",
        ip[0], ip[1], ip[2], ip[3]
    ));
    if let Some(iface) = config.interface() {
        B::println(format_args!("  IF:  {}", iface));
    }

    // Per-board pre-kernel init. New 212.N.1 `BoardInit::init_hardware`
    // is parameterless — board crates read any needed config off
    // their own `pub const` / `pub static` rather than a passed-in
    // arg.
    B::init_hardware();

    // Static-storage placement of AppContext. Closure size is
    // bounded by CTX_STORAGE_SIZE (8 KB) — asserted so overflow is
    // caught loudly instead of corrupting adjacent memory.
    let ctx_ptr = unsafe {
        let size = core::mem::size_of::<AppContext<C, F>>();
        let align = core::mem::align_of::<AppContext<C, F>>();
        assert!(
            size <= CTX_STORAGE_SIZE,
            "AppContext too large for CTX_STORAGE — bump CTX_STORAGE_SIZE"
        );
        let storage_ptr = core::ptr::addr_of_mut!(CTX_STORAGE) as *mut u8;
        let addr = storage_ptr as usize;
        let aligned = (addr + align - 1) & !(align - 1);
        let offset = aligned - addr;
        assert!(
            offset + size <= CTX_STORAGE_SIZE,
            "AppContext alignment + size exceeds CTX_STORAGE"
        );
        let ptr = storage_ptr.add(offset) as *mut AppContext<C, F>;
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

    // Materialise interface name into the static buffer (with NUL
    // terminator) or pass NULL for bare-metal overlays.
    let iface_ptr: *const u8 = unsafe {
        let cfg = &(*ctx_ptr).config;
        match cfg.interface() {
            Some(iface) => {
                let buf_ptr = core::ptr::addr_of_mut!(IFACE_BUF) as *mut u8;
                let bytes = iface.as_bytes();
                let n = bytes.len().min(IFACE_BUF_SIZE - 1);
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), buf_ptr, n);
                *buf_ptr.add(n) = 0;
                buf_ptr as *const u8
            }
            None => core::ptr::null(),
        }
    };

    unsafe {
        let cfg = &(*ctx_ptr).config;
        nros_threadx_set_config(
            cfg.ip().as_ptr(),
            cfg.netmask().as_ptr(),
            cfg.gateway().as_ptr(),
            cfg.mac().as_ptr(),
            iface_ptr,
        );
        nros_threadx_set_app_callback(app_task_entry_runtime::<B, C, F, E>, ctx_ptr as *mut c_void);

        // Enter the ThreadX kernel — does not return on a working
        // bring-up.
        tx_kernel_enter();
    }

    // Unreachable — kernel enter diverges on production paths.
    // `exit_failure()` is `-> !`, so this satisfies the
    // `Result<(), E>` signature without an explicit `Ok` arm.
    B::exit_failure()
}

/// LIGHTWEIGHT, NO-SESSION variant of [`run_entry`].
///
/// Boots the ThreadX kernel + NetX config (same pre-kernel path as `run_entry`),
/// then runs `setup` on the app thread WITHOUT opening an `Executor` session. For
/// logging / init-only fixtures (`logging-smoke-*`, `*-board-bringup`) that must
/// exercise the board boot + platform log writer but do NOT open a ROS session —
/// where `run_entry`'s `Executor::open` would fail `Transport(ConnectionFailed)`
/// with no router and abort before `setup` ever runs.
///
/// The closure takes NO `RuntimeCtx` (there is no session to back it); it returns
/// `Ok`→`exit_success`, `Err`→`exit_failure`. This is the new-family replacement
/// for the no-session role the legacy `run<B>(config, closure)` also served.
pub fn run_bare<B, C, F, E>(config: C, setup: F) -> core::result::Result<(), E>
where
    B: BoardInit + BoardPrint + BoardExit,
    C: ThreadxConfig,
    F: FnOnce() -> core::result::Result<(), E>,
    E: core::fmt::Debug,
{
    // issue 0708 — publish the nros_log sink list at the boot funnel.
    //
    // The board also installs a `log`-crate logger below, and that is a
    // DIFFERENT facade: an `log_error!` raised inside a LIBRARY (the zenoh
    // session-pool diagnostic of issue 0589, for one) dispatches through
    // nros_log, which drops every record until a sink list is published.
    // Measured before the fix: the threadx-linux logging fixture with its own
    // `init` removed booted fully and emitted 0 of 6 records.
    //
    // At the FUNNEL, not next to `install_uart_logger`/`install_stdout_logger`:
    // those live in inner helpers, and a first attempt that patched them left
    // `run_bare` — the funnel the fixture actually boots through — still
    // silent. Idempotent, so nesting funnels may each call it.
    ::nros_platform_cffi::log::init_default();
    B::println(format_args!(""));
    B::println(format_args!("========================================"));
    B::println(format_args!("  nros ThreadX Platform (bare)"));
    B::println(format_args!("========================================"));
    B::println(format_args!(""));

    B::init_hardware();

    let ctx_ptr = unsafe {
        let size = core::mem::size_of::<AppContext<C, F>>();
        let align = core::mem::align_of::<AppContext<C, F>>();
        assert!(
            size <= CTX_STORAGE_SIZE,
            "AppContext too large for CTX_STORAGE — bump CTX_STORAGE_SIZE"
        );
        let storage_ptr = core::ptr::addr_of_mut!(CTX_STORAGE) as *mut u8;
        let addr = storage_ptr as usize;
        let aligned = (addr + align - 1) & !(align - 1);
        let offset = aligned - addr;
        assert!(
            offset + size <= CTX_STORAGE_SIZE,
            "AppContext alignment + size exceeds CTX_STORAGE"
        );
        let ptr = storage_ptr.add(offset) as *mut AppContext<C, F>;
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

    let iface_ptr: *const u8 = unsafe {
        let cfg = &(*ctx_ptr).config;
        match cfg.interface() {
            Some(iface) => {
                let buf_ptr = core::ptr::addr_of_mut!(IFACE_BUF) as *mut u8;
                let bytes = iface.as_bytes();
                let n = bytes.len().min(IFACE_BUF_SIZE - 1);
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), buf_ptr, n);
                *buf_ptr.add(n) = 0;
                buf_ptr as *const u8
            }
            None => core::ptr::null(),
        }
    };

    unsafe {
        let cfg = &(*ctx_ptr).config;
        nros_threadx_set_config(
            cfg.ip().as_ptr(),
            cfg.netmask().as_ptr(),
            cfg.gateway().as_ptr(),
            cfg.mac().as_ptr(),
            iface_ptr,
        );
        nros_threadx_set_app_callback(app_task_entry_bare::<B, C, F, E>, ctx_ptr as *mut c_void);
        tx_kernel_enter();
    }

    B::exit_failure()
}

/// ThreadX task entry for the NO-SESSION [`run_bare`] path — runs the closure
/// directly (no `Executor`, no `RuntimeCtx`), then exits.
///
/// # Safety
/// `arg` must point to a valid `AppContext<C, F>` written into `CTX_STORAGE` by
/// [`run_bare`], surviving until the ThreadX kernel terminates.
unsafe extern "C" fn app_task_entry_bare<B, C, F, E>(arg: *mut c_void)
where
    B: BoardPrint + BoardExit,
    C: ThreadxConfig,
    F: FnOnce() -> core::result::Result<(), E>,
    E: core::fmt::Debug,
{
    let ctx = unsafe { &*(arg as *const AppContext<C, F>) };
    // FnOnce / by-value — this task entry runs once.
    let closure = unsafe { core::ptr::read(&ctx.closure) };
    // Mirror the legacy `node::app_task_entry` completion banner so fixtures
    // that grep for "Application completed successfully." keep passing.
    match closure() {
        Ok(()) => {
            B::println(format_args!(""));
            B::println(format_args!("Application completed successfully."));
            B::println(format_args!(""));
            B::println(format_args!("========================================"));
            B::println(format_args!("  Done"));
            B::println(format_args!("========================================"));
            B::exit_success();
        }
        Err(e) => {
            B::println(format_args!(""));
            B::println(format_args!("Application error: {:?}", e));
            B::exit_failure();
        }
    }
}

/// The boot config, resolved from the baked rung (identity from the bake,
/// locator and domain from the board) — with the process environment on top
/// when this image is a Linux process.
///
/// phase-359 W10 stage B / issue 1763 — threadx-linux is `#![no_std]` but a
/// Linux process with a C library, and its C / C++ images already honoured
/// `$ROS_DOMAIN_ID` / `$NROS_LOCATOR` through `nros::env`. The Rust image read
/// only `$NROS_LOCATOR`, through a reader of its own in the board crate, so one
/// board answered "which domain" two ways. A target build (riscv64,
/// `target_os = "none"`) has no environment and resolves the bake alone.
fn resolve_boot(baked: ::nros::BootConfig<'_>) -> ::nros::ExecutorConfig<'_> {
    #[cfg(target_os = "linux")]
    {
        ::nros::env::resolve_hosted(baked)
    }
    #[cfg(not(target_os = "linux"))]
    {
        ::nros::ExecutorConfig::resolve(baked)
    }
}
