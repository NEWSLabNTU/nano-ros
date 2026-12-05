// RFC-0145: the compact log format.
//! The compact log format's one contract.
//!
//! A compact image keeps each log call's format string, file and line in a
//! non-allocated `.nros_log` ELF section. The board sends one line per record:
//!
//! ```text
//! <anything the board's console writer prefixes>\x1bNL1:<base64(frame)>
//! ```
//!
//! and the host formats it from the image's ELF. Both halves use this crate,
//! so the layout has one definition:
//!
//! * [`entry`] — the bytes of one `.nros_log` entry; its offset in the section
//!   is its index.
//! * [`FrameWriter`] — the board side: builds a frame into a caller's buffer,
//!   `core` only, never allocates.
//! * [`base64`] — the line encoding, streamed (board) and decoded (host).
//! * `decode` (feature `decode`, needs `alloc`) — the host side: parses a
//!   frame, checks it against the ELF's entry and build-id, and formats it.
//!
//! The host keeps whatever the board's console writer put before the marker
//! (its `[LEVEL] name: ` prefix, in that board's own shape) and replaces only
//! the marker and payload with the formatted message, so a compact line reads
//! exactly as the text line would. The frame therefore carries no logger name
//! and no severity: the prefix has them.
//!
//! A frame carries the first [`BUILD_ID_PREFIX`] bytes of the image's GNU
//! build-id and the call site's line and format length. The host refuses to
//! format a record whose build-id or entry disagrees with the ELF it loaded,
//! and prints it raw instead: a wrong line must never print silently.
#![no_std]

#[cfg(feature = "decode")]
extern crate alloc;

pub mod base64;
pub mod entry;
pub mod leb;

#[cfg(feature = "decode")]
pub mod decode;

/// The marker that opens a compact record in a console line. ESC keeps it out
/// of anything a person would type, and the version digit lets a later format
/// coexist with this one.
pub const LINE_MARKER: &str = "\x1bNL1:";

/// Frame format version, the first byte of every frame.
pub const FRAME_VERSION: u8 = 1;

/// How many leading bytes of the GNU build-id every frame carries.
pub const BUILD_ID_PREFIX: usize = 4;

/// Frame flag: a timestamp follows the flags byte.
pub const FLAG_TIMESTAMP: u8 = 0x01;
/// Frame flag: the arguments were cut short because the buffer filled.
pub const FLAG_TRUNCATED: u8 = 0x02;

/// One argument's type tag, the byte before its payload.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    /// Unsigned integer, LEB128.
    U = 1,
    /// Signed integer, zigzag then LEB128.
    I = 2,
    /// `f32`, 4 bytes little-endian.
    F32 = 3,
    /// `f64`, 8 bytes little-endian.
    F64 = 4,
    /// `bool`, 1 byte.
    Bool = 5,
    /// `char`, its scalar value as LEB128.
    Char = 6,
    /// UTF-8 string (or bytes), LEB128 length then the bytes.
    Str = 7,
    /// Text the board already formatted, for a type the format cannot carry.
    /// Same payload as [`Tag::Str`]. The board formatted it with the whole
    /// placeholder, so the host prints it as it is.
    Text = 8,
}

impl Tag {
    /// The tag for a byte, if it is one.
    #[must_use]
    pub fn from_u8(b: u8) -> Option<Self> {
        Some(match b {
            1 => Tag::U,
            2 => Tag::I,
            3 => Tag::F32,
            4 => Tag::F64,
            5 => Tag::Bool,
            6 => Tag::Char,
            7 => Tag::Str,
            8 => Tag::Text,
            _ => return None,
        })
    }
}

/// Builds one frame into a caller-supplied buffer. Board side: `core` only.
///
/// Every `push_*` returns `false` once the buffer cannot hold the argument;
/// the writer then stops accepting arguments and [`finish`](Self::finish)
/// marks the frame [`FLAG_TRUNCATED`], so a cut record is reported as cut,
/// never as complete.
pub struct FrameWriter<'b> {
    buf: &'b mut [u8],
    len: usize,
    flags_at: usize,
    full: bool,
}

