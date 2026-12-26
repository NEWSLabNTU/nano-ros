//! GitHub #7726 -- the `nros_platform_*` ABI conformance checks, run inside an
//! RTOS image.
//!
//! A port is only as good as the ABI it implements, and an RTOS port has no host
//! harness: its behaviour exists only on the target. So the image of a board
//! runs these checks through the C ABI its board links, and prints one line per
//! check, which a host test reads from the console:
//!
//! ```text
//! PASS threads
//! PASS mutex_rec
//! ...
//! CONFORMANCE OK
//! ```
//!
//! A failing check prints `FAIL <name>: <detail>` and the run carries on, so one
//! console shows every defect. Nothing here names an RTOS: the same checks run
//! on any port. The one thing a check cannot ask the ABI is the raw tick count
//! under the clock, which proves a wrap was crossed; the image supplies it
//! ([`Hooks::raw_ticks`]).

#![no_std]

use core::{
    cell::UnsafeCell,
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};

unsafe extern "C" {
    fn nros_platform_clock_ns() -> u64;
    fn nros_platform_sleep_ms(ms: usize);
    fn nros_platform_alloc(size: usize) -> *mut c_void;
    fn nros_platform_dealloc(ptr: *mut c_void);
    fn nros_platform_heap_used_bytes() -> usize;
    fn nros_platform_mutex_init(m: *mut c_void) -> i8;
    fn nros_platform_mutex_drop(m: *mut c_void) -> i8;
    fn nros_platform_mutex_lock(m: *mut c_void) -> i8;
    fn nros_platform_mutex_unlock(m: *mut c_void) -> i8;
    fn nros_platform_mutex_rec_init(m: *mut c_void) -> i8;
    fn nros_platform_mutex_rec_drop(m: *mut c_void) -> i8;
    fn nros_platform_mutex_rec_lock(m: *mut c_void) -> i8;
    fn nros_platform_mutex_rec_try_lock(m: *mut c_void) -> i8;
    fn nros_platform_mutex_rec_unlock(m: *mut c_void) -> i8;
    fn nros_platform_condvar_init(cv: *mut c_void) -> i8;
    fn nros_platform_condvar_drop(cv: *mut c_void) -> i8;
    fn nros_platform_condvar_signal(cv: *mut c_void) -> i8;
    fn nros_platform_condvar_signal_all(cv: *mut c_void) -> i8;
    fn nros_platform_condvar_wait_until(cv: *mut c_void, m: *mut c_void, abstime: u64) -> i8;
    fn nros_platform_task_init(
        task: *mut c_void,
        attr: *mut c_void,
        entry: extern "C" fn(*mut c_void) -> *mut c_void,
        arg: *mut c_void,
    ) -> i8;
    fn nros_platform_task_join(task: *mut c_void) -> i8;
    fn nros_platform_task_attr_init(attr: *mut nros_platform_task_attr_t);
    fn nros_platform_timer_create_periodic(
        period_us: u32,
        callback: extern "C" fn(*mut c_void),
        user_data: *mut c_void,
    ) -> *mut c_void;
    fn nros_platform_timer_create_oneshot(
        timeout_us: u32,
        callback: extern "C" fn(*mut c_void),
        user_data: *mut c_void,
    ) -> *mut c_void;
    fn nros_platform_timer_destroy(handle: *mut c_void);
}

/// `nros_platform_task_attr_t` (`nros/platform.h`), hand-mirrored and named as
/// the header names it, which `check-platform-abi-mirror` compares against the
/// generated bindings.
#[allow(non_camel_case_types)]
#[repr(C)]
struct nros_platform_task_attr_t {
    name: *const u8,
    stack_bytes: usize,
    stack_mem: *mut c_void,
    priority: i32,
    core: i8,
    flags: u8,
}

/// What the image supplies that the ABI cannot.
#[derive(Clone, Copy, Default)]
pub struct Hooks {
    /// The 32-bit tick count under the platform clock. The image starts it a
    /// few seconds before it wraps; `clock_monotonic_across_wrap` reads it
    /// before and after sampling to prove the wrap fell inside the window.
    pub raw_ticks: Option<fn() -> u32>,
}

/// Printed before the name of every check that passed.
pub const PASS_PREFIX: &str = "PASS ";
/// Printed before the name of every check that failed.
pub const FAIL_PREFIX: &str = "FAIL ";
/// Printed once, after every check passed.
pub const ALL_PASSED: &str = "CONFORMANCE OK";

