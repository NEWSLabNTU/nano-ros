//! C-API surface for the `nros_log` facade.
//!
//! Mirrors `<rclc/log.h>`. The `rclc_log_emit` /
//! `rclc_log_emit_fmt` symbols dispatch through the same per-platform
//! sink chain the Rust call sites use.
//!
//! cbindgen is told to skip every item in this module — the
//! hand-written `<rclc/log.h>` is authoritative for the C ABI
//! (cbindgen would re-emit the enum + functions under their
//! mangled names, colliding with the hand-written header).

use core::ffi::{c_char, c_void};

/// C severity mirror of `nros_log::Severity`, on **rcutils's number line**.
///
/// Ledger row `c:log_severity_t`. Two things were wrong at
/// once and each is fixed here.
///
/// **The NUMBERS.** rcutils — which `rcl_log_severity_t` mirrors — numbers
/// `UNSET=0, DEBUG=10, INFO=20, WARN=30, ERROR=40, FATAL=50`. These values cross
/// ABIs as integers: they are read from configuration files and from the
/// environment, and a ported file spells them as rcutils constants. Ours were a
/// dense `0..=5`, so our `0` collided with rcutils's `UNSET` and no rcutils
/// value mapped onto ours at all — a ported `RCUTILS_LOG_SEVERITY_UNSET` meant
/// TRACE, the most verbose level, silently. The gaps are deliberate: they are
/// how a caller writes a THRESHOLD between two named levels, so
/// [`Self::to_facade`] resolves by band rather than by equality. Our extra
/// `TRACE` (rcutils has none) takes `5`, a value inside rcutils's own gap
/// between `UNSET` and `DEBUG`, which is what that gap is for.
///
/// **The WIDTH.** The hand-written `<rclc/log.h>` declares a plain C `enum` —
/// implementation-defined underlying type, `int`-sized on every ABI we target —
/// and this was `#[repr(u8)]`, so one side passed a byte where the other passed
/// four. That is the hand-mirrored-FFI class one layer over from
/// `check-ffi-struct-mirrors`; the header now carries a `static_assert` on the
/// width and this side is a transparent newtype over `c_int`.
///
/// **Why a newtype and not an `enum`.** The C declaration is an unfixed `enum`,
/// so C accepts any `int` there. Arriving as an out-of-range discriminant of a
/// Rust `enum` is instant UB — and the old `to_facade` matched exhaustively
/// over six variants with no `_` arm, so there was nowhere for such a value to
/// land. Every `c_int` is representable here, and `to_facade` is total.
///
/// cbindgen:ignore
#[repr(transparent)]
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub struct rcl_log_severity_t(pub core::ffi::c_int);

impl rcl_log_severity_t {
    /// rcutils's "no level set" — INHERIT, not a level. Where a level is
    /// STORED ([`rclc_logger_set_level`], [`rclc_log_set_default_level`]) it
    /// means "take the stored level away"; anywhere a severity is merely
    /// compared it resolves by band like any other integer, which puts it at
    /// `TRACE` (see [`Self::to_facade`]).
    /// cbindgen:ignore
    pub const RCLC_LOG_SEVERITY_UNSET: Self = Self(0);
    /// Ours, in rcutils's `UNSET`..`DEBUG` gap — rcutils has no trace level.
    /// cbindgen:ignore
    pub const RCLC_LOG_SEVERITY_TRACE: Self = Self(5);
    /// cbindgen:ignore
    pub const RCLC_LOG_SEVERITY_DEBUG: Self = Self(10);
    /// cbindgen:ignore
    pub const RCLC_LOG_SEVERITY_INFO: Self = Self(20);
    /// cbindgen:ignore
    pub const RCLC_LOG_SEVERITY_WARN: Self = Self(30);
    /// cbindgen:ignore
    pub const RCLC_LOG_SEVERITY_ERROR: Self = Self(40);
    /// cbindgen:ignore
    pub const RCLC_LOG_SEVERITY_FATAL: Self = Self(50);

    /// The integer this severity crosses the ABI as.
    #[must_use]
    pub const fn value(self) -> core::ffi::c_int {
        self.0
    }

    /// Resolve to the facade severity, by BAND and TOTALLY.
    ///
    /// By band, because rcutils's gaps exist so a caller can write a threshold
    /// between two named levels: such a value resolves to the named level at or
    /// below it. Totally, because the C type is an unfixed `enum` and any `int`
    /// can arrive — including `UNSET` (0) and negatives, which are below every
    /// named level and therefore resolve to the lowest band we have.
    ///
    /// **`UNSET` IS NOT RESOLVED HERE, AND THAT IS THE POINT** (ledger row
    /// `c:log_severity_t`). `UNSET` means INHERIT, which is a statement about
    /// a STORED level, not about a severity being compared —
    /// [`rclc_logger_set_level`] and [`rclc_log_set_default_level`] read it
    /// before they ever reach this function, and they are the only two entry
    /// points where "take the level away" is a thing a caller can mean. What
    /// arrives here is a record's severity or a threshold question, for which
    /// upstream has no answer either (`rcutils_logging_logger_is_enabled_for`
    /// simply compares the number), so `0` resolves by band like every other
    /// integer: to `Severity::Trace`, the lowest band we have. Refusing it
    /// instead would make this function partial for one value, which is what
    /// the transparent newtype exists to avoid.
    fn to_facade(self) -> nros_log::Severity {
        match self.0 {
            v if v >= Self::RCLC_LOG_SEVERITY_FATAL.0 => nros_log::Severity::Fatal,
            v if v >= Self::RCLC_LOG_SEVERITY_ERROR.0 => nros_log::Severity::Error,
            v if v >= Self::RCLC_LOG_SEVERITY_WARN.0 => nros_log::Severity::Warn,
            v if v >= Self::RCLC_LOG_SEVERITY_INFO.0 => nros_log::Severity::Info,
            v if v >= Self::RCLC_LOG_SEVERITY_DEBUG.0 => nros_log::Severity::Debug,
            _ => nros_log::Severity::Trace,
        }
    }
}

