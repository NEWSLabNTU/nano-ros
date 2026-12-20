//! GitHub #7303 -- an unbounded type's `[types."pkg/Msg"] max_serialized` is
//! its bound in every pack.
//!
//! A heap-mode field makes a type unbounded, so before this the type had no
//! bound anywhere: receivers were sized from nothing and a large sample was
//! dropped inside the transport. With a stated limit each pack exports it as
//! the type's bound and refuses a publish past it; without one each pack is
//! exactly as before.

use rosidl_codegen::{
    CapacityResolver, generate_c_message_package, generate_cpp_message_package,
    generate_nros_message_package,
};
use rosidl_parser::parse_message;
use std::collections::BTreeSet;

const HEAP: &str = "[fields]\n\"p/Objects.items\" = { cap = 16, mode = \"heap\" }\n";
const LIMITED: &str = "[fields]\n\"p/Objects.items\" = { cap = 16, mode = \"heap\" }\n\
                       [types.\"p/Objects\"]\nmax_serialized = 65535\n";

fn caps(body: &str) -> CapacityResolver {
    CapacityResolver::from_toml_str(body).expect("config")
}

fn message() -> rosidl_parser::Message {
    parse_message("int32 seq\nuint8[] items\n").expect("parse")
}

#[test]
fn the_rust_pack_falls_back_to_the_stated_limit() {
    let render = |body: &str| {
        generate_nros_message_package(
            "p",
            "Objects",
            &message(),
            &BTreeSet::new(),
            "0.0.0",
            "h",
            &caps(body),
        )
        .expect("generate")
        .message_rs
    };
    let limited = render(LIMITED);
    assert!(
        limited.contains("None => Some(65536)"),
        "a limited type's bound falls back to the framed limit:\n{limited}"
    );
    let plain = render(HEAP);
    assert!(
        !plain.contains("None => Some("),
        "no limit, no fallback:\n{plain}"
    );
    assert!(plain.contains("::nros_serdes::size::max_serialized_bound::<Self>();"));
}

#[test]
fn the_c_pack_states_the_limit_instead_of_the_poison() {
    let render = |body: &str| {
        let p = generate_c_message_package("p", "Objects", &message(), "h", &caps(body))
            .expect("generate");
        (p.header, p.source)
    };
    let (header, source) = render(LIMITED);
    assert!(
        header.contains("__TX_MAX_SERIALIZED_SIZE 65535"),
        "{header}"
    );
    assert!(
        header.contains("__RX_MAX_SERIALIZED_SIZE 65536"),
        "{header}"
    );
    assert!(
        !header.contains("NROS_UNBOUNDED__"),
        "the limit replaces the poison:\n{header}"
    );
    assert!(
        source.contains("65536"),
        "the descriptor's serialized_size_max is the limit, which rcl_publish checks:\n{source}"
    );
    let (plain, _) = render(HEAP);
    assert!(
        plain.contains("NROS_UNBOUNDED__"),
        "no limit: still poisoned:\n{plain}"
    );
}

#[test]
fn the_cpp_pack_refuses_a_publish_past_the_limit() {
    let render = |body: &str| {
        generate_cpp_message_package("p", "Objects", &message(), "h", &caps(body))
            .expect("generate")
    };
    let limited = render(LIMITED);
    assert!(
        limited.ffi.exports_rs.contains("if len > 65536 {")
            && limited.ffi.exports_rs.contains("return -23;"),
        "the FFI publish refuses past the limit:\n{}",
        limited.ffi.exports_rs
    );
    assert!(
        limited.header.contains("RX_MAX_SERIALIZED_SIZE = 65536"),
        "{}",
        limited.header
    );
    let plain = render(HEAP);
    assert!(
        !plain.ffi.exports_rs.contains("if len > "),
        "no limit: nothing to refuse past:\n{}",
        plain.ffi.exports_rs
    );
}

/// The stack-buffer publish (a type with no heap field, as L4's
/// PredictedObjects is: inline sequences, but an uncapped string keeps the
/// type unbounded) refuses past the limit too. Its buffer is the limit, so an
/// oversized sample surfaces as a writer overflow first, which must be the
/// same -23 and not the generic -1.
#[test]
fn the_cpp_stack_buffer_publish_refuses_past_the_limit() {
    let message = parse_message("int32 seq\nuint8[<=8] items\nstring name\n").expect("parse");
    let body = "[types.\"p/Objects\"]\nmax_serialized = 60000\n";
    let p =
        generate_cpp_message_package("p", "Objects", &message, "h", &caps(body)).expect("generate");
    let e = &p.ffi.exports_rs;
    assert!(
        !e.contains("nros_platform_malloc(needed)"),
        "expected the stack-buffer branch:\n{e}"
    );
    assert!(e.contains("[0u8; 60000]"), "the buffer is the limit:\n{e}");
    assert!(
        e.contains("Err(SerError::BufferTooSmall) => return -23,"),
        "{e}"
    );
    assert!(e.contains("if len > 60000 {"), "{e}");
    // Without a limit the type has no bound, and neither refusal is emitted.
    let plain =
        generate_cpp_message_package("p", "Objects", &message, "h", &caps("")).expect("generate");
    assert!(
        !plain
            .ffi
            .exports_rs
            .contains("BufferTooSmall) => return -23")
    );
}
