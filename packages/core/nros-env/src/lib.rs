//! The one run-time reader of nano-ros environment variables.
//!
//! A variable the running process reads is an `env` row of the configuration
//! registry: core's rows are generated into [`CORE_ROWS`] from
//! `packages/tooling/nros-zephyr-build/knobs.toml`, and a package's rows into
//! its own `$OUT_DIR/nros_knobs.rs` (`nros_knob_build::emit`) or, for a package
//! whose code is C, its generated `<owner>_env.h`. This crate holds the one
//! `getenv` call and the decisions every reader shares:
//!
//! * [`get`]: the value, or `None` where the target has no environment;
//! * [`resolve`]: the environment over the image's statement, with one warning
//!   when both set a value and they differ;
//! * [`notice_if_set`] and [`refuse_if_set`]: what an IGNORE and a REFUSE row
//!   do when the variable is set;
//! * [`sweep`]: the startup walk over a table of rows: every `run:` retired
//!   spelling is refused naming its replacement, every REFUSE row whose
//!   condition holds refuses, and every IGNORE row that is set gets its
//!   notice;
//! * [`notice_rmw_implementation`]: `RMW_IMPLEMENTATION`'s notice, printed
//!   only when it names a backend other than the image's;
//! * a once-per-row atomic bitset, so a row warns, notices or refuses in the
//!   log at most once per process, however many sessions, tiers or levels
//!   resolve it;
//! * the operational rows' readers ([`entry_spin`] and its siblings, [`path`],
//!   [`is_on`]): each variable read by one function, whatever road reads it;
//! * the C ABI behind `<nros/env.h>` (`nros_env_get`, `nros_env_resolve_str`,
//!   `nros_env_resolve_u32`, `nros_env_notice_if_set`,
//!   `nros_env_refuse_retired`, `nros_env_warn_once`,
//!   `nros_env_entry_spin_ms`), so a C or C++ backend reads through the same
//!   rules.
//!
//! **Which targets have an environment.** A Linux process with a C library and
//! a NuttX process. Everywhere else, Zephyr `native_sim` included (its
//! picolibc `getenv` returns NULL for every name), [`get`] is
//! compiled to "always unset" and no `getenv` is referenced, so the crate and
//! every package's rows still build into an image with no environment.
//!
//! Warnings go to logger `nros.env` through `nros_log`, never a raw stderr
//! write (on Zephyr `native_sim` a Rust stdio write is fatal).

// Design: RFC-0140 D11 (this crate), D8-D10 and Decisions 8-9 (which targets
// have an environment); RFC-0102 (logging); issue 0589 (why never stderr).

#![no_std]

#[cfg(test)]
extern crate std;

use core::{
    ffi::{CStr, c_char, c_int},
    fmt,
};

// Generated beside knob_registry.rs, so rustfmt leaves it as written.
#[rustfmt::skip]
mod rows;
pub use rows::*;

// RFC-0140 D8, Decision 9.
/// Whether this target is a process with an environment to read: a Linux
/// process with a C library, or a NuttX process.
pub const HAS_ENVIRONMENT: bool = cfg!(any(target_os = "linux", target_os = "nuttx"));

// RFC-0140 D9.
/// What a running process does with a set variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// Read: the value overrides the statement, warned once on a mismatch.
    Respect,
    /// Not read; a notice says so.
    Ignore,
    /// The process refuses to start.
    Refuse,
    /// Registered and read, with no statement rule (tooling and test controls).
    Listed,
}

// RFC-0140 D4.
/// A spelling a row replaced on the `run:` road. Set, it refuses the start: an
/// ignored old name would be a silent default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retired {
    /// The old variable.
    pub spelling: &'static str,
    /// For a manual retirement, what to do instead; `None` when the row's own
    /// variable replaces it.
    pub instead: Option<&'static str>,
}

