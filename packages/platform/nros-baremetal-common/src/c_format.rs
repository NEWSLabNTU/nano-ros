//! A small `printf`-family formatter for the bare-metal `vsnprintf` stub.
//!
//! It renders the conversions C diagnostics use, reading each argument through
//! [`VaArgs`], so the target-specific part (how a `va_list` lays its arguments
//! out) stays in the stub and the formatting itself can be tested on the host.
//!
//! Supported: flags `-` and `0`, a width and a precision (digits or `*`), the
//! length modifiers `hh h l ll j z t`, and the conversions `d i u x X o c s p %`.
//! At any other conversion the rest of `fmt` is copied verbatim and no further
//! argument is read: its size is unknown, so every argument after it would be
//! read from the wrong place. A verbatim tail still carries the fixed prose.

// #6592 -- the stub used to copy `fmt` verbatim, so every XRCE diagnostic on a
// bare-metal image lost the entity, knob or value it names
// (`XRCE %s: no answer from the Agent within %d ms`).

use core::ffi::c_long;

/// Where the formatter reads its arguments from, in order.
pub trait VaArgs {
    /// The next integer argument, `bytes` (4 or 8) wide after C's default
    /// promotions, zero-extended to 64 bits.
    fn integer(&mut self, bytes: usize) -> u64;
    /// The next `char *` argument, without its NUL, or `None` for a null
    /// pointer.
    fn c_str(&mut self) -> Option<&[u8]>;
}

/// The width of an `int` argument after the default promotions.
const INT: usize = 4;
const LONG: usize = core::mem::size_of::<c_long>();
const PTR: usize = core::mem::size_of::<usize>();

/// Writes into `buf`, keeping one byte for the NUL, and counts every byte the
/// whole output would take.
struct Out<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl Out<'_> {
    fn byte(&mut self, b: u8) {
        if self.len + 1 < self.buf.len() {
            self.buf[self.len] = b;
        }
        self.len += 1;
    }

    fn bytes(&mut self, s: &[u8]) {
        for &b in s {
            self.byte(b);
        }
    }

    fn pad(&mut self, b: u8, n: usize) {
        for _ in 0..n {
            self.byte(b);
        }
    }

    fn finish(self) -> usize {
        if !self.buf.is_empty() {
            let end = self.len.min(self.buf.len() - 1);
            self.buf[end] = 0;
        }
        self.len
    }
}