/// The checks, in the order they run and print.
pub const CHECKS: [&str; 9] = [
    "threads",
    "mutex_rec",
    "condvar_past_deadline_times_out",
    "condvar_signal_without_waiter_is_lost",
    "condvar_signal_all_wakes_3",
    "clock_monotonic_across_wrap",
    "alloc_exhaustion_returns_null",
    "create_join_100_no_leak",
    "timers",
];

/// A task needs a few hundred bytes of stack here. The port raises this to its
/// own floor.
const TASK_STACK_BYTES: usize = 4096;

/// How long `clock_monotonic_across_wrap` samples, and how often.
const WRAP_WINDOW_MS: u64 = 10_000;
const WRAP_SAMPLE_MS: usize = 10;

/// Opaque storage at least `NROS_PLATFORM_{MUTEX,CONDVAR}_STORAGE_SIZE` (256)
/// or `NROS_PLATFORM_TASK_STORAGE_SIZE` (512), aligned to
/// `NROS_PLATFORM_STORAGE_ALIGN` (8).
#[repr(C, align(8))]
struct Storage<const N: usize>(UnsafeCell<[u8; N]>);

// SAFETY: the bytes are only ever handed to the platform, whose primitives do
// their own synchronisation; this crate never reads or writes them.
unsafe impl<const N: usize> Sync for Storage<N> {}

impl<const N: usize> Storage<N> {
    const fn new() -> Self {
        Self(UnsafeCell::new([0; N]))
    }
    fn ptr(&self) -> *mut c_void {
        self.0.get().cast()
    }
}

const WAITERS: usize = 3;

static CV: Storage<256> = Storage::new();
static M: Storage<256> = Storage::new();
static REC: Storage<256> = Storage::new();
static TASKS: [Storage<512>; WAITERS] = [Storage::new(), Storage::new(), Storage::new()];

static COUNT: AtomicU32 = AtomicU32::new(0);
static WAITING: AtomicU32 = AtomicU32::new(0);
static RELEASED: AtomicBool = AtomicBool::new(false);
static WOKEN: AtomicU32 = AtomicU32::new(0);
static TRY_LOCK_RET: AtomicU32 = AtomicU32::new(0);

fn now_ms() -> u64 {
    // SAFETY: plain call into the board's clock.
    unsafe { nros_platform_clock_ns() / 1_000_000 }
}

fn sleep_ms(ms: usize) {
    // SAFETY: plain call into the board's sleep.
    unsafe { nros_platform_sleep_ms(ms) }
}

/// Spawn `entry` on task storage `slot`, with a small stack.
fn spawn(slot: usize, entry: extern "C" fn(*mut c_void) -> *mut c_void) -> i8 {
    let mut attr = nros_platform_task_attr_t {
        name: ptr::null(),
        stack_bytes: 0,
        stack_mem: ptr::null_mut(),
        priority: 0,
        core: 0,
        flags: 0,
    };
    // SAFETY: `attr` is a valid attr struct; the storage outlives the task
    // (static), and every spawned task is joined before its slot is reused.
    unsafe {
        nros_platform_task_attr_init(&mut attr);
        attr.stack_bytes = TASK_STACK_BYTES;
        nros_platform_task_init(
            TASKS[slot].ptr(),
            (&mut attr as *mut nros_platform_task_attr_t).cast(),
            entry,
            ptr::null_mut(),
        )
    }
}

fn join(slot: usize) -> i8 {
    // SAFETY: the slot holds a task `spawn` started.
    unsafe { nros_platform_task_join(TASKS[slot].ptr()) }
}

extern "C" fn count_once(_arg: *mut c_void) -> *mut c_void {
    COUNT.fetch_add(1, Ordering::SeqCst);
    ptr::null_mut()
}

extern "C" fn try_rec_lock(_arg: *mut c_void) -> *mut c_void {
    // SAFETY: REC was initialised by `mutex_rec` before this task spawned.
    let r = unsafe { nros_platform_mutex_rec_try_lock(REC.ptr()) };
    TRY_LOCK_RET.store(r as u8 as u32, Ordering::SeqCst);
    if r == 0 {
        // SAFETY: this task holds it.
        unsafe { nros_platform_mutex_rec_unlock(REC.ptr()) };
    }
    ptr::null_mut()
}

