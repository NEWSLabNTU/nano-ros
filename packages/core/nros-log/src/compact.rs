// RFC-0145 D3/D4/D5: the board side of the compact log format.
//! The board side of the compact format, reached only from the call-site
//! macro (`nros_log_macros::__compact_line!`), which is why it is hidden.
//!
//! A compact call site produces the same thing a text one does, a
//! [`FormatBuffer`] that becomes [`Record::message`](crate::Record::message),
//! so every sink, the early-record ring and the platform writer handle it
//! unchanged. What the buffer holds is the record's console text:
//! `\x1bNL1:` and the base64 of its frame, which the host turns back into the
//! line the text format would have printed. The board-writer prefix
//! (`[LEVEL] name: `, and the timestamp `PlatformSink` adds) stays as text in
//! front of it; the host keeps it.
//!
//! An argument is encoded by type, chosen at the call site through
//! [`Wrap`]: a type with [`Encode`] travels as a value, any other type is
//! formatted here with its placeholder and travels as text.

use core::fmt::{self, Write as _};

use nros_log_wire::{FrameHead, FrameWriter, LINE_MARKER, entry};

use crate::FormatBuffer;

#[doc(hidden)]
pub use nros_log_macros::__compact_line;
#[doc(hidden)]
pub use nros_log_wire::entry::HEADER_LEN;

/// The buffer a board-formatted argument is written into.
pub type Scratch = FormatBuffer;

/// Frame bytes that still fit in one [`FormatBuffer`] once base64-encoded
/// behind the marker.
const FRAME_CAP: usize = crate::format_buffer_capacity().saturating_sub(LINE_MARKER.len()) / 4 * 3;

/// One call site's `.nros_log` entry.
#[must_use]
pub const fn entry<const N: usize>(line: u32, fmt: &str, file: &str) -> [u8; N] {
    entry::build(
        entry::KIND_RUST,
        entry::SEVERITY_AT_RUN_TIME,
        line,
        fmt,
        file,
    )
}

/// Build one record's console text. `site` is the call site's `.nros_log`
/// entry: only its address is taken, never its bytes, because the section is
/// not loaded.
///
/// One copy for the whole image: `args` is `dyn`, and this is never inlined,
/// so a call site costs its argument pushes and one call, not a frame writer
/// and a base64 encoder of its own.
#[must_use]
#[inline(never)]
pub fn line(
    site: &'static [u8],
    line: u32,
    fmt_len: usize,
    args: &mut dyn FnMut(&mut Writer<'_>),
) -> FormatBuffer {
    // The section starts at address 0, so the address is the offset.
    line_at(site.as_ptr() as usize as u32, line, fmt_len, args)
}

/// [`line`] for a call site whose entry is not a Rust static: a C or C++
/// call site passes its entry's address, which is its index for the same
/// reason.
#[must_use]
pub fn line_at(
    index: u32,
    line: u32,
    fmt_len: usize,
    args: &mut dyn FnMut(&mut Writer<'_>),
) -> FormatBuffer {
    let mut frame = [0u8; FRAME_CAP];
    let head = FrameHead {
        build_id: build_id(),
        index,
        line,
        fmt_len: fmt_len as u32,
        // `PlatformSink` prints the record's stamp in its text prefix.
        timestamp_ns: None,
    };
    let mut out = FormatBuffer::new();
    match FrameWriter::new(&mut frame, &head) {
        Some(w) => {
            let mut w = Writer { w };
            args(&mut w);
            nros_log_wire::write_line(w.w.finish(), |b| {
                // base64 and the marker are ASCII.
                let _ = out.write_str(core::str::from_utf8(b).unwrap_or(""));
            });
        }
        None => {
            let _ = out.write_str("[compact log: the log buffer cannot hold a record]");
        }
    }
    out
}

/// The frame a call site's arguments go into.
pub struct Writer<'b> {
    w: FrameWriter<'b>,
}

// Every push is one out-of-line call: a call site's closure is then a
// sequence of calls, not a copy of the encoder for each argument.
impl Writer<'_> {
    /// Text the board formatted.
    #[inline(never)]
    pub fn text(&mut self, s: &str) {
        let _ = self.w.push_text(s);
    }

    /// An `f32`.
    #[inline(never)]
    pub fn float(&mut self, v: f32) {
        let _ = self.w.push_f32(v);
    }

    /// A `bool`.
    #[inline(never)]
    pub fn boolean(&mut self, v: bool) {
        let _ = self.w.push_bool(v);
    }

    /// A `char`.
    #[inline(never)]
    pub fn character(&mut self, v: char) {
        let _ = self.w.push_char(v);
    }

    /// A string.
    #[inline(never)]
    pub fn string(&mut self, v: &str) {
        let _ = self.w.push_str(v);
    }

    /// An unsigned integer (a C `%u`, `%x`, `%o`, `%p` or `%c` argument).
    #[inline(never)]
    pub fn unsigned(&mut self, v: u64) {
        let _ = self.w.push_u64(v);
    }

    /// A signed integer (a C `%d` or `%i` argument, or a `*` width).
    #[inline(never)]
    pub fn signed(&mut self, v: i64) {
        let _ = self.w.push_i64(v);
    }

    /// A C `double` (every `%f`, `%e` and `%g` argument: varargs promote
    /// `float`).
    #[inline(never)]
    pub fn double(&mut self, v: f64) {
        let _ = self.w.push_f64(v);
    }

    /// A string argument, sent as its bytes.
    #[inline(never)]
    pub fn bytes(&mut self, s: &[u8]) {
        let _ = self.w.push_bytes(s);
    }
}

