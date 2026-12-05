//! The host side: find a compact record in a console line, check it against
//! the image's ELF, and format it (feature `decode`).
//!
//! Nothing here drops a record. Whatever cannot be checked or formatted comes
//! back as [`Rendered::Raw`] with the reason, and the caller prints that.

use alloc::{borrow::ToOwned, format, string::String, vec::Vec};

use crate::{
    BUILD_ID_PREFIX, FLAG_TIMESTAMP, FLAG_TRUNCATED, FRAME_VERSION, LINE_MARKER, Tag, base64,
    entry, leb,
};

/// One argument, decoded.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    /// Unsigned integer.
    U(u64),
    /// Signed integer.
    I(i64),
    /// `f32`.
    F32(f32),
    /// `f64`.
    F64(f64),
    /// `bool`.
    Bool(bool),
    /// `char`.
    Char(char),
    /// A string (lossy UTF-8).
    Str(String),
    /// Text the board already formatted (lossy UTF-8), printed as it is.
    Text(String),
}

/// A frame, decoded but not yet checked.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// The image's build-id prefix.
    pub build_id: [u8; BUILD_ID_PREFIX],
    /// The entry's offset in `.nros_log`.
    pub index: u32,
    /// The call site's line, as the board knew it.
    pub line: u32,
    /// The call site's format length, as the board knew it.
    pub fmt_len: u32,
    /// The timestamp, when the image has a clock.
    pub timestamp_ns: Option<u64>,
    /// Whether the board cut the arguments short.
    pub truncated: bool,
    /// The arguments.
    pub args: Vec<Arg>,
}

/// Parse a frame's bytes.
pub fn parse_frame(b: &[u8]) -> Result<Frame, &'static str> {
    let mut at = 0;
    let mut read_n = |n: usize| -> Result<&[u8], &'static str> {
        let s = b.get(at..at + n).ok_or("frame ends early")?;
        at += n;
        Ok(s)
    };
    if read_n(1)?[0] != FRAME_VERSION {
        return Err("unknown frame version");
    }
    let build_id: [u8; BUILD_ID_PREFIX] = read_n(BUILD_ID_PREFIX)?
        .try_into()
        .map_err(|_| "build-id")?;
    let mut rest = &b[1 + BUILD_ID_PREFIX..];
    let leb_next = |rest: &mut &[u8]| -> Result<u64, &'static str> {
        let (v, n) = leb::read(rest).ok_or("bad integer")?;
        *rest = &rest[n..];
        Ok(v)
    };
    let index = u32::try_from(leb_next(&mut rest)?).map_err(|_| "index too large")?;
    let line = u32::try_from(leb_next(&mut rest)?).map_err(|_| "line too large")?;
    let fmt_len = u32::try_from(leb_next(&mut rest)?).map_err(|_| "format length too large")?;
    let flags = *rest.first().ok_or("frame ends early")?;
    rest = &rest[1..];
    let timestamp_ns = if flags & FLAG_TIMESTAMP != 0 {
        Some(leb_next(&mut rest)?)
    } else {
        None
    };
    let mut args = Vec::new();
    while let Some((&t, tail)) = rest.split_first() {
        rest = tail;
        let tag = Tag::from_u8(t).ok_or("unknown argument tag")?;
        args.push(match tag {
            Tag::U => Arg::U(leb_next(&mut rest)?),
            Tag::I => Arg::I(leb::unzigzag(leb_next(&mut rest)?)),
            Tag::F32 => {
                let v = rest.get(..4).ok_or("frame ends early")?;
                rest = &rest[4..];
                Arg::F32(f32::from_le_bytes(v.try_into().map_err(|_| "f32")?))
            }
            Tag::F64 => {
                let v = rest.get(..8).ok_or("frame ends early")?;
                rest = &rest[8..];
                Arg::F64(f64::from_le_bytes(v.try_into().map_err(|_| "f64")?))
            }
            Tag::Bool => {
                let v = *rest.first().ok_or("frame ends early")?;
                rest = &rest[1..];
                Arg::Bool(v != 0)
            }
            Tag::Char => {
                let v = u32::try_from(leb_next(&mut rest)?).map_err(|_| "char")?;
                Arg::Char(char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER))
            }
            Tag::Str | Tag::Text => {
                let n = usize::try_from(leb_next(&mut rest)?).map_err(|_| "string length")?;
                let v = rest.get(..n).ok_or("frame ends early")?;
                rest = &rest[n..];
                let v = String::from_utf8_lossy(v).into_owned();
                if tag == Tag::Text {
                    Arg::Text(v)
                } else {
                    Arg::Str(v)
                }
            }
        });
    }
    Ok(Frame {
        build_id,
        index,
        line,
        fmt_len,
        timestamp_ns,
        truncated: flags & FLAG_TRUNCATED != 0,
        args,
    })
}