/// One variable a running process reads, as the registry declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvRow {
    /// The variable.
    pub name: &'static str,
    pub disposition: Disposition,
    /// The statement or knob key the value is compared with (`domain_id`).
    pub stated: Option<&'static str>,
    /// The condition a REFUSE row refuses under: `NAME=VALUE` clauses joined
    /// by `&&` (`ROS_SECURITY_ENABLE=true && ROS_SECURITY_STRATEGY=Enforce`).
    /// Set while it does not hold, the row is ignored with a notice
    /// ([`sweep`]).
    pub condition: Option<&'static str>,
    /// For a refused variable: what to do instead.
    pub instead: Option<&'static str>,
    pub help: &'static str,
    /// An IGNORE row's values that are stock ROS 2's own default, so setting
    /// one changes nothing in stock ROS either and is not noticed
    /// (`ROS_LOCALHOST_ONLY=0`). Compared exactly.
    pub silent: &'static [&'static str],
    /// The `run:` spellings this row replaced.
    pub retired: &'static [Retired],
}

/// Why the process must not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// A retired spelling is set. `replacement` is the variable to set
    /// instead; `instead` the text of a manual retirement.
    Retired {
        name: &'static str,
        replacement: &'static str,
        instead: Option<&'static str>,
    },
    /// A REFUSE row is set.
    Refused {
        name: &'static str,
        instead: Option<&'static str>,
    },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Refusal::Retired {
                name,
                instead: Some(instead),
                ..
            } => write!(f, "{name} is retired and no longer read: use {instead}"),
            Refusal::Retired {
                name, replacement, ..
            } => retired_text(f, name, replacement),
            Refusal::Refused { name, instead } => {
                write!(f, "{name} is set, and nano-ros refuses to start with it")?;
                match instead {
                    Some(i) => write!(f, ": {i}"),
                    None => Ok(()),
                }
            }
        }
    }
}

/// The refusal of a mechanically retired spelling, in the words the boot
/// resolver has always used (`BootConfigError::RetiredEnvVar`).
fn retired_text(f: &mut dyn fmt::Write, name: &str, replacement: &str) -> fmt::Result {
    write!(
        f,
        "{name} is retired and no longer read; set {replacement} instead (unset {name})"
    )
}

/// A set value that does not parse as the row's type (`ROS_DOMAIN_ID=abc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed {
    pub name: &'static str,
}

// ---------------------------------------------------------------------------
// The one `getenv`.
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "linux", target_os = "nuttx"))]
mod sys {
    use core::ffi::{CStr, c_char};

    unsafe extern "C" {
        fn getenv(name: *const c_char) -> *const c_char;
    }

    /// `$NAME` as a C string, or `None` when unset.
    pub fn getenv_c(name: &CStr) -> Option<&'static CStr> {
        // SAFETY: `name` is NUL-terminated; `getenv` returns NULL or a pointer
        // to a NUL-terminated string in the process environment, which lives
        // for the process (nothing in nano-ros calls `setenv` after boot).
        unsafe {
            let p = getenv(name.as_ptr());
            (!p.is_null()).then(|| CStr::from_ptr(p))
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "nuttx")))]
mod sys {
    use core::ffi::CStr;

    /// No environment on this target: every variable is unset.
    pub fn getenv_c(_name: &CStr) -> Option<&'static CStr> {
        None
    }
}

/// `name` as a NUL-terminated buffer; `None` for a name no row can have
/// (longer than 63 bytes, or holding a NUL).
fn c_name(name: &str, buf: &mut [u8; 64]) -> bool {
    if name.len() >= buf.len() || name.as_bytes().contains(&0) {
        return false;
    }
    buf[..name.len()].copy_from_slice(name.as_bytes());
    buf[name.len()] = 0;
    true
}

/// Whether `$name` is set at all, whatever its bytes (a retired spelling
/// refuses on presence: an empty or non-UTF-8 value is still somebody's
/// intent).
fn is_set(name: &str) -> bool {
    let mut buf = [0u8; 64];
    c_name(name, &mut buf)
        && CStr::from_bytes_until_nul(&buf)
            .ok()
            .and_then(sys::getenv_c)
            .is_some()
}

/// `$name` as UTF-8, or `None` when unset or not UTF-8.
///
/// The reader for a variable that is not yet a row. A row is read with
/// [`get`].
// phase-581 W11's gate counts the callers of this one.
#[must_use]
pub fn get_name(name: &str) -> Option<&'static str> {
    let mut buf = [0u8; 64];
    if !c_name(name, &mut buf) {
        return None;
    }
    sys::getenv_c(CStr::from_bytes_until_nul(&buf).ok()?)?
        .to_str()
        .ok()
}