#[cfg(nros_log_compact)]
fn build_id() -> [u8; nros_log_wire::BUILD_ID_PREFIX] {
    // The board's linker script places the GNU build-id note between these.
    unsafe extern "C" {
        static __nros_build_id_start: u8;
        static __nros_build_id_end: u8;
    }
    let start = &raw const __nros_build_id_start;
    let end = &raw const __nros_build_id_end;
    let len = (end as usize).saturating_sub(start as usize);
    // SAFETY: the linker script defines both symbols around the note it
    // places in flash; `len` is the distance between them.
    let note = unsafe { core::slice::from_raw_parts(start, len) };
    // No note: zeros, which the host reports as another build, never as this one.
    nros_log_wire::build_id_prefix(note).unwrap_or([0; nros_log_wire::BUILD_ID_PREFIX])
}

/// Present in every compact image, so the linker script can refuse one linked
/// without a build-id.
#[cfg(nros_log_compact)]
#[used]
#[unsafe(no_mangle)]
static __nros_log_compact: u8 = 0;

/// A text image has no build-id symbols; the macro tests run on the host.
#[cfg(not(nros_log_compact))]
fn build_id() -> [u8; nros_log_wire::BUILD_ID_PREFIX] {
    [0; nros_log_wire::BUILD_ID_PREFIX]
}

/// A type that travels as a value, formatted on the host.
pub trait Encode {
    /// Append `self` to the frame.
    fn encode(&self, w: &mut Writer<'_>);
}

/// An [`Encode`] type the host can also print in hex, octal and binary.
pub trait EncodeInt: Encode {}

macro_rules! encode_uint {
    ($($t:ty),*) => {$(
        impl Encode for $t {
            fn encode(&self, w: &mut Writer<'_>) {
                w.unsigned(*self as u64);
            }
        }
        impl EncodeInt for $t {}
    )*};
}
macro_rules! encode_int {
    ($($t:ty),*) => {$(
        impl Encode for $t {
            fn encode(&self, w: &mut Writer<'_>) {
                w.signed(*self as i64);
            }
        }
        impl EncodeInt for $t {}
    )*};
}
encode_uint!(u8, u16, u32, u64, usize);
encode_int!(i8, i16, i32, i64, isize);

impl Encode for f32 {
    fn encode(&self, w: &mut Writer<'_>) {
        w.float(*self);
    }
}
impl Encode for f64 {
    fn encode(&self, w: &mut Writer<'_>) {
        w.double(*self);
    }
}
impl Encode for bool {
    fn encode(&self, w: &mut Writer<'_>) {
        w.boolean(*self);
    }
}
impl Encode for char {
    fn encode(&self, w: &mut Writer<'_>) {
        w.character(*self);
    }
}
impl Encode for str {
    fn encode(&self, w: &mut Writer<'_>) {
        w.string(self);
    }
}
impl<T: Encode + ?Sized> Encode for &T {
    fn encode(&self, w: &mut Writer<'_>) {
        (**self).encode(w);
    }
}
impl<T: Encode + ?Sized> Encode for &mut T {
    fn encode(&self, w: &mut Writer<'_>) {
        (**self).encode(w);
    }
}
impl<T: EncodeInt + ?Sized> EncodeInt for &T {}
impl<T: EncodeInt + ?Sized> EncodeInt for &mut T {}

/// One argument at a call site. The macro calls
/// `(&&Wrap(arg)).__nros_<trait>(…)`: method lookup tries `&Wrap` first, where
/// the [`Encode`] impls are, and only then `Wrap`, where the formatting ones
/// are. Each method also takes the closure that formats the argument with its
/// placeholder, which only the formatting impls call.
pub struct Wrap<'a, T: ?Sized>(pub &'a T);