/// The fixed head of a frame: which call site, in which build.
#[derive(Clone, Copy, Debug)]
pub struct FrameHead {
    /// The image's GNU build-id prefix.
    pub build_id: [u8; BUILD_ID_PREFIX],
    /// The entry's offset in `.nros_log`.
    pub index: u32,
    /// The call site's line, the second staleness check.
    pub line: u32,
    /// The call site's format length, the third.
    pub fmt_len: u32,
    /// Nanoseconds since the clock's epoch, when the image has a clock.
    pub timestamp_ns: Option<u64>,
}

impl<'b> FrameWriter<'b> {
    /// Start a frame. Returns `None` when `buf` cannot hold the head.
    pub fn new(buf: &'b mut [u8], head: &FrameHead) -> Option<Self> {
        let mut w = FrameWriter {
            buf,
            len: 0,
            flags_at: 0,
            full: false,
        };
        let _fits = w.byte(FRAME_VERSION)
            && w.bytes(&head.build_id)
            && w.leb(u64::from(head.index))
            && w.leb(u64::from(head.line))
            && w.leb(u64::from(head.fmt_len))
            && {
                w.flags_at = w.len;
                w.byte(if head.timestamp_ns.is_some() {
                    FLAG_TIMESTAMP
                } else {
                    0
                })
            }
            && head.timestamp_ns.is_none_or(|t| w.leb(t));
        if w.full { None } else { Some(w) }
    }

    fn byte(&mut self, b: u8) -> bool {
        self.bytes(&[b])
    }

    /// Append `b` whole, or mark the writer full. Copies with `zip`, not
    /// `copy_from_slice`: the latter is `#[track_caller]`, so its length check
    /// would put a panic location for this file into every image.
    fn bytes(&mut self, b: &[u8]) -> bool {
        let dst = match self.len.checked_add(b.len()) {
            Some(end) if !self.full => self.buf.get_mut(self.len..end).map(|d| (d, end)),
            _ => None,
        };
        let Some((dst, end)) = dst else {
            self.full = true;
            return false;
        };
        for (d, s) in dst.iter_mut().zip(b) {
            *d = *s;
        }
        self.len = end;
        true
    }

    fn leb(&mut self, v: u64) -> bool {
        let mut tmp = [0u8; leb::MAX_LEN];
        match leb::write(v, &mut tmp).and_then(|n| tmp.get(..n)) {
            Some(b) => self.bytes(b),
            None => {
                self.full = true;
                false
            }
        }
    }

    /// Append an argument as a whole, or not at all: a half-written argument
    /// would desynchronise the decoder.
    fn arg(&mut self, tag: Tag, payload: impl FnOnce(&mut [u8]) -> Option<usize>) -> bool {
        if self.full {
            return false;
        }
        let start = self.len;
        let mut tmp = [0u8; 1 + 16];
        // Fixed-size payloads go through `tmp`; strings are handled by `push_str`.
        let n = match tmp.split_first_mut() {
            Some((t, rest)) => {
                *t = tag as u8;
                payload(rest)
            }
            None => None,
        };
        match n.and_then(|n| n.checked_add(1)).and_then(|e| tmp.get(..e)) {
            Some(b) if self.bytes(b) => true,
            _ => {
                self.len = start;
                self.full = true;
                false
            }
        }
    }

    /// An unsigned integer.
    pub fn push_u64(&mut self, v: u64) -> bool {
        self.arg(Tag::U, |out| leb::write(v, out))
    }

    /// A signed integer.
    pub fn push_i64(&mut self, v: i64) -> bool {
        self.arg(Tag::I, |out| leb::write(leb::zigzag(v), out))
    }

    /// An `f32`.
    pub fn push_f32(&mut self, v: f32) -> bool {
        self.arg(Tag::F32, |out| put(out, &v.to_le_bytes()))
    }

    /// An `f64`.
    pub fn push_f64(&mut self, v: f64) -> bool {
        self.arg(Tag::F64, |out| put(out, &v.to_le_bytes()))
    }

    /// A `bool`.
    pub fn push_bool(&mut self, v: bool) -> bool {
        self.arg(Tag::Bool, |out| put(out, &[u8::from(v)]))
    }

    /// A `char`.
    pub fn push_char(&mut self, v: char) -> bool {
        self.arg(Tag::Char, |out| leb::write(u64::from(u32::from(v)), out))
    }