/// The row's value, or `None` when unset, not UTF-8, or the target has no
/// environment.
#[must_use]
pub fn get(row: &EnvRow) -> Option<&'static str> {
    get_name(row.name)
}

/// The row's value as the NUL-terminated string the environment holds, for a
/// reader that keeps it as a C string (the console sink's format), or `None`
/// when unset or the target has no environment.
#[must_use]
pub fn get_cstr(row: &EnvRow) -> Option<&'static CStr> {
    let mut buf = [0u8; 64];
    if !c_name(row.name, &mut buf) {
        return None;
    }
    sys::getenv_c(CStr::from_bytes_until_nul(&buf).ok()?)
}

// ---------------------------------------------------------------------------
// The once-per-row bitset.
// ---------------------------------------------------------------------------

/// The row warned that the environment overrides its statement.
const WARNED: u8 = 1;
/// The row's IGNORE notice was printed.
const NOTICED: u8 = 2;
/// The row's refusal was logged.
const REFUSED: u8 = 4;

#[cfg(any(target_os = "linux", target_os = "nuttx"))]
mod once {
    use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

    /// More slots than the registry has rows (core and every in-tree package
    /// together hold fewer than 50); a full table answers "first" again,
    /// which costs a repeated line, never a lost one.
    const SLOTS: usize = 128;
    static KEYS: [AtomicU32; SLOTS] = [const { AtomicU32::new(0) }; SLOTS];
    static BITS: [AtomicU8; SLOTS] = [const { AtomicU8::new(0) }; SLOTS];

    /// A row's key: the FNV-1a hash of its variable name, never 0. Keyed by
    /// NAME, so a C caller's string and a Rust row's `&'static str` for one
    /// variable share a bit.
    fn key(name: &str) -> u32 {
        let mut h: u32 = 0x811c_9dc5;
        for b in name.bytes() {
            h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
        h | 1
    }

    /// True the first time `bit` is claimed for `name` in this process.
    pub fn first(name: &str, bit: u8) -> bool {
        let k = key(name);
        let start = k as usize % SLOTS;
        for i in 0..SLOTS {
            let slot = (start + i) % SLOTS;
            let cur = KEYS[slot].load(Ordering::Acquire);
            let owned = cur == k
                || (cur == 0
                    && match KEYS[slot].compare_exchange(0, k, Ordering::AcqRel, Ordering::Acquire)
                    {
                        Ok(_) => true,
                        Err(now) => now == k,
                    });
            if owned {
                return BITS[slot].fetch_or(bit, Ordering::AcqRel) & bit == 0;
            }
        }
        true
    }
}

#[cfg(not(any(target_os = "linux", target_os = "nuttx")))]
mod once {
    /// No environment, so no row is ever set and nothing is ever printed.
    pub fn first(_name: &str, _bit: u8) -> bool {
        true
    }
}

static LOGGER: nros_log::Logger = nros_log::Logger::new("nros.env");

fn logger() -> &'static nros_log::Logger {
    nros_log::register_logger(&LOGGER)
}

// ---------------------------------------------------------------------------
// The decisions.
// ---------------------------------------------------------------------------