/// What the host knows about the image: its `.nros_log` bytes and build-id.
#[derive(Clone, Debug, Default)]
pub struct Table {
    /// The section's contents.
    pub section: Vec<u8>,
    /// The ELF's build-id prefix, `None` when it has no build-id note.
    pub build_id: Option<[u8; BUILD_ID_PREFIX]>,
}

/// One console line, after decoding.
#[derive(Clone, Debug, PartialEq)]
pub enum Rendered {
    /// Not a compact record: print the line as it came.
    Text,
    /// Formatted: print this instead of the line.
    Formatted(String),
    /// A compact record that could not be checked or formatted: print this
    /// (the line's prefix, then the reason and the raw record).
    Raw(String),
}

/// Decode one console line (without its line ending). `table` is `None` when
/// no ELF is known.
#[must_use]
pub fn render_line(line: &str, table: Option<&Table>) -> Rendered {
    let Some(at) = line.find(LINE_MARKER) else {
        return Rendered::Text;
    };
    let prefix = &line[..at];
    let payload = line[at + LINE_MARKER.len()..].trim_end();
    let mut bytes = alloc::vec![0u8; payload.len() / 4 * 3];
    let raw = |why: &str| {
        Rendered::Raw(format!(
            "{prefix}[compact log: {why}; {} payload bytes]",
            payload.len()
        ))
    };
    let Some(n) = base64::decode(payload.as_bytes(), &mut bytes) else {
        return raw("not valid base64");
    };
    let frame = match parse_frame(&bytes[..n]) {
        Ok(f) => f,
        Err(why) => return raw(why),
    };
    let Some(table) = table else {
        return Rendered::Raw(format!(
            "{prefix}[compact log #{}: no ELF to read it; pass --elf]",
            frame.index
        ));
    };
    match table.build_id {
        None => return raw("the ELF has no build-id"),
        Some(id) if id != frame.build_id => {
            return Rendered::Raw(format!(
                "{prefix}[compact log #{}: the board runs build {}, the ELF is build {}]",
                frame.index,
                hex(&frame.build_id),
                hex(&id)
            ));
        }
        Some(_) => {}
    }
    let Some(e) = entry::parse(&table.section, frame.index) else {
        return Rendered::Raw(format!(
            "{prefix}[compact log #{}: no such entry in the ELF]",
            frame.index
        ));
    };
    if e.line != frame.line || e.fmt.len() as u32 != frame.fmt_len {
        return Rendered::Raw(format!(
            "{prefix}[compact log #{}: the ELF's entry is line {} ({} format bytes), the board's is line {} ({})]",
            frame.index,
            e.line,
            e.fmt.len(),
            frame.line,
            frame.fmt_len
        ));
    }
    let fmt = String::from_utf8_lossy(e.fmt);
    let body = match e.kind {
        entry::KIND_RUST => format_rust(&fmt, &frame.args),
        entry::KIND_PRINTF => format_printf(&fmt, &frame.args),
        _ => {
            return Rendered::Raw(format!(
                "{prefix}[compact log #{}: unknown entry kind]",
                frame.index
            ));
        }
    };
    let mut out = String::from(prefix);
    if let Some(ts) = frame.timestamp_ns.filter(|&t| t != 0) {
        // The text platform sink's prefix, byte for byte.
        out.push_str(&format!(
            "[{:5}.{:06}] ",
            ts / 1_000_000_000,
            (ts % 1_000_000_000) / 1_000
        ));
    }
    out.push_str(&body);
    if frame.truncated {
        // The text path marks a cut message with "..." too.
        out.push_str("...");
    }
    Rendered::Formatted(out)
}

