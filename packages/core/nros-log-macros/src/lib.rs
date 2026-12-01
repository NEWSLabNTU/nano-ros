// RFC-0145 D2/D3/D4: the compact log format's Rust call site.
//! The call-site macro behind `nros-log`'s log macros in a compact image.
//!
//! `nros-log` expands every log macro to `__compact_line!($crate, <format
//! arguments>)` when the image logs in the compact format. This macro:
//!
//! * puts the call site's format string, file and line in a static in the
//!   `.nros_log` section, which the image's linker script keeps out of flash
//!   (the entry's address is the record's index);
//! * rewrites the format string so its placeholders are sequential `{}` /
//!   `{:spec}`, which is what the host formatter reads: positional (`{0}`),
//!   named (`{name}`, `name = value`) and captured (`{x}`) arguments are
//!   resolved here, on the host, at build time;
//! * encodes each argument instead of formatting it. Integers, floats, `bool`,
//!   `char` and `&str` travel as values; any other type is formatted on the
//!   board with its own placeholder and travels as text.
//!
//! A call it cannot read that way (a format string that is not a literal, a
//! width or precision taken from an argument, an argument it cannot place) is
//! still logged: the board formats the whole message, which reaches the host as
//! one text argument to a `{}` entry. The format string then stays in flash, as
//! it does in a text image. Mistakes in the call are reported by
//! `core::write!` on that path, so they read as they do in a text image.
//!
//! No dependencies: this crate is built on the host for every image that logs.

use proc_macro::{Delimiter, Group, Ident, Literal, Spacing, Span, TokenStream, TokenTree};

/// Expand one compact-log call site to an expression of type
/// `nros_log::FormatBuffer` holding the record's console text.
///
/// Input: the `nros-log` crate path (`$crate`), a comma, then the call's format
/// arguments exactly as `core::write!` would take them.
#[proc_macro]
#[doc(hidden)]
pub fn __compact_line(input: TokenStream) -> TokenStream {
    let mut it = input.into_iter();
    let Some(krate) = it.next() else {
        return compile_error("nros-log: the compact call site lost its crate path");
    };
    match it.next() {
        Some(TokenTree::Punct(p)) if p.as_char() == ',' => {}
        _ => return compile_error("nros-log: the compact call site lost its crate path"),
    }
    let rest: TokenStream = it.collect();
    match Site::read(rest.clone()) {
        Some(site) => site.expand(&krate),
        None => fallback(&krate, rest),
    }
}

/// The `core::fmt` trait a placeholder names.
#[derive(Clone, Copy)]
enum Trait {
    Display,
    Debug,
    LowerHex,
    UpperHex,
    Octal,
    Binary,
    LowerExp,
    UpperExp,
}

impl Trait {
    /// The method `nros_log::__compact` dispatches on for this trait.
    fn method(self) -> &'static str {
        match self {
            Trait::Display => "__nros_display",
            Trait::Debug => "__nros_debug",
            Trait::LowerHex => "__nros_lower_hex",
            Trait::UpperHex => "__nros_upper_hex",
            Trait::Octal => "__nros_octal",
            Trait::Binary => "__nros_binary",
            Trait::LowerExp => "__nros_lower_exp",
            Trait::UpperExp => "__nros_upper_exp",
        }
    }
}

enum ArgRef {
    Next,
    Index(usize),
    Name(String),
}

struct Hole {
    arg: ArgRef,
    spec: String,
    tr: Trait,
}

enum Piece {
    Lit(String),
    Hole(Hole),
}

/// Where a placeholder's value comes from, once resolved.
#[derive(Clone)]
enum Source {
    Positional(usize),
    Named(usize),
    Captured(usize),
}

struct Site {
    /// The format string, rewritten to sequential placeholders.
    fmt: String,
    /// `let` bindings, in argument order: `(binding name, expression)`.
    bindings: Vec<(String, TokenStream)>,
    /// One per placeholder, in order: the binding it reads and its trait/spec.
    holes: Vec<(String, Trait, String)>,
}