/// A value a row parses to.
pub trait EnvValue: Copy + PartialEq + fmt::Display {
    /// The set text as a value: `Ok(None)` when the text means unset,
    /// `Err(())` when it is malformed.
    #[allow(clippy::result_unit_err)]
    fn from_env(text: &'static str) -> Result<Option<Self>, ()>;
}

/// Text is taken as set, an empty value included: an empty `NROS_LOCATOR` is
/// the environment's answer (the backend's default locator), and a reader
/// that means "empty is unset" filters it before comparing.
// issue 0330.
impl EnvValue for &str {
    fn from_env(text: &'static str) -> Result<Option<Self>, ()> {
        Ok(Some(text))
    }
}

/// A decimal integer, surrounding blanks ignored; an empty value is unset.
impl EnvValue for u32 {
    fn from_env(text: &'static str) -> Result<Option<Self>, ()> {
        let t = text.trim();
        if t.is_empty() {
            return Ok(None);
        }
        t.parse().map(Some).map_err(|_| ())
    }
}

// issue 2714's user ruling.
/// Where the environment overrides a statement: `(env, stated)` exactly when
/// both give a value and they differ. An unstated value has nothing to
/// override, and an equal one changes nothing.
pub fn overrides<T: PartialEq>(env: Option<T>, stated: Option<T>) -> Option<(T, T)> {
    match (env, stated) {
        (Some(e), Some(s)) if e != s => Some((e, s)),
        _ => None,
    }
}

/// Where a statement lives, for the warning's words: `system.toml` unless a
/// row's statement is somewhere else (the launch file's node identity, the
/// middleware file's session mode).
const SYSTEM_TOML: &str = "system.toml";

/// Warn, once per row, that the environment overrides the statement.
fn warn_override(
    name: &str,
    stated_key: Option<&str>,
    env: &dyn fmt::Display,
    stated: &dyn fmt::Display,
) {
    warn_override_in(name, SYSTEM_TOML, stated_key, env, stated);
}

/// [`warn_override`], naming the place the statement lives:
/// `NROS_SESSION_MODE=peer overrides the session file's mode=client`.
fn warn_override_in(
    name: &str,
    source: &str,
    stated_key: Option<&str>,
    env: &dyn fmt::Display,
    stated: &dyn fmt::Display,
) {
    if once::first(name, WARNED) {
        nros_log::log_warn!(
            logger(),
            "{}={} overrides {}'s {}={}",
            name,
            env,
            source,
            stated_key.unwrap_or("value"),
            stated
        );
    }
}

/// The row's value with the environment over `stated`; when both are set and
/// differ, one warning per process names both:
/// `ROS_DOMAIN_ID=7 overrides system.toml's domain_id=42`.
///
/// `stated` is what the image's build inputs state and nothing else, never a
/// built-in default: a default is not a statement, and warning against one
/// would report every override.
///
/// # Errors
///
/// [`Malformed`] when the set text does not parse as `T`.
pub fn resolve<T: EnvValue>(row: &EnvRow, stated: Option<T>) -> Result<Option<T>, Malformed> {
    let env = match get(row) {
        None => None,
        Some(text) => T::from_env(text).map_err(|()| Malformed { name: row.name })?,
    };
    if let Some((e, s)) = overrides(env, stated) {
        warn_override(row.name, row.stated, &e, &s);
    }
    Ok(env.or(stated))
}

/// [`resolve`] for a row whose statement is not in `system.toml`: `source`
/// names where it is (`"the launch"`, `"the session file"`) and `key` what it
/// is called there, for the warning's words
/// (`NROS_SESSION_MODE=peer overrides the session file's mode=client`). The
/// decision is [`resolve`]'s.
///
/// # Errors
///
/// [`Malformed`] when the set text does not parse as `T`.
pub fn resolve_from<T: EnvValue>(
    row: &EnvRow,
    stated: Option<T>,
    source: &str,
    key: &str,
) -> Result<Option<T>, Malformed> {
    let env = match get(row) {
        None => None,
        Some(text) => T::from_env(text).map_err(|()| Malformed { name: row.name })?,
    };
    if let Some((e, s)) = overrides(env, stated) {
        warn_override_in(row.name, source, Some(key), &e, &s);
    }
    Ok(env.or(stated))
}

/// [`resolve_from`] for a patterned row, whose variable is the pattern filled
/// in (`NROS_BRIDGE_<N>_DOMAIN` with `<N>` replaced by a domain's name):
/// `name` is the filled-in variable, and the once-per-row bit is keyed on it, so each
/// instance warns once. Returns `Err(())` when the set text does not parse as
/// `T` (the caller names the variable; a pattern has no `&'static` name).
///
/// # Errors
///
/// The set text does not parse as `T`.
// RFC-0140 D9: `pattern = true` rows.
#[allow(clippy::result_unit_err)]
pub fn resolve_named_from<T: EnvValue>(
    name: &str,
    stated: Option<T>,
    source: &str,
    key: &str,
) -> Result<Option<T>, ()> {
    let env = match get_name(name) {
        None => None,
        Some(text) => T::from_env(text)?,
    };
    if let Some((e, s)) = overrides(env, stated) {
        warn_override_in(name, source, Some(key), &e, &s);
    }
    Ok(env.or(stated))
}

/// Warn once per process for `row`, in the row's own words: for a variable
/// whose comparison with the statement is not one value against another (a
/// file the environment replaces or composes with, a key override). Returns
/// whether this call printed it.
// RFC-0140 D9: the middleware file rows.
pub fn warn_once(row: &EnvRow, message: fmt::Arguments<'_>) -> bool {
    warn_once_keyed(row.name, message)
}

/// [`warn_once`], with its once-per-process bit keyed on `key` rather than a
/// row's name: for a second, distinct warning one row can give (a
/// `ZENOH_CONFIG_OVERRIDE` key against another variable, beside its warning
/// against the baked file). Use a key no variable has (`ROW:what`).
pub fn warn_once_keyed(key: &str, message: fmt::Arguments<'_>) -> bool {
    let first = once::first(key, WARNED);
    if first {
        nros_log::log_warn!(logger(), "{}", message);
    }
    first
}

/// An IGNORE row: when the variable is set, say once that nano-ros does not
/// read it. A value in the row's [`EnvRow::silent`] list (stock ROS 2's own
/// default) is not noticed. Returns whether it is set.
pub fn notice_if_set(row: &EnvRow) -> bool {
    notice_name(row.name, row.help, row.silent)
}

fn notice_name(name: &str, help: &str, silent: &[&str]) -> bool {
    if !is_set(name) {
        return false;
    }
    if get_name(name).is_some_and(|v| silent.contains(&v)) {
        return true;
    }
    if once::first(name, NOTICED) {
        nros_log::log_info!(
            logger(),
            "{} is set, but nano-ros does not read it: {}",
            name,
            help
        );
    }
    true
}

fn refuse(r: Refusal, key: &str) -> Refusal {
    if once::first(key, REFUSED) {
        nros_log::log_error!(logger(), "{}", r);
    }
    r
}

/// A REFUSE row: when the variable is set, the process must not start.
///
/// # Errors
///
/// [`Refusal::Refused`], logged once.
pub fn refuse_if_set(row: &EnvRow) -> Result<(), Refusal> {
    if !is_set(row.name) {
        return Ok(());
    }
    Err(refuse(
        Refusal::Refused {
            name: row.name,
            instead: row.instead,
        },
        row.name,
    ))
}

/// Refuse any set `run:` spelling the row replaced.
///
/// # Errors
///
/// [`Refusal::Retired`] for the first set one, logged once.
pub fn refuse_retired(row: &EnvRow) -> Result<(), Refusal> {
    for r in row.retired {
        if is_set(r.spelling) {
            return Err(refuse(
                Refusal::Retired {
                    name: r.spelling,
                    replacement: row.name,
                    instead: r.instead,
                },
                r.spelling,
            ));
        }
    }
    Ok(())
}

// RFC-0140 D9, ruled 2026-11-21 (off until measured); phase-581 W14 measured
// each notice and turned them on.
/// Whether [`sweep`] prints the notice of a set IGNORE row.
pub const SWEEP_NOTICES: bool = true;

/// Whether every clause of a REFUSE row's `condition` holds: clauses are
/// `NAME=VALUE`, joined by `&&`, each true when `$NAME` is exactly `VALUE`
/// (`ROS_SECURITY_ENABLE=true && ROS_SECURITY_STRATEGY=Enforce`, rcl's own
/// spellings of "security on" and "enforced"). A clause without `=` never
/// holds, so a malformed condition refuses nothing.
fn condition_holds(condition: &str) -> bool {
    condition.split("&&").all(|clause| {
        clause
            .split_once('=')
            .is_some_and(|(name, value)| get_name(name.trim()) == Some(value.trim()))
    })
}

/// A REFUSE row with a `condition`: refuse when the row is set and the
/// condition holds; set otherwise, the row is not read, and (with `notices`)
/// says so like an IGNORE row.
fn refuse_conditioned(row: &EnvRow, condition: &str, notices: bool) -> Result<(), Refusal> {
    if !is_set(row.name) {
        return Ok(());
    }
    if condition_holds(condition) {
        return refuse_if_set(row);
    }
    if notices {
        notice_if_set(row);
    }
    Ok(())
}

// RFC-0140 D11.
/// The startup sweep over a table of rows: every `run:` retired spelling
/// refuses, every REFUSE row that is set refuses (a row with a `condition`
/// only when it holds, and is otherwise noticed as ignored), and, when
/// [`SWEEP_NOTICES`] is on, every IGNORE row that is set prints its notice.
///
/// Walks the whole table, so each problem is logged (once per process) even
/// after the first refusal, and returns that first refusal. Safe to call on
/// every resolve: the bitset keeps the log to one line per row.
///
/// An IGNORE row compared with a statement (`RMW_IMPLEMENTATION`, against
/// the image's backend) is its own reader's to decide
/// ([`notice_rmw_implementation`]).
///
/// # Errors
///
/// The first [`Refusal`] in table order.
pub fn sweep(table: &[&EnvRow]) -> Result<(), Refusal> {
    sweep_with(table, SWEEP_NOTICES)
}

/// [`sweep`], with the IGNORE notices on or off.
fn sweep_with(table: &[&EnvRow], notices: bool) -> Result<(), Refusal> {
    let mut first = Ok(());
    for row in table {
        let verdict = refuse_retired(row).and_then(|()| match row.disposition {
            Disposition::Ignore if notices && row.stated.is_none() => {
                notice_if_set(row);
                Ok(())
            }
            Disposition::Refuse => match row.condition {
                None => refuse_if_set(row),
                Some(c) => refuse_conditioned(row, c, notices),
            },
            _ => Ok(()),
        });
        if first.is_ok() {
            first = verdict;
        }
    }
    first
}

// RFC-0140 D9: what keeps the common case silent. Derived from the
// backend's own implementation identifier rather than a table of backend
// names, which a core crate may not hold (RFC-0071 D2): `rmw_zenoh_cpp`
// names `zenoh`, `rmw_cyclonedds_cpp` `cyclonedds`, `rmw_microxrcedds`
// `xrce`, and `rmw_fastrtps_cpp` none of them.
/// Whether the stock RMW library `library` stands for the backend whose
/// implementation identifier is `backend`: the library's stem (its name
/// without the `rmw_` prefix and the `_cpp` suffix) contains the identifier.
#[must_use]
pub fn rmw_library_names(library: &str, backend: &str) -> bool {
    let stem = library.strip_prefix("rmw_").unwrap_or(library);
    let stem = stem.strip_suffix("_cpp").unwrap_or(stem);
    !backend.is_empty() && stem.contains(backend)
}

/// `RMW_IMPLEMENTATION`'s notice: nano-ros links its backends at build time
/// and never loads one by this variable, so when it names a backend other
/// than `image` (the backend the image's session opens on, by its
/// implementation identifier, [`rmw_library_names`]), say once that
/// it is not read. Silent when unset or empty, and when it names the image's
/// own backend, which is what a sourced ROS shell for that backend sets.
/// `image` is `None` when the backend is not known; any set value is then
/// noticed. Returns whether this call printed the notice.
pub fn notice_rmw_implementation(image: Option<&str>) -> bool {
    let Some(library) = get(&RMW_IMPLEMENTATION).filter(|v| !v.is_empty()) else {
        return false;
    };
    if image.is_some_and(|b| rmw_library_names(library, b)) {
        return false;
    }
    if !once::first(RMW_IMPLEMENTATION.name, NOTICED) {
        return false;
    }
    nros_log::log_info!(
        logger(),
        "{}={} is set, but nano-ros does not read it: this image's backend is {} \
         (an image links its backends at build time; NROS_RMW picks among them)",
        RMW_IMPLEMENTATION.name,
        library,
        image.unwrap_or("not known")
    );
    true
}

// ---------------------------------------------------------------------------
// The operational rows (RFC-0140 D9: registered, read here, no statement rule).
// ---------------------------------------------------------------------------

// phase-581 W15: `NROS_ENTRY_SPIN_MS` had seven readers with four spellings
// of the parse (a prefix of digits in the C funnel, `u32` and `u64` widths,
// `forever` known to one of them); this is the one.
/// What `NROS_ENTRY_SPIN_MS` asks of a hosted entry's spin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntrySpin {
    /// Unset, empty, `0` or not a number: the entry's own default (run until
    /// signalled, or register and exit, by entry).
    Unbounded,
    /// `forever`: run until signalled, whatever the entry's default.
    Forever,
    /// A positive number of milliseconds: the bounded external-observer run.
    Bounded(u64),
}