/// The first `n` characters of `s`, as `{:.n}` and `%.ns` cut a string.
fn truncate_chars(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((at, _)) => s[..at].to_owned(),
        None => s.to_owned(),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A Rust format string, already normalised by the call-site macro to
/// sequential `{}` / `{:spec}` placeholders, `{{` and `}}`.
#[must_use]
pub fn format_rust(fmt: &str, args: &[Arg]) -> String {
    let mut out = String::new();
    let mut it = args.iter();
    let mut chars = fmt.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '{' if fmt[i + 1..].starts_with('{') => {
                chars.next();
                out.push('{');
            }
            '}' if fmt[i + 1..].starts_with('}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let end = fmt[i..].find('}').map_or(fmt.len(), |e| i + e);
                let spec = fmt[i + 1..end].strip_prefix(':').unwrap_or("");
                while chars.peek().is_some_and(|&(j, _)| j <= end) {
                    chars.next();
                }
                match it.next() {
                    Some(a) => out.push_str(&rust_one(spec, a)),
                    None => out.push_str("{?}"),
                }
            }
            c => out.push(c),
        }
    }
    out
}

struct Spec {
    fill: char,
    align: Option<char>,
    plus: bool,
    alt: bool,
    zero: bool,
    width: usize,
    precision: Option<usize>,
    ty: String,
}

fn parse_rust_spec(s: &str) -> Spec {
    let mut sp = Spec {
        fill: ' ',
        align: None,
        plus: false,
        alt: false,
        zero: false,
        width: 0,
        precision: None,
        ty: String::new(),
    };
    let mut cs: Vec<char> = s.chars().collect();
    if cs.len() >= 2 && matches!(cs[1], '<' | '>' | '^') {
        sp.fill = cs[0];
        sp.align = Some(cs[1]);
        cs.drain(..2);
    } else if cs.first().is_some_and(|c| matches!(c, '<' | '>' | '^')) {
        sp.align = Some(cs[0]);
        cs.remove(0);
    }
    let mut i = 0;
    if cs.get(i) == Some(&'+') {
        sp.plus = true;
        i += 1;
    }
    if cs.get(i) == Some(&'#') {
        sp.alt = true;
        i += 1;
    }
    if cs.get(i) == Some(&'0') {
        sp.zero = true;
        i += 1;
    }
    let num = |cs: &[char], i: &mut usize| -> usize {
        let mut n = 0;
        while let Some(d) = cs.get(*i).and_then(|c| c.to_digit(10)) {
            n = n * 10 + d as usize;
            *i += 1;
        }
        n
    };
    sp.width = num(&cs, &mut i);
    if cs.get(i) == Some(&'.') {
        i += 1;
        sp.precision = Some(num(&cs, &mut i));
    }
    sp.ty = cs[i..].iter().collect();
    sp
}

fn pad(body: String, sp: &Spec, numeric: bool) -> String {
    let len = body.chars().count();
    if len >= sp.width {
        return body;
    }
    let n = sp.width - len;
    if sp.zero && numeric && sp.align.is_none() {
        let (sign, digits) = match body.strip_prefix('-') {
            Some(d) => ("-", d.to_owned()),
            None => match body.strip_prefix('+') {
                Some(d) => ("+", d.to_owned()),
                None => ("", body.clone()),
            },
        };
        let (pre, digits) =
            if digits.starts_with("0x") || digits.starts_with("0b") || digits.starts_with("0o") {
                (digits[..2].to_owned(), digits[2..].to_owned())
            } else {
                (String::new(), digits)
            };
        return format!("{sign}{pre}{}{digits}", "0".repeat(n));
    }
    let fill: String = core::iter::repeat_n(sp.fill, n).collect();
    match sp.align.unwrap_or(if numeric { '>' } else { '<' }) {
        '>' => format!("{fill}{body}"),
        '^' => {
            let l: String = core::iter::repeat_n(sp.fill, n / 2).collect();
            let r: String = core::iter::repeat_n(sp.fill, n - n / 2).collect();
            format!("{l}{body}{r}")
        }
        _ => format!("{body}{fill}"),
    }
}

