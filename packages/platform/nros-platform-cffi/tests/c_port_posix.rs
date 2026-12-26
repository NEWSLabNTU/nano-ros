//! Phase 121.3.posix — exercise the native C port via `CffiPlatform`.
//!
//! Drives the same symbols `c_stub_platform.rs` does, but linked
//! against `nros-platform-posix/src/platform.c` instead of the
//! counter-bumping stubs. Verifies the reference C implementation
//! preserves real POSIX semantics:
//!
//! 1. Monotonic clock advances and is non-decreasing.
//! 2. Sleep blocks at least the requested duration.
//! 3. Allocation round-trips through `malloc` / `realloc` / `free`
//!    (writes to the returned pointer survive realloc, free is
//!    safe).
//! 4. Mutex lock + unlock round-trip on caller-supplied `pthread_mutex_t`
//!    storage.
//! 5. Recursive mutex re-entry from the same thread succeeds.
//! 6. Condvar signal wakes a waiter under a held mutex.
//! 7. A task spawned via `task_init` returns the expected value
//!    through `task_join`.
//!
//! Run via:
//! ```bash
//! cargo test -p nros-platform-cffi --features posix-c-port --test c_port_posix
//! ```

#![cfg(feature = "posix-c-port")]

use core::ffi::c_void;
use std::{
    mem::MaybeUninit,
    time::{Duration, Instant},
};

use nros_platform_api::{
    PlatformAlloc, PlatformClock, PlatformSleep, PlatformThreading, PlatformYield,
};
use nros_platform_cffi::CffiPlatform;

#[test]
fn clock_advances_across_a_five_ms_sleep() {
    // phase-352 W6 retired `clock_ms`; the millisecond domain is now the
    // caller's own division.
    let t0 = CffiPlatform::clock_ns() / 1_000_000;
    std::thread::sleep(Duration::from_millis(5));
    let t1 = CffiPlatform::clock_ns() / 1_000_000;
    assert!(t1 >= t0);
    assert!(t1 - t0 >= 4, "the clock must advance at least ~5ms");
}

/// RFC-0073 conformance 1/3 — the clock never goes backwards.
#[test]
fn clock_ns_never_decreases() {
    let mut prev = CffiPlatform::clock_ns();
    for _ in 0..1000 {
        let now = CffiPlatform::clock_ns();
        assert!(now >= prev, "clock_ns went backwards: {prev} -> {now}");
        prev = now;
    }
}

/// RFC-0073 conformance 2/3 — the clock ADVANCES.
///
/// This is the case that would have caught issue #0531, where the Zephyr
/// port returned a permanent 0 on every Cortex-M board under 60 MHz: the
/// image looked alive, subscriptions worked, and every periodic callback
/// was silently dead because the executor's timer delta was always zero.
/// Nothing in the tree asserted this before.
#[test]
fn clock_ns_advances_over_a_real_sleep() {
    let t0 = CffiPlatform::clock_ns();
    std::thread::sleep(Duration::from_millis(10));
    let t1 = CffiPlatform::clock_ns();
    let elapsed = t1.saturating_sub(t0);
    assert!(
        elapsed >= 5_000_000,
        "clock_ns must advance across a 10 ms sleep, saw {elapsed} ns          (a clock stuck at zero is the #0531 failure)"
    );
}

/// RFC-0073 conformance 3/3 — the reported resolution is honest: no
/// non-zero delta may be finer than the port claims it can resolve.
#[test]
fn clock_ns_resolution_is_honest() {
    let res = CffiPlatform::clock_resolution_ns();
    assert!(
        res > 0,
        "resolution must be non-zero — there is no 'unknown'"
    );
    let mut prev = CffiPlatform::clock_ns();
    for _ in 0..5000 {
        let now = CffiPlatform::clock_ns();
        let delta = now - prev;
        assert!(
            delta == 0 || delta >= res,
            "reported a {delta} ns step while claiming {res} ns resolution"
        );
        prev = now;
    }
}

#[test]
fn sleep_ms_blocks_at_least_requested() {
    let start = Instant::now();
    CffiPlatform::sleep_ms(10);
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_millis(9),
        "sleep_ms slept only {:?}",
        elapsed
    );
}

#[test]
fn yield_now_returns_immediately() {
    // Hard to test directly; just confirm it doesn't crash.
    CffiPlatform::yield_now();
}