/// `NROS_ENTRY_SPIN_MS`: the one reader. Surrounding blanks are ignored; a
/// value that is not `forever` or a whole number of milliseconds is
/// [`EntrySpin::Unbounded`], as every reader before this one treated it.
#[must_use]
pub fn entry_spin() -> EntrySpin {
    let Some(text) = get(&NROS_ENTRY_SPIN_MS).map(str::trim) else {
        return EntrySpin::Unbounded;
    };
    if text == "forever" {
        return EntrySpin::Forever;
    }
    match text.parse::<u64>() {
        Ok(ms) if ms > 0 => EntrySpin::Bounded(ms),
        _ => EntrySpin::Unbounded,
    }
}

/// The bounded run's length in milliseconds, or `None` for any other
/// [`entry_spin`] answer.
#[must_use]
pub fn entry_spin_ms() -> Option<u64> {
    match entry_spin() {
        EntrySpin::Bounded(ms) => Some(ms),
        EntrySpin::Unbounded | EntrySpin::Forever => None,
    }
}

/// A whole number from `row`, or `default` when it is unset or not one.
fn usize_or(row: &EnvRow, default: usize) -> usize {
    get(row)
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

/// `NROS_ENTRY_SPIN_STEP_MS`: the step of a bounded hosted spin, default 10.
#[must_use]
pub fn entry_spin_step_ms() -> usize {
    usize_or(&NROS_ENTRY_SPIN_STEP_MS, 10)
}

/// `NROS_ENTRY_EXPECT_MESSAGE_CALLBACKS`: the message callbacks a bounded
/// hosted spin ends on, 0 for none.
#[must_use]
pub fn entry_expect_message_callbacks() -> usize {
    usize_or(&NROS_ENTRY_EXPECT_MESSAGE_CALLBACKS, 0)
}

/// A path-valued row, an empty value read as unset (the census and profile
/// switches: an empty one is no file to write).
#[must_use]
pub fn path(row: &EnvRow) -> Option<&'static str> {
    get(row).filter(|v| !v.is_empty())
}