impl Site {
    fn read(rest: TokenStream) -> Option<Site> {
        let mut items = split_commas(rest);
        if items.last().is_some_and(Vec::is_empty) {
            items.pop();
        }
        let mut items = items.into_iter();
        let fmt_tokens = items.next()?;
        let (fmt, fmt_span) = string_literal(&fmt_tokens)?;
        let pieces = parse_format(&fmt)?;

        let mut positional: Vec<TokenStream> = Vec::new();
        let mut named: Vec<(String, TokenStream)> = Vec::new();
        for item in items {
            if let Some((name, expr)) = named_argument(&item) {
                if named.iter().any(|(n, _)| *n == name) {
                    return None;
                }
                named.push((name, expr));
            } else {
                if !named.is_empty() || item.is_empty() {
                    return None;
                }
                positional.push(item.into_iter().collect());
            }
        }

        let mut used_pos = vec![false; positional.len()];
        let mut used_named = vec![false; named.len()];
        let mut captured: Vec<String> = Vec::new();
        let mut next = 0usize;
        let mut out_fmt = String::new();
        let mut holes = Vec::new();
        for piece in pieces {
            match piece {
                Piece::Lit(s) => {
                    for c in s.chars() {
                        match c {
                            '{' => out_fmt.push_str("{{"),
                            '}' => out_fmt.push_str("}}"),
                            c => out_fmt.push(c),
                        }
                    }
                }
                Piece::Hole(h) => {
                    let src = match h.arg {
                        ArgRef::Next => {
                            next += 1;
                            Source::Positional(next - 1)
                        }
                        ArgRef::Index(i) => Source::Positional(i),
                        ArgRef::Name(n) => match named.iter().position(|(m, _)| *m == n) {
                            Some(k) => Source::Named(k),
                            None => {
                                let k =
                                    captured.iter().position(|m| *m == n).unwrap_or_else(|| {
                                        captured.push(n);
                                        captured.len() - 1
                                    });
                                Source::Captured(k)
                            }
                        },
                    };
                    let binding = match src {
                        Source::Positional(i) => {
                            *used_pos.get_mut(i)? = true;
                            format!("__nros_p{i}")
                        }
                        Source::Named(k) => {
                            used_named[k] = true;
                            format!("__nros_n{k}")
                        }
                        Source::Captured(k) => format!("__nros_c{k}"),
                    };
                    out_fmt.push('{');
                    if !h.spec.is_empty() {
                        out_fmt.push(':');
                        out_fmt.push_str(&h.spec);
                    }
                    out_fmt.push('}');
                    holes.push((binding, h.tr, h.spec));
                }
            }
        }
        // `core::fmt` refuses an argument no placeholder reads; the fallback
        // path lets it say so in its own words.
        if used_pos.iter().chain(&used_named).any(|u| !u) {
            return None;
        }

        let mut bindings = Vec::new();
        for (i, e) in positional.into_iter().enumerate() {
            bindings.push((format!("__nros_p{i}"), e));
        }
        for (k, (_, e)) in named.into_iter().enumerate() {
            bindings.push((format!("__nros_n{k}"), e));
        }
        for (k, name) in captured.into_iter().enumerate() {
            // The literal's span, so the name resolves where the user wrote it,
            // not inside the macro that forwarded the call.
            let ident = if let Some(raw) = name.strip_prefix("r#") {
                Ident::new_raw(raw, fmt_span)
            } else {
                Ident::new(&name, fmt_span)
            };
            bindings.push((format!("__nros_c{k}"), TokenTree::Ident(ident).into()));
        }
        Some(Site {
            fmt: out_fmt,
            bindings,
            holes,
        })
    }

    fn expand(self, krate: &TokenTree) -> TokenStream {
        let mut body = prologue(krate, &self.fmt);
        for (name, expr) in &self.bindings {
            body.extend(code(&format!("let {name} = &")));
            body.extend([group(Delimiter::Parenthesis, expr.clone())]);
            body.extend(code(";"));
        }
        let mut pushes = String::from(
            "#[allow(unused_imports)] use ::core::fmt::Write as _; \
             #[allow(unused_imports)] use __nros_c::{ViaEncode as _, ViaEncodeInt as _, \
             ViaDisplay as _, ViaDebug as _, ViaLowerHex as _, ViaUpperHex as _, \
             ViaOctal as _, ViaBinary as _, ViaLowerExp as _, ViaUpperExp as _};",
        );
        for (binding, tr, spec) in &self.holes {
            let one = if spec.is_empty() {
                "{}".to_string()
            } else {
                format!("{{:{spec}}}")
            };
            // The closure formats the argument with its own placeholder; only
            // the text path calls it. It formats `*__nros_v`, the argument's
            // own type, as the text-format macro does: formatting the
            // reference would instantiate `<&T as Trait>::fmt` beside the
            // `<T as Trait>::fmt` other sites reach, and LLVM inlines a whole
            // derived `Debug` into each (measured: +1.5 KiB per such type).
            pushes.push_str(&format!(
                "(&&__nros_c::Wrap({binding})).{}(__nros_w, |__nros_b, __nros_v| \
                 {{ let _ = ::core::write!(__nros_b, {}, *__nros_v); }});",
                tr.method(),
                Literal::string(&one)
            ));
        }
        body.extend(line_call(code(&pushes)));
        group(Delimiter::Brace, body).into()
    }
}

