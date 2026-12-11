// #5771 -- the in-callback refusal (RFC-0108 D9) on a multi-level image.

//! A C or C++ image with more than one level runs every level's band pass on
//! one executor, under the lock the runner installs with its thread identity
//! (`nros_cpp_executor_set_lock` + `nros_cpp_executor_set_thread_id`, the
//! calls `nros_board_native_run_levels_in` makes). A band pass sets no
//! `in_dispatch` flag, so the refusal now asks the executor, per thread and
//! under its lock, whether the caller is inside one of its callbacks.
//!
//! Over the stub backend of `tests_wait_lock`:
//! - a callback on a level thread is refused by the C call
//!   (`rclc_executor_wait_for_publishers`) and the C++ one
//!   (`nros_cpp_spin_once`), with the header flag clear while it runs;
//! - another thread, in no callback, making the same C call during that
//!   callback is not refused;
//! - an owned pass (`rclc_executor_spin_some`, through `spin_once_raw`),
//!   which opens no window even with thread identity, still refuses its own
//!   callback: through the flag it sets.

extern crate std;

use std::{
    boxed::Box,
    format,
    time::{Duration, Instant},
    vec,
};

use core::{
    ffi::c_void,
    sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, Ordering},
};

use crate::{
    CppContext, nros_cpp_executor_set_lock, nros_cpp_executor_set_thread_id, nros_cpp_init_rmw,
    nros_cpp_level_open, nros_cpp_level_spin_once, nros_cpp_scheduler_backing_size,
    nros_cpp_scheduler_open, nros_cpp_scheduler_set_registering_level, nros_cpp_spin_once,
    tests_wait_lock::{LOCK, VTABLE, lock_give, lock_take, thread_id},
    timer::nros_cpp_timer_create,
};

const STUB: &str = "cpp_in_callback_refusal_stub";
const UNSET: i32 = i32::MIN;

/// A fresh executor over the stub backend, with the runner's lock and thread
/// identity installed.
fn locked_executor(name: &core::ffi::CStr) -> *mut c_void {
    let c_name = format!("{STUB}\0");
    // SAFETY: a NUL-terminated name and a vtable that lives for the process.
    let _ = unsafe { nros_rmw_cffi::nros_rmw_cffi_register_named(c_name.as_ptr().cast(), &VTABLE) };
    let storage: &'static mut [u64] =
        Box::leak(vec![0u64; crate::CPP_EXECUTOR_OPAQUE_U64S].into_boxed_slice());
    let handle = storage.as_mut_ptr().cast::<c_void>();
    // SAFETY: NUL-terminated strings; `storage` is the documented size.
    let ret = unsafe {
        nros_cpp_init_rmw(
            c_name.as_ptr().cast(),
            c"stub/0".as_ptr(),
            0,
            name.as_ptr(),
            c"/".as_ptr(),
            handle,
        )
    };
    assert_eq!(
        ret,
        crate::NROS_CPP_RET_OK,
        "nros_cpp_init_rmw over the stub"
    );
    // SAFETY: a static lock that outlives the executor; no second thread yet.
    let ret = unsafe {
        nros_cpp_executor_set_lock(
            handle,
            lock_take,
            lock_give,
            core::ptr::addr_of!(LOCK) as *mut c_void,
        )
    };
    assert_eq!(ret, crate::NROS_CPP_RET_OK, "set_lock");
    // SAFETY: the lock is installed; no second thread yet.
    let ret = unsafe { nros_cpp_executor_set_thread_id(handle, thread_id) };
    assert_eq!(ret, crate::NROS_CPP_RET_OK, "set_thread_id");
    handle
}

/// The `rclc_executor_t` header the context embeds: the one a C component of
/// this image registers on.
fn c_header(handle: *mut c_void) -> *mut nros_c::rclc_executor_t {
    // SAFETY: `handle` is a live context (the tag was proven at init).
    unsafe { core::ptr::addr_of_mut!((*(handle as *mut CppContext)).c) }
}