extern "C" fn waiter(_arg: *mut c_void) -> *mut c_void {
    // SAFETY: CV and M were initialised before any waiter spawned.
    unsafe {
        nros_platform_mutex_lock(M.ptr());
        WAITING.fetch_add(1, Ordering::SeqCst);
        // Bounded, so a lost broadcast FAILS the check instead of hanging it.
        // Only a WAKE counts: a waiter that ran out its own deadline missed it.
        let deadline = now_ms() + 5_000;
        let mut timed_out = false;
        while !RELEASED.load(Ordering::SeqCst) {
            if nros_platform_condvar_wait_until(CV.ptr(), M.ptr(), deadline) == 1 {
                timed_out = true;
                break;
            }
        }
        if RELEASED.load(Ordering::SeqCst) && !timed_out {
            WOKEN.fetch_add(1, Ordering::SeqCst);
        }
        nros_platform_mutex_unlock(M.ptr());
    }
    ptr::null_mut()
}

extern "C" fn tick(_user: *mut c_void) {
    COUNT.fetch_add(1, Ordering::SeqCst);
}

type Report<'a> = &'a mut dyn FnMut(&str, Result<(), &str>);

fn threads() -> Result<(), &'static str> {
    COUNT.store(0, Ordering::SeqCst);
    if spawn(0, count_once) != 0 {
        return Err("task_init failed");
    }
    if join(0) != 0 {
        return Err("task_join failed");
    }
    match COUNT.load(Ordering::SeqCst) {
        1 => Ok(()),
        _ => Err("the task did not run exactly once before join returned"),
    }
}

fn mutex_rec() -> Result<(), &'static str> {
    // SAFETY: REC is static storage of the advertised size; every call below
    // follows init, and the mutex is dropped last.
    unsafe {
        if nros_platform_mutex_rec_init(REC.ptr()) != 0 {
            return Err("mutex_rec_init failed");
        }
        if nros_platform_mutex_rec_lock(REC.ptr()) != 0
            || nros_platform_mutex_rec_lock(REC.ptr()) != 0
        {
            return Err("the owner could not take it twice");
        }
        // Held twice here: another task must not get it.
        if spawn(0, try_rec_lock) != 0 || join(0) != 0 {
            return Err("could not run the contending task");
        }
        if TRY_LOCK_RET.load(Ordering::SeqCst) == 0 {
            return Err("another task took it while the owner held it");
        }
        // Released once: still held.
        nros_platform_mutex_rec_unlock(REC.ptr());
        if spawn(0, try_rec_lock) != 0 || join(0) != 0 {
            return Err("could not run the contending task");
        }
        if TRY_LOCK_RET.load(Ordering::SeqCst) == 0 {
            return Err("one unlock of two released it");
        }
        // Released twice: free.
        nros_platform_mutex_rec_unlock(REC.ptr());
        if spawn(0, try_rec_lock) != 0 || join(0) != 0 {
            return Err("could not run the contending task");
        }
        if TRY_LOCK_RET.load(Ordering::SeqCst) != 0 {
            return Err("still held after as many unlocks as locks");
        }
        nros_platform_mutex_rec_drop(REC.ptr());
    }
    Ok(())
}

fn condvar_init() -> Result<(), &'static str> {
    // SAFETY: static storage of the advertised sizes.
    unsafe {
        if nros_platform_mutex_init(M.ptr()) != 0 || nros_platform_condvar_init(CV.ptr()) != 0 {
            return Err("condvar_init or mutex_init failed");
        }
    }
    Ok(())
}

fn condvar_drop() {
    // SAFETY: both were initialised by `condvar_init`; nobody waits any more.
    unsafe {
        nros_platform_condvar_drop(CV.ptr());
        nros_platform_mutex_drop(M.ptr());
    }
}

/// A deadline already in the past times out (`1`) at once, without blocking.
fn condvar_past_deadline_times_out() -> Result<(), &'static str> {
    condvar_init()?;
    let start = now_ms();
    // SAFETY: initialised above; the mutex is held across the wait.
    let r = unsafe {
        nros_platform_mutex_lock(M.ptr());
        let r = nros_platform_condvar_wait_until(CV.ptr(), M.ptr(), start.saturating_sub(1));
        nros_platform_mutex_unlock(M.ptr());
        r
    };
    let took = now_ms() - start;
    condvar_drop();
    match r {
        1 if took < 50 => Ok(()),
        1 => Err("timed out, but blocked 50 ms or more first"),
        _ => Err("did not return 1 (timed out)"),
    }
}

