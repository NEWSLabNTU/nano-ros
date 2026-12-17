//! The `LogSink` that speaks the platform ABI.
//!
//! ## Why it lives here and not in the facade
//!
//! `nros-log` is a facade: `LogSink` + `init` exist so delivery is PLUGGABLE.
//! `PlatformSink` is one bridge among possible many — it is the only one that
//! needs `nros_platform_log_write`, which is a LINK-TIME requirement on the
//! final binary.
//!
//! While it lived in `nros-log`, "does this binary need the platform log ABI?"
//! was answerable only by a Cargo feature, and that cannot work:
//! `nros-platform-cffi` and `nros-rmw-bridge` enable `nros-node/rmw-cffi`
//! unconditionally, so workspace feature unification turns any forwarded gate
//! back ON for every member of the build. A feature is a property of the BUILD.
//!
//! A DEPENDENCY is a property of the binary. Here, the question answers itself:
//! a binary that links this crate has the ABI (that is what this crate is), and
//! one that does not cannot accidentally acquire the requirement. The extern is
//! also declared exactly once now, in `generated.rs` — bindgen output from
//! `<nros/platform.h>`, the single source of truth — rather than a second time
//! by hand in the facade.
//!
//! ## Using it
//!
//! ```ignore
//! nros_log::init(nros_platform_cffi::log::default_sinks());
//! // or, equivalently:
//! nros_platform_cffi::log::init_default();
//! ```
//!
//! Apps wanting fan-out (e.g. platform + `/rosout`) compose their own
//! `&'static [&dyn LogSink]` and pass it to `nros_log::init`, exactly as before.

use nros_log::{FormatBuffer, LogSink, Record};

/// Forwards every record to the platform port's `nros_platform_log_write`.
///
/// Zero-sized. Threading + ISR safety inherit from the linked
/// `nros-platform-<rtos>` impl.
pub struct PlatformSink;

impl LogSink for PlatformSink {
    fn log(&self, record: &Record<'_>) {
        // RFC-0140 Decision 5 (phase-581 W14) -- the POSIX port's console is
        // the Linux console sink, and it follows rcutils' two console
        // variables (`nros_log::console`, installed by the hosted boot
        // resolver from the environment): with a format set or colour on,
        // the line is rendered here, whole, and written as it is.
        #[cfg(all(feature = "posix-c-port", not(target_os = "nuttx")))]
        {
            let style = nros_log::console::style();
            if style.is_active() {
                // rcutils' `{time}` is the wall clock; this port's
                // `nros_platform_time_now_ns` is CLOCK_REALTIME (0: none).
                // SAFETY: takes no arguments; every port defines it.
                let wall = unsafe { crate::generated::nros_platform_time_now_ns() };
                let line =
                    nros_log::console::Line::new(record, &style, (wall != 0).then_some(wall));
                let text = line.as_str().as_bytes();
                // SAFETY: a pointer and length of a live `&str`.
                unsafe { nros_posix_console_write(text.as_ptr(), text.len()) };
                return;
            }
        }
        // Issue 0503 — prefix the rendered line with the record's monotonic
        // stamp as `[sssss.uuuuuu]`. Done by message rewrite because the
        // `nros_platform_log_write` ABI has no timestamp parameter and widening
        // it would touch every platform port; the prefix is additive, not a
        // re-format of the caller's text.
        //
        // Keyed on the STAMP, not on a Cargo feature. In `nros-log` this was
        // `#[cfg(feature = "platform-clock")]`, which cannot follow the sink
        // across a crate boundary without inventing a second feature that means
        // the same thing. A record with no stamp (`0`) is already the "no clock"
        // case, so the runtime check subsumes the cfg — and one branch on a u64
        // is not what a log path is spending its time on.
        if record.timestamp_ns != 0 {
            use core::fmt::Write as _;
            let secs = record.timestamp_ns / 1_000_000_000;
            let micros = (record.timestamp_ns % 1_000_000_000) / 1_000;
            let mut buf = FormatBuffer::new();
            let _ = core::write!(buf, "[{secs:5}.{micros:06}] {}", record.message);
            emit(record.severity.as_u8(), record.logger_name, buf.as_str());
            return;
        }
        emit(record.severity.as_u8(), record.logger_name, record.message);
    }

    fn flush(&self) {
        // SAFETY: no args, no preconditions.
        unsafe { crate::generated::nros_platform_log_flush() };
    }

    /// Issue 2762 -- a property of the linked PORT, stated by the feature
    /// that port's build enables (`reentrant-log-write`).
    fn reentrant(&self) -> bool {
        cfg!(feature = "reentrant-log-write")
    }
}

// The POSIX port's own entry (`nros-platform-posix/src/platform.c`), not
// part of `<nros/platform.h>`: one already-rendered console line, written
// under the port's log lock.
#[cfg(all(feature = "posix-c-port", not(target_os = "nuttx")))]
unsafe extern "C" {
    fn nros_posix_console_write(line: *const u8, len: usize);
}

fn emit(severity: u8, name: &str, msg: &str) {
    let name = name.as_bytes();
    let msg = msg.as_bytes();
    // SAFETY: pointers come from `&str` references that outlive the call;
    // lengths match.
    unsafe {
        crate::generated::nros_platform_log_write(
            severity,
            name.as_ptr(),
            name.len(),
            msg.as_ptr(),
            msg.len(),
        );
    }
}

static PLATFORM_SINK: PlatformSink = PlatformSink;

/// The default sink list: just [`PlatformSink`].
#[must_use]
pub fn default_sinks() -> &'static [&'static dyn LogSink] {
    static SINKS: &[&dyn LogSink] = &[&PLATFORM_SINK];
    SINKS
}

/// Install [`default_sinks`] as the global sink list.
///
/// Convenience for the common boot funnel; equivalent to
/// `nros_log::init(default_sinks())`, and it drains anything
/// `nros_log::early` held before this point.
pub fn init_default() {
    nros_log::init(default_sinks());
}

/// Install [`default_sinks`] only if no sink is installed yet, and say whether
/// it did.
///
/// For a `main` that opens an executor without a board entry. `nros_log` holds
/// every record until something installs a sink, and nothing else on that road
/// does, so the framework's warnings (a full receive ring, a QoS depth cut to
/// the ring) were never printed. Sinks the program installed itself are kept.
/// Like [`init_default`], it replays what was held.
// GitHub #6985.
pub fn init_default_if_none() -> bool {
    if nros_log::sinks_installed() {
        return false;
    }
    init_default();
    true
}

/// Route the `log` FACADE (`log::info!` in an application body) into the same
/// sink list [`init_default`] installs, so one funnel carries both.
///
/// A Zephyr Rust image used `zephyr::set_logger()` for this, and with
/// `CONFIG_LOG` in full mode that logger exists only under `CONFIG_RUST_ALLOC`
/// — the zephyr-lang-rust allocator that put a SECOND, unpriced heap under
/// every Zephyr Rust image (host glibc on an XRCE native_sim image). That
/// allocator is now refused; this is what replaces the logger it carried.
/// Idempotent; a second `log::Log` already installed is left in place, which is
/// the `log` crate's own rule.
#[cfg(feature = "log-compat")]
pub fn install_log_crate_bridge() {
    let _ = nros_log::log_compat::install_log_crate_bridge();
}
