//! Shared by every integration test binary in this crate (issue #6376).
//!
//! Each `tests/*.rs` file is ONE process, and `cargo test` runs that
//! binary's tests on parallel threads. Almost every test here registers a
//! backend under a process-global name (`nros_rmw_cffi_register_named`) and
//! counts calls in file-level statics, so two tests running at once see each
//! other's registrations and counts: a red that moves between tests and passes
//! alone. nextest runs one process per test and hides it, so no lane saw it.
//!
//! The rule: every `#[test]` in `tests/*.rs` starts with
//!
//! ```ignore
//! let _serial = common::serial();
//! ```
//!
//! and `just check cffi-tests-serial` refuses a test that does not. A per-file
//! `GUARD` is not enough: the shared state is the process's, not the file's
//! intent, and a second test added without taking it races again.

use std::sync::{Mutex, MutexGuard};

// GitHub #7351 -- the platform port. With `safety-e2e` this crate's take paths
// read the port's wall clock to judge a companion frame's age, and an rlib
// nothing names is dropped from the link, so every test binary names it here.
use nros_platform_cffi as _;

static SERIAL: Mutex<()> = Mutex::new(());

/// Hold this for the whole test. A test that panics while holding it poisons
/// the mutex; the next test still runs (its own verdict is what matters), so
/// the poison is cleared rather than turned into a second, unrelated red.
pub fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