/// The board formats the whole message and sends it as one text argument.
fn fallback(krate: &TokenTree, args: TokenStream) -> TokenStream {
    let mut body = prologue(krate, "{}");
    body.extend(code("let mut __nros_t = __nros_c::Scratch::new();"));
    let mut write_args = code("__nros_t,");
    write_args.extend(args);
    let mut inner = code("use ::core::fmt::Write as _; let _ = ::core::write!");
    inner.extend([group(Delimiter::Parenthesis, write_args)]);
    inner.extend(code(";"));
    body.extend([group(Delimiter::Brace, inner)]);
    body.extend(line_call(code("__nros_w.text(__nros_t.as_str());")));
    group(Delimiter::Brace, body).into()
}

/// `__nros_c::line(&__NROS_ENTRY, line!(), fmt_len, &mut |__nros_w| { <pushes> })`
fn line_call(pushes: TokenStream) -> TokenStream {
    let mut args = code(
        "&__NROS_ENTRY, ::core::line!(), __NROS_FMT.len(), \
         &mut |__nros_w: &mut __nros_c::Writer<'_>| ",
    );
    args.extend([group(Delimiter::Brace, pushes)]);
    let mut s = code("__nros_c::line");
    s.extend([group(Delimiter::Parenthesis, args)]);
    s
}

fn group(d: Delimiter, ts: TokenStream) -> TokenTree {
    TokenTree::Group(Group::new(d, ts))
}

/// `use <krate>::__compact as __nros_c;` and the call site's `.nros_log` entry.
fn prologue(krate: &TokenTree, fmt: &str) -> TokenStream {
    let mut s: TokenStream = code("use");
    s.extend([krate.clone()]);
    s.extend(code("::__compact as __nros_c; const __NROS_FMT: &str = "));
    s.extend([TokenTree::Literal(Literal::string(fmt))]);
    s.extend(code(
        "; const __NROS_FILE: &str = ::core::file!(); \
         #[unsafe(link_section = \".nros_log\")] \
         static __NROS_ENTRY: [u8; __nros_c::HEADER_LEN + __NROS_FMT.len() + __NROS_FILE.len()] = \
         __nros_c::entry(::core::line!(), __NROS_FMT, __NROS_FILE);",
    ));
    s
}

fn code(s: &str) -> TokenStream {
    s.parse().expect("nros-log-macros: generated code parses")
}

fn compile_error(msg: &str) -> TokenStream {
    let mut s = code("::core::compile_error!");
    let lit: TokenStream = TokenTree::Literal(Literal::string(msg)).into();
    s.extend([TokenTree::Group(Group::new(Delimiter::Parenthesis, lit))]);
    s
}

/// Split at top-level commas. Groups are single tokens, so a comma inside
/// `()`, `[]` or `{}` is not split on; one between generic arguments outside
/// any group is, which sends that call down the fallback path.
fn split_commas(ts: TokenStream) -> Vec<Vec<TokenTree>> {
    let mut out = vec![Vec::new()];
    for tt in ts {
        match &tt {
            TokenTree::Punct(p) if p.as_char() == ',' => out.push(Vec::new()),
            _ => out.last_mut().expect("non-empty").push(tt),
        }
    }
    out
}

/// `name = expr`, but not `name == expr`.
fn named_argument(item: &[TokenTree]) -> Option<(String, TokenStream)> {
    match item {
        [TokenTree::Ident(name), TokenTree::Punct(eq), rest @ ..]
            if eq.as_char() == '=' && eq.spacing() == Spacing::Alone && !rest.is_empty() =>
        {
            Some((name.to_string(), rest.iter().cloned().collect()))
        }
        _ => None,
    }
}

/// The value and span of a lone string literal, looking through the invisible
/// groups a `macro_rules!` forward can wrap a token in.
fn string_literal(tokens: &[TokenTree]) -> Option<(String, Span)> {
    match tokens {
        [TokenTree::Literal(l)] => Some((unescape(&l.to_string())?, l.span())),
        [TokenTree::Group(g)] if g.delimiter() == Delimiter::None => {
            let inner: Vec<TokenTree> = g.stream().into_iter().collect();
            string_literal(&inner)
        }
        _ => None,
    }
}