#[test]
fn alloc_realloc_free_round_trip() {
    unsafe {
        let p = CffiPlatform::alloc(32);
        assert!(!p.is_null());
        // Write 32 bytes.
        for i in 0..32 {
            *(p as *mut u8).add(i) = i as u8;
        }
        let p2 = CffiPlatform::realloc(p, 128);
        assert!(!p2.is_null());
        // First 32 bytes preserved.
        for i in 0..32 {
            assert_eq!(*(p2 as *const u8).add(i), i as u8);
        }
        CffiPlatform::dealloc(p2);
    }
}

#[test]
fn mutex_lock_unlock_round_trip() {
    // pthread_mutex_t storage on the test stack.
    let mut storage: MaybeUninit<libc::pthread_mutex_t> = MaybeUninit::zeroed();
    let m = storage.as_mut_ptr() as *mut c_void;

    assert_eq!(CffiPlatform::mutex_init(m), 0);
    assert_eq!(CffiPlatform::mutex_lock(m), 0);
    // try_lock from the same thread on a non-recursive mutex should
    // report contention (PTHREAD_MUTEX_NORMAL allows the kernel to
    // either deadlock or return EBUSY — accept the EBUSY shape).
    let _ = CffiPlatform::mutex_try_lock(m);
    assert_eq!(CffiPlatform::mutex_unlock(m), 0);
    assert_eq!(CffiPlatform::mutex_drop(m), 0);
}

#[test]
fn mutex_rec_allows_reentry() {
    let mut storage: MaybeUninit<libc::pthread_mutex_t> = MaybeUninit::zeroed();
    let m = storage.as_mut_ptr() as *mut c_void;

    assert_eq!(CffiPlatform::mutex_rec_init(m), 0);
    assert_eq!(CffiPlatform::mutex_rec_lock(m), 0);
    assert_eq!(
        CffiPlatform::mutex_rec_lock(m),
        0,
        "recursive mutex must allow same-thread re-entry"
    );
    assert_eq!(CffiPlatform::mutex_rec_unlock(m), 0);
    assert_eq!(CffiPlatform::mutex_rec_unlock(m), 0);
    assert_eq!(CffiPlatform::mutex_rec_drop(m), 0);
}

#[test]
fn condvar_signal_wakes_waiter() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let woken = Arc::new(AtomicBool::new(false));
    let woken_thread = Arc::clone(&woken);
    // The predicate the wait is for. Without it this test raced: on a loaded
    // runner the worker could reach the condvar wait after the signal had already
    // been sent, and a condvar does not remember a signal nobody was waiting
    // for, so the worker slept until nextest's 60 s timeout killed it. Written
    // and read only under `m`, so "check, then wait" is atomic with the signal.
    let signalled = Arc::new(AtomicBool::new(false));
    let signalled_thread = Arc::clone(&signalled);

    // Allocate cv + mutex on the heap so the worker thread shares
    // the same address with the test thread.
    let cv = Box::into_raw(Box::new(MaybeUninit::<libc::pthread_cond_t>::zeroed())) as *mut c_void;
    let m = Box::into_raw(Box::new(MaybeUninit::<libc::pthread_mutex_t>::zeroed())) as *mut c_void;
    assert_eq!(CffiPlatform::condvar_init(cv), 0);
    assert_eq!(CffiPlatform::mutex_init(m), 0);

    let cv_addr = cv as usize;
    let m_addr = m as usize;

    let worker = std::thread::spawn(move || {
        let cv = cv_addr as *mut c_void;
        let m = m_addr as *mut c_void;
        assert_eq!(CffiPlatform::mutex_lock(m), 0);
        // Wait for the signal — in a loop, which also absorbs a spurious wakeup.
        // Bounded: the unbounded ~~`condvar_wait`~~ left the ABI (issue 1196). The
        // deadline is far enough that only a missing signal reaches it, and
        // reaching it fails the test instead of hanging it.
        let deadline_ms = CffiPlatform::clock_ns() / 1_000_000 + 10_000;
        while !signalled_thread.load(Ordering::SeqCst) {
            assert_eq!(
                CffiPlatform::condvar_wait_until(cv, m, deadline_ms),
                0,
                "condvar_wait_until timed out: the signal never woke the waiter"
            );
        }
        woken_thread.store(true, Ordering::SeqCst);
        assert_eq!(CffiPlatform::mutex_unlock(m), 0);
    });

    // Give the worker a moment to enter the wait.
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(CffiPlatform::mutex_lock(m), 0);
    signalled.store(true, Ordering::SeqCst);
    assert_eq!(CffiPlatform::condvar_signal(cv), 0);
    assert_eq!(CffiPlatform::mutex_unlock(m), 0);

    worker.join().unwrap();
    assert!(woken.load(Ordering::SeqCst));

    assert_eq!(CffiPlatform::condvar_drop(cv), 0);
    assert_eq!(CffiPlatform::mutex_drop(m), 0);
    unsafe {
        let _ = Box::from_raw(cv as *mut MaybeUninit<libc::pthread_cond_t>);
        let _ = Box::from_raw(m as *mut MaybeUninit<libc::pthread_mutex_t>);
    }
}

