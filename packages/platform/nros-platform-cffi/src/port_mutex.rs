//! A static lock over the port's mutex (`nros_platform_mutex_*`).
//!
//! For state a backend or runtime crate keeps in one `static` and reaches from
//! more than one thread: two levels of a multi-level image, a level and an
//! application task. The port's mutex is priority-inheriting on every port
//! that has threads (a FreeRTOS mutex, Zephyr's `k_mutex`, ThreadX with
//! `TX_INHERIT`, POSIX with `PTHREAD_PRIO_INHERIT`, ChibiOS's `chMtxObjectInit` mutex; NuttX
//! with `CONFIG_PRIORITY_INHERITANCE`), so a more urgent thread that finds it
//! held is blocked by one section and lends its priority to the holder.
//!
//! A spin lock does the opposite on one core: a more urgent thread spinning
//! on a lock a preempted, less urgent one holds never yields, and the core
//! hangs. A `RefCell` marked `Sync` is a data race. `nros_rmw::sync::Mutex` is
//! one of those, depending on which feature the build graph selects, which is
//! why a lock reached from several threads does not use it.
//!
//! No user code may run under the lock: what it guards is the caller's own
//! state, and a callback that took it again would deadlock (the mutex is not
//! recursive).
// GitHub #7896.

use core::{
    cell::UnsafeCell,
    ffi::c_void,
    sync::atomic::{AtomicU8, Ordering},
};

use crate::{
    NROS_PLATFORM_MUTEX_STORAGE_SIZE, nros_platform_critical_section_acquire,
    nros_platform_critical_section_release, nros_platform_mutex_init, nros_platform_mutex_lock,
    nros_platform_mutex_storage_align, nros_platform_mutex_storage_size,
    nros_platform_mutex_unlock, nros_platform_sleep_ms,
};

const WORDS: usize = NROS_PLATFORM_MUTEX_STORAGE_SIZE as usize / 8;

/// Nobody has claimed the initialisation.
const UNINIT: u8 = 0;
/// One thread claimed it (under the port's critical section) and is running
/// `nros_platform_mutex_init`; nobody may lock yet.
const INITIALISING: u8 = 1;
/// The port's mutex is initialised; `with` may lock it.
const READY: u8 = 2;

/// A value guarded by the port's mutex, usable in a `static`.
///
/// The port's mutex needs a runtime init, so the first [`with`](Self::with)
/// (or an explicit [`init`](Self::init), which a backend calls from its
/// registration, before any second thread exists) initialises it once.
pub struct PortMutex<T> {
    storage: UnsafeCell<[u64; WORDS]>,
    state: AtomicU8,
    data: UnsafeCell<T>,
}

// SAFETY: `data` is reached only while the port's mutex is held, and the
// storage only by the port's own calls, which are thread-safe once
// initialised; initialisation happens once, ordered by `state`.
unsafe impl<T: Send> Sync for PortMutex<T> {}
// SAFETY: as `Sync`: the value moves with the lock.
unsafe impl<T: Send> Send for PortMutex<T> {}

impl<T> PortMutex<T> {
    /// A lock over `value`; the port's mutex is initialised on first use.
    pub const fn new(value: T) -> Self {
        Self {
            storage: UnsafeCell::new([0; WORDS]),
            state: AtomicU8::new(UNINIT),
            data: UnsafeCell::new(value),
        }
    }

    /// Initialise the port's mutex now, if nothing has yet. Call it before a
    /// second thread can reach the lock, so the first `with` never races
    /// another thread's initialisation.
    pub fn init(&self) {
        if self.state.load(Ordering::Acquire) == READY {
            return;
        }
        // Claim the initialisation with a load and a store inside the port's
        // critical section, not a compare-exchange: a target with no atomic
        // compare-and-swap (thumbv6m, riscv32imc) has none. The init itself
        // runs outside it, since the port's mutex init may allocate.
        // SAFETY: the port's critical section, released just below.
        let token = unsafe { nros_platform_critical_section_acquire() };
        let claimed = self.state.load(Ordering::Acquire) == UNINIT;
        if claimed {
            self.state.store(INITIALISING, Ordering::Relaxed);
        }
        // SAFETY: the token `acquire` returned.
        unsafe { nros_platform_critical_section_release(token) };
        if claimed {
            // SAFETY: the port's own probes, no arguments.
            let (size, align) = unsafe {
                (
                    nros_platform_mutex_storage_size(),
                    nros_platform_mutex_storage_align(),
                )
            };
            assert!(
                size <= WORDS * 8 && align <= 8,
                "the port's mutex ({size} B, align {align}) does not fit the reserved storage"
            );
            // SAFETY: the storage is `NROS_PLATFORM_MUTEX_STORAGE_SIZE` bytes,
            // which holds the port's mutex (checked above), aligned to 8, and
            // this thread alone initialises it (it claimed it above).
            let rc = unsafe { nros_platform_mutex_init(self.storage.get().cast::<c_void>()) };
            assert!(rc == 0, "the port could not initialise a mutex ({rc})");
            self.state.store(READY, Ordering::Release);
            return;
        }
        // Another thread claimed it and is initialising it (state
        // INITIALISING; READY only after its `nros_platform_mutex_init`
        // returned), so wait for READY before the caller locks. Sleep, never
        // spin and never just yield: on one core under strict priorities a
        // more urgent waiter that spins or yields never lets a less urgent
        // initialiser run. A backend calls `init` from its registration, at
        // boot, before a second thread exists, so this path is not reached
        // there; it is the fallback for a caller that skipped that.
        while self.state.load(Ordering::Acquire) != READY {
            // SAFETY: the port's sleep, callable from any thread.
            unsafe { nros_platform_sleep_ms(1) };
        }
    }

    /// Run `f` with the value, holding the port's mutex.
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        self.init();
        let m = self.storage.get().cast::<c_void>();
        // SAFETY: the mutex is initialised (`init`).
        let rc = unsafe { nros_platform_mutex_lock(m) };
        assert!(rc == 0, "the port's mutex refused a lock ({rc})");
        struct Unlock(*mut c_void);
        impl Drop for Unlock {
            fn drop(&mut self) {
                // SAFETY: this thread holds the mutex it locked above.
                unsafe { nros_platform_mutex_unlock(self.0) };
            }
        }
        let _held = Unlock(m);
        // SAFETY: the mutex is held for the whole borrow, so no other thread
        // reaches `data`; `_held` releases it after `f` returns or unwinds.
        f(unsafe { &mut *self.data.get() })
    }
}
