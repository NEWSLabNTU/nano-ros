// GitHub #7731.
//! Where the C code created an entity, as `__FILE__` / `__LINE__`.
//!
//! Rust entities record their creating line through `#[track_caller]`; C has
//! no such thing, so the creating macros in `<rclc/detail/call_site.h>` stage
//! the caller's `__FILE__` and `__LINE__` here just before they call the
//! function of the same name, and that function takes the pair at its entry.
//! It reaches the census as the entity's `source`, the field the Rust origins
//! fill, through `nros::metadata_mode::SourceScope`.
//!
//! One slot serves the process: a stage is taken by the very next creating
//! call, which is the one the macro wraps. A call that does not come through a
//! macro (an address taken, a parenthesised name) takes nothing, and a stage
//! nobody took is overwritten by the next. The census is recorded by a
//! single-threaded host probe, so the slot is never contended there; on an
//! image without the recorder the pair is carried and ignored.
//!
//! Heap-free: the file is borrowed, never copied, and the handle the creating
//! call fills keeps the pointer. It must have static storage (`__FILE__`
//! does), the contract `rclc_log_emit_at` already states.

use core::{
    ffi::{c_char, c_int},
    sync::atomic::{AtomicPtr, AtomicU32, Ordering},
};

static FILE: AtomicPtr<c_char> = AtomicPtr::new(core::ptr::null_mut());
static LINE: AtomicU32 = AtomicU32::new(0);

/// Stage the call site of the creating call that follows: `file` and `line`
/// as `__FILE__` and `__LINE__` give them. The creating macros of
/// `<rclc/detail/call_site.h>` call this; application code need not.
///
/// # Safety
/// `file` is NULL or a NUL-terminated string with static storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_set_call_site(file: *const c_char, line: c_int) {
    LINE.store(u32::try_from(line).unwrap_or(0), Ordering::Relaxed);
    FILE.store(file.cast_mut(), Ordering::Release);
}

/// Take the staged call site, clearing it: the file pointer as staged (NULL
/// never comes back) and the line. `None` when nothing was staged. The handle
/// that keeps it reads it back with `CStr` under the staging contract.
pub(crate) fn take() -> Option<(*const c_char, u32)> {
    let file = FILE.swap(core::ptr::null_mut(), Ordering::Acquire);
    if file.is_null() {
        return None;
    }
    Some((file.cast_const(), LINE.load(Ordering::Relaxed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_staged_call_site_is_taken_once() {
        let file = c"src/main.c".as_ptr();
        unsafe { rclc_set_call_site(file, 42) };
        assert_eq!(take(), Some((file, 42)));
        assert_eq!(take(), None, "a stage answers one creating call");
        unsafe { rclc_set_call_site(core::ptr::null(), 7) };
        assert_eq!(take(), None, "a NULL file stages nothing");
    }
}