/// Low-level emit. `message` is UTF-8 text + explicit length; the
/// dispatcher hands it to whichever sink list was registered via
/// `nros_log::init`.
///
/// `logger` is the opaque handle from `rclc_node_get_logger(...)`;
/// passing NULL drops the record silently.
///
/// Carries no call site — the record lands with `file`/`line` unknown. Kept at
/// this signature because it is the C ABI every existing consumer (and
/// `rclc_log_emit_fmt`) already links; new call sites want
/// [`rclc_log_emit_at`], which the `NROS_LOG_*` macros use.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_log_emit(
    logger: *const c_void,
    severity: rcl_log_severity_t,
    message: *const c_char,
    message_len: usize,
) {
    rclc_log_emit_at(logger, severity, message, message_len, core::ptr::null(), 0);
}

/// Emit WITH the call site.
///
/// The record `rclc_log_emit` built was hardcoded: `file: "<nros-c>", line: 0,
/// timestamp_ns: 0`, while `<rclc/log.h>`'s own header comment promised the
/// macros "attach severity + line info". Every C and C++ record in the tree
/// therefore reached the sinks stripped of the two fields the sinks render.
///
/// `file` must be a pointer with STATIC storage duration — `__FILE__`, which is
/// what the macros pass. It is borrowed for the life of the program (a
/// [`nros_log::Record`] holds `&'static str`), never copied. NULL means
/// "unknown" and lands as `<nros-c>`, which is what the un-located
/// `rclc_log_emit` above passes.
///
/// `timestamp_ns` is not a parameter: it comes from `nros_log`'s own
/// `__timestamp_ns()`, so C records are stamped by the same clock, at the same
/// resolution, under the same `cfg(nros_log_clock)` as Rust ones. A second
/// C-side clock read would be a second answer to "when".
///
/// # Safety
/// * `logger` is NULL or a handle from `rclc_log_get_logger` /
///   `rclc_log_default_logger` / `rclc_node_get_logger`.
/// * `message` is readable for `message_len` bytes.
/// * `file` is NULL or a NUL-terminated string with static storage duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_log_emit_at(
    logger: *const c_void,
    severity: rcl_log_severity_t,
    message: *const c_char,
    message_len: usize,
    file: *const c_char,
    line: u32,
) {
    if logger.is_null() {
        return;
    }
    // Lazy-install the default sink list on first emit so C/C++
    // call sites work without an explicit `rclc_log_init` step from
    // the user. Rust callers that want a custom sink list can still
    // call `nros_log::init(...)` before any record fires (the
    // install is idempotent — replacing the pointer is fine).
    ensure_default_sinks();
    let logger: &'static nros_log::Logger = &*(logger as *const nros_log::Logger);
    let sev = severity.to_facade();
    if !logger.is_enabled(sev) {
        return;
    }
    let msg_bytes: &[u8] = if message.is_null() || message_len == 0 {
        &[]
    } else {
        core::slice::from_raw_parts(message.cast::<u8>(), message_len)
    };
    let msg_str = core::str::from_utf8(msg_bytes).unwrap_or("<invalid utf-8>");
    let record = nros_log::Record {
        severity: sev,
        logger_name: logger.name(),
        message: msg_str,
        file: static_str(file).unwrap_or("<nros-c>"),
        line,
        timestamp_ns: nros_log::__timestamp_ns(),
    };
    logger.dispatch(&record);
}

// RFC-0145 D4: the compact form of a C or C++ call site. `<rclc/log.h>`'s
// macros reach this through `rclc_log_emit_compact_at` (c-stubs/log_fmt.c),
// which walks the format's `%` conversions over its `va_list` and hands each
// argument to one of the `nros_log_compact_push_*` functions below. The
// frame, its encoding and the console line are `nros_log`'s, the same code a
// Rust call site reaches.

/// The C walker: given its context and the frame writer, push every argument.
pub type CompactWalk = unsafe extern "C" fn(ctx: *mut c_void, writer: *mut c_void);

/// Emit one compact record for a C or C++ call site.
///
/// `entry` is the call site's `.nros_log` entry; only its address is used.
/// `line` and `fmt_len` are the call site's, sent so the host can tell a
/// stale ELF. `walk` is called once, with `ctx` and an opaque writer, while
/// the record is built; it pushes the arguments.
///
/// # Safety
/// * `logger` is NULL or a handle from `rclc_log_get_logger` /
///   `rclc_log_default_logger` / `rclc_node_get_logger`.
/// * `file` is NULL or a NUL-terminated string with static storage duration.
/// * `walk` is safe to call with `ctx` and the writer it is given, and pushes
///   only through the `nros_log_compact_push_*` functions.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_log_compact_emit(
    logger: *const c_void,
    severity: rcl_log_severity_t,
    entry: *const c_void,
    line: u32,
    fmt_len: u32,
    file: *const c_char,
    walk: Option<CompactWalk>,
    ctx: *mut c_void,
) {
    if logger.is_null() {
        return;
    }
    ensure_default_sinks();
    let logger: &'static nros_log::Logger = &*(logger as *const nros_log::Logger);
    let sev = severity.to_facade();
    if !logger.is_enabled(sev) {
        return;
    }
    let text = nros_log::__compact::line_at(
        entry as usize as u32,
        line,
        fmt_len as usize,
        &mut |w: &mut nros_log::__compact::Writer<'_>| {
            if let Some(walk) = walk {
                // SAFETY: the caller's promise about `walk`; the writer
                // outlives the call.
                unsafe { walk(ctx, (w as *mut nros_log::__compact::Writer<'_>).cast()) };
            }
        },
    );
    let record = nros_log::Record {
        severity: sev,
        logger_name: logger.name(),
        message: text.as_str(),
        file: static_str(file).unwrap_or("<nros-c>"),
        line,
        timestamp_ns: nros_log::__timestamp_ns(),
    };
    logger.dispatch(&record);
}

/// # Safety
/// `writer` is the pointer [`nros_log_compact_emit`] handed its walk.
unsafe fn compact_writer<'a>(writer: *mut c_void) -> &'a mut nros_log::__compact::Writer<'a> {
    &mut *writer.cast::<nros_log::__compact::Writer<'a>>()
}

/// Push an unsigned argument into the record being built.
///
/// # Safety
/// `writer` is the pointer [`nros_log_compact_emit`] handed its walk.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_log_compact_push_unsigned(writer: *mut c_void, v: u64) {
    compact_writer(writer).unsigned(v);
}