/// The C call under test: it waits (spins the executor), so it is refused
/// from inside a callback. Outside one it passes the refusal and asks the
/// backend, and the stub has no graph query: UNSUPPORTED.
fn c_refusable_call(handle: *mut c_void) -> i32 {
    // SAFETY: an initialised header and a NUL-terminated topic.
    unsafe { nros_c::rclc_executor_wait_for_publishers(c_header(handle), c"/none".as_ptr(), 1, 0) }
}

fn timer(handle: *mut c_void, cb: unsafe extern "C" fn(*mut c_void)) {
    let mut id = 0usize;
    // SAFETY: a live context; the callback lives for the process.
    let ret = unsafe { nros_cpp_timer_create(handle, 1, Some(cb), core::ptr::null_mut(), &mut id) };
    assert_eq!(ret, 0, "timer");
}

/// A scheduler of two levels over `handle`, both levels open, and the
/// callbacks registered from now on level 1's, as a runner does before a
/// level's setup.
fn two_levels(handle: *mut c_void) -> *mut c_void {
    let bytes = nros_cpp_scheduler_backing_size(2);
    let words: &'static mut [u64] = Box::leak(vec![0u64; bytes.div_ceil(8)].into_boxed_slice());
    // SAFETY: a live executor and `bytes` writable bytes that outlive it.
    let sched = unsafe { nros_cpp_scheduler_open(0, 2, handle, words.as_mut_ptr().cast(), bytes) };
    assert!(!sched.is_null(), "lock and identity: the scheduler opens");
    for level in 0..2 {
        // SAFETY: a scheduler handle from `nros_cpp_scheduler_open`.
        let rc = unsafe { nros_cpp_level_open(sched, level, core::ptr::null(), 0) };
        assert!(
            rc == crate::NROS_CPP_RET_OK || rc == crate::NROS_CPP_RET_BAD_SEQUENCE,
            "level {level} open: {rc}"
        );
    }
    // SAFETY: as above.
    let rc = unsafe { nros_cpp_scheduler_set_registering_level(sched, 1) };
    assert_eq!(rc, crate::NROS_CPP_RET_OK, "set_registering_level");
    sched
}

/// Spin both levels' band passes on the calling thread until `done`.
fn spin_levels_until(sched: *mut c_void, done: &AtomicBool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done.load(Ordering::SeqCst) {
        assert!(
            Instant::now() < deadline,
            "the timer callback never ran on a level"
        );
        for level in 0..2 {
            // SAFETY: a live scheduler; this thread is the only spinner.
            let _ = unsafe { nros_cpp_level_spin_once(sched, level, 1) };
        }
    }
}

// ── case 1: a callback on a level thread is refused, with the flag clear ──

static BAND_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(core::ptr::null_mut());
static BAND_C: AtomicI32 = AtomicI32::new(UNSET);
static BAND_CPP: AtomicI32 = AtomicI32::new(UNSET);
static BAND_FLAG_SET: AtomicBool = AtomicBool::new(true);
static BAND_DONE: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn band_callback(_: *mut c_void) {
    if BAND_DONE.load(Ordering::SeqCst) {
        return;
    }
    let h = BAND_HANDLE.load(Ordering::SeqCst);
    // The band road must not pass through the flag: it is clear here.
    // SAFETY: a raw read of the header's own flag.
    let flag = unsafe { core::ptr::read(core::ptr::addr_of!((*c_header(h)).in_dispatch)) };
    BAND_FLAG_SET.store(flag, Ordering::SeqCst);
    BAND_C.store(c_refusable_call(h), Ordering::SeqCst);
    // SAFETY: a live context.
    BAND_CPP.store(unsafe { nros_cpp_spin_once(h, 0) }, Ordering::SeqCst);
    BAND_DONE.store(true, Ordering::SeqCst);
}

