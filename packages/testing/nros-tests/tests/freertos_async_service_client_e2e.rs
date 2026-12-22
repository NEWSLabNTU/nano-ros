//! A declarative service client that never blocks its component, on FreeRTOS
//! on MPS2-AN385 (GitHub #7437).
//!
//! **Bucket: matrix consumer.** The cell
//! `(FreertosMps2, Rust, Zenoh, AsyncServiceClient, Workspace)`.
//!
//! The image is `packages/testing/nros-tests/bins/async-service-client`'s
//! `freertos` image: the client and both of its servers on one level, with
//! each client's `timeout` declared in the image's contract. It runs five
//! calls and logs a line for each, as on Linux
//! (`async_service_client_e2e.rs`):
//!
//!   * a request sent from `tick` to a server on its own level is answered in
//!     the reply callback;
//!   * one sent from `tick` to an absent server times out at the contract's
//!     300 ms, while the component's 10 ms timer keeps firing;
//!   * a blocking `call` waits its declared 700 ms, not the 2 s default;
//!   * a request sent from the timer's callback is answered, and one sent from
//!     it to the absent server times out at 300 ms.
//!
//! ## Prerequisites
//!
//! - the row `async-service-client-freertos` (`just build freertos`)
//! - `qemu-system-arm` and `zenohd`
//!
//! Run with: `cargo nextest run -p nros-tests --test freertos_async_service_client_e2e`

use nros_tests::{
    alloc::port_of,
    fixtures::{
        QemuProcess, RequireFixture, ZenohRouter, build_async_service_client_freertos,
        is_qemu_available,
    },
    matrix::{Lang, PlatformId, Workload},
    output::{
        ASYNC_REPLY_PREFIX, ASYNC_TIMEOUT_PREFIX, BLOCKING_CALL_PREFIX, CALLBACK_REPLY_PREFIX,
        CALLBACK_TIMEOUT_PREFIX,
    },
    process::require_zenohd,
};
use std::time::Duration;

/// `absent: { timeout: 300ms }` in the image's contract.
const ABSENT_TIMEOUT_MS: u64 = 300;
/// `mute: { timeout: 700ms }` in the image's contract.
const MUTE_TIMEOUT_MS: u64 = 700;
/// What a blocking call waits when its contract declares no timeout.
const DEFAULT_WAIT_MS: u64 = 2000;

/// How long the boot and all five calls may take under QEMU.
const RUN_TIMEOUT: Duration = Duration::from_secs(120);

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

#[test]
fn freertos_async_client_gets_its_replies_and_contract_timeouts() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[PlatformId::FreertosMps2],
        "the FreeRTOS async service client image",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not available");
    }
    require_zenohd();
    let image = build_async_service_client_freertos()
        .require("async-service-client-freertos — run `just build freertos`");
    let port = port_of(
        PlatformId::FreertosMps2,
        Lang::Rust,
        Workload::AsyncServiceClient,
    );
    let _router = ZenohRouter::start_on("0.0.0.0", port)
        .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"));
    let mut qemu = QemuProcess::start_mps2_an385_networked(image)
        .unwrap_or_else(|e| panic!("start QEMU: {e}"));
    let out = qemu
        .wait_for_output_pattern(CALLBACK_TIMEOUT_PREFIX, RUN_TIMEOUT)
        .unwrap_or_else(|e| panic!("the image never finished its five calls: {e}"));
    for prefix in [
        ASYNC_REPLY_PREFIX,
        ASYNC_TIMEOUT_PREFIX,
        BLOCKING_CALL_PREFIX,
        CALLBACK_REPLY_PREFIX,
        CALLBACK_TIMEOUT_PREFIX,
    ] {
        eprintln!("{prefix}{}", after(&out, prefix));
    }

    // Sent from `tick`.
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

    // Sent from the timer's callback.
    assert_eq!(after(&out, CALLBACK_REPLY_PREFIX), "5", "{out}");
    let ms = number(after(&out, CALLBACK_TIMEOUT_PREFIX));
    assert!(
        (ABSENT_TIMEOUT_MS..DEFAULT_WAIT_MS).contains(&ms),
        "the contract declares {ABSENT_TIMEOUT_MS} ms and the callback-sent request timed out \
         at {ms} ms\n{out}"
    );
}

/// The case above answers exactly the cell `matrix::consumer_of` routes here.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_config_cases,
    };
    assert_consumer_config_cases(
        Consumer::FreertosAsyncServiceClient,
        &[(
            (
                P::FreertosMps2,
                L::Rust,
                R::Zenoh,
                W::AsyncServiceClient,
                K::Workspace,
            ),
            &[],
        )],
    );
}