/// Push a signed argument into the record being built.
///
/// # Safety
/// `writer` is the pointer [`nros_log_compact_emit`] handed its walk.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_log_compact_push_signed(writer: *mut c_void, v: i64) {
    compact_writer(writer).signed(v);
}

/// Push a floating-point argument into the record being built.
///
/// # Safety
/// `writer` is the pointer [`nros_log_compact_emit`] handed its walk.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_log_compact_push_double(writer: *mut c_void, v: f64) {
    compact_writer(writer).double(v);
}

/// Push a string argument into the record being built. NULL is sent as
/// `(null)`, as glibc prints it.
///
/// # Safety
/// * `writer` is the pointer [`nros_log_compact_emit`] handed its walk.
/// * `s` is NULL or readable for `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_log_compact_push_bytes(
    writer: *mut c_void,
    s: *const c_char,
    len: usize,
) {
    let bytes: &[u8] = if s.is_null() {
        b"(null)"
    } else {
        core::slice::from_raw_parts(s.cast::<u8>(), len)
    };
    compact_writer(writer).bytes(bytes);
}

/// Borrow a caller-owned NUL-terminated C string as a `&'static str`.
///
/// The `'static` is the CALLER's promise, stated in every doc comment that
/// reaches this: the only pointers we accept here are `__FILE__` and logger
/// names, and a record holds `&'static str` because a sink may outlive the
/// frame that raised it. `None` for NULL or non-UTF-8, never a silent
/// substitution.
///
/// # Safety
/// `ptr` is NULL or a NUL-terminated string that lives for the program.
unsafe fn static_str(ptr: *const c_char) -> Option<&'static str> {
    if ptr.is_null() {
        return None;
    }
    core::ffi::CStr::from_ptr(ptr).to_str().ok()
}

/// Borrow a caller-owned NUL-terminated C string for the duration of THIS call.
///
/// Separate from [`static_str`] on purpose: a logger NAME is looked up and
/// copied into `nros_log`'s arena, so it needs no lifetime beyond the call, and
/// giving it one would be a promise nobody made.
///
/// # Safety
/// `ptr` is NULL or a NUL-terminated string valid for this call.
unsafe fn borrowed_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    core::ffi::CStr::from_ptr(ptr).to_str().ok()
}

use portable_atomic::{AtomicBool, Ordering};
static DEFAULT_SINKS_INSTALLED: AtomicBool = AtomicBool::new(false);

/// Whether the default sinks are installed, for tests of what a call does
/// before it installs them.
#[cfg(test)]
pub(crate) fn default_sinks_installed() -> bool {
    DEFAULT_SINKS_INSTALLED.load(Ordering::Acquire)
}

/// Install the platform's default sink list once, unless something already did.
///
/// Called on the first C/C++ emit (below) AND from every
/// C/C++ session-init entry point (`rclc_support_init_rmw`, `nros_cpp_init_rmw`,
/// `nros_cpp_init_multi`). Before that, a C or C++ image on an RTOS board had
/// no sink until its OWN code logged something: every RUST-side record the
/// runtime raised first — the RMW adapter's out-of-heap diagnostic, the
/// subscription-pool exhaustion line, `ensure_node_liveliness`'s lost-token
/// error — was HELD by `nros_log::early` and never printed. Measured on the
/// Zephyr derived-sched-tasks-cpp image: a publisher's create failed with
/// `BAD_ALLOC` and its named error never reached the console, because no
/// C/C++ board funnel installs a sink the way every Rust board funnel does
/// (`nros_platform_cffi::log::init_default()`).
pub fn ensure_default_sinks() {
    if DEFAULT_SINKS_INSTALLED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        // RFC-0140 Decision 5 -- rcutils' console variables, before the sink
        // prints its first line.
        #[cfg(any(target_os = "linux", target_os = "nuttx"))]
        nros::env::apply_console_style();
        nros_log::init(nros_platform_cffi::log::default_sinks());
        // Issue 1875 -- and the `log` crate into the same sinks, which every
        // Rust image gets from `nros::main!`. Without it the framework's
        // `log::` records -- `nros-node`'s `nros: session open` stability
        // marker first -- reached no console on a C or C++ image.
        #[cfg(feature = "log")]
        nros_platform_cffi::log::install_log_crate_bridge();
    }
}

/// Explicit C-side install of the default sink list.
///
/// Pins `nros_log::init` as a linker root for cross-language consumers
/// (FreeRTOS / NuttX / ThreadX C and C++ examples). Without this,
/// `--gc-sections` can drop `nros_log::init` because it is only
/// reachable from the lazy `ensure_default_sinks` guard inside Rust,
/// and the C example never resolves a symbol that drags it in.
///
/// Idempotent: re-calling replaces the sink-list pointer with the
/// same default. Safe to call from any task / thread once the
/// platform-log fn-ptr slot is registered by the board crate.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_log_init() {
    DEFAULT_SINKS_INSTALLED.store(true, Ordering::Release);
    #[cfg(any(target_os = "linux", target_os = "nuttx"))]
    nros::env::apply_console_style();
    nros_log::init(nros_platform_cffi::log::default_sinks());
    // Issue 1875 -- see `ensure_default_sinks`.
    #[cfg(feature = "log")]
    nros_platform_cffi::log::install_log_crate_bridge();
}

/// Opaque handle to `nros_log::DEFAULT_LOGGER`.
///
/// Lets C callers emit records without standing up a full `Node`
/// (useful for boot-time diagnostics, panic hooks, smoke fixtures).
/// The returned pointer is `'static`. Never free.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_log_default_logger() -> *const c_void {
    (&raw const nros_log::DEFAULT_LOGGER).cast()
}