/// Whether `row` is set at all, whatever its value (a switch such as
/// `NROS_GRAPH_DUMP` or `NROS_RMW_TRACE_OPEN`).
#[must_use]
pub fn is_on(row: &EnvRow) -> bool {
    is_set(row.name)
}

/// A core row by its variable name.
#[must_use]
pub fn core_row(name: &str) -> Option<&'static EnvRow> {
    CORE_ROWS.iter().copied().find(|r| r.name == name)
}

// ---------------------------------------------------------------------------
// The C ABI (`<nros/env.h>`).
//
// Defined on every target, so a hosted C translation unit links whatever the
// image's environment is; a FREESTANDING one never references these, because
// the header answers NULL inline there. Strings returned point into the
// process environment or are the caller's own `stated`.
// ---------------------------------------------------------------------------

/// # Safety
/// `p` is NULL or a NUL-terminated string that outlives the call.
unsafe fn c_str<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the caller's contract.
    unsafe { CStr::from_ptr(p) }.to_str().ok()
}

/// `getenv(name)`, or NULL where the target has no environment.
///
/// # Safety
/// `name` is NULL or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_env_get(name: *const c_char) -> *const c_char {
    if name.is_null() {
        return core::ptr::null();
    }
    // SAFETY: the caller's contract.
    sys::getenv_c(unsafe { CStr::from_ptr(name) }).map_or(core::ptr::null(), CStr::as_ptr)
}

