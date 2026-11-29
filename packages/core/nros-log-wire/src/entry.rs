//! One `.nros_log` entry: what a call site puts in the ELF.
//!
//! ```text
//! offset  size  field
//! 0       1     kind      (KIND_RUST: `{}` syntax; KIND_PRINTF: C printf)
//! 1       1     severity  (the nros-log numbering)
//! 2       4     line      (u32, little-endian)
//! 6       2     fmt_len   (u16, little-endian)
//! 8       2     file_len  (u16, little-endian)
//! 10      ..    fmt bytes, then file bytes
//! ```
//!
//! The entry is 1-aligned, so its offset in the section is exact, and that
//! offset is the record's index. The section is `(INFO)`: never loaded, so the
//! board only ever takes an entry's address, never reads it.

/// The bytes before the format string.
pub const HEADER_LEN: usize = 10;

/// A Rust call site: `core::fmt` syntax.
pub const KIND_RUST: u8 = 0;
/// A C or C++ call site: printf syntax.
pub const KIND_PRINTF: u8 = 1;

/// The severity byte of a call site whose level is chosen at run time (Rust's
/// `log!`, and every Rust macro, which share one emitter). The host never needs
/// it: the console line's prefix carries the record's level.
pub const SEVERITY_AT_RUN_TIME: u8 = 0xff;

/// The section the entries live in.
pub const SECTION: &str = ".nros_log";

/// Build an entry's bytes at compile time. `N` must be
/// `HEADER_LEN + fmt.len() + file.len()`; a wrong `N` is a compile error.
#[must_use]
pub const fn build<const N: usize>(
    kind: u8,
    severity: u8,
    line: u32,
    fmt: &str,
    file: &str,
) -> [u8; N] {
    let fmt = fmt.as_bytes();
    let file = file.as_bytes();
    assert!(N == HEADER_LEN + fmt.len() + file.len(), "entry length");
    assert!(
        fmt.len() <= u16::MAX as usize && file.len() <= u16::MAX as usize,
        "entry field too long"
    );
    let mut out = [0u8; N];
    out[0] = kind;
    out[1] = severity;
    let l = line.to_le_bytes();
    out[2] = l[0];
    out[3] = l[1];
    out[4] = l[2];
    out[5] = l[3];
    let fl = (fmt.len() as u16).to_le_bytes();
    out[6] = fl[0];
    out[7] = fl[1];
    let pl = (file.len() as u16).to_le_bytes();
    out[8] = pl[0];
    out[9] = pl[1];
    let mut i = 0;
    while i < fmt.len() {
        out[HEADER_LEN + i] = fmt[i];
        i += 1;
    }
    let mut j = 0;
    while j < file.len() {
        out[HEADER_LEN + fmt.len() + j] = file[j];
        j += 1;
    }
    out
}

/// One entry read back from a section's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    /// [`KIND_RUST`] or [`KIND_PRINTF`].
    pub kind: u8,
    /// The severity the call site logs at.
    pub severity: u8,
    /// `line!()` / `__LINE__`.
    pub line: u32,
    /// The format string.
    pub fmt: &'a [u8],
    /// `file!()` / `__FILE__`.
    pub file: &'a [u8],
}

/// Parse the entry at `index` in the section's bytes.
#[must_use]
pub fn parse(section: &[u8], index: u32) -> Option<Entry<'_>> {
    let at = index as usize;
    let h = section.get(at..at + HEADER_LEN)?;
    let fmt_len = usize::from(u16::from_le_bytes([h[6], h[7]]));
    let file_len = usize::from(u16::from_le_bytes([h[8], h[9]]));
    let body = section.get(at + HEADER_LEN..at + HEADER_LEN + fmt_len + file_len)?;
    Some(Entry {
        kind: h[0],
        severity: h[1],
        line: u32::from_le_bytes([h[2], h[3], h[4], h[5]]),
        fmt: &body[..fmt_len],
        file: &body[fmt_len..],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_round_trips_at_its_offset() {
        const E: [u8; HEADER_LEN + 7 + 6] = build(KIND_RUST, 2, 41, "v = {}!", "lib.rs");
        let mut all = [0u8; 3 + HEADER_LEN + 7 + 6];
        all[3..].copy_from_slice(&E);
        let got = parse(&all, 3).unwrap();
        assert_eq!(got.kind, KIND_RUST);
        assert_eq!(got.severity, 2);
        assert_eq!(got.line, 41);
        assert_eq!(got.fmt, b"v = {}!");
        assert_eq!(got.file, b"lib.rs");
        assert_eq!(
            parse(&all, all.len() as u32 - 2),
            None,
            "a header past the end"
        );
    }
}