// -----------------------------------------------------------------------------
// phase-417 W4.d — named loggers, per-logger levels, sinks, throttle.
//
// RFC-0019: the Rust API is the implementation, C delegates. Everything below
// is a pointer/UTF-8 conversion around a `nros_log` call — no level table, no
// throttle arithmetic, no sink list lives here. The one thing that IS here is
// STORAGE (the `CSink` slots), because a C function pointer plus a `void *` is
// not a Rust type and `nros_log::add_sink` takes `&'static dyn LogSink`.
// -----------------------------------------------------------------------------

/// Look up a logger by name, CREATING one if the name is new.
///
/// `rclcpp::get_logger` / `rcutils`' shape. Before this the C surface had only
/// `rclc_log_default_logger()`, so every C node shared one logger and one
/// threshold.
///
/// Total: always returns a usable handle. NULL/empty `name`, a name longer
/// than `nros_log::MAX_LOGGER_NAME_LEN`, or an exhausted arena answers the
/// catch-all logger AND reports it at WARN — the alternative is handing back
/// the catch-all silently, which makes `rclc_logger_set_level` on the result
/// move the threshold of every other unnamed logger in the image.
///
/// The handle is `'static`. Never free it.
///
/// # Safety
/// `name` is NULL or a NUL-terminated UTF-8 string valid for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_log_get_logger(name: *const c_char) -> *const c_void {
    let Some(name) = borrowed_str(name).filter(|n| !n.is_empty()) else {
        return rclc_log_default_logger();
    };
    // phase-427 W5 — the create-or-fall-back-loudly resolution moved to
    // `nros_log::resolve_logger`, because three OTHER accessors answering
    // "which logger is this node's?" were spelled as a bare `get_logger`
    // lookup and so answered the catch-all. One helper, four call sites.
    (nros_log::resolve_logger(name) as *const nros_log::Logger).cast()
}

/// Copy the logger's name into `buf` as a NUL-terminated string.
///
/// Returns the name's length in bytes EXCLUDING the NUL, whether or not it
/// fit — `snprintf`'s convention, so a caller can size a buffer from one call.
/// Writes nothing when `buf` is NULL or `buf_len` is 0. Returns 0 for a NULL
/// logger.
///
/// A copy rather than a borrowed pointer because `nros_log::Logger` holds a
/// Rust `&str`, which is length-delimited and not NUL-terminated; handing out
/// its pointer would hand out a string every C function reads past the end of.
///
/// # Safety
/// `logger` is NULL or a handle from this module; `buf` is NULL or writable for
/// `buf_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_logger_get_name(
    logger: *const c_void,
    buf: *mut c_char,
    buf_len: usize,
) -> usize {
    let Some(logger) = logger_ref(logger) else {
        return 0;
    };
    let name = logger.name();
    if !buf.is_null() && buf_len > 0 {
        let copy = core::cmp::min(name.len(), buf_len - 1);
        core::ptr::copy_nonoverlapping(name.as_ptr(), buf.cast::<u8>(), copy);
        buf.add(copy).write(0);
    }
    name.len()
}

/// A logger that is a descendant of `logger` — `rclcpp::Logger::get_child`'s
/// C half. Named `<parent>.<suffix>`, except that the
/// catch-all's (`rclc_log_default_logger()`) children are top-level names.
///
/// A child with no level of its own filters at its nearest ancestor's, so
/// `rclc_logger_set_level(parent, DEBUG)` reaches it. Idempotent: the same
/// name answers the same handle, which is `'static` — never free it.
///
/// Returns NULL, and warns ONCE per process, when no child can be made: the
/// full name is over `nros_log::MAX_LOGGER_NAME_LEN` bytes, empty, or the
/// runtime-logger arena is full. NULL rather than a substitute, because the
/// right substitute is the caller's: `rclcpp::Logger::get_child` emits through
/// the parent and refuses `set_level`, and handing back the
/// parent here would make a C caller's `rclc_logger_set_level(child, ..)` move
/// the parent's threshold silently.
///
/// # Safety
/// `logger` is NULL or a handle from this module; `suffix` is NULL or a
/// NUL-terminated UTF-8 string valid for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_logger_get_child(
    logger: *const c_void,
    suffix: *const c_char,
) -> *const c_void {
    let (Some(parent), Some(suffix)) = (logger_ref(logger), borrowed_str(suffix)) else {
        return core::ptr::null();
    };
    match parent.create_child(suffix) {
        Ok(child) => (child as *const nros_log::Logger).cast(),
        Err(why) => {
            static REPORTED: AtomicBool = AtomicBool::new(false);
            if !REPORTED.swap(true, Ordering::Relaxed) {
                // RFC-0102 D3
                nros_log::log_warn!(
                    &nros_log::DEFAULT_LOGGER,
                    "get_child(\"{}\", \"{suffix}\"): {why}. Records go out under the \
                     parent; set_level on that child is refused. Reported \
                     once per process.",
                    parent.name()
                );
            }
            core::ptr::null()
        }
    }
}

/// Set this logger's runtime severity threshold. Records below it are dropped
/// before any sink sees them.
///
/// `RCLC_LOG_SEVERITY_UNSET` UNSETS the level instead of setting one — the
/// logger goes back to filtering on [`rclc_log_get_default_level`]. Ledger
/// row `c:log_severity_t`: this used to resolve `UNSET` by band and so
/// selected `TRACE`, the most verbose level, where upstream restores a default.
///
/// Measured against the implementation Humble ships (rcutils 5.1.9,
/// `src/logging.c`), because upstream's own DOC BLOCK does not promise this:
/// `rcutils_logging_set_logger_level(name, UNSET)` stores the string `"UNSET"`
/// in the severity map, `rcutils_logging_get_logger_leveln` maps it back to
/// `RCUTILS_LOG_SEVERITY_UNSET`, and `..._get_logger_effective_level` treats
/// that exactly as it treats an absent entry — it keeps walking, and falls to
/// `g_rcutils_logging_default_logger_level`. See `<rclc/log.h>`'s
/// `rcl_log_severity_t` comment for the one thing we do NOT do: the ancestry
/// walk itself.
///
/// Returns `false` for a NULL handle, `true` otherwise.
///
/// # Safety
/// `logger` is NULL or a handle from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_logger_set_level(
    logger: *const c_void,
    severity: rcl_log_severity_t,
) -> bool {
    match logger_ref(logger) {
        Some(logger) => {
            if severity == rcl_log_severity_t::RCLC_LOG_SEVERITY_UNSET {
                logger.unset_level();
            } else {
                logger.set_level(severity.to_facade());
            }
            true
        }
        None => false,
    }
}