/// Renders `fmt` (without its NUL) into `buf` as C's `vsnprintf` does: at most
/// `buf.len() - 1` bytes and a NUL, and returns the length the whole output
/// would have had. An empty `buf` gets nothing.
pub fn format(buf: &mut [u8], fmt: &[u8], args: &mut impl VaArgs) -> usize {
    let mut out = Out { buf, len: 0 };
    let mut i = 0;
    while i < fmt.len() {
        let start = i;
        if fmt[i] != b'%' {
            out.byte(fmt[i]);
            i += 1;
            continue;
        }
        i += 1;
        let (mut left, mut zero) = (false, false);
        while i < fmt.len() && matches!(fmt[i], b'-' | b'0' | b'+' | b' ' | b'#') {
            match fmt[i] {
                b'-' => left = true,
                b'0' => zero = true,
                _ => {}
            }
            i += 1;
        }
        let mut width = 0usize;
        if i < fmt.len() && fmt[i] == b'*' {
            let w = args.integer(INT) as u32 as i32;
            left |= w < 0;
            width = w.unsigned_abs() as usize;
            i += 1;
        } else {
            while i < fmt.len() && fmt[i].is_ascii_digit() {
                width = width
                    .saturating_mul(10)
                    .saturating_add((fmt[i] - b'0') as usize);
                i += 1;
            }
        }
        let mut precision = None;
        if i < fmt.len() && fmt[i] == b'.' {
            i += 1;
            if i < fmt.len() && fmt[i] == b'*' {
                let p = args.integer(INT) as u32 as i32;
                precision = usize::try_from(p).ok();
                i += 1;
            } else {
                let mut p = 0usize;
                while i < fmt.len() && fmt[i].is_ascii_digit() {
                    p = p
                        .saturating_mul(10)
                        .saturating_add((fmt[i] - b'0') as usize);
                    i += 1;
                }
                precision = Some(p);
            }
        }
        let mut size = INT;
        while i < fmt.len() && matches!(fmt[i], b'h' | b'l' | b'j' | b'z' | b't') {
            size = match fmt[i] {
                b'h' => INT,
                b'l' if fmt[i - 1] == b'l' => 8,
                b'l' => LONG,
                b'j' => 8,
                _ => PTR,
            };
            i += 1;
        }
        let Some(&conv) = fmt.get(i) else {
            out.bytes(&fmt[start..]);
            break;
        };
        i += 1;
        let mut digits = [0u8; 24];
        match conv {
            b'%' => out.byte(b'%'),
            b'c' => {
                let c = args.integer(INT) as u8;
                pad_field(&mut out, &[c], b"", width, left, false);
            }
            b's' => {
                let s = args.c_str().unwrap_or(b"(null)");
                let s = match precision {
                    Some(p) => &s[..p.min(s.len())],
                    None => s,
                };
                pad_field(&mut out, s, b"", width, left, false);
            }
            b'd' | b'i' => {
                let raw = args.integer(size);
                let shift = 64 - 8 * size as u32;
                let v = ((raw << shift) as i64) >> shift;
                let n = render(&mut digits, v.unsigned_abs(), 10, false, precision);
                let sign: &[u8] = if v < 0 { b"-" } else { b"" };
                pad_field(&mut out, n, sign, width, left, zero && precision.is_none());
            }
            b'u' | b'x' | b'X' | b'o' => {
                let v = args.integer(size);
                let base = match conv {
                    b'u' => 10,
                    b'o' => 8,
                    _ => 16,
                };
                let n = render(&mut digits, v, base, conv == b'X', precision);
                pad_field(&mut out, n, b"", width, left, zero && precision.is_none());
            }
            b'p' => {
                let v = args.integer(PTR);
                let n = render(&mut digits, v, 16, false, None);
                pad_field(&mut out, n, b"0x", width, left, false);
            }
            _ => {
                out.bytes(&fmt[start..]);
                break;
            }
        }
    }
    out.finish()
}

/// `v` in `base`, at least `precision` digits (C: a zero precision prints no
/// digits for zero).
fn render(
    digits: &mut [u8; 24],
    mut v: u64,
    base: u64,
    upper: bool,
    precision: Option<usize>,
) -> &[u8] {
    let table: &[u8; 16] = if upper {
        b"0123456789ABCDEF"
    } else {
        b"0123456789abcdef"
    };
    let min = precision.unwrap_or(1).min(digits.len());
    let mut at = digits.len();
    while v != 0 || digits.len() - at < min {
        at -= 1;
        digits[at] = table[(v % base) as usize];
        v /= base;
    }
    &digits[at..]
}