/// A signal nobody waits for is not remembered: a later wait still times out,
/// and not before its deadline.
fn condvar_signal_without_waiter_is_lost() -> Result<(), &'static str> {
    condvar_init()?;
    // SAFETY: initialised above; the mutex is held across the wait.
    let (r, took) = unsafe {
        nros_platform_condvar_signal(CV.ptr());
        nros_platform_mutex_lock(M.ptr());
        let start = now_ms();
        let r = nros_platform_condvar_wait_until(CV.ptr(), M.ptr(), start + 100);
        let took = now_ms() - start;
        nros_platform_mutex_unlock(M.ptr());
        (r, took)
    };
    condvar_drop();
    match r {
        1 if took >= 100 => Ok(()),
        1 => Err("timed out before its deadline"),
        _ => Err("a wait after an unheard signal returned without timing out"),
    }
}

/// A broadcast wakes every waiter.
fn condvar_signal_all_wakes_3() -> Result<(), &'static str> {
    condvar_init()?;
    WAITING.store(0, Ordering::SeqCst);
    RELEASED.store(false, Ordering::SeqCst);
    WOKEN.store(0, Ordering::SeqCst);
    for slot in 0..WAITERS {
        if spawn(slot, waiter) != 0 {
            return Err("could not spawn the waiter tasks");
        }
    }
    let deadline = now_ms() + 2_000;
    while WAITING.load(Ordering::SeqCst) < WAITERS as u32 && now_ms() < deadline {
        sleep_ms(5);
    }
    // SAFETY: initialised above. Taking the mutex means every counted waiter is
    // inside its wait (it holds the mutex until the wait releases it).
    unsafe {
        nros_platform_mutex_lock(M.ptr());
        RELEASED.store(true, Ordering::SeqCst);
        nros_platform_condvar_signal_all(CV.ptr());
        nros_platform_mutex_unlock(M.ptr());
    }
    for slot in 0..WAITERS {
        join(slot);
    }
    condvar_drop();
    match WOKEN.load(Ordering::SeqCst) {
        3 => Ok(()),
        _ => Err("a broadcast did not wake all 3 waiters"),
    }
}

/// The clock never goes backwards and never jumps, sampled across a wrap of
/// the 32-bit tick count under it.
fn clock_monotonic_across_wrap(hooks: &Hooks) -> Result<(), &'static str> {
    let Some(raw_ticks) = hooks.raw_ticks else {
        return Err("the image supplies no raw tick count, so a wrap cannot be shown");
    };
    let raw_before = raw_ticks();
    // SAFETY: plain call into the board's clock.
    let first = unsafe { nros_platform_clock_ns() };
    let mut prev = first;
    // Bounded by samples too, so a stalled clock fails rather than hangs.
    let max_samples = 4 * WRAP_WINDOW_MS as usize / WRAP_SAMPLE_MS;
    let mut samples = 0;
    while prev - first < WRAP_WINDOW_MS * 1_000_000 {
        if samples == max_samples {
            return Err("the clock stalled");
        }
        samples += 1;
        sleep_ms(WRAP_SAMPLE_MS);
        // SAFETY: as above.
        let now = unsafe { nros_platform_clock_ns() };
        if now < prev {
            return Err("the clock went backwards");
        }
        // A sleep of 10 ms reading as a second or more is a jump.
        if now - prev >= 1_000_000_000 {
            return Err("the clock jumped forward by a second or more");
        }
        prev = now;
    }
    let raw_after = raw_ticks();
    // The window is far shorter than a full tick range, so the count is lower
    // after it exactly when it wrapped inside it.
    if raw_after >= raw_before {
        return Err("the tick count did not wrap inside the window (start it nearer 2^32)");
    }
    Ok(())
}