/// This logger's EFFECTIVE runtime severity threshold — its own level if it
/// has one, else its nearest ancestor's, else the process
/// default.
///
/// `rcutils_logging_get_logger_effective_level`'s answer rather than
/// `rcutils_logging_get_logger_level`'s, so it is never
/// `RCLC_LOG_SEVERITY_UNSET`: this is the number that decides whether a record
/// is emitted, which is the question a call site asks.
///
/// A NULL handle answers `RCLC_LOG_SEVERITY_FATAL` — the value at which almost
/// nothing is emitted — so a dropped handle reads as "quiet", not as "trace
/// everything".
///
/// # Safety
/// `logger` is NULL or a handle from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_logger_get_level(logger: *const c_void) -> rcl_log_severity_t {
    match logger_ref(logger) {
        Some(logger) => rcl_log_severity_t::from_facade(logger.level()),
        None => rcl_log_severity_t::RCLC_LOG_SEVERITY_FATAL,
    }
}

/// Move the threshold that every logger WITHOUT a level of its own filters on.
///
/// `nros_log::Logger::set_default_level`, which is where the one
/// process-wide byte lives; the store stays on the Rust side.
///
/// `RCLC_LOG_SEVERITY_UNSET` restores `RCLC_LOG_SEVERITY_INFO` rather than
/// resolving by band — `rcutils_logging_set_default_logger_level` documents
/// exactly that ("the default value for the default logger,
/// `RCUTILS_DEFAULT_LOGGER_DEFAULT_LEVEL`, will be restored instead"), and
/// `RCUTILS_DEFAULT_LOGGER_DEFAULT_LEVEL` is `RCUTILS_LOG_SEVERITY_INFO`.
/// There is nothing for the default itself to inherit FROM, so this is the one
/// place where `UNSET` means "restore" rather than "take away".
#[unsafe(no_mangle)]
pub extern "C" fn rclc_log_set_default_level(severity: rcl_log_severity_t) {
    let level = if severity == rcl_log_severity_t::RCLC_LOG_SEVERITY_UNSET {
        nros_log::Severity::Info
    } else {
        severity.to_facade()
    };
    nros_log::Logger::set_default_level(level);
}

/// The threshold every logger without a level of its own filters on.
///
/// `RCLC_LOG_SEVERITY_INFO` until [`rclc_log_set_default_level`] moves it.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_log_get_default_level() -> rcl_log_severity_t {
    rcl_log_severity_t::from_facade(nros_log::Logger::default_level())
}

/// Whether a record at `severity` would pass this logger's threshold.
///
/// The `NROS_LOG_*_THROTTLE` macros call this so the severity test runs BEFORE
/// the throttle window — a record the level filters must not consume the
/// window. NULL handle answers `false`.
///
/// # Safety
/// `logger` is NULL or a handle from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_logger_is_enabled(
    logger: *const c_void,
    severity: rcl_log_severity_t,
) -> bool {
    logger_ref(logger).is_some_and(|logger| logger.is_enabled(severity.to_facade()))
}

/// # Safety
/// `logger` is NULL or a handle from this module.
unsafe fn logger_ref(logger: *const c_void) -> Option<&'static nros_log::Logger> {
    if logger.is_null() {
        None
    } else {
        Some(&*(logger as *const nros_log::Logger))
    }
}

impl rcl_log_severity_t {
    /// A facade severity on rcutils's number line.
    ///
    /// ONE DERIVATION (issue 1025's class). This used to be a six-arm match
    /// re-stating the numbers a third time — after `<rclc/log.h>`'s `enum` and
    /// the constants above — and a third statement of a number is a third
    /// thing to forget. `rcl_interfaces/msg/Log.level` needed the same mapping
    /// for the `/rosout` bridge (phase-467 Q4), so the rule moved down to
    /// `nros_log::Severity::rcutils_level`, where both callers can reach it and
    /// neither has to know about the other.
    ///
    /// The header's constants stay where they are — this crate cannot see the
    /// C header, and RFC-0054 makes that header the ABI SSoT — and
    /// `the_constants_agree_with_the_facade_rule` below is the join. Where a
    /// value comes from is one question; that the two agree is another, and it
    /// is now asked by a test rather than by whoever edits next.
    fn from_facade(severity: nros_log::Severity) -> Self {
        Self(core::ffi::c_int::from(severity.rcutils_level()))
    }
}

// -----------------------------------------------------------------------------
// C sinks.
// -----------------------------------------------------------------------------

/// A C log sink. See `rclc_log_add_sink`.
///
/// Deliberately NOT a `const nros_log_record_t *`: a struct crossing this FFI
/// would be a hand-mirrored one (cbindgen skips this module), and a mirror that
/// misses an appended field passes a SHORTER struct than the reader reads —
/// the hand-mirror class, which has bitten three times. With flat arguments an
/// appended field changes the function-pointer TYPE, so every sink fails to
/// compile instead.
///
/// Strings are pointer + length and are NOT NUL-terminated.
///
/// cbindgen:ignore
pub type rclc_log_sink_fn = unsafe extern "C" fn(
    user_data: *mut c_void,
    severity: rcl_log_severity_t,
    logger_name: *const c_char,
    logger_name_len: usize,
    message: *const c_char,
    message_len: usize,
    file: *const c_char,
    file_len: usize,
    line: u32,
    timestamp_ns: u64,
);

/// One registered C sink. Storage only; the list, the ordering and the
/// dispatch are `nros_log`'s.
struct CSink {
    func: portable_atomic::AtomicPtr<()>,
    user: portable_atomic::AtomicPtr<c_void>,
}