/// The value path, for any [`Encode`] type.
pub trait ViaEncode {
    /// The argument's type.
    type T: ?Sized;
    /// `{}`
    fn __nros_display(&self, w: &mut Writer<'_>, f: impl FnOnce(&mut Scratch, &Self::T));
    /// `{:?}`
    fn __nros_debug(&self, w: &mut Writer<'_>, f: impl FnOnce(&mut Scratch, &Self::T));
}

impl<T: Encode + ?Sized> ViaEncode for &Wrap<'_, T> {
    type T = T;
    fn __nros_display(&self, w: &mut Writer<'_>, _: impl FnOnce(&mut Scratch, &T)) {
        self.0.encode(w);
    }
    fn __nros_debug(&self, w: &mut Writer<'_>, _: impl FnOnce(&mut Scratch, &T)) {
        self.0.encode(w);
    }
}

/// The value path for integers in hex, octal and binary.
pub trait ViaEncodeInt {
    /// The argument's type.
    type T: ?Sized;
    /// `{:x}`
    fn __nros_lower_hex(&self, w: &mut Writer<'_>, f: impl FnOnce(&mut Scratch, &Self::T));
    /// `{:X}`
    fn __nros_upper_hex(&self, w: &mut Writer<'_>, f: impl FnOnce(&mut Scratch, &Self::T));
    /// `{:o}`
    fn __nros_octal(&self, w: &mut Writer<'_>, f: impl FnOnce(&mut Scratch, &Self::T));
    /// `{:b}`
    fn __nros_binary(&self, w: &mut Writer<'_>, f: impl FnOnce(&mut Scratch, &Self::T));
}

impl<T: EncodeInt + ?Sized> ViaEncodeInt for &Wrap<'_, T> {
    type T = T;
    fn __nros_lower_hex(&self, w: &mut Writer<'_>, _: impl FnOnce(&mut Scratch, &T)) {
        self.0.encode(w);
    }
    fn __nros_upper_hex(&self, w: &mut Writer<'_>, _: impl FnOnce(&mut Scratch, &T)) {
        self.0.encode(w);
    }
    fn __nros_octal(&self, w: &mut Writer<'_>, _: impl FnOnce(&mut Scratch, &T)) {
        self.0.encode(w);
    }
    fn __nros_binary(&self, w: &mut Writer<'_>, _: impl FnOnce(&mut Scratch, &T)) {
        self.0.encode(w);
    }
}

fn formatted<T: ?Sized>(w: &mut Writer<'_>, v: &T, f: impl FnOnce(&mut Scratch, &T)) {
    let mut f = Some(f);
    formatted_with(w, &mut |s| {
        if let Some(f) = f.take() {
            f(s, v);
        }
    });
}

/// The scratch buffer and the text push, once for the image: a call site
/// keeps only its own formatting call.
#[inline(never)]
fn formatted_with(w: &mut Writer<'_>, f: &mut dyn FnMut(&mut Scratch)) {
    let mut s = Scratch::new();
    f(&mut s);
    w.text(s.as_str());
}

macro_rules! via_fmt {
    ($($via:ident $method:ident $tr:path;)*) => {$(
        /// The text path for a type the format cannot carry as a value.
        pub trait $via {
            /// The argument's type.
            type T: ?Sized;
            #[allow(missing_docs)]
            fn $method(&self, w: &mut Writer<'_>, f: impl FnOnce(&mut Scratch, &Self::T));
        }
        impl<T: $tr + ?Sized> $via for Wrap<'_, T> {
            type T = T;
            fn $method(&self, w: &mut Writer<'_>, f: impl FnOnce(&mut Scratch, &T)) {
                formatted(w, self.0, f);
            }
        }
    )*};
}
via_fmt! {
    ViaDisplay __nros_display fmt::Display;
    ViaDebug __nros_debug fmt::Debug;
    ViaLowerHex __nros_lower_hex fmt::LowerHex;
    ViaUpperHex __nros_upper_hex fmt::UpperHex;
    ViaOctal __nros_octal fmt::Octal;
    ViaBinary __nros_binary fmt::Binary;
    ViaLowerExp __nros_lower_exp fmt::LowerExp;
    ViaUpperExp __nros_upper_exp fmt::UpperExp;
}
