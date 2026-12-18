//! A repository crate outside `src/`, a member of the authored root
//! workspace, whose `Cargo.toml` inherits every key it can (GitHub #7057).
//!
//! The build is the test, so this crate refuses to compile unless its keys
//! came from THIS repository's root. cargo can resolve `*.workspace = true`
//! against a different workspace it has already loaded (an ancestor that
//! lists a member whose path covers this crate), and the build then succeeds
//! with the wrong values. Measured: under `packages/testing/nros-tests/`, the
//! nano-ros root claimed this crate and it built as `0.6.0`, edition 2024.

#![no_std]

/// The greeting the talker publishes.
pub const GREETING: &str = "Hello World";

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

// `version.workspace = true`: the root says 0.3.0.
const _: () = assert!(
    same(env!("CARGO_PKG_VERSION"), "0.3.0"),
    "board_hal inherited `version` from a workspace other than this repository's root"
);

// `edition.workspace = true`: the root says 2021. `gen` is a reserved keyword
// from edition 2024 on, so this line compiles only under an older edition.
#[allow(dead_code)]
const fn edition_is_before_2024() -> u8 {
    let gen = 0;
    gen
}