impl CSink {
    const fn new() -> Self {
        Self {
            func: portable_atomic::AtomicPtr::new(core::ptr::null_mut()),
            user: portable_atomic::AtomicPtr::new(core::ptr::null_mut()),
        }
    }
}

impl nros_log::LogSink for CSink {
    fn log(&self, record: &nros_log::Record<'_>) {
        let raw = self.func.load(Ordering::Acquire);
        if raw.is_null() {
            return;
        }
        // SAFETY: `raw` is non-null only after `rclc_log_add_sink` stored a
        // `rclc_log_sink_fn` there, and the slot is never rewritten.
        let func: rclc_log_sink_fn = unsafe { core::mem::transmute(raw) };
        let user = self.user.load(Ordering::Acquire);
        // SAFETY: the callback is the caller's, invoked with the pointers and
        // lengths its type declares; all four slices outlive the call.
        unsafe {
            func(
                user,
                rcl_log_severity_t::from_facade(record.severity),
                record.logger_name.as_ptr().cast::<c_char>(),
                record.logger_name.len(),
                record.message.as_ptr().cast::<c_char>(),
                record.message.len(),
                record.file.as_ptr().cast::<c_char>(),
                record.file.len(),
                record.line,
                record.timestamp_ns,
            );
        }
    }
}

/// One slot per `nros_log::MAX_ADDED_SINKS`, so the C surface can fill the
/// registry and no further — the bound is `nros_log`'s, not a second one.
#[allow(clippy::declare_interior_mutable_const)]
const EMPTY_C_SINK: CSink = CSink::new();
static C_SINKS: [CSink; nros_log::MAX_ADDED_SINKS] = [EMPTY_C_SINK; nros_log::MAX_ADDED_SINKS];

/// Install a C callback as a log sink.
///
/// Before this the C surface could not install a sink at all: `rclc_log_init()`
/// takes no arguments and hardcodes the platform default. `add_sink` APPENDS,
/// so a consumer teeing records to its own transport does not discard whatever
/// the board installed.
///
/// Returns `false` — and installs nothing — when `sink` is NULL, all
/// `nros_log::MAX_ADDED_SINKS` slots are taken, or the image logs in the
/// compact format, where a C callback would receive no text (`nros_log`
/// logs that refusal with the way back). Check it; a sink that silently was
/// not installed is indistinguishable from one that never fires.
///
/// Records raised before the first sink existed are replayed into it, so a
/// sink installed at boot still sees the boot story.
///
/// `user_data` is passed back untouched and is never dereferenced here; it must
/// outlive the program, because a sink cannot be removed (the read path is
/// lock-free).
///
/// # Safety
/// `sink` must be callable for the life of the program, and `user_data` valid
/// for the same.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_log_add_sink(
    sink: Option<rclc_log_sink_fn>,
    user_data: *mut c_void,
) -> bool {
    let Some(sink) = sink else {
        return false;
    };
    let raw = sink as *mut ();
    for slot in &C_SINKS {
        if slot
            .func
            .compare_exchange(
                core::ptr::null_mut(),
                raw,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            continue;
        }
        slot.user.store(user_data, Ordering::Release);
        // Reachable only from here on: `nros_log` owns the list.
        if nros_log::add_sink(slot) {
            return true;
        }
        // The facade refused (its own bound). Release the slot so a later call
        // is not charged for it.
        slot.func.store(core::ptr::null_mut(), Ordering::Release);
        return false;
    }
    false
}

// -----------------------------------------------------------------------------
// Throttle.
// -----------------------------------------------------------------------------

/// Decide whether a throttled call site may emit now, and arm its window.
///
/// `last_ns` is CALLER-OWNED storage — a `static uint64_t` the
/// `NROS_LOG_*_THROTTLE` macros declare, zero-initialised. Caller-owned rather
/// than a handle into a Rust-side pool because a pool needs a bound, and a
/// throttled call site is not a resource anyone should have to budget.
///
/// The RULE — and the ENCODING of the word — is `nros_log::throttle_decide`,
/// the same function `nros_log::ThrottleState` and the Rust `nros_*_throttle!`
/// macros use. Only the storage differs. This shim never interprets the word:
/// a bug was a second spelling of "last emitted" living here (`0 -> 1`),
/// and the rule then measured `u64::MAX` of elapsed time against it.
///
/// Returns `true` when the record should be emitted. NULL `last_ns` returns
/// `true`: a broken caller gets every record, never silence.
///
/// # Safety
/// `last_ns` is NULL or points to a `u64` that lives as long as the call site
/// (a function-scope `static`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_log_throttle_admit(last_ns: *mut u64, interval_ms: u64) -> bool {
    if last_ns.is_null() {
        return true;
    }
    warn_once_if_no_clock();
    admit_word(&mut *last_ns, interval_ms, nros_log::__timestamp_ns())
}

/// [`rclc_log_throttle_admit`] on a clock reading the CALLER supplies.
///
/// The C++ `RCLCPP_*_THROTTLE` macros call this with the `clock` argument's own
/// reading, which is what upstream measures the window on. Same rule, same
/// word encoding, same storage contract — only the time source differs, so no
/// clock warning: the caller's clock is not `nros_log`'s.
///
/// # Safety
/// As [`rclc_log_throttle_admit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_log_throttle_admit_at(
    last_ns: *mut u64,
    interval_ms: u64,
    now_ns: u64,
) -> bool {
    if last_ns.is_null() {
        return true;
    }
    admit_word(&mut *last_ns, interval_ms, now_ns)
}

/// The one place either entry point reads and writes the caller's word.
fn admit_word(last_ns: &mut u64, interval_ms: u64, now_ns: u64) -> bool {
    match nros_log::throttle_decide(*last_ns, now_ns, nros_log::interval_ms_to_ns(interval_ms)) {
        Some(next) => {
            *last_ns = next;
            true
        }
        None => false,
    }
}

static NO_CLOCK_REPORTED: AtomicBool = AtomicBool::new(false);