fn rust_one(spec: &str, a: &Arg) -> String {
    let sp = parse_rust_spec(spec);
    // The board formatted it with the whole placeholder, as `core::fmt` would.
    if let Arg::Text(v) = a {
        return v.clone();
    }
    let numeric = !matches!(a, Arg::Str(_) | Arg::Char(_) | Arg::Bool(_));
    let radix = |v: u64, neg: bool| -> String {
        let (p, s) = match sp.ty.as_str() {
            "x" => ("0x", format!("{v:x}")),
            "X" => ("0x", format!("{v:X}")),
            "o" => ("0o", format!("{v:o}")),
            "b" => ("0b", format!("{v:b}")),
            _ => ("", format!("{v}")),
        };
        let sign = if neg {
            "-"
        } else if sp.plus {
            "+"
        } else {
            ""
        };
        format!("{sign}{}{s}", if sp.alt { p } else { "" })
    };
    let body = match a {
        Arg::U(v) => radix(*v, false),
        Arg::I(v) => radix(v.unsigned_abs(), *v < 0),
        Arg::F32(v) => float(f64::from(*v), &sp, Some(*v)),
        Arg::F64(v) => float(*v, &sp, None),
        Arg::Bool(v) => format!("{v}"),
        Arg::Char(v) if sp.ty == "?" => format!("{v:?}"),
        Arg::Char(v) => format!("{v}"),
        Arg::Str(v) if sp.ty == "?" => format!("{v:?}"),
        Arg::Str(v) => match sp.precision {
            Some(p) => truncate_chars(v, p),
            None => v.clone(),
        },
        Arg::Text(v) => v.clone(),
    };
    pad(body, &sp, numeric)
}

fn float(v: f64, sp: &Spec, as_f32: Option<f32>) -> String {
    let s = match (sp.precision, sp.ty.as_str(), as_f32) {
        (Some(p), "e", _) => format!("{v:.p$e}"),
        (None, "e", Some(f)) => format!("{f:e}"),
        (None, "e", None) => format!("{v:e}"),
        (Some(p), _, _) => format!("{v:.p$}"),
        // Display of an f32 is its own shortest form, not the f64's.
        (None, "?", Some(f)) => format!("{f:?}"),
        (None, "?", None) => format!("{v:?}"),
        (None, _, Some(f)) => format!("{f}"),
        (None, _, None) => format!("{v}"),
    };
    if sp.plus && v >= 0.0 {
        format!("+{s}")
    } else {
        s
    }
}

