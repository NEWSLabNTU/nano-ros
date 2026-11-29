//! The compact call site (RFC-0145 D2/D4): what the macro sends, decoded by
//! the host's own decoder, must print exactly what `format!` prints.
//!
//! The macro is invoked directly, because a host build is a text image: the
//! log macros reach it only in a compact one. The `.nros_log` entry is placed
//! by the host linker here and is never read, so the tests compare the frame's
//! format length with the rewritten format string they expect instead.

use core::fmt;

use nros_log::__compact::__compact_line;
use nros_log_wire::{
    LINE_MARKER, base64,
    decode::{Arg, format_rust, parse_frame},
};

/// The decoded frame of one call site's output.
fn frame(buf: &nros_log::FormatBuffer) -> nros_log_wire::decode::Frame {
    let line = buf.as_str();
    let payload = line.strip_prefix(LINE_MARKER).expect("marker first");
    let mut bytes = vec![0u8; payload.len() / 4 * 3];
    let n = base64::decode(payload.as_bytes(), &mut bytes).expect("base64");
    parse_frame(&bytes[..n]).expect("frame")
}

/// Assert the call site sent `fmt` (rewritten) and that the host prints `want`.
fn check(buf: &nros_log::FormatBuffer, fmt: &str, want: &str) -> Vec<Arg> {
    let f = frame(buf);
    assert_eq!(f.fmt_len as usize, fmt.len(), "rewritten format: {fmt:?}");
    assert!(!f.truncated);
    assert_eq!(format_rust(fmt, &f.args), want);
    f.args
}

#[test]
fn values_travel_encoded_and_print_as_core_fmt_does() {
    let n = 42u32;
    let name = "talker";
    let t = -1.5f64;
    let b = __compact_line!(
        nros_log,
        "n={} {:#x} {:>8}|{:+.2} {} {:?}",
        n,
        255u8,
        name,
        t,
        true,
        'c'
    );
    let want = format!(
        "n={} {:#x} {:>8}|{:+.2} {} {:?}",
        n, 255u8, name, t, true, 'c'
    );
    let args = check(&b, "n={} {:#x} {:>8}|{:+.2} {} {:?}", &want);
    assert_eq!(
        args,
        vec![
            Arg::U(42),
            Arg::U(255),
            Arg::Str("talker".into()),
            Arg::F64(-1.5),
            Arg::Bool(true),
            Arg::Char('c'),
        ],
        "every argument here has a value encoding"
    );
}

#[test]
fn positional_named_and_captured_arguments_are_placed_at_build_time() {
    let x = 7i16;
    let b = __compact_line!(nros_log, "{1}-{0} {x} {who} {x:?}", 1u8, 2u8, who = "me");
    let want = format!("{1}-{0} {x} {who} {x:?}", 1u8, 2u8, who = "me");
    let args = check(&b, "{}-{} {} {} {:?}", &want);
    assert_eq!(
        args,
        vec![
            Arg::U(2),
            Arg::U(1),
            Arg::I(7),
            Arg::Str("me".into()),
            Arg::I(7)
        ]
    );
}

#[test]
fn a_type_without_a_value_encoding_is_formatted_on_the_board() {
    struct Point(i32, i32);
    impl fmt::Display for Point {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "({}, {})", self.0, self.1)
        }
    }
    #[derive(Debug)]
    struct Pose {
        _x: u8,
    }
    let p = Point(1, -2);
    let q = Pose { _x: 3 };
    let b = __compact_line!(nros_log, "at {:>10} pose {:?} {{lit}}", p, q);
    let want = format!("at {:>10} pose {:?} {{lit}}", p, q);
    let args = check(&b, "at {:>10} pose {:?} {{lit}}", &want);
    assert_eq!(
        args,
        vec![Arg::Text(format!("{p:>10}")), Arg::Text(format!("{q:?}"))]
    );
}

#[test]
fn a_call_the_macro_cannot_rewrite_is_still_logged_whole() {
    let w = 6usize;
    // A width read from an argument is not rewritten: the board formats the
    // message and sends it as one text argument to a `{}` entry.
    let b = __compact_line!(nros_log, "[{:>w$}]", 5, w = w);
    let args = check(&b, "{}", &format!("[{:>w$}]", 5, w = w));
    assert_eq!(args, vec![Arg::Text("[     5]".into())]);
}

#[test]
fn every_call_site_has_its_own_entry() {
    let a = frame(&__compact_line!(nros_log, "one"));
    let b = frame(&__compact_line!(nros_log, "one"));
    assert_ne!(a.index, b.index, "two call sites, two entries");
    assert_ne!(a.line, b.line);
    assert!(a.args.is_empty());
}