/// Say it once, out loud, rather than degrading quietly.
///
/// Without the platform clock (`cfg(nros_log_clock)` in nros-log: the
/// platform's `clock` capability or the `platform-clock` feature, issue 1037)
/// every timestamp is a constant `0`, so
/// `throttle_decide` sees an elapsed time that never grows: each throttled
/// site emits its FIRST record and then nothing (issue 1152 — a clock that
/// does not move must read as a window that never elapses, because a broken
/// clock is when a log flood is most likely). That is not what the call site
/// says, and RFC-0089 puts the burden on us to say so, once, out loud.
fn warn_once_if_no_clock() {
    if nros_log::timestamp_available() {
        return;
    }
    if NO_CLOCK_REPORTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        nros_log::log_warn!(
            &nros_log::DEFAULT_LOGGER,
            "NROS_LOG_*_THROTTLE has no monotonic clock (nros-log was built with neither the \
             platform's `clock` capability nor its `platform-clock` feature), so every timestamp \
             is 0 and the window can never elapse: each throttled site will emit its FIRST record \
             and then NOTHING. Build nros-c with its `platform-*` feature (which links a port), \
             or for a platform whose nros-platform.toml declares `[capabilities] clock = true`."
        );
    }
}

/// Whether `Record::timestamp_ns` is a real clock reading rather than `0`.
///
/// Exposed so a C consumer can decide what a zero timestamp means instead of
/// guessing — and so the throttle's degradation above is inspectable.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_log_timestamp_available() -> bool {
    nros_log::timestamp_available()
}

// `rclc_log_emit_fmt` is implemented in C
// (`packages/api/nros-c/c-stubs/log_fmt.c`) because the Rust
// `c_variadic` feature is still unstable on stable. The C shim
// vsnprintfs the format args + forwards to `rclc_log_emit` above.
unsafe extern "C" {
    pub fn rclc_log_emit_fmt(
        logger: *const c_void,
        severity: rcl_log_severity_t,
        fmt: *const c_char,
        ...
    );
}

// Force the Rust symbol to land even when the linker greedily prunes.
#[used]
static _ANCHOR: unsafe extern "C" fn(*const c_void, rcl_log_severity_t, *const c_char, usize) =
    rclc_log_emit;

// Same for the phase-417 W4.d entry points. The `NROS_LOG_*` macros reach
// `rclc_log_emit_at` and `rclc_log_throttle_admit` from C, and
// `rclc_log_get_logger` is the entry a C node starts from — none of them is
// referenced from Rust, so `--gc-sections` on a cross-language image is free to
// drop them. That is the Phase 88.16.H failure mode one family over.
#[used]
static _ANCHOR_EMIT_AT: unsafe extern "C" fn(
    *const c_void,
    rcl_log_severity_t,
    *const c_char,
    usize,
    *const c_char,
    u32,
) = rclc_log_emit_at;
#[used]
static _ANCHOR_GET_LOGGER: unsafe extern "C" fn(*const c_char) -> *const c_void =
    rclc_log_get_logger;
#[used]
static _ANCHOR_THROTTLE: unsafe extern "C" fn(*mut u64, u64) -> bool = rclc_log_throttle_admit;
#[used]
static _ANCHOR_THROTTLE_AT: unsafe extern "C" fn(*mut u64, u64, u64) -> bool =
    rclc_log_throttle_admit_at;

// ============================================================================
// phase-417 stage 3 — ledger row `c:log_severity_t`.
//
// Two claims, both measured: the NUMBER LINE is rcutils's, and the Rust mirror
// is the size the hand-written C `enum` in <rclc/log.h> is. The header carries
// the C half of the second claim as a `static_assert`.
// ============================================================================

#[cfg(test)]
mod severity_tests {
    use super::*;
    use core::mem::size_of;

    /// rcutils's own numbering, which these values cross ABIs as — read from
    /// configuration, from the environment, or written by a ported file.
    #[test]
    fn the_c_severities_sit_on_rcutils_number_line() {
        for (severity, want) in [
            (rcl_log_severity_t::RCLC_LOG_SEVERITY_UNSET, 0),
            (rcl_log_severity_t::RCLC_LOG_SEVERITY_TRACE, 5),
            (rcl_log_severity_t::RCLC_LOG_SEVERITY_DEBUG, 10),
            (rcl_log_severity_t::RCLC_LOG_SEVERITY_INFO, 20),
            (rcl_log_severity_t::RCLC_LOG_SEVERITY_WARN, 30),
            (rcl_log_severity_t::RCLC_LOG_SEVERITY_ERROR, 40),
            (rcl_log_severity_t::RCLC_LOG_SEVERITY_FATAL, 50),
        ] {
            assert_eq!(severity.value(), want, "{severity:?}");
        }
    }

    /// The hand-mirrored C declaration is a plain `enum` — `int`-sized on every
    /// ABI we target. A `#[repr(u8)]` Rust mirror passes one byte where the
    /// caller passes four; the values 0-50 survived only by how the ABIs in
    /// play happen to pass small integers.
    #[test]
    fn the_rust_mirror_is_the_width_of_a_c_enum() {
        assert_eq!(
            size_of::<rcl_log_severity_t>(),
            size_of::<core::ffi::c_int>()
        );
    }

    /// The gaps are deliberate: they are how a caller writes a threshold
    /// BETWEEN two named levels. Such a value must resolve to the named level
    /// at or below it, never be rejected and never be UB.
    #[test]
    fn a_value_in_a_gap_resolves_to_the_level_at_or_below_it() {
        for (raw, want) in [
            (11, nros_log::Severity::Debug),
            (19, nros_log::Severity::Debug),
            (20, nros_log::Severity::Info),
            (29, nros_log::Severity::Info),
            (31, nros_log::Severity::Warn),
            (41, nros_log::Severity::Error),
            (49, nros_log::Severity::Error),
            (50, nros_log::Severity::Fatal),
            (51, nros_log::Severity::Fatal),
            (5, nros_log::Severity::Trace),
            (9, nros_log::Severity::Trace),
        ] {
            assert_eq!(
                rcl_log_severity_t(raw).to_facade(),
                want,
                "raw severity {raw}"
            );
        }
    }