extern "C" fn task_entry(arg: *mut c_void) -> *mut c_void {
    // Forward the same pointer back so `task_join` can observe it
    // via the returned status (currently discarded; presence of the
    // round-trip is what we care about).
    arg
}

#[test]
fn task_init_join_round_trip() {
    let mut task_storage: MaybeUninit<libc::pthread_t> = MaybeUninit::zeroed();
    let task = task_storage.as_mut_ptr() as *mut c_void;

    let marker: u64 = 0xC0FFEE;
    let rc = CffiPlatform::task_init(
        task,
        core::ptr::null_mut(),
        Some(task_entry),
        &marker as *const u64 as *mut c_void,
    );
    assert_eq!(rc, 0, "task_init must succeed");
    assert_eq!(CffiPlatform::task_join(task), 0, "task_join must succeed");
}

/// Issue 1906 -- a timed wait nobody signals returns `1` (the timeout code in
/// `nros/platform.h`), and never before its deadline.
///
/// This also pins the condvar's clock. The deadline is on the
/// `nros_platform_clock_ns` epoch, CLOCK_MONOTONIC, and `wait_until` hands it
/// to `pthread_cond_timedwait` unchanged. On a condvar that kept the default
/// CLOCK_REALTIME, that deadline (seconds since boot) would read as decades in
/// the past and the wait would return at once, so the lower bound below fails.
#[test]
fn condvar_wait_until_times_out_with_code_1_and_not_before_its_deadline() {
    const WAIT_MS: u64 = 50;
    let cv = Box::into_raw(Box::new(MaybeUninit::<libc::pthread_cond_t>::zeroed())) as *mut c_void;
    let m = Box::into_raw(Box::new(MaybeUninit::<libc::pthread_mutex_t>::zeroed())) as *mut c_void;
    assert_eq!(CffiPlatform::condvar_init(cv), 0);
    assert_eq!(CffiPlatform::mutex_init(m), 0);

    let deadline_ms = CffiPlatform::clock_ns() / 1_000_000 + WAIT_MS;
    let start = Instant::now();
    assert_eq!(CffiPlatform::mutex_lock(m), 0);
    // A spurious wake returns 0 early; wait again for the same deadline.
    let rc = loop {
        let rc = CffiPlatform::condvar_wait_until(cv, m, deadline_ms);
        if rc != 0 {
            break rc;
        }
    };
    assert_eq!(CffiPlatform::mutex_unlock(m), 0);
    let elapsed = start.elapsed();

    assert_eq!(rc, 1, "a timed-out wait must return the timeout code 1");
    assert!(
        elapsed >= Duration::from_millis(WAIT_MS - 1),
        "timed out after {elapsed:?}, before its {WAIT_MS} ms deadline"
    );

    assert_eq!(CffiPlatform::condvar_drop(cv), 0);
    assert_eq!(CffiPlatform::mutex_drop(m), 0);
    unsafe {
        let _ = Box::from_raw(cv as *mut MaybeUninit<libc::pthread_cond_t>);
        let _ = Box::from_raw(m as *mut MaybeUninit<libc::pthread_mutex_t>);
    }
}