/// `body` after `prefix`, padded to `width`: spaces on the left (or the right
/// with `-`), or zeros between the prefix and the body with `0`.
fn pad_field(out: &mut Out<'_>, body: &[u8], prefix: &[u8], width: usize, left: bool, zero: bool) {
    let fill = width.saturating_sub(body.len() + prefix.len());
    if left {
        out.bytes(prefix);
        out.bytes(body);
        out.pad(b' ', fill);
    } else if zero {
        out.bytes(prefix);
        out.pad(b'0', fill);
        out.bytes(body);
    } else {
        out.pad(b' ', fill);
        out.bytes(prefix);
        out.bytes(body);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;

    enum Arg {
        I(u64),
        S(Option<&'static [u8]>),
    }

    /// Hands out its arguments in order and checks each is asked for as the
    /// kind it is.
    struct Queue(&'static [Arg], usize);

    impl VaArgs for Queue {
        fn integer(&mut self, _bytes: usize) -> u64 {
            self.1 += 1;
            match self.0[self.1 - 1] {
                Arg::I(v) => v,
                Arg::S(_) => panic!("argument {} is a string", self.1),
            }
        }
        fn c_str(&mut self) -> Option<&[u8]> {
            self.1 += 1;
            match self.0[self.1 - 1] {
                Arg::S(s) => s,
                Arg::I(_) => panic!("argument {} is an integer", self.1),
            }
        }
    }

    fn fmt(f: &str, args: &'static [Arg]) -> (String, usize) {
        let mut buf = [0u8; 256];
        let mut q = Queue(args, 0);
        let n = format(&mut buf, f.as_bytes(), &mut q);
        let end = buf.iter().position(|&b| b == 0).unwrap();
        (std::str::from_utf8(&buf[..end]).unwrap().into(), n)
    }

    use Arg::{I, S};

    #[test]
    fn the_xrce_diagnostics_get_their_values() {
        let (s, n) = fmt(
            "XRCE %s: no answer from the Agent within %d ms",
            &[S(Some(b"/chatter")), I(1000)],
        );
        assert_eq!(s, "XRCE /chatter: no answer from the Agent within 1000 ms");
        assert_eq!(n, s.len());
        let (s, _) = fmt(
            "no free %s slot for '%s': built with %s=%u",
            &[
                S(Some(b"publisher")),
                S(Some(b"/t")),
                S(Some(b"XRCE_MAX_PUBLISHERS")),
                I(4),
            ],
        );
        assert_eq!(
            s,
            "no free publisher slot for '/t': built with XRCE_MAX_PUBLISHERS=4"
        );
        assert_eq!(fmt("%lu.%03lu s", &[I(2), I(7)]).0, "2.007 s");
    }

    #[test]
    fn integers_follow_c() {
        assert_eq!(fmt("%d", &[I(0xffff_ffff)]).0, "-1");
        assert_eq!(fmt("%u", &[I(0xffff_ffff)]).0, "4294967295");
        assert_eq!(fmt("%lld", &[I(u64::MAX)]).0, "-1");
        assert_eq!(fmt("%x %X %o", &[I(255), I(255), I(8)]).0, "ff FF 10");
        assert_eq!(
            fmt("[%5d|%-5d|%05d]", &[I(42), I(42), I(42)]).0,
            "[   42|42   |00042]"
        );
        assert_eq!(fmt("%05d", &[I((-42i32) as u32 as u64)]).0, "-0042");
        assert_eq!(fmt("%.3u %.0u|", &[I(5), I(0)]).0, "005 |");
        assert_eq!(fmt("%*d|%-*d|", &[I(4), I(1), I(3), I(2)]).0, "   1|2  |");
        assert_eq!(fmt("%p", &[I(0x20)]).0, "0x20");
        assert_eq!(
            fmt("%c%c 100%%", &[I(b'o' as u64), I(b'k' as u64)]).0,
            "ok 100%"
        );
    }

    #[test]
    fn strings_take_a_precision_and_name_null() {
        assert_eq!(
            fmt(
                "[%.3s|%6s|%-4s]",
                &[S(Some(b"abcdef")), S(Some(b"ab")), S(Some(b"x"))]
            )
            .0,
            "[abc|    ab|x   ]"
        );
        assert_eq!(fmt("%s", &[S(None)]).0, "(null)");
    }

    /// An unknown conversion stops reading arguments, since its size is
    /// unknown; the rest of the format still comes out.
    #[test]
    fn an_unknown_conversion_copies_the_rest_verbatim() {
        assert_eq!(fmt("v=%d %f then %s", &[I(1)]).0, "v=1 %f then %s");
        assert_eq!(fmt("trailing %", &[]).0, "trailing %");
        assert_eq!(fmt("trailing %l", &[]).0, "trailing %l");
    }

    /// The output is cut to the buffer with a NUL, and the return is the
    /// length the whole output would have had, as C's.
    #[test]
    fn truncation_keeps_the_nul_and_the_full_length() {
        let mut buf = [0xaau8; 6];
        let mut q = Queue(&[S(Some(b"abcdefgh"))], 0);
        assert_eq!(format(&mut buf, b"<%s>", &mut q), 10);
        assert_eq!(&buf, b"<abcd\0");
        let mut q = Queue(&[], 0);
        assert_eq!(format(&mut [], b"abc", &mut q), 3);
    }
}