/// Exhausting the heap returns NULL -- never an abort -- and the heap is whole
/// again once everything is freed.
fn alloc_exhaustion_returns_null() -> Result<(), &'static str> {
    const BLOCK: usize = 4096;
    const MAX_BLOCKS: usize = 1024;
    static BLOCKS: [core::sync::atomic::AtomicPtr<c_void>; MAX_BLOCKS] =
        [const { core::sync::atomic::AtomicPtr::new(ptr::null_mut()) }; MAX_BLOCKS];
    // SAFETY: plain calls into the allocator; every block taken is freed below.
    unsafe {
        if !nros_platform_alloc(usize::MAX / 2).is_null() {
            return Err("an impossible request returned a block");
        }
        let before = nros_platform_heap_used_bytes();
        let mut taken = 0;
        while taken < MAX_BLOCKS {
            let p = nros_platform_alloc(BLOCK);
            if p.is_null() {
                break;
            }
            BLOCKS[taken].store(p, Ordering::Relaxed);
            taken += 1;
        }
        for b in BLOCKS.iter().take(taken) {
            nros_platform_dealloc(b.swap(ptr::null_mut(), Ordering::Relaxed));
        }
        if taken == MAX_BLOCKS {
            return Err("4 MiB of blocks never ran the heap out");
        }
        if taken == 0 {
            return Err("not one block could be allocated");
        }
        if nros_platform_heap_used_bytes() != before {
            return Err("freeing every block did not return the heap to where it was");
        }
        let p = nros_platform_alloc(BLOCK);
        if p.is_null() {
            return Err("the heap stayed exhausted after everything was freed");
        }
        nros_platform_dealloc(p);
    }
    Ok(())
}

/// A hundred tasks created and joined leave the heap where it was.
fn create_join_100_no_leak() -> Result<(), &'static str> {
    COUNT.store(0, Ordering::SeqCst);
    // SAFETY: plain call into the allocator.
    let before = unsafe { nros_platform_heap_used_bytes() };
    for _ in 0..100 {
        if spawn(0, count_once) != 0 {
            return Err("task_init failed before 100 tasks");
        }
        if join(0) != 0 {
            return Err("task_join failed before 100 tasks");
        }
    }
    if COUNT.load(Ordering::SeqCst) != 100 {
        return Err("not every task ran");
    }
    // SAFETY: as above.
    if unsafe { nros_platform_heap_used_bytes() } != before {
        return Err("the heap grew across 100 create/join cycles");
    }
    Ok(())
}

/// A one-shot fires once; a periodic fires at its period and stops when
/// destroyed.
fn timers() -> Result<(), &'static str> {
    COUNT.store(0, Ordering::SeqCst);
    // SAFETY: `tick` touches only an atomic; the handles are destroyed below.
    unsafe {
        let h = nros_platform_timer_create_oneshot(20_000, tick, ptr::null_mut());
        if h.is_null() {
            return Err("timer_create_oneshot failed");
        }
        sleep_ms(100);
        nros_platform_timer_destroy(h);
        if COUNT.load(Ordering::SeqCst) != 1 {
            return Err("a one-shot did not fire exactly once");
        }
        COUNT.store(0, Ordering::SeqCst);
        let h = nros_platform_timer_create_periodic(10_000, tick, ptr::null_mut());
        if h.is_null() {
            return Err("timer_create_periodic failed");
        }
        sleep_ms(105);
        nros_platform_timer_destroy(h);
        let fired = COUNT.load(Ordering::SeqCst);
        if !(8..=12).contains(&fired) {
            return Err("a 10 ms periodic did not fire about 10 times in 105 ms");
        }
        sleep_ms(50);
        if COUNT.load(Ordering::SeqCst) != fired {
            return Err("a periodic kept firing after it was destroyed");
        }
    }
    Ok(())
}

/// Run every check in [`CHECKS`] order, calling `report(name, result)` as
/// each one finishes (so a check that hangs leaves the earlier lines on the
/// console), and return whether all passed.
pub fn run(report: Report<'_>, hooks: &Hooks) -> bool {
    let mut all = true;
    let mut one = |name: &str, r: Result<(), &str>| {
        all &= r.is_ok();
        report(name, r);
    };
    one(CHECKS[0], threads());
    one(CHECKS[1], mutex_rec());
    one(CHECKS[2], condvar_past_deadline_times_out());
    one(CHECKS[3], condvar_signal_without_waiter_is_lost());
    one(CHECKS[4], condvar_signal_all_wakes_3());
    one(CHECKS[5], clock_monotonic_across_wrap(hooks));
    one(CHECKS[6], alloc_exhaustion_returns_null());
    one(CHECKS[7], create_join_100_no_leak());
    one(CHECKS[8], timers());
    all
}