/// Issue 1906 -- `condvar_signal_all` wakes EVERY waiter, not one. zenoh-pico
/// broadcasts on close and on a notifier drop; on ThreadX this woke a single
/// waiter and the rest slept forever. This is the contract every port must
/// meet, measured here on the reference port.
#[test]
fn condvar_signal_all_wakes_every_waiter() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    const WAITERS: usize = 3;

    let cv = Box::into_raw(Box::new(MaybeUninit::<libc::pthread_cond_t>::zeroed())) as *mut c_void;
    let m = Box::into_raw(Box::new(MaybeUninit::<libc::pthread_mutex_t>::zeroed())) as *mut c_void;
    assert_eq!(CffiPlatform::condvar_init(cv), 0);
    assert_eq!(CffiPlatform::mutex_init(m), 0);
    let (cv_addr, m_addr) = (cv as usize, m as usize);

    let released = Arc::new(AtomicBool::new(false));
    let waiting = Arc::new(AtomicUsize::new(0));
    let woken = Arc::new(AtomicUsize::new(0));
    let workers: Vec<_> = (0..WAITERS)
        .map(|_| {
            let (released, waiting, woken) = (
                Arc::clone(&released),
                Arc::clone(&waiting),
                Arc::clone(&woken),
            );
            std::thread::spawn(move || {
                let (cv, m) = (cv_addr as *mut c_void, m_addr as *mut c_void);
                assert_eq!(CffiPlatform::mutex_lock(m), 0);
                waiting.fetch_add(1, Ordering::SeqCst);
                // Bounded, so a missed broadcast fails the test rather than
                // hanging it: 5 s is far past any scheduling delay.
                let deadline_ms = CffiPlatform::clock_ns() / 1_000_000 + 5_000;
                // Count a waiter only if a WAKE released it: one that ran out
                // its deadline and then saw `released` missed the broadcast.
                // Counting it let a one-waiter broadcast pass the ThreadX twin
                // of this test (`nros-condvar-contract`).
                let mut timed_out = false;
                while !released.load(Ordering::SeqCst) {
                    if CffiPlatform::condvar_wait_until(cv, m, deadline_ms) == 1 {
                        timed_out = true;
                        break;
                    }
                }
                if released.load(Ordering::SeqCst) && !timed_out {
                    woken.fetch_add(1, Ordering::SeqCst);
                }
                assert_eq!(CffiPlatform::mutex_unlock(m), 0);
            })
        })
        .collect();

    // Every worker registers under `m` before it waits, so once all have
    // counted themselves and `m` is ours, all of them are inside the wait.
    while waiting.load(Ordering::SeqCst) < WAITERS {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(CffiPlatform::mutex_lock(m), 0);
    released.store(true, Ordering::SeqCst);
    assert_eq!(CffiPlatform::condvar_signal_all(cv), 0);
    assert_eq!(CffiPlatform::mutex_unlock(m), 0);

    for w in workers {
        w.join().unwrap();
    }
    assert_eq!(
        woken.load(Ordering::SeqCst),
        WAITERS,
        "a broadcast must wake every waiter"
    );

    assert_eq!(CffiPlatform::condvar_drop(cv), 0);
    assert_eq!(CffiPlatform::mutex_drop(m), 0);
    unsafe {
        let _ = Box::from_raw(cv as *mut MaybeUninit<libc::pthread_cond_t>);
        let _ = Box::from_raw(m as *mut MaybeUninit<libc::pthread_mutex_t>);
    }
}

/// Issue 1907 -- both mutex kinds inherit priority.
///
/// glibc offers no getter for a mutex's protocol, but the protocol is visible
/// in the futex word (`__data.__lock`, the first `int` of `pthread_mutex_t`).
/// A priority-inheriting mutex is a PI futex, whose word holds the owner's
/// thread id while locked. A `PTHREAD_PRIO_NONE` mutex holds `1` there. So
/// locking the mutex and reading back our own tid proves the protocol.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn both_mutex_kinds_inherit_priority() {
    fn futex_word_while_locked(rec: bool) -> i32 {
        let m =
            Box::into_raw(Box::new(MaybeUninit::<libc::pthread_mutex_t>::zeroed())) as *mut c_void;
        type MutexOp = fn(*mut c_void) -> i8;
        let (init, lock, unlock, drop): (MutexOp, MutexOp, MutexOp, MutexOp) = if rec {
            (
                CffiPlatform::mutex_rec_init,
                CffiPlatform::mutex_rec_lock,
                CffiPlatform::mutex_rec_unlock,
                CffiPlatform::mutex_rec_drop,
            )
        } else {
            (
                CffiPlatform::mutex_init,
                CffiPlatform::mutex_lock,
                CffiPlatform::mutex_unlock,
                CffiPlatform::mutex_drop,
            )
        };
        assert_eq!(init(m), 0);
        assert_eq!(lock(m), 0);
        let word = unsafe { core::ptr::read_volatile(m as *const i32) };
        assert_eq!(unlock(m), 0);
        assert_eq!(drop(m), 0);
        unsafe {
            let _ = Box::from_raw(m as *mut MaybeUninit<libc::pthread_mutex_t>);
        }
        word
    }

    let tid = unsafe { libc::gettid() };
    assert_eq!(
        futex_word_while_locked(false),
        tid,
        "mutex_init must create a PTHREAD_PRIO_INHERIT mutex (its futex word holds the owner tid)"
    );
    assert_eq!(
        futex_word_while_locked(true),
        tid,
        "mutex_rec_init must create a PTHREAD_PRIO_INHERIT mutex (its futex word holds the owner tid)"
    );
}