    /// A string. All of it or none of it, like every other argument.
    pub fn push_str(&mut self, s: &str) -> bool {
        self.push_bytes(s.as_bytes())
    }

    /// Bytes, decoded on the host as (lossy) UTF-8.
    pub fn push_bytes(&mut self, s: &[u8]) -> bool {
        self.push_tagged(Tag::Str, s)
    }

    /// Text the board formatted itself; see [`Tag::Text`].
    pub fn push_text(&mut self, s: &str) -> bool {
        self.push_tagged(Tag::Text, s.as_bytes())
    }

    fn push_tagged(&mut self, tag: Tag, s: &[u8]) -> bool {
        if self.full {
            return false;
        }
        let start = self.len;
        if self.byte(tag as u8) && self.leb(s.len() as u64) && self.bytes(s) {
            true
        } else {
            self.len = start;
            self.full = true;
            false
        }
    }

    /// Close the frame and return its bytes.
    #[must_use]
    pub fn finish(self) -> &'b [u8] {
        let FrameWriter {
            buf,
            len,
            flags_at,
            full,
        } = self;
        if full {
            if let Some(flags) = buf.get_mut(flags_at) {
                *flags |= FLAG_TRUNCATED;
            }
        }
        let buf: &'b [u8] = buf;
        buf.get(..len).unwrap_or(&[])
    }
}

/// Copy `src` to the front of `out`: its length, or `None` when `out` is too
/// short. The panic-free spelling of `out[..n].copy_from_slice(src)`.
fn put(out: &mut [u8], src: &[u8]) -> Option<usize> {
    let dst = out.get_mut(..src.len())?;
    for (d, s) in dst.iter_mut().zip(src) {
        *d = *s;
    }
    Some(src.len())
}

/// Write one record's console text — [`LINE_MARKER`] then the base64 of
/// `frame` — through `out`, in chunks, with no buffer of its own beyond a few
/// bytes. The caller adds the line ending its console wants.
pub fn write_line(frame: &[u8], mut out: impl FnMut(&[u8])) {
    out(LINE_MARKER.as_bytes());
    base64::encode_chunks(frame, &mut out);
}