    /// No integer is an invalid discriminant, so nothing a C caller can pass —
    /// a ported rcutils constant, a config file, an environment variable — is
    /// UB at the boundary. This is the whole reason the mirror is a transparent
    /// newtype rather than a Rust `enum`.
    #[test]
    fn every_integer_resolves_rather_than_being_an_invalid_discriminant() {
        for raw in [
            core::ffi::c_int::MIN,
            -1,
            0,
            1,
            7,
            11,
            25,
            49,
            51,
            1_000,
            core::ffi::c_int::MAX,
        ] {
            // The point is that this is a total function: no arm is missing,
            // so no value reaches an unreachable match.
            let resolved = rcl_log_severity_t(raw).to_facade();
            assert!(
                resolved.as_u8() <= nros_log::Severity::Fatal.as_u8(),
                "raw {raw} resolved out of range"
            );
        }
    }

    /// phase-467, ledger row `c:log_severity_t`: `UNSET` is INHERIT where a
    /// level is STORED, and the floor nowhere.
    ///
    /// ONE test, and it restores what it moved: the process default is
    /// process-wide state shared with every other test in this binary.
    ///
    /// ONE `unsafe` block, too — the entry points that take a handle are
    /// `unsafe extern "C"`, and a block per call would be seven sites for one
    /// safety argument (`check-unsafe-census`).
    #[test]
    fn unset_takes_a_stored_level_away_rather_than_selecting_trace() {
        use rcl_log_severity_t as Sev;

        // SAFETY: `name` is a NUL-terminated literal, and every handle passed
        // below is the `'static` one `rclc_log_get_logger` returned (it is
        // total — the catch-all on failure — so it is never null). A fresh
        // interned logger, not `rclc_log_default_logger()`: that is the one
        // logger named "nros" and every other test in this binary can see it.
        unsafe {
            let logger = rclc_log_get_logger(c"phase467_c_unset".as_ptr());
            assert!(!logger.is_null());

            // Stated, then taken away: the level falls back to the process
            // default, which is INFO. Before phase-467 this selected TRACE.
            assert!(rclc_logger_set_level(logger, Sev::RCLC_LOG_SEVERITY_ERROR));
            assert_eq!(rclc_logger_get_level(logger), Sev::RCLC_LOG_SEVERITY_ERROR);
            assert!(rclc_logger_set_level(logger, Sev::RCLC_LOG_SEVERITY_UNSET));
            assert_eq!(rclc_logger_get_level(logger), Sev::RCLC_LOG_SEVERITY_INFO);
            assert!(!rclc_logger_is_enabled(
                logger,
                Sev::RCLC_LOG_SEVERITY_TRACE
            ));

            // The process default is reachable from C, and moving it moves
            // this logger with it.
            assert_eq!(rclc_log_get_default_level(), Sev::RCLC_LOG_SEVERITY_INFO);
            rclc_log_set_default_level(Sev::RCLC_LOG_SEVERITY_WARN);
            assert_eq!(rclc_logger_get_level(logger), Sev::RCLC_LOG_SEVERITY_WARN);
        }

        // `UNSET` on the DEFAULT restores INFO — the one place it means
        // "restore" rather than "take away", because the default has nothing
        // to inherit from. `rcutils_logging_set_default_logger_level`
        // documents exactly this.
        rclc_log_set_default_level(Sev::RCLC_LOG_SEVERITY_UNSET);
        assert_eq!(rclc_log_get_default_level(), Sev::RCLC_LOG_SEVERITY_INFO);

        // A value in a gap still bands, on this entry point too.
        rclc_log_set_default_level(Sev(31));
        assert_eq!(rclc_log_get_default_level(), Sev::RCLC_LOG_SEVERITY_WARN);
        rclc_log_set_default_level(Sev::RCLC_LOG_SEVERITY_INFO);
    }

    /// The join `from_facade` names: the header's constants and
    /// `nros_log::Severity::rcutils_level` are two statements of one number
    /// line, and this is what makes them one fact.
    ///
    /// It has to be a test. This crate cannot see `<rclc/log.h>` (RFC-0054
    /// makes the header the ABI SSoT and `nros-log` sits below it), so there
    /// is no `const` assertion available — the constants above are the Rust
    /// mirror, the header static_asserts itself, and this closes the triangle.
    #[test]
    fn the_constants_agree_with_the_facade_rule() {
        use rcl_log_severity_t as Sev;
        for (severity, spelled) in [
            (nros_log::Severity::Trace, Sev::RCLC_LOG_SEVERITY_TRACE),
            (nros_log::Severity::Debug, Sev::RCLC_LOG_SEVERITY_DEBUG),
            (nros_log::Severity::Info, Sev::RCLC_LOG_SEVERITY_INFO),
            (nros_log::Severity::Warn, Sev::RCLC_LOG_SEVERITY_WARN),
            (nros_log::Severity::Error, Sev::RCLC_LOG_SEVERITY_ERROR),
            (nros_log::Severity::Fatal, Sev::RCLC_LOG_SEVERITY_FATAL),
        ] {
            assert_eq!(
                Sev::from_facade(severity),
                spelled,
                "{severity:?}: `nros_log::Severity::rcutils_level` and this \
                 crate's mirror of <rclc/log.h> disagree"
            );
            assert_eq!(
                i64::from(spelled.value()),
                i64::from(severity.rcutils_level())
            );
        }
    }

    /// Every facade severity has a C spelling, and it maps back unchanged —
    /// `rclc_logger_get_level` and the sink shim both round-trip through here.
    #[test]
    fn every_facade_severity_round_trips_through_the_c_mirror() {
        for severity in [
            nros_log::Severity::Trace,
            nros_log::Severity::Debug,
            nros_log::Severity::Info,
            nros_log::Severity::Warn,
            nros_log::Severity::Error,
            nros_log::Severity::Fatal,
        ] {
            assert_eq!(
                rcl_log_severity_t::from_facade(severity).to_facade(),
                severity
            );
        }
    }
}