/// A Rust string literal's value: `"…"` with escapes, or `r"…"` / `r#"…"#`.
fn unescape(src: &str) -> Option<String> {
    if let Some(raw) = src.strip_prefix('r') {
        let hashes = raw.len() - raw.trim_start_matches('#').len();
        let body = raw.get(hashes..)?;
        let body = body.strip_prefix('"')?;
        let body = body.strip_suffix(&"#".repeat(hashes))?;
        return body.strip_suffix('"').map(str::to_owned);
    }
    let body = src.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut cs = body.chars().peekable();
    while let Some(c) = cs.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match cs.next()? {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            '\\' => out.push('\\'),
            '0' => out.push('\0'),
            '\'' => out.push('\''),
            '"' => out.push('"'),
            'x' => {
                let h: String = [cs.next()?, cs.next()?].iter().collect();
                out.push(char::from(u8::from_str_radix(&h, 16).ok()?));
            }
            'u' => {
                if cs.next()? != '{' {
                    return None;
                }
                let mut h = String::new();
                loop {
                    match cs.next()? {
                        '}' => break,
                        '_' => {}
                        d => h.push(d),
                    }
                }
                out.push(char::from_u32(u32::from_str_radix(&h, 16).ok()?)?);
            }
            '\n' => {
                while cs.peek().is_some_and(|c| c.is_whitespace()) {
                    cs.next();
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Split a format string into literal text and placeholders. `None` for
/// anything this crate does not rewrite, which then takes the fallback path.
fn parse_format(s: &str) -> Option<Vec<Piece>> {
    let mut out = Vec::new();
    let mut lit = String::new();
    let mut cs = s.chars().peekable();
    while let Some(c) = cs.next() {
        match c {
            '{' if cs.peek() == Some(&'{') => {
                cs.next();
                lit.push('{');
            }
            '}' if cs.peek() == Some(&'}') => {
                cs.next();
                lit.push('}');
            }
            '}' => return None,
            '{' => {
                let mut inner = String::new();
                loop {
                    match cs.next()? {
                        '}' => break,
                        '{' => return None,
                        c => inner.push(c),
                    }
                }
                if !lit.is_empty() {
                    out.push(Piece::Lit(core::mem::take(&mut lit)));
                }
                out.push(Piece::Hole(parse_hole(&inner)?));
            }
            c => lit.push(c),
        }
    }
    if !lit.is_empty() {
        out.push(Piece::Lit(lit));
    }
    Some(out)
}

fn parse_hole(inner: &str) -> Option<Hole> {
    let (arg, spec) = match inner.split_once(':') {
        Some((a, s)) => (a.trim(), s),
        None => (inner.trim(), ""),
    };
    let arg = if arg.is_empty() {
        ArgRef::Next
    } else if arg.bytes().all(|b| b.is_ascii_digit()) {
        ArgRef::Index(arg.parse().ok()?)
    } else if is_identifier(arg) {
        ArgRef::Name(arg.to_owned())
    } else {
        return None;
    };
    // A width or precision read from an argument (`$`, `*`) is not rewritten.
    if spec.contains(['$', '*']) {
        return None;
    }
    let tr = match spec_type(spec)? {
        "" => Trait::Display,
        "?" | "x?" | "X?" => Trait::Debug,
        "x" => Trait::LowerHex,
        "X" => Trait::UpperHex,
        "o" => Trait::Octal,
        "b" => Trait::Binary,
        "e" => Trait::LowerExp,
        "E" => Trait::UpperExp,
        _ => return None,
    };
    Some(Hole {
        arg,
        spec: spec.to_owned(),
        tr,
    })
}

/// The type part of a `[[fill]align][sign]['#']['0'][width]['.' precision][type]`
/// spec, or `None` when a width or precision is not a plain number.
fn spec_type(spec: &str) -> Option<&str> {
    let cs: Vec<(usize, char)> = spec.char_indices().collect();
    let mut i = 0;
    let is_align = |c: char| matches!(c, '<' | '^' | '>');
    if cs.len() >= 2 && is_align(cs[1].1) {
        i = 2;
    } else if cs.first().is_some_and(|&(_, c)| is_align(c)) {
        i = 1;
    }
    let at = |i: usize| cs.get(i).map(|&(_, c)| c);
    if matches!(at(i), Some('+' | '-')) {
        i += 1;
    }
    if at(i) == Some('#') {
        i += 1;
    }
    if at(i) == Some('0') {
        i += 1;
    }
    while at(i).is_some_and(|c| c.is_ascii_digit()) {
        i += 1;
    }
    if at(i) == Some('.') {
        i += 1;
        if !at(i).is_some_and(|c| c.is_ascii_digit()) {
            return None;
        }
        while at(i).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
        }
    }
    let from = cs.get(i).map_or(spec.len(), |&(b, _)| b);
    Some(&spec[from..])
}

fn is_identifier(s: &str) -> bool {
    let s = s.strip_prefix("r#").unwrap_or(s);
    let mut cs = s.chars();
    cs.next().is_some_and(|c| c == '_' || c.is_alphabetic())
        && cs.all(|c| c == '_' || c.is_alphanumeric())
}