/// The first [`BUILD_ID_PREFIX`] bytes of a GNU build-id note's descriptor,
/// given the note's raw bytes (`namesz`, `descsz`, `type`, `"GNU\0"`,
/// descriptor). `None` when the bytes are not such a note.
#[must_use]
pub fn build_id_prefix(note: &[u8]) -> Option<[u8; BUILD_ID_PREFIX]> {
    let word = |i: usize| -> Option<u32> {
        Some(u32::from_le_bytes(note.get(i..i + 4)?.try_into().ok()?))
    };
    let namesz = word(0)? as usize;
    let descsz = word(4)? as usize;
    const NT_GNU_BUILD_ID: u32 = 3;
    if word(8)? != NT_GNU_BUILD_ID || note.get(12..12usize.checked_add(namesz)?)? != b"GNU\0" {
        return None;
    }
    let desc_at = namesz.checked_next_multiple_of(4)?.checked_add(12)?;
    let desc = note.get(desc_at..desc_at.checked_add(descsz)?)?;
    desc.get(..BUILD_ID_PREFIX)?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head() -> FrameHead {
        FrameHead {
            build_id: [1, 2, 3, 4],
            index: 300,
            line: 42,
            fmt_len: 9,
            timestamp_ns: Some(1_000_000_007),
        }
    }

    /// version, build-id, index (2 bytes as LEB), line, fmt_len.
    const FLAGS_AT: usize = 1 + BUILD_ID_PREFIX + 2 + 1 + 1;

    #[test]
    fn a_frame_that_fits_is_not_truncated() {
        let mut buf = [0u8; 64];
        let mut w = FrameWriter::new(&mut buf, &head()).unwrap();
        assert!(w.push_u64(7));
        assert!(w.push_i64(-3));
        assert!(w.push_str("hi"));
        let f = w.finish();
        assert_eq!(f[FLAGS_AT] & FLAG_TRUNCATED, 0);
    }

    #[test]
    fn an_argument_that_does_not_fit_is_dropped_whole_and_the_frame_says_so() {
        let mut buf = [0u8; 24];
        let mut w = FrameWriter::new(&mut buf, &head()).unwrap();
        let before = w.len;
        assert!(!w.push_str("a string longer than the room left"));
        assert_eq!(w.len, before, "no half-written argument");
        assert!(!w.push_u64(1), "nothing after a cut");
        let f = w.finish();
        assert_ne!(f[FLAGS_AT] & FLAG_TRUNCATED, 0);
    }

    #[test]
    fn a_head_that_does_not_fit_is_refused() {
        let mut buf = [0u8; 8];
        assert!(FrameWriter::new(&mut buf, &head()).is_none());
    }

    /// The head's length, so a buffer can be sized to leave exactly `room`
    /// bytes after it.
    fn head_len() -> usize {
        let mut buf = [0u8; 64];
        let w = FrameWriter::new(&mut buf, &head()).unwrap();
        w.finish().len()
    }

    /// Every argument kind, one byte short of fitting: refused whole, the
    /// frame keeps its length, and `finish` marks it truncated. One case per
    /// error path of the writer, so "never panics, always reports" stays true.
    #[test]
    fn every_argument_kind_that_does_not_fit_is_refused_without_a_panic() {
        type Push = fn(&mut FrameWriter<'_>) -> bool;
        let cases: [(&str, usize, Push); 8] = [
            ("u64", 1 + 2, |w| w.push_u64(300)),
            ("i64", 1 + 2, |w| w.push_i64(-300)),
            ("f32", 1 + 4, |w| w.push_f32(1.5)),
            ("f64", 1 + 8, |w| w.push_f64(1.5)),
            ("bool", 1 + 1, |w| w.push_bool(true)),
            ("char", 1 + 2, |w| w.push_char('\u{e9}')),
            ("str", 1 + 1 + 3, |w| w.push_str("abc")),
            ("text", 1 + 1 + 3, |w| w.push_text("abc")),
        ];
        let at = head_len();
        for (what, needs, push) in cases {
            let mut fits = [0u8; 64];
            let mut w = FrameWriter::new(&mut fits[..at + needs], &head()).unwrap();
            assert!(push(&mut w), "{what}: {needs} bytes is enough");
            assert_eq!(w.finish().len(), at + needs, "{what}: payload length");

            let mut short = [0u8; 64];
            let mut w = FrameWriter::new(&mut short[..at + needs - 1], &head()).unwrap();
            assert!(!push(&mut w), "{what}: one byte short is refused");
            assert_eq!(w.len, at, "{what}: no half-written argument");
            assert!(!w.push_bool(false), "{what}: nothing after a cut");
            let f = w.finish();
            assert_eq!(f.len(), at, "{what}");
            assert_ne!(f[FLAGS_AT] & FLAG_TRUNCATED, 0, "{what}: reported as cut");
        }
    }

    #[test]
    fn a_head_cut_at_every_byte_is_refused_without_a_panic() {
        for room in 0..head_len() {
            let mut buf = [0u8; 64];
            assert!(
                FrameWriter::new(&mut buf[..room], &head()).is_none(),
                "{room}"
            );
        }
    }

    #[test]
    fn a_note_whose_sizes_overflow_is_refused_without_a_panic() {
        let mut note = [0u8; 12 + 4 + 4];
        note[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        note[8..12].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(build_id_prefix(&note), None, "namesz past the note");
        note[0..4].copy_from_slice(&4u32.to_le_bytes());
        note[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        note[12..16].copy_from_slice(b"GNU\0");
        assert_eq!(build_id_prefix(&note), None, "descsz past the note");
        assert_eq!(build_id_prefix(&[]), None, "empty");
    }

    #[test]
    fn the_build_id_prefix_is_read_from_a_gnu_note() {
        let mut note = [0u8; 12 + 4 + 20];
        note[0..4].copy_from_slice(&4u32.to_le_bytes());
        note[4..8].copy_from_slice(&20u32.to_le_bytes());
        note[8..12].copy_from_slice(&3u32.to_le_bytes());
        note[12..16].copy_from_slice(b"GNU\0");
        note[16..20].copy_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
        assert_eq!(build_id_prefix(&note), Some([0xde, 0xad, 0xbe, 0xef]));
        note[8] = 1;
        assert_eq!(build_id_prefix(&note), None, "not a build-id note");
    }
}