/// A C printf format string. The board encoded `*` widths and precisions as
/// arguments of their own, in order, in the order the C side reads its variadic arguments.
#[must_use]
pub fn format_printf(fmt: &str, args: &[Arg]) -> String {
    let mut out = String::new();
    let mut it = args.iter();
    let b = fmt.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'%' {
            let start = i;
            while i < b.len() && b[i] != b'%' {
                i += 1;
            }
            out.push_str(&fmt[start..i]);
            continue;
        }
        i += 1;
        if b.get(i) == Some(&b'%') {
            out.push('%');
            i += 1;
            continue;
        }
        let (mut left, mut plus, mut space, mut alt, mut zero) =
            (false, false, false, false, false);
        while let Some(&c) = b.get(i) {
            match c {
                b'-' => left = true,
                b'+' => plus = true,
                b' ' => space = true,
                b'#' => alt = true,
                b'0' => zero = true,
                _ => break,
            }
            i += 1;
        }
        let star = |it: &mut core::slice::Iter<'_, Arg>| -> Option<i64> {
            match it.next() {
                Some(Arg::I(v)) => Some(*v),
                Some(Arg::U(v)) => Some(*v as i64),
                _ => None,
            }
        };
        let mut width: usize = 0;
        if b.get(i) == Some(&b'*') {
            i += 1;
            let w = star(&mut it).unwrap_or(0);
            if w < 0 {
                left = true;
            }
            width = w.unsigned_abs() as usize;
        } else {
            while let Some(d) = b.get(i).filter(|c| c.is_ascii_digit()) {
                width = width * 10 + usize::from(d - b'0');
                i += 1;
            }
        }
        let mut precision: Option<usize> = None;
        if b.get(i) == Some(&b'.') {
            i += 1;
            if b.get(i) == Some(&b'*') {
                i += 1;
                precision = star(&mut it).filter(|p| *p >= 0).map(|p| p as usize);
            } else {
                let mut p = 0;
                while let Some(d) = b.get(i).filter(|c| c.is_ascii_digit()) {
                    p = p * 10 + usize::from(d - b'0');
                    i += 1;
                }
                precision = Some(p);
            }
        }
        while b
            .get(i)
            .is_some_and(|c| matches!(c, b'h' | b'l' | b'z' | b'j' | b't' | b'L'))
        {
            i += 1;
        }
        let Some(&conv) = b.get(i) else { break };
        i += 1;
        // `%n` prints nothing and the board sends no argument for it.
        if conv == b'n' {
            continue;
        }
        let arg = it.next();
        let sign = |neg: bool| {
            if neg {
                "-"
            } else if plus {
                "+"
            } else if space {
                " "
            } else {
                ""
            }
        };
        let int = |neg: bool, mag: u64| -> String {
            let digits = match conv {
                b'x' => format!("{mag:x}"),
                b'X' => format!("{mag:X}"),
                b'o' => format!("{mag:o}"),
                _ => format!("{mag}"),
            };
            let digits = match precision {
                Some(p) if digits.len() < p => format!("{}{digits}", "0".repeat(p - digits.len())),
                Some(0) if mag == 0 => String::new(),
                _ => digits,
            };
            let pre = match (alt, conv) {
                (true, b'x') if mag != 0 => "0x",
                (true, b'X') if mag != 0 => "0X",
                (true, b'o') if !digits.starts_with('0') => "0",
                _ => "",
            };
            format!(
                "{}{pre}{digits}",
                if matches!(conv, b'd' | b'i') {
                    sign(neg)
                } else {
                    ""
                }
            )
        };
        let (body, numeric) = match (conv, arg) {
            (b'd' | b'i', Some(Arg::I(v))) => (int(*v < 0, v.unsigned_abs()), true),
            (b'd' | b'i', Some(Arg::U(v))) => (int(false, *v), true),
            (b'u' | b'x' | b'X' | b'o', Some(Arg::U(v))) => (int(false, *v), true),
            (b'u' | b'x' | b'X' | b'o', Some(Arg::I(v))) => (int(false, *v as u64), true),
            (b'p', Some(Arg::U(v))) => (format!("0x{v:x}"), true),
            (b'c', Some(Arg::U(v))) => (char::from_u32(*v as u32).unwrap_or('?').into(), false),
            (b'c', Some(Arg::I(v))) => (char::from_u32(*v as u32).unwrap_or('?').into(), false),
            (b'c', Some(Arg::Char(v))) => ((*v).into(), false),
            (b's', Some(Arg::Str(v) | Arg::Text(v))) => (
                match precision {
                    Some(p) => truncate_chars(v, p),
                    None => v.clone(),
                },
                false,
            ),
            (b'f' | b'F' | b'e' | b'E' | b'g' | b'G', Some(Arg::F64(v))) => {
                (c_float(conv, *v, precision, sign(*v < 0.0), alt), true)
            }
            (b'f' | b'F' | b'e' | b'E' | b'g' | b'G', Some(Arg::F32(v))) => (
                c_float(conv, f64::from(*v), precision, sign(*v < 0.0), alt),
                true,
            ),
            (_, None) => ("(missing)".into(), false),
            (_, Some(_)) => ("(mismatched argument)".into(), false),
        };
        let len = body.chars().count();
        if len >= width {
            out.push_str(&body);
        } else if left {
            out.push_str(&body);
            out.push_str(&" ".repeat(width - len));
        } else if zero
            && numeric
            && !(precision.is_some() && !matches!(conv, b'f' | b'F' | b'e' | b'E' | b'g' | b'G'))
        {
            let signs = body
                .chars()
                .take_while(|c| matches!(c, '-' | '+' | ' '))
                .count();
            let (s, d) = body.split_at(signs);
            let (p, d) = if d.starts_with("0x") || d.starts_with("0X") {
                d.split_at(2)
            } else {
                ("", d)
            };
            out.push_str(&format!("{s}{p}{}{d}", "0".repeat(width - len)));
        } else {
            out.push_str(&" ".repeat(width - len));
            out.push_str(&body);
        }
    }
    out
}