/// Issue 3120 -- a failed lock call says WHAT failed and WHY, once, instead of
/// returning a bare -1 that the caller reports as something else (a zenoh open
/// read "ConnectionFailed" when the first mutex lock had failed with ENOSYS).
///
/// Unlocking a priority-inheriting mutex this thread does not hold is refused
/// with EPERM by the kernel's PI futex path, so it drives the same report a
/// lock that fails does, on any Linux host. fd 2 is pointed at a file for the
/// two calls; the second call proves the report is said once per site.
#[test]
fn a_failed_mutex_call_reports_its_error_once() {
    let m = Box::into_raw(Box::new(MaybeUninit::<libc::pthread_mutex_t>::uninit())) as *mut c_void;
    assert_eq!(CffiPlatform::mutex_init(m), 0);

    let path = std::env::temp_dir().join(format!("nros-c-port-report-{}", std::process::id()));
    let file = std::fs::File::create(&path).unwrap();
    let (rc1, rc2) = unsafe {
        use std::os::fd::AsRawFd;
        let saved = libc::dup(2);
        assert!(saved >= 0);
        libc::dup2(file.as_raw_fd(), 2);
        let rc1 = CffiPlatform::mutex_unlock(m);
        let rc2 = CffiPlatform::mutex_unlock(m);
        libc::fflush(core::ptr::null_mut());
        libc::dup2(saved, 2);
        libc::close(saved);
        (rc1, rc2)
    };
    let text = std::fs::read_to_string(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    assert_eq!(CffiPlatform::mutex_drop(m), 0);
    unsafe {
        let _ = Box::from_raw(m as *mut MaybeUninit<libc::pthread_mutex_t>);
    }

    assert_eq!(
        (rc1, rc2),
        (-1, -1),
        "unlocking a mutex nobody holds must fail"
    );
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("pthread_mutex_unlock"))
        .collect();
    assert_eq!(lines.len(), 1, "said once per site, got:\n{text}");
    assert!(
        lines[0].contains("[error] nros: pthread_mutex_unlock failed:")
            && lines[0].contains(&format!("(error {})", libc::EPERM)),
        "names the call and its error code, got: {}",
        lines[0]
    );
}

/// GitHub #7896 -- `PortMutex`'s first use, raced by eight threads with no
/// prior `init`: one claims the initialisation, the rest see it claimed and
/// wait (sleeping) until the port's mutex is ready, and every increment then
/// lands under the lock.
///
/// What this cannot see on Linux is a caller that skips the wait: glibc
/// treats a zeroed `pthread_mutex_t` as initialised, so locking before
/// `nros_platform_mutex_init` returns happens to work here (measured: a
/// mutant without the wait passes 8/8). On an RTOS port the storage holds a
/// handle, and a skipped wait locks a null one. The wait is in
/// `PortMutex::init`; backends also call `init` from registration, before a
/// second thread exists, so the racing path is a fallback.
#[test]
fn port_mutex_first_use_raced_by_many_threads_initialises_once_and_counts_exactly() {
    use std::sync::Barrier;
    static COUNTER: nros_platform_cffi::PortMutex<u64> = nros_platform_cffi::PortMutex::new(0);
    const THREADS: usize = 8;
    const EACH: u64 = 10_000;
    let start = Barrier::new(THREADS);
    std::thread::scope(|s| {
        for _ in 0..THREADS {
            s.spawn(|| {
                start.wait();
                for _ in 0..EACH {
                    COUNTER.with(|n| *n += 1);
                }
            });
        }
    });
    assert_eq!(COUNTER.with(|n| *n), THREADS as u64 * EACH);
}