/// The variable over `stated` (NULL: nothing stated), warning once when both
/// are set and differ. Returns the environment's value, else `stated`.
///
/// # Safety
/// `name` is a NUL-terminated string; `stated` is NULL or one.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_env_resolve_str(
    name: *const c_char,
    stated: *const c_char,
) -> *const c_char {
    // SAFETY: the caller's contract.
    let env = unsafe { nros_env_get(name) };
    if env.is_null() {
        return stated;
    }
    // SAFETY: the caller's contract; `env` came from `getenv`.
    if let (Some(n), Some(e), Some(s)) = unsafe { (c_str(name), c_str(env), c_str(stated)) }
        && e != s
    {
        warn_override(n, core_row(n).and_then(|r| r.stated), &e, &s);
    }
    env
}

/// The variable as a decimal `u32` over `stated` (`has_stated` = 0: nothing
/// stated), warning once when both are set and differ. Returns 1 and writes
/// `*out` when a value results, 0 when none does, -1 when the set text is
/// malformed.
///
/// # Safety
/// `name` is a NUL-terminated string; `out` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_env_resolve_u32(
    name: *const c_char,
    stated: u32,
    has_stated: c_int,
    out: *mut u32,
) -> c_int {
    // SAFETY: the caller's contract.
    let Some(n) = (unsafe { c_str(name) }) else {
        return 0;
    };
    let stated = (has_stated != 0).then_some(stated);
    let env = match get_name(n).map(u32::from_env) {
        None => None,
        Some(Ok(v)) => v,
        Some(Err(())) => return -1,
    };
    if let Some((e, s)) = overrides(env, stated) {
        warn_override(n, core_row(n).and_then(|r| r.stated), &e, &s);
    }
    match env.or(stated) {
        Some(v) => {
            if !out.is_null() {
                // SAFETY: the caller's contract.
                unsafe { *out = v };
            }
            1
        }
        None => 0,
    }
}

