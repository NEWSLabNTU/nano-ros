//! How a console sink lays out a line: rcutils' two console variables.
//!
//! A ROS 2 user sets `RCUTILS_CONSOLE_OUTPUT_FORMAT` and
//! `RCUTILS_COLORIZED_OUTPUT` to shape what a node prints. nano-ros honours
//! both in the Linux console sink. This module holds the style and the
//! rendering; it reads no environment itself (the reader is `nros-env`, which
//! depends on this crate): the hosted boot resolver reads
//! the two variables and calls [`set_style`], and a console sink asks
//! [`style`] and renders with [`render`].
//!
//! The format's tokens are rcutils' own: `{severity}`, `{name}`, `{message}`,
//! `{function_name}`, `{file_name}`, `{line_number}`, `{time}` and
//! `{time_as_nanoseconds}`. A record carries no function name, so
//! `{function_name}` renders empty; `{time}` (`seconds.nanoseconds`) and
//! `{time_as_nanoseconds}` are the wall clock (time since the UNIX epoch, as
//! rcutils prints them) when the sink passes one, and the record's monotonic
//! stamp on a board without a wall clock; any other `{word}` is copied as
//! written, as rcutils does.

// Design: RFC-0140 D9 and Decision 5 (phase-581 W14).

use core::{
    ffi::{CStr, c_char},
    fmt::{self, Write},
};

use portable_atomic::{AtomicPtr, AtomicU8, Ordering};

use crate::{Record, Severity};

/// The console style the process was started with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ConsoleStyle {
    /// `RCUTILS_CONSOLE_OUTPUT_FORMAT`; `None` keeps the sink's own layout.
    pub format: Option<&'static str>,
    /// `RCUTILS_COLORIZED_OUTPUT`: `Some(true)` colours each line by its
    /// severity, `Some(false)` never does, `None` keeps the sink's default
    /// (no colour).
    pub colorized: Option<bool>,
}

impl ConsoleStyle {
    /// Whether a sink must render the line itself rather than in its own
    /// layout: a format is set, or colour is on.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.format.is_some() || self.colorized == Some(true)
    }
}

/// The format, as the NUL-terminated string the environment holds (NULL: none).
static FORMAT: AtomicPtr<c_char> = AtomicPtr::new(core::ptr::null_mut());
/// 0: unset, 1: off, 2: on.
static COLORIZED: AtomicU8 = AtomicU8::new(0);

/// Install the console style. `format` is a C string that lives for the
/// process (a process environment value); an empty one is no format.
pub fn set_style(format: Option<&'static CStr>, colorized: Option<bool>) {
    let ptr = format
        .filter(|f| !f.is_empty())
        .map_or(core::ptr::null_mut(), |f| f.as_ptr().cast_mut());
    FORMAT.store(ptr, Ordering::Release);
    COLORIZED.store(
        match colorized {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        },
        Ordering::Release,
    );
}

/// The installed console style.
#[must_use]
pub fn style() -> ConsoleStyle {
    let ptr = FORMAT.load(Ordering::Acquire);
    let format = if ptr.is_null() {
        None
    } else {
        // SAFETY: `set_style` stored a pointer to a NUL-terminated string
        // that lives for the process.
        unsafe { CStr::from_ptr(ptr) }.to_str().ok()
    };
    let colorized = match COLORIZED.load(Ordering::Acquire) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    };
    ConsoleStyle { format, colorized }
}

/// rcutils' colour for a severity (`logging.c`): debug green, info the
/// terminal's default, warn yellow, error and fatal red.
fn colour(severity: Severity) -> &'static str {
    match severity {
        Severity::Trace | Severity::Debug => "\x1b[32m",
        Severity::Info => "\x1b[0m",
        Severity::Warn => "\x1b[33m",
        Severity::Error | Severity::Fatal => "\x1b[31m",
    }
}

const RESET: &str = "\x1b[0m";

/// The record's stamp as `seconds.microseconds`, the layout every console
/// sink of this tree prints (`[    1.234567]`).
fn stamp(out: &mut dyn Write, ns: u64) -> fmt::Result {
    let secs = ns / 1_000_000_000;
    let micros = (ns % 1_000_000_000) / 1_000;
    write!(out, "[{secs:5}.{micros:06}] ")
}

/// The sink's own layout, `[INFO] name: [    1.234567] message`: what the
/// POSIX port prints when no format is set.
fn default_layout(out: &mut dyn Write, r: &Record<'_>) -> fmt::Result {
    write!(out, "[{}] ", r.severity.as_str())?;
    if !r.logger_name.is_empty() {
        write!(out, "{}: ", r.logger_name)?;
    }
    if r.timestamp_ns != 0 {
        stamp(out, r.timestamp_ns)?;
    }
    out.write_str(r.message)
}

/// One rcutils token's value, or `None` for a word rcutils does not know.
fn token(out: &mut dyn Write, word: &str, r: &Record<'_>, time_ns: u64) -> Option<fmt::Result> {
    Some(match word {
        "severity" => out.write_str(r.severity.as_str()),
        "name" => out.write_str(r.logger_name),
        "message" => out.write_str(r.message),
        "function_name" => Ok(()),
        "file_name" => out.write_str(r.file),
        "line_number" => write!(out, "{}", r.line),
        "time" => write!(
            out,
            "{}.{:09}",
            time_ns / 1_000_000_000,
            time_ns % 1_000_000_000
        ),
        "time_as_nanoseconds" => write!(out, "{time_ns}"),
        _ => return None,
    })
}

