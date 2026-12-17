//! `log::init_default_if_none` keeps a sink the program installed itself:
//! records still reach it, not the platform default. Its own test binary,
//! because the sink list is process-global.
//!
//! ```bash
//! cargo test -p nros-platform-cffi --features posix-c-port --test default_sinks_if_none_keeps_user
//! ```
// GitHub #6985.

#![cfg(feature = "posix-c-port")]

use std::sync::Mutex;

use nros_log::{LogSink, Record};
use nros_platform_cffi::log::init_default_if_none;

static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

impl LogSink for Capture {
    fn log(&self, record: &Record<'_>) {
        SEEN.lock().unwrap().push(record.message.to_string());
    }
}

static CAPTURE: Capture = Capture;
static SINKS: &[&dyn LogSink] = &[&CAPTURE];

#[test]
fn a_sink_the_program_installed_keeps_receiving() {
    nros_log::init(SINKS);

    assert!(
        !init_default_if_none(),
        "a sink is installed, so the default must not replace it"
    );

    nros_log::log_warn!(nros_log::get_logger("t6985"), "after the call");
    let seen = SEEN.lock().unwrap();
    assert!(
        seen.iter().any(|m| m == "after the call"),
        "the program's own sink received nothing after the call: {seen:?}"
    );
}
