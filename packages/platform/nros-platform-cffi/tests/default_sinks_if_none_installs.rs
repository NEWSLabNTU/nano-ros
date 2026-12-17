//! `log::init_default_if_none` installs the platform sink when a program has
//! none, and only once. Its own test binary: the sink list is process-global,
//! so the "a sink was already installed" case lives in
//! `default_sinks_if_none_keeps_user.rs`.
//!
//! ```bash
//! cargo test -p nros-platform-cffi --features posix-c-port --test default_sinks_if_none_installs
//! ```
// GitHub #6985.

#![cfg(feature = "posix-c-port")]

use nros_platform_cffi::log::init_default_if_none;

#[test]
fn a_program_with_no_sink_gets_the_platform_default_once() {
    // What a board-less program raises before it installs anything: held.
    nros_log::log_warn!(nros_log::get_logger("t6985"), "held before any sink");
    assert!(
        !nros_log::sinks_installed(),
        "precondition: this process starts with no sink"
    );

    assert!(
        init_default_if_none(),
        "no sink was installed, so it installs one"
    );
    assert!(nros_log::sinks_installed());

    assert!(
        !init_default_if_none(),
        "a second call finds the sink the first installed and changes nothing"
    );
}