#[test]
fn a_callback_on_a_level_thread_is_refused_with_the_flag_clear() {
    let h = locked_executor(c"in_cb_band");
    BAND_HANDLE.store(h, Ordering::SeqCst);
    let sched = two_levels(h);
    timer(h, band_callback);
    {
        let sched = sched as usize;
        std::thread::spawn(move || spin_levels_until(sched as *mut c_void, &BAND_DONE))
    }
    .join()
    .unwrap();
    assert!(
        !BAND_FLAG_SET.load(Ordering::SeqCst),
        "a band pass sets no `in_dispatch`, so this case proves the per-thread answer"
    );
    assert_eq!(
        BAND_C.load(Ordering::SeqCst),
        nros_c::RCLC_RET_REENTRANT,
        "the C wait from a level-thread callback is refused"
    );
    assert_eq!(
        BAND_CPP.load(Ordering::SeqCst),
        crate::NROS_CPP_RET_REENTRANT,
        "the C++ spin from a level-thread callback is refused"
    );
}

// ── case 2: another thread, in no callback, is not refused meanwhile ──

static OTHER_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(core::ptr::null_mut());
static OTHER_IN_WINDOW: AtomicBool = AtomicBool::new(false);
static OTHER_RELEASE: AtomicBool = AtomicBool::new(false);
static OTHER_DONE: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn holding_callback(_: *mut c_void) {
    if OTHER_DONE.load(Ordering::SeqCst) {
        return;
    }
    OTHER_IN_WINDOW.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !OTHER_RELEASE.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    OTHER_DONE.store(true, Ordering::SeqCst);
}

#[test]
fn another_thread_in_no_callback_is_not_refused_during_one() {
    let h = locked_executor(c"in_cb_other");
    OTHER_HANDLE.store(h, Ordering::SeqCst);
    let sched = two_levels(h);
    timer(h, holding_callback);
    let sched = sched as usize;
    let level = std::thread::spawn(move || spin_levels_until(sched as *mut c_void, &OTHER_DONE));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !OTHER_IN_WINDOW.load(Ordering::SeqCst) {
        assert!(
            Instant::now() < deadline,
            "the timer callback never ran on a level"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    // The level thread is inside its callback's window now; this thread is not.
    let got = c_refusable_call(OTHER_HANDLE.load(Ordering::SeqCst));
    OTHER_RELEASE.store(true, Ordering::SeqCst);
    level.join().unwrap();
    assert_eq!(
        got,
        nros_c::RCL_RET_UNSUPPORTED,
        "a thread in no callback must not get RCLC_RET_REENTRANT: it passes the refusal \
         and reaches the backend, whose stub answers UNSUPPORTED"
    );
}

// ── case 3: an owned pass, which opens no window, refuses its own callback ──

static OWNED_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(core::ptr::null_mut());
static OWNED_C: AtomicI32 = AtomicI32::new(UNSET);

unsafe extern "C" fn owned_callback(_: *mut c_void) {
    if OWNED_C.load(Ordering::SeqCst) == UNSET {
        OWNED_C.store(
            c_refusable_call(OWNED_HANDLE.load(Ordering::SeqCst)),
            Ordering::SeqCst,
        );
    }
}

#[test]
fn an_owned_pass_with_thread_identity_still_refuses_its_own_callback() {
    let h = locked_executor(c"in_cb_owned");
    OWNED_HANDLE.store(h, Ordering::SeqCst);
    timer(h, owned_callback);
    let deadline = Instant::now() + Duration::from_secs(10);
    while OWNED_C.load(Ordering::SeqCst) == UNSET {
        assert!(Instant::now() < deadline, "the timer callback never ran");
        // SAFETY: the context's initialised header; the C spin is the owned
        // pass, which holds the lock across its callbacks and opens no window.
        let _ = unsafe { nros_c::rclc_executor_spin_some(c_header(h), 1_000_000) };
    }
    assert_eq!(
        OWNED_C.load(Ordering::SeqCst),
        nros_c::RCLC_RET_REENTRANT,
        "an owned pass's callback is refused (through the flag it sets)"
    );
}
