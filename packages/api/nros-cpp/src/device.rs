// Phase 579 W4 (#5981); RFC-0139 D7.
//! The device companion package for C++ (`<nros/device.hpp>`).
//!
//! A C++ executor carries the C API's executor inside it, so a C++ node's
//! devices go through the C entry points of `<nros/device.h>` unchanged: this
//! module only hands that executor out. Nothing of the device logic is written
//! here a second time.

use core::ffi::c_void;

use crate::cpp_ctx_checked;

/// The C API executor inside the C++ executor `executor_handle`, for the
/// `<nros/device.h>` calls (an `rclc_executor_t *`, untyped here so this
/// header needs no C API header); null when the handle is not a live C++
/// executor.
///
/// # Safety
/// `executor_handle` must be null or a C++ executor's handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_device_executor(executor_handle: *mut c_void) -> *mut c_void {
    // SAFETY: the caller's contract; the tag check proves the handle.
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor_handle) }) else {
        return core::ptr::null_mut();
    };
    // The pointer outlives the lock this check took; every device call takes
    // the executor's lock again for itself.
    core::ptr::addr_of_mut!(ctx.c).cast()
}