/// `format` with each rcutils token replaced by the record's value.
fn formatted(out: &mut dyn Write, format: &str, r: &Record<'_>, time_ns: u64) -> fmt::Result {
    let mut rest = format;
    while let Some(open) = rest.find('{') {
        out.write_str(&rest[..open])?;
        let after = &rest[open..];
        match after.find('}') {
            Some(close) => {
                let word = &after[1..close];
                match token(out, word, r, time_ns) {
                    Some(res) => res?,
                    None => out.write_str(&after[..=close])?,
                }
                rest = &after[close + 1..];
            }
            None => {
                out.write_str(after)?;
                rest = "";
            }
        }
    }
    out.write_str(rest)
}

/// Render `r` as one console line (no newline) in `style`: the format when
/// one is set, the sink's own layout otherwise, wrapped in the severity's
/// colour when colour is on. `wall_ns` is the wall clock (nanoseconds since
/// the UNIX epoch) for the format's `{time}` tokens, `None` on a board without
/// one, where they read the record's monotonic stamp.
///
/// # Errors
///
/// What `out` returns.
pub fn render(
    out: &mut dyn Write,
    r: &Record<'_>,
    style: &ConsoleStyle,
    wall_ns: Option<u64>,
) -> fmt::Result {
    let colour_on = style.colorized == Some(true);
    if colour_on {
        out.write_str(colour(r.severity))?;
    }
    match style.format {
        Some(f) => formatted(out, f, r, wall_ns.unwrap_or(r.timestamp_ns))?,
        None => default_layout(out, r)?,
    }
    if colour_on {
        out.write_str(RESET)?;
    }
    Ok(())
}

/// Capacity of [`Line`]: a format around a full message body.
pub const LINE_CAPACITY: usize = crate::format_buffer_capacity() * 2 + 128;

/// A stack buffer for one rendered console line. A line past
/// [`LINE_CAPACITY`] is cut at a character boundary.
pub struct Line(heapless::String<LINE_CAPACITY>);

impl Line {
    /// Render `r` in `style` ([`render`]).
    #[must_use]
    pub fn new(r: &Record<'_>, style: &ConsoleStyle, wall_ns: Option<u64>) -> Self {
        let mut line = Self(heapless::String::new());
        let _ = render(&mut line, r, style, wall_ns);
        line
    }

    /// The rendered line.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let room = LINE_CAPACITY - self.0.len();
        let mut cut = s.len().min(room);
        while cut > 0 && !s.is_char_boundary(cut) {
            cut -= 1;
        }
        let _ = self.0.push_str(&s[..cut]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::string::String;

    fn record(message: &str) -> Record<'_> {
        Record {
            severity: Severity::Warn,
            logger_name: "talker",
            message,
            file: "src/main.c",
            line: 42,
            timestamp_ns: 1_500_000_000,
        }
    }

    fn show(r: &Record<'_>, style: &ConsoleStyle) -> String {
        let mut s = String::new();
        render(&mut s, r, style, None).unwrap();
        s
    }

    #[test]
    fn a_format_replaces_rcutils_tokens_and_copies_unknown_words() {
        let style = ConsoleStyle {
            format: Some("[{severity}] {message}"),
            colorized: None,
        };
        assert_eq!(show(&record("hello"), &style), "[WARN] hello");
        let style = ConsoleStyle {
            format: Some("{name}|{file_name}:{line_number}|{time}|{function_name}|{nope}|{"),
            colorized: Some(false),
        };
        assert_eq!(
            show(&record("x"), &style),
            "talker|src/main.c:42|1.500000000||{nope}|{"
        );
    }

    #[test]
    fn time_tokens_read_the_wall_clock_when_the_sink_has_one() {
        let style = ConsoleStyle {
            format: Some("{time} {time_as_nanoseconds}"),
            colorized: None,
        };
        let mut s = String::new();
        render(
            &mut s,
            &record("x"),
            &style,
            Some(1_700_000_000_000_000_042),
        )
        .unwrap();
        assert_eq!(s, "1700000000.000000042 1700000000000000042");
        // No wall clock: the record's monotonic stamp.
        assert_eq!(show(&record("x"), &style), "1.500000000 1500000000");
    }

    #[test]
    fn colour_wraps_the_line_and_no_format_keeps_the_sink_layout() {
        let style = ConsoleStyle {
            format: None,
            colorized: Some(true),
        };
        assert_eq!(
            show(&record("hi"), &style),
            "\x1b[33m[WARN] talker: [    1.500000] hi\x1b[0m"
        );
        assert!(!ConsoleStyle::default().is_active());
        assert!(
            !ConsoleStyle {
                format: None,
                colorized: Some(false)
            }
            .is_active()
        );
    }

    #[test]
    fn a_line_is_cut_at_its_capacity_on_a_character_boundary() {
        let long: String = core::iter::repeat_n('\u{e9}', LINE_CAPACITY).collect();
        let style = ConsoleStyle {
            format: Some("{message}{message}"),
            colorized: None,
        };
        let r = record(&long);
        let line = Line::new(&r, &style, None);
        assert!(line.as_str().len() <= LINE_CAPACITY);
        assert!(line.as_str().len() > LINE_CAPACITY - 2);
        assert!(line.as_str().chars().all(|c| c == '\u{e9}'));
    }
}