/// An IGNORE variable: when set, print once that nano-ros does not read it
/// (`help` says why; NULL takes the core row's). Returns 1 when set.
///
/// # Safety
/// `name` is a NUL-terminated string; `help` is NULL or one.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_env_notice_if_set(name: *const c_char, help: *const c_char) -> c_int {
    // SAFETY: the caller's contract.
    let (Some(n), help) = (unsafe { c_str(name) }, unsafe { c_str(help) }) else {
        return 0;
    };
    let row = core_row(n);
    let help = help.or_else(|| row.map(|r| r.help)).unwrap_or("");
    c_int::from(notice_name(n, help, row.map_or(&[][..], |r| r.silent)))
}

/// A retired spelling: when `retired` is set, log once that it is refused,
/// naming `replacement`. Returns 1 when set (the caller then refuses to start).
///
/// # Safety
/// Both are NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_env_refuse_retired(
    retired: *const c_char,
    replacement: *const c_char,
) -> c_int {
    // SAFETY: the caller's contract.
    let (Some(r), Some(n)) = (unsafe { c_str(retired) }, unsafe { c_str(replacement) }) else {
        return 0;
    };
    if !is_set(r) {
        return 0;
    }
    if once::first(r, REFUSED) {
        struct Line<'a>(&'a str, &'a str);
        impl fmt::Display for Line<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                retired_text(f, self.0, self.1)
            }
        }
        nros_log::log_error!(logger(), "{}", Line(r, n));
    }
    1
}

/// Warn once per process, keyed on `key` (a variable, or a key no variable
/// has for a second warning about one), on logger `nros.env`: a C or C++
/// backend's own words about a variable it reads (the Cyclone backend's
/// "composes with the baked file"). Returns 1 when this call printed it.
///
/// # Safety
/// Both are NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_env_warn_once(key: *const c_char, message: *const c_char) -> c_int {
    // SAFETY: the caller's contract.
    let (Some(k), Some(m)) = (unsafe { c_str(key) }, unsafe { c_str(message) }) else {
        return 0;
    };
    c_int::from(warn_once_keyed(k, format_args!("{m}")))
}

/// `NROS_ENTRY_SPIN_MS` as a C entry's bounded spin in milliseconds:
/// [`entry_spin`]'s bounded length, saturated at `u32::MAX`, or 0 for an
/// unbounded spin (unset, `0`, `forever`, not a number).
#[unsafe(no_mangle)]
pub extern "C" fn nros_env_entry_spin_ms() -> u32 {
    entry_spin_ms().map_or(0, |ms| u32::try_from(ms).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests;
