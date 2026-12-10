// #6077: the C++ level runner's open calls refuse an executor lock that
// cannot open per-callback windows.

//! A second level is a second thread on the core's one executor, so it needs
//! the executor lock AND the thread identity that lets a pass release the lock
//! around each callback. Without the identity a pass holds the lock across
//! every callback it runs, and a more urgent level waits a whole pass rather
//! than one critical section. `nros_cpp_scheduler_open` (more than one level)
//! and `nros_cpp_level_open` refuse it, over the stub backend of
//! `tests_wait_lock`.

extern crate std;

use std::{boxed::Box, format, vec};

use core::ffi::c_void;

use crate::{
    nros_cpp_executor_set_lock, nros_cpp_executor_set_thread_id, nros_cpp_init_rmw,
    nros_cpp_level_open, nros_cpp_scheduler_backing_size, nros_cpp_scheduler_open,
    tests_wait_lock::{LOCK, VTABLE, lock_give, lock_take, thread_id},
};

const STUB: &str = "cpp_level_lock_stub";

/// A fresh executor over the stub backend.
fn executor(name: &core::ffi::CStr) -> *mut c_void {
    let c_name = format!("{STUB}\0");
    // SAFETY: a NUL-terminated name and a vtable that lives for the process.
    // Registering the same name again is harmless for these tests.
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
    handle
}

/// Backing for a scheduler of `n` levels, leaked for the process.
fn backing(n: u8) -> (*mut c_void, usize) {
    let bytes = nros_cpp_scheduler_backing_size(n);
    let words: &'static mut [u64] = Box::leak(vec![0u64; bytes.div_ceil(8)].into_boxed_slice());
    (words.as_mut_ptr().cast(), bytes)
}

fn install_lock(handle: *mut c_void) {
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
}

fn open(handle: *mut c_void, n: u8) -> *mut c_void {
    let (b, bytes) = backing(n);
    // SAFETY: a live executor and `bytes` writable bytes that outlive it.
    unsafe { nros_cpp_scheduler_open(0, n, handle, b, bytes) }
}

#[test]
fn a_scheduler_of_two_levels_refuses_an_executor_with_no_lock() {
    let h = executor(c"level_lock_none");
    assert!(open(h, 2).is_null(), "two levels and no lock: refused");
}

#[test]
fn a_scheduler_of_two_levels_refuses_a_lock_without_thread_identity() {
    let h = executor(c"level_lock_no_id");
    install_lock(h);
    assert!(open(h, 2).is_null(), "a lock with no identity: refused");
    // One level is one thread: it needs no lock, so nothing is refused.
    let one = executor(c"level_lock_one");
    assert!(!open(one, 1).is_null(), "one level opens with no lock");
}

#[test]
fn a_lock_with_thread_identity_opens_and_a_level_that_loses_it_is_refused() {
    let h = executor(c"level_lock_ok");
    install_lock(h);
    // SAFETY: the lock is installed; no second thread yet.
    let ret = unsafe { nros_cpp_executor_set_thread_id(h, thread_id) };
    assert_eq!(ret, crate::NROS_CPP_RET_OK, "set_thread_id");
    let sched = open(h, 2);
    assert!(!sched.is_null(), "lock and identity: the scheduler opens");
    // SAFETY: a scheduler handle from `nros_cpp_scheduler_open`.
    assert_eq!(
        unsafe { nros_cpp_level_open(sched, 1, core::ptr::null(), 0) },
        crate::NROS_CPP_RET_OK,
        "a worker level opens"
    );

    // Reinstalling the lock without the identity, then opening another level:
    // the backstop at `nros_cpp_level_open` refuses, and the seat stays free.
    let h2 = executor(c"level_lock_lost");
    install_lock(h2);
    // SAFETY: as above.
    assert_eq!(unsafe { nros_cpp_executor_set_thread_id(h2, thread_id) }, 0);
    let sched2 = open(h2, 3);
    assert!(!sched2.is_null());
    install_lock(h2);
    // SAFETY: as above.
    assert_eq!(
        unsafe { nros_cpp_level_open(sched2, 1, core::ptr::null(), 0) },
        crate::NROS_CPP_RET_BAD_SEQUENCE,
        "a lock without identity: the level is refused"
    );
    // SAFETY: as above.
    assert_eq!(unsafe { nros_cpp_executor_set_thread_id(h2, thread_id) }, 0);
    // SAFETY: as above.
    assert_eq!(
        unsafe { nros_cpp_level_open(sched2, 1, core::ptr::null(), 0) },
        crate::NROS_CPP_RET_OK,
        "the refused open left the seat free"
    );
}
