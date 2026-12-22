//! GitHub #7091 -- a Rust component's service client that never blocks it.
//!
//! One image, one level: the client, a server that answers and a server that
//! never does (`bins/async-service-client`). Its contract declares each
//! client's `timeout`, and the image measures itself:
//!
//!   * a request to a server on the client's own level is answered, in the
//!     client's reply callback;
//!   * while a request to an absent server is outstanding, the client's 10 ms
//!     timer keeps firing, and the callback reports the timeout at the time the
//!     contract declares;
//!   * a blocking `call` waits its own declared time, not the 2 s default;
//!   * a request sent from a timer callback, not from `tick`, is answered, and
//!     one to the absent server times out at its declared time (GitHub #7437).
//!
//! Run with: `cargo nextest run -p nros-tests --test async_service_client_e2e`

use nros_tests::{
    fixtures::{
        ManagedProcess, RequireFixture, ZenohRouter, build_async_service_client, require_zenohd,
        zenohd_unique,
    },
    output::{
        ASYNC_REPLY_PREFIX, ASYNC_TIMEOUT_PREFIX, BLOCKING_CALL_PREFIX, CALLBACK_REPLY_PREFIX,
        CALLBACK_TIMEOUT_PREFIX,
    },
};
use rstest::rstest;
use std::{process::Command, time::Duration};

/// `absent: { timeout: 300ms }` in the image's contract.
const ABSENT_TIMEOUT_MS: u64 = 300;
/// `mute: { timeout: 700ms }` in the image's contract.
const MUTE_TIMEOUT_MS: u64 = 700;
/// What a blocking call waits when its contract declares no timeout.
const DEFAULT_WAIT_MS: u64 = 2000;

/// The rest of the first line that holds `prefix`.
fn after<'a>(out: &'a str, prefix: &str) -> &'a str {
    out.lines()
        .find_map(|l| l.split_once(prefix))
        .unwrap_or_else(|| panic!("no `{prefix}` line in:\n{out}"))
        .1
        .trim()
}

/// The number `s` starts with.
fn number(s: &str) -> u64 {
    let digits = s.split(|c: char| !c.is_ascii_digit()).next().unwrap_or("");
    digits
        .parse()
        .unwrap_or_else(|_| panic!("no number at the start of {s:?}"))
}

#[rstest]
fn a_client_keeps_its_period_and_times_out_as_its_contract_declares(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let image = build_async_service_client().require("async-service-client");
    let mut cmd = Command::new(image);
    cmd.env("RUST_LOG", "info")
        .env("NROS_LOCATOR", zenohd_unique.locator());
    let mut proc =
        ManagedProcess::spawn_image(cmd, "async-service-client").expect("spawn the image");
    let out = proc.wait_for_output_pattern(CALLBACK_TIMEOUT_PREFIX, Duration::from_secs(30));
    proc.kill();
    let out = out.expect("the image never finished its five calls");

    assert_eq!(after(&out, ASYNC_REPLY_PREFIX), "5", "{out}");

    let timeout = after(&out, ASYNC_TIMEOUT_PREFIX);
    let ms = number(timeout);
    assert!(
        (ABSENT_TIMEOUT_MS..DEFAULT_WAIT_MS).contains(&ms),
        "the contract declares {ABSENT_TIMEOUT_MS} ms and the callback ran at {ms} ms\n{out}"
    );
    // 30 at an exact period. A client that waited would count 0 or 1.
    let beats = number(timeout.split_once("beats=").expect("a beat count").1);
    assert!(
        beats * 10 >= ABSENT_TIMEOUT_MS * 2 / 3,
        "the 10 ms timer fired {beats} times in {ms} ms\n{out}"
    );

    let blocking = after(&out, BLOCKING_CALL_PREFIX);
    let ms = number(blocking);
    assert!(
        (MUTE_TIMEOUT_MS..DEFAULT_WAIT_MS).contains(&ms),
        "the contract declares {MUTE_TIMEOUT_MS} ms and the blocking call took {ms} ms\n{out}"
    );
    assert!(blocking.ends_with("answered=false"), "{out}");

    // Sent from the `beat` callback: answered, then timed out on time.
    assert_eq!(after(&out, CALLBACK_REPLY_PREFIX), "5", "{out}");
    let ms = number(after(&out, CALLBACK_TIMEOUT_PREFIX));
    assert!(
        (ABSENT_TIMEOUT_MS..DEFAULT_WAIT_MS).contains(&ms),
        "the contract declares {ABSENT_TIMEOUT_MS} ms and the callback-sent request \
         timed out at {ms} ms\n{out}"
    );
}
