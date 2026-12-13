//! Minimal libc stubs for bare-metal targets without a C runtime.
//!
//! Required by C libraries (zenoh-pico, XRCE-DDS) but not available in
//! no_std. Provides minimal implementations sufficient for embedded use.
//!
//! Exported as `#[unsafe(no_mangle)]` symbols directly — these are C
//! standard library functions resolved at link time.
//!
//! **Linker discipline**: enable the `libc-stubs` feature on **exactly
//! one** crate per binary. Multiple definitions cause linker errors.
//! ESP32 / ESP32-QEMU should NOT enable this — `esp-hal` already
//! provides these symbols.

#![allow(clippy::missing_safety_doc)]
#![allow(clippy::unnecessary_cast)]

use core::ffi::{c_char, c_int, c_ulong, c_void};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn strlen(s: *const c_char) -> usize {
    unsafe {
        let mut len = 0;
        while *s.add(len) != 0 {
            len += 1;
        }
        len
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memcpy(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    unsafe {
        let d = dest as *mut u8;
        let s = src as *const u8;
        for i in 0..n {
            *d.add(i) = *s.add(i);
        }
        dest
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memmove(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    unsafe {
        let d = dest as *mut u8;
        let s = src as *const u8;
        if (d as usize) < (s as usize) {
            for i in 0..n {
                *d.add(i) = *s.add(i);
            }
        } else {
            for i in (0..n).rev() {
                *d.add(i) = *s.add(i);
            }
        }
        dest
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memset(dest: *mut c_void, c: c_int, n: usize) -> *mut c_void {
    unsafe {
        let d = dest as *mut u8;
        for i in 0..n {
            *d.add(i) = c as u8;
        }
        dest
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memcmp(s1: *const c_void, s2: *const c_void, n: usize) -> c_int {
    unsafe {
        let a = s1 as *const u8;
        let b = s2 as *const u8;
        for i in 0..n {
            let diff = (*a.add(i) as c_int) - (*b.add(i) as c_int);
            if diff != 0 {
                return diff;
            }
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memchr(s: *const c_void, c: c_int, n: usize) -> *mut c_void {
    unsafe {
        let ptr = s as *const u8;
        let byte = c as u8;
        for i in 0..n {
            if *ptr.add(i) == byte {
                return ptr.add(i) as *mut c_void;
            }
        }
        core::ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn strchr(s: *const c_char, c: c_int) -> *mut c_char {
    unsafe {
        let byte = c as u8;
        let mut ptr = s;
        loop {
            if *ptr as u8 == byte {
                return ptr as *mut c_char;
            }
            if *ptr == 0 {
                return core::ptr::null_mut();
            }
            ptr = ptr.add(1);
        }
    }
}

/// XRCE's nano-ros wrapper (`nros-rmw-xrce/src/session.c`) calls `strrchr` to
/// split locator strings. Tiny scan from start (the only way without backwards
/// iteration on a null-terminated string).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn strrchr(s: *const c_char, c: c_int) -> *mut c_char {
    unsafe {
        let target = c as u8;
        let mut last: *mut c_char = core::ptr::null_mut();
        let mut p = s;
        loop {
            let b = *p as u8;
            if b == target {
                last = p as *mut c_char;
            }
            if b == 0 {
                return last;
            }
            p = p.add(1);
        }
    }
}

/// `strtol` for XRCE's locator-parse path. The UDP-locator path that
/// uses `strtol(agent_port)` is never hit in custom-transport
/// bare-metal mode, so a no-op `0` return is correct — the symbol just
/// has to exist for the link to resolve.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn strtol(s: *const c_char, endptr: *mut *mut c_char, _base: c_int) -> i64 {
    if !endptr.is_null() {
        unsafe { *endptr = s as *mut c_char }
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn strcmp(s1: *const c_char, s2: *const c_char) -> c_int {
    unsafe {
        let mut i = 0;
        loop {
            let c1 = *s1.add(i);
            let c2 = *s2.add(i);
            if c1 != c2 || c1 == 0 {
                return (c1 as c_int) - (c2 as c_int);
            }
            i += 1;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn strncmp(s1: *const c_char, s2: *const c_char, n: usize) -> c_int {
    unsafe {
        for i in 0..n {
            let c1 = *s1.add(i);
            let c2 = *s2.add(i);
            if c1 != c2 || c1 == 0 {
                return (c1 as c_int) - (c2 as c_int);
            }
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn strncpy(dest: *mut c_char, src: *const c_char, n: usize) -> *mut c_char {
    unsafe {
        let mut i = 0;
        while i < n && *src.add(i) != 0 {
            *dest.add(i) = *src.add(i);
            i += 1;
        }
        while i < n {
            *dest.add(i) = 0;
            i += 1;
        }
        dest
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn strtoul(
    nptr: *const c_char,
    endptr: *mut *mut c_char,
    base: c_int,
) -> c_ulong {
    unsafe {
        let mut ptr = nptr;
        let mut result: c_ulong = 0;

        while *ptr as u8 == b' ' || *ptr as u8 == b'\t' {
            ptr = ptr.add(1);
        }

        let radix = if base == 0 {
            if *ptr as u8 == b'0' {
                ptr = ptr.add(1);
                if *ptr as u8 == b'x' || *ptr as u8 == b'X' {
                    ptr = ptr.add(1);
                    16
                } else {
                    8
                }
            } else {
                10
            }
        } else if base == 16 && *ptr as u8 == b'0' {
            ptr = ptr.add(1);
            if *ptr as u8 == b'x' || *ptr as u8 == b'X' {
                ptr = ptr.add(1);
            }
            16
        } else {
            base as c_ulong
        };

        loop {
            let c = *ptr as u8;
            let digit = match c {
                b'0'..=b'9' => (c - b'0') as c_ulong,
                b'a'..=b'z' => (c - b'a' + 10) as c_ulong,
                b'A'..=b'Z' => (c - b'A' + 10) as c_ulong,
                _ => break,
            };
            if digit >= radix {
                break;
            }
            result = result.wrapping_mul(radix).wrapping_add(digit);
            ptr = ptr.add(1);
        }

        if !endptr.is_null() {
            *endptr = ptr as *mut c_char;
        }
        result
    }
}

static mut ERRNO: c_int = 0;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __errno() -> *mut c_int {
    &raw mut ERRNO
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __assert_func(
    _file: *const c_char,
    _line: c_int,
    _func: *const c_char,
    _expr: *const c_char,
) -> ! {
    loop {
        // ARM Cortex-M breakpoint when available; otherwise just spin so
        // a debugger attached to the chip can still observe the halt.
        #[cfg(all(target_arch = "arm", target_os = "none"))]
        unsafe {
            core::arch::asm!("bkpt", options(nomem, nostack, preserves_flags));
        }
        #[cfg(not(all(target_arch = "arm", target_os = "none")))]
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sprintf(_buf: *mut c_char, _fmt: *const c_char) -> c_int {
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn snprintf(buf: *mut c_char, size: usize, _fmt: *const c_char) -> c_int {
    if !buf.is_null() && size > 0 {
        unsafe { *buf = 0 };
    }
    0
}

/// The varargs sibling of `snprintf`, and the one stub here that is NOT a
/// no-op -- deliberately.
///
/// `nros-rmw-xrce` has a single diagnostic funnel, `xrce_log_error`, which calls
/// `vsnprintf` and emits the result through `nros_platform_log_write`. That C TU
/// is compiled into `nros-rmw-xrce-cffi` and linked into BARE-METAL images, where
/// this file is the entire libc. Every `mps2-an385-baremetal` XRCE fixture
/// failed to link without it:
///
/// ```text
/// rust-lld: error: undefined symbol: vsnprintf
///   >>> referenced by session.c:58 … in archive libnros_rmw_xrce_cffi-….rlib
///   >>> did you mean: snprintf
/// ```
///
/// It formats through [`crate::c_format`], so a diagnostic keeps the entity,
/// knob or value it names, not only its fixed prose. The caller uses the
/// return as a length, as C's.
///
/// Reading the arguments needs the target's `va_list` layout. On 32-bit Arm
/// (AAPCS, every target that enables this file today) a `va_list` is a
/// one-word struct holding a pointer into the argument area, passed in a
/// register like the pointer `ap` is declared as here: each argument takes a
/// 4-byte slot, and an 8-byte one is 8-aligned. Any other target keeps the
/// verbatim copy, which still names the failure.
// #6592 -- it used to copy `fmt` verbatim.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vsnprintf(
    buf: *mut c_char,
    size: usize,
    fmt: *const c_char,
    ap: *mut c_void,
) -> c_int {
    if fmt.is_null() {
        if !buf.is_null() && size > 0 {
            unsafe { *buf = 0 };
        }
        return 0;
    }
    // SAFETY: C's contract -- `fmt` is NUL-terminated, and `buf` holds `size`
    // bytes when it is not null.
    let fmt = unsafe { core::ffi::CStr::from_ptr(fmt) }.to_bytes();
    let out: &mut [u8] = if buf.is_null() || size == 0 {
        &mut []
    } else {
        unsafe { core::slice::from_raw_parts_mut(buf as *mut u8, size) }
    };
    #[cfg(target_arch = "arm")]
    let n = crate::c_format::format(out, fmt, &mut AapcsArgs(ap as *const u8));
    #[cfg(not(target_arch = "arm"))]
    let n = {
        let _ = ap;
        verbatim(out, fmt)
    };
    n.min(c_int::MAX as usize) as c_int
}

/// The arguments behind an AAPCS `va_list`: 4-byte slots, an 8-byte argument
/// 8-aligned.
#[cfg(target_arch = "arm")]
struct AapcsArgs(*const u8);

#[cfg(target_arch = "arm")]
impl crate::c_format::VaArgs for AapcsArgs {
    fn integer(&mut self, bytes: usize) -> u64 {
        // SAFETY: the caller's format names the arguments it passed, and the
        // formatter asks for each one once, at its promoted width.
        unsafe {
            if bytes == 8 {
                let p = (self.0 as usize).next_multiple_of(8) as *const u64;
                self.0 = p.add(1) as *const u8;
                p.read()
            } else {
                let p = self.0 as *const u32;
                self.0 = p.add(1) as *const u8;
                u64::from(p.read())
            }
        }
    }

    fn c_str(&mut self) -> Option<&[u8]> {
        let p = self.integer(4) as usize as *const c_char;
        // SAFETY: a `%s` argument is a NUL-terminated string or null.
        (!p.is_null()).then(|| unsafe { core::ffi::CStr::from_ptr(p) }.to_bytes())
    }
}

/// `fmt` copied as it is, cut to `out` with a NUL: what a target whose
/// `va_list` this file cannot read still prints.
#[cfg(not(target_arch = "arm"))]
fn verbatim(out: &mut [u8], fmt: &[u8]) -> usize {
    if let Some(room) = out.len().checked_sub(1) {
        let n = fmt.len().min(room);
        out[..n].copy_from_slice(&fmt[..n]);
        out[n] = 0;
        return n;
    }
    0
}