fn c_float(conv: u8, v: f64, precision: Option<usize>, sign: &str, alt: bool) -> String {
    let p = precision.unwrap_or(6);
    let mag = v.abs();
    if mag.is_nan() {
        return format!(
            "{sign}{}",
            if conv.is_ascii_uppercase() {
                "NAN"
            } else {
                "nan"
            }
        );
    }
    if mag.is_infinite() {
        return format!(
            "{sign}{}",
            if conv.is_ascii_uppercase() {
                "INF"
            } else {
                "inf"
            }
        );
    }
    let exp_form = |p: usize, upper: bool| -> String {
        // Rust's `{:e}` writes `1.5e2`; C writes `1.500000e+02`.
        let s = format!("{mag:.p$e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let e: i32 = e.parse().unwrap_or(0);
        let es = format!("{}{:02}", if e < 0 { '-' } else { '+' }, e.unsigned_abs());
        format!("{m}{}{es}", if upper { 'E' } else { 'e' })
    };
    let body = match conv {
        b'f' | b'F' => format!("{mag:.p$}"),
        b'e' | b'E' => exp_form(p, conv == b'E'),
        _ => {
            // %g: precision P (0 means 1); exponent X of %e form; fixed when
            // P > X >= -4, else exponential; trailing zeros dropped unless '#'.
            let pp = if p == 0 { 1 } else { p };
            let x = if mag == 0.0 {
                0
            } else {
                format!("{mag:.*e}", pp - 1)
                    .split_once('e')
                    .map_or(0, |(_, e)| e.parse::<i32>().unwrap_or(0))
            };
            let mut s = if (pp as i32) > x && x >= -4 {
                let prec = (pp as i32 - 1 - x).max(0) as usize;
                format!("{mag:.prec$}")
            } else {
                exp_form(pp - 1, conv == b'G')
            };
            if !alt {
                let (m, e) = match s.find(['e', 'E']) {
                    Some(k) => (s[..k].to_owned(), s[k..].to_owned()),
                    None => (s.clone(), String::new()),
                };
                let m = if m.contains('.') {
                    m.trim_end_matches('0').trim_end_matches('.').to_owned()
                } else {
                    m
                };
                s = format!("{m}{e}");
            }
            s
        }
    };
    format!("{sign}{body}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FrameHead, FrameWriter};
    use alloc::string::ToString;

    #[test]
    fn rust_specs_match_core_fmt() {
        let a = |v: &[Arg]| v.to_vec();
        assert_eq!(
            format_rust("v={} w={:?}", &a(&[Arg::U(7), Arg::Str("x".into())])),
            "v=7 w=\"x\""
        );
        assert_eq!(
            format_rust(
                "{:#x} {:08.3} {:>5}|",
                &a(&[Arg::U(255), Arg::F64(1.23456), Arg::Str("ab".into())])
            ),
            format!("{:#x} {:08.3} {:>5}|", 255, 1.23456, "ab")
        );
        assert_eq!(
            format_rust("{} {{}} {}", &a(&[Arg::I(-4), Arg::Bool(true)])),
            "-4 {} true"
        );
        assert_eq!(
            format_rust("{}", &a(&[Arg::F32(0.1)])),
            format!("{}", 0.1f32)
        );
        assert_eq!(
            format_rust("{:+05}", &a(&[Arg::I(42)])),
            format!("{:+05}", 42)
        );
    }

    #[test]
    fn printf_specs_match_c() {
        let a = |v: &[Arg]| v.to_vec();
        // `%n` takes no argument on the wire and prints nothing.
        assert_eq!(format_printf("a%nb%d", &a(&[Arg::I(3)])), "ab3");
        assert_eq!(format_printf("seq=%d", &a(&[Arg::I(-5)])), "seq=-5");
        assert_eq!(
            format_printf(
                "%05d|%-4s|%x|%#X",
                &a(&[Arg::I(42), Arg::Str("ab".into()), Arg::U(255), Arg::U(255)])
            ),
            "00042|ab  |ff|0XFF"
        );
        assert_eq!(
            format_printf(
                "%.2f %e %g %g",
                &a(&[
                    Arg::F64(1.23456),
                    Arg::F64(1500.0),
                    Arg::F64(0.0001),
                    Arg::F64(1e20)
                ])
            ),
            "1.23 1.500000e+03 0.0001 1e+20"
        );
        assert_eq!(
            format_printf(
                "%*d|%.*s|100%%",
                &a(&[Arg::I(4), Arg::I(7), Arg::I(2), Arg::Str("hello".into())])
            ),
            "   7|he|100%"
        );
        assert_eq!(format_printf("%c%c", &a(&[Arg::I(104), Arg::I(105)])), "hi");
    }

    fn table_with(fmt: &str, line: u32, kind: u8) -> (Table, u32) {
        let mut section = alloc::vec![0xAAu8; 5];
        section.push(kind);
        section.push(2);
        section.extend_from_slice(&line.to_le_bytes());
        section.extend_from_slice(&(fmt.len() as u16).to_le_bytes());
        section.extend_from_slice(&(6u16).to_le_bytes());
        section.extend_from_slice(fmt.as_bytes());
        section.extend_from_slice(b"lib.rs");
        (
            Table {
                section,
                build_id: Some([9, 9, 9, 9]),
            },
            5,
        )
    }

    fn line_for(
        index: u32,
        line: u32,
        fmt_len: u32,
        build_id: [u8; 4],
        ts: Option<u64>,
        push: impl FnOnce(&mut FrameWriter<'_>),
    ) -> String {
        let mut buf = [0u8; 128];
        let mut w = FrameWriter::new(
            &mut buf,
            &FrameHead {
                build_id,
                index,
                line,
                fmt_len,
                timestamp_ns: ts,
            },
        )
        .unwrap();
        push(&mut w);
        let f = w.finish();
        let mut s = String::from("[INFO] talker: ");
        crate::write_line(f, |b| s.push_str(core::str::from_utf8(b).unwrap()));
        s
    }

    #[test]
    fn board_formatted_text_prints_as_it_is() {
        let (t, idx) = table_with("[{:>12}] {:.1}", 7, entry::KIND_RUST);
        let l = line_for(idx, 7, 14, [9; 4], None, |w| {
            assert!(w.push_text("Point(1, 2)"));
            assert!(w.push_text("x"));
        });
        // Neither the width nor the precision applies twice: the board
        // already formatted both with the whole placeholder.
        assert_eq!(
            render_line(&l, Some(&t)),
            Rendered::Formatted("[INFO] talker: [Point(1, 2)] x".into())
        );
    }

    #[test]
    fn a_compact_line_reads_as_its_text_line_would() {
        let (t, idx) = table_with("Publishing: '{}'", 41, entry::KIND_RUST);
        let l = line_for(idx, 41, 16, [9; 4], Some(12_000_345_000), |w| {
            w.push_str("Hello 3");
        });
        assert_eq!(
            render_line(&l, Some(&t)),
            Rendered::Formatted("[INFO] talker: [   12.000345] Publishing: 'Hello 3'".to_string())
        );
    }

    #[test]
    fn a_line_without_the_marker_is_text() {
        assert_eq!(render_line("boot ok", None), Rendered::Text);
    }

    #[test]
    fn every_unverifiable_record_is_printed_raw_never_dropped() {
        let (t, idx) = table_with("v={}", 41, entry::KIND_RUST);
        let ok = |w: &mut FrameWriter<'_>| {
            w.push_u64(1);
        };
        let no_elf = render_line(&line_for(idx, 41, 4, [9; 4], None, ok), None);
        assert!(
            matches!(&no_elf, Rendered::Raw(s) if s.contains("no ELF") && s.contains("--elf")),
            "{no_elf:?}"
        );
        let other_build = render_line(&line_for(idx, 41, 4, [1, 2, 3, 4], None, ok), Some(&t));
        assert!(
            matches!(&other_build, Rendered::Raw(s) if s.contains("01020304") && s.contains("09090909")),
            "{other_build:?}"
        );
        let moved_line = render_line(&line_for(idx, 40, 4, [9; 4], None, ok), Some(&t));
        assert!(
            matches!(&moved_line, Rendered::Raw(s) if s.contains("line 41") && s.contains("line 40")),
            "{moved_line:?}"
        );
        let no_entry = render_line(&line_for(9_999, 41, 4, [9; 4], None, ok), Some(&t));
        assert!(
            matches!(&no_entry, Rendered::Raw(s) if s.contains("no such entry")),
            "{no_entry:?}"
        );
        let garbage = render_line("[INFO] x: \x1bNL1:!!!!", Some(&t));
        assert!(
            matches!(&garbage, Rendered::Raw(s) if s.starts_with("[INFO] x: ")),
            "{garbage:?}"
        );
    }

    #[test]
    fn a_truncated_record_says_so() {
        let (t, idx) = table_with("{}", 41, entry::KIND_RUST);
        let mut buf = [0u8; 12];
        let mut w = FrameWriter::new(
            &mut buf,
            &FrameHead {
                build_id: [9; 4],
                index: idx,
                line: 41,
                fmt_len: 2,
                timestamp_ns: None,
            },
        )
        .unwrap();
        assert!(!w.push_str("far too long for twelve bytes"));
        let f = w.finish();
        let mut s = String::new();
        crate::write_line(f, |b| s.push_str(core::str::from_utf8(b).unwrap()));
        assert_eq!(
            render_line(&s, Some(&t)),
            Rendered::Formatted("{?}...".to_string())
        );
    }
}
