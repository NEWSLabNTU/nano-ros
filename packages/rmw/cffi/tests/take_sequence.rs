//! Phase 124.D.4 — `CffiSubscription::take_sequence` routing test.
//!
//! Two scenarios:
//!
//! 1. Backend exposes a native batch slot. The runtime calls it
//!    once, the stub writes 8 messages with growing payloads, and
//!    the caller observes all 8 messages back-to-back with correct
//!    per-slot lengths.
//!
//! 2. Backend leaves the slot NULL. The runtime falls back to a
//!    `take_serialized` loop. A counter-driven stub `take_serialized`
//!    feeds 8 messages on consecutive calls and then reports empty;
//!    the loop terminates at the correct count.
//!
//! Both paths share the user-facing call shape; the test asserts
//! they deliver identical content.
#![cfg(feature = "alloc")]

mod common;

use core::{
    ffi::c_void,
    sync::atomic::{AtomicUsize, Ordering},
};

use nros_rmw::{Session, SessionMode, Subscription, TopicInfo, TransportError};
use nros_rmw_cffi::{
    EMPTY_VTABLE, NROS_RMW_RET_BUFFER_TOO_SMALL, NROS_RMW_RET_OK, NROS_RMW_RET_UNSUPPORTED,
    NrosRmwClient, NrosRmwEventCallback, NrosRmwEventKind, NrosRmwNode, NrosRmwPublisher,
    NrosRmwQos, NrosRmwRet, NrosRmwService, NrosRmwSession, NrosRmwSessionOptions,
    NrosRmwSubscription, NrosRmwVtable, nros_rmw_cffi_register_named,
};

const PER_MSG_CAP: usize = 32;
const QUEUE: [&[u8]; 8] = [
    b"m0",
    b"msg-01",
    b"sample-002",
    b"event-0003",
    b"datum-00004",
    b"reading-000005",
    b"telemetry-0000006",
    b"observation-0000007",
];

// ---- Stub backend wiring ----

// `RAW_CURSOR` and `SEQ_CALLS_NATIVE` are file-globals that several tests in
// this binary both reset and assert on, so they must not run concurrently.
// Without this the suite went red roughly one run in one under load, always on
// whichever test read a cursor a sibling had just advanced.
static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

static SEQ_CALLS_NATIVE: AtomicUsize = AtomicUsize::new(0);
static RAW_CURSOR: AtomicUsize = AtomicUsize::new(0);
/// Issue 0971 — cursor for the too-small stub, separate from `RAW_CURSOR` so
/// the existing tests keep their exact call counts.
static TOO_SMALL_CURSOR: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn stub_open(
    _: *const core::ffi::c_char,
    _: u8,
    _: u32,
    _: *const core::ffi::c_char,
    _options: *const NrosRmwSessionOptions,
    out: *mut NrosRmwSession,
) -> NrosRmwRet {
    unsafe { (*out).backend_data = std::ptr::dangling_mut::<c_void>() };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_close(_: *mut NrosRmwSession) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_drive_io(_: *mut NrosRmwSession, _: i32) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_create_publisher(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::rmw_publisher_options_t,
    _: *mut NrosRmwPublisher,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_destroy_publisher(_: *mut NrosRmwPublisher) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_publish_raw(
    _: *const NrosRmwPublisher,
    _: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_create_subscription(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::rmw_subscription_options_t,
    out: *mut NrosRmwSubscription,
) -> NrosRmwRet {
    unsafe { (*out).backend_data = 0xa5a5usize as *mut c_void };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_destroy_subscription(_: *mut NrosRmwSubscription) -> NrosRmwRet {
    NROS_RMW_RET_OK
}

// `take_serialized` stub: feed the i-th queue entry on the i-th call.
unsafe extern "C" fn stub_take(
    _: *const NrosRmwSubscription,
    buf: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    taken: *mut bool,
) -> NrosRmwRet {
    let out_len = unsafe { &raw mut (*buf).len };
    let (buf, buf_len) = unsafe { ((*buf).data, (*buf).capacity) };
    // Phase 376 W3.d step A — the byte count is an out-parameter now, so a
    // drained queue (`taken = false`) and a zero-length message (`taken = true`
    // with `out_len == 0`) stop sharing the value 0.
    let cursor = RAW_CURSOR.fetch_add(1, Ordering::SeqCst);
    if cursor >= QUEUE.len() {
        unsafe { *taken = false };
        return NROS_RMW_RET_OK;
    }
    let msg = QUEUE[cursor];
    let copy = msg.len().min(buf_len);
    unsafe {
        core::ptr::copy_nonoverlapping(msg.as_ptr(), buf, copy);
        *out_len = copy;
        *taken = true;
    }
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_take_no_data(
    _: *const NrosRmwSubscription,
    _: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    taken: *mut bool,
) -> NrosRmwRet {
    unsafe { *taken = false };
    NROS_RMW_RET_OK
}
/// Issue 0971 — two messages, then a sample that does not fit, then empty.
///
/// This is what a backend does when `buf_len` cannot hold the next sample:
/// `BUFFER_TOO_SMALL`, never a truncated success (the `take` slot's phase-403
/// W1 rule). The message is consumed, so a second call moves past it.
unsafe extern "C" fn stub_take_too_small(
    _: *const NrosRmwSubscription,
    buf: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    taken: *mut bool,
) -> NrosRmwRet {
    let out_len = unsafe { &raw mut (*buf).len };
    let (data, buf_len) = unsafe { ((*buf).data, (*buf).capacity) };
    let cursor = TOO_SMALL_CURSOR.fetch_add(1, Ordering::SeqCst);
    match cursor {
        0 | 1 => {
            let msg = QUEUE[cursor];
            let copy = msg.len().min(buf_len);
            unsafe {
                core::ptr::copy_nonoverlapping(msg.as_ptr(), data, copy);
                *out_len = copy;
                *taken = true;
            }
            NROS_RMW_RET_OK
        }
        2 => {
            unsafe { *taken = false };
            NROS_RMW_RET_BUFFER_TOO_SMALL
        }
        _ => {
            unsafe { *taken = false };
            NROS_RMW_RET_OK
        }
    }
}
/// Issue 1612 — what the refusing stub does with the span's `len`. One stub
/// and one registered name for all three cells: the registry holds
/// `MAX_BACKENDS` names per process and this binary already uses most of them.
const REFUSED_SAMPLE_LEN: usize = 500;
/// The backend knows the size and writes it, as `rmw_vtable.h` now asks.
const WRITES_SIZE: u8 = 0;
/// A backend written before the rule: never touches `len` on a refusal.
const LEAVES_LEN: u8 = 1;
/// A backend that breaks the rule: writes a `len` that would have FIT.
const WRITES_FITTING_LEN: u8 = 2;
static REFUSAL_MODE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(WRITES_SIZE);
unsafe extern "C" fn stub_take_refuses(
    _: *const NrosRmwSubscription,
    buf: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    taken: *mut bool,
) -> NrosRmwRet {
    unsafe {
        assert_eq!(
            (*buf).len,
            nros_rmw_cffi::generated::NROS_RMW_TAKE_LEN_UNKNOWN as usize,
            "the caller must pre-set `len` to UNKNOWN, or a backend that never \
             writes it reports whatever was there"
        );
        match REFUSAL_MODE.load(Ordering::SeqCst) {
            WRITES_SIZE => (*buf).len = REFUSED_SAMPLE_LEN,
            WRITES_FITTING_LEN => (*buf).len = 1,
            _ => {}
        }
        *taken = false;
    }
    NROS_RMW_RET_BUFFER_TOO_SMALL
}
unsafe extern "C" fn stub_has_data(
    _: *mut NrosRmwSubscription,
    out_has_data: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — flag out, status returned.
    unsafe { *out_has_data = RAW_CURSOR.load(Ordering::SeqCst) < QUEUE.len() };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_create_service(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_service_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::generated::rmw_service_options_t,
    _: *mut NrosRmwService,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_destroy_service(_: *mut NrosRmwService) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_take_request(
    _: *const NrosRmwService,
    _: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    _: *mut i64,
    taken: *mut bool,
) -> NrosRmwRet {
    unsafe { *taken = false };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_has_request(
    _: *mut NrosRmwService,
    out_has_request: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — flag out, status returned.
    unsafe { *out_has_request = false };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_send_response(
    _: *const NrosRmwService,
    _: i64,
    _: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_create_client(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_service_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::generated::rmw_client_options_t,
    _: *mut NrosRmwClient,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_destroy_client(_: *mut NrosRmwClient) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_reg_sub_event(
    _: *const NrosRmwSubscription,
    _: NrosRmwEventKind,
    _: u32,
    _: NrosRmwEventCallback,
    _: *mut core::ffi::c_void,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_reg_pub_event(
    _: *const NrosRmwPublisher,
    _: NrosRmwEventKind,
    _: u32,
    _: NrosRmwEventCallback,
    _: *mut core::ffi::c_void,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_assert_liveliness(_: *const NrosRmwPublisher) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
// Native batch: write all 8 messages in one call.
unsafe extern "C" fn stub_take_sequence(
    _: *const NrosRmwSubscription,
    buf: *mut u8,
    per_msg_cap: usize,
    max_msgs: usize,
    out_lens: *mut usize,
    taken: *mut usize,
) -> NrosRmwRet {
    // Phase 376 W3.b/W3.d step A — the count is an out-parameter.
    SEQ_CALLS_NATIVE.fetch_add(1, Ordering::SeqCst);
    let to_emit = QUEUE.len().min(max_msgs);
    for (i, msg) in QUEUE.iter().take(to_emit).enumerate() {
        let copy = msg.len().min(per_msg_cap);
        unsafe {
            core::ptr::copy_nonoverlapping(msg.as_ptr(), buf.add(i * per_msg_cap), copy);
            *out_lens.add(i) = copy;
        }
    }
    unsafe { *taken = to_emit };
    NROS_RMW_RET_OK
}

fn make_vtable(native_batch: bool) -> NrosRmwVtable {
    NrosRmwVtable {
        create_session: Some(stub_open),
        destroy_session: Some(stub_close),
        drive_io: Some(stub_drive_io),
        create_publisher: Some(stub_create_publisher),
        destroy_publisher: Some(stub_destroy_publisher),
        publish: Some(stub_publish_raw),
        create_subscription: Some(stub_create_subscription),
        destroy_subscription: Some(stub_destroy_subscription),
        take: Some(stub_take),
        has_data: Some(stub_has_data),
        create_service: Some(stub_create_service),
        destroy_service: Some(stub_destroy_service),
        take_request: Some(stub_take_request),
        has_request: Some(stub_has_request),
        send_response: Some(stub_send_response),
        create_client: Some(stub_create_client),
        destroy_client: Some(stub_destroy_client),
        subscription_event_init: Some(stub_reg_sub_event),
        publisher_event_init: Some(stub_reg_pub_event),
        publisher_assert_liveliness: Some(stub_assert_liveliness),
        take_sequence: if native_batch {
            Some(stub_take_sequence)
        } else {
            None
        },
        ..EMPTY_VTABLE
    }
}

static VTABLE_TOO_SMALL: NrosRmwVtable = make_vtable_too_small();

/// Issue 0971 — the fallback loop, with a backend whose third take does not fit.
const fn make_vtable_too_small() -> NrosRmwVtable {
    NrosRmwVtable {
        take: Some(stub_take_too_small),
        ..make_vtable_fallback()
    }
}

static VTABLE_REFUSES: NrosRmwVtable = NrosRmwVtable {
    take: Some(stub_take_refuses),
    ..make_vtable_fallback()
};

static VTABLE_NATIVE: NrosRmwVtable = make_vtable_native();
static VTABLE_FALLBACK: NrosRmwVtable = make_vtable_fallback();
static VTABLE_NO_DATA: NrosRmwVtable = make_vtable_no_data();

const fn make_vtable_native() -> NrosRmwVtable {
    NrosRmwVtable {
        create_session: Some(stub_open),
        destroy_session: Some(stub_close),
        drive_io: Some(stub_drive_io),
        create_publisher: Some(stub_create_publisher),
        destroy_publisher: Some(stub_destroy_publisher),
        publish: Some(stub_publish_raw),
        create_subscription: Some(stub_create_subscription),
        destroy_subscription: Some(stub_destroy_subscription),
        take: Some(stub_take),
        has_data: Some(stub_has_data),
        create_service: Some(stub_create_service),
        destroy_service: Some(stub_destroy_service),
        take_request: Some(stub_take_request),
        has_request: Some(stub_has_request),
        send_response: Some(stub_send_response),
        create_client: Some(stub_create_client),
        destroy_client: Some(stub_destroy_client),
        subscription_event_init: Some(stub_reg_sub_event),
        publisher_event_init: Some(stub_reg_pub_event),
        publisher_assert_liveliness: Some(stub_assert_liveliness),
        take_sequence: Some(stub_take_sequence),
        ..EMPTY_VTABLE
    }
}

const fn make_vtable_fallback() -> NrosRmwVtable {
    NrosRmwVtable {
        create_session: Some(stub_open),
        destroy_session: Some(stub_close),
        drive_io: Some(stub_drive_io),
        create_publisher: Some(stub_create_publisher),
        destroy_publisher: Some(stub_destroy_publisher),
        publish: Some(stub_publish_raw),
        create_subscription: Some(stub_create_subscription),
        destroy_subscription: Some(stub_destroy_subscription),
        take: Some(stub_take),
        has_data: Some(stub_has_data),
        create_service: Some(stub_create_service),
        destroy_service: Some(stub_destroy_service),
        take_request: Some(stub_take_request),
        has_request: Some(stub_has_request),
        send_response: Some(stub_send_response),
        create_client: Some(stub_create_client),
        destroy_client: Some(stub_destroy_client),
        subscription_event_init: Some(stub_reg_sub_event),
        publisher_event_init: Some(stub_reg_pub_event),
        publisher_assert_liveliness: Some(stub_assert_liveliness),
        ..EMPTY_VTABLE
    }
}

const fn make_vtable_no_data() -> NrosRmwVtable {
    NrosRmwVtable {
        create_session: Some(stub_open),
        destroy_session: Some(stub_close),
        drive_io: Some(stub_drive_io),
        create_publisher: Some(stub_create_publisher),
        destroy_publisher: Some(stub_destroy_publisher),
        publish: Some(stub_publish_raw),
        create_subscription: Some(stub_create_subscription),
        destroy_subscription: Some(stub_destroy_subscription),
        take: Some(stub_take_no_data),
        has_data: Some(stub_has_data),
        create_service: Some(stub_create_service),
        destroy_service: Some(stub_destroy_service),
        take_request: Some(stub_take_request),
        has_request: Some(stub_has_request),
        send_response: Some(stub_send_response),
        create_client: Some(stub_create_client),
        destroy_client: Some(stub_destroy_client),
        subscription_event_init: Some(stub_reg_sub_event),
        publisher_event_init: Some(stub_reg_pub_event),
        publisher_assert_liveliness: Some(stub_assert_liveliness),
        ..EMPTY_VTABLE
    }
}

fn open_subscriber(name: &str, vtable: &'static NrosRmwVtable) -> nros_rmw_cffi::CffiSubscription {
    let cname = format!("{name}\0");
    let ret = unsafe { nros_rmw_cffi_register_named(cname.as_ptr() as *const _, vtable) };
    assert_eq!(ret, NROS_RMW_RET_OK);
    // Each test uses its own backend name; route through the named
    // open path so we don't depend on default-vtable semantics
    // when other tests in the same binary register competing
    // backends.
    let mut session = nros_rmw_cffi::CffiSession::open_named(
        name,
        "tcp/127.0.0.1:7447",
        SessionMode::Client as u8,
        0,
        "stub_node",
        "",
    )
    .expect("open_named");
    let _ = &session as &dyn core::any::Any; // silence unused if `Session` unused
    let info = TopicInfo::new("/burst", "example/Burst", "RIHS01_burst");
    let qos = nros_rmw::QoSProfile::default();
    let sub = session.create_subscription(&info, qos).expect("create_sub");
    core::mem::forget(session);
    sub
}

#[test]
fn take_sequence_native_batch() {
    let _serial = common::serial();
    let _g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    SEQ_CALLS_NATIVE.store(0, Ordering::SeqCst);
    RAW_CURSOR.store(0, Ordering::SeqCst);
    let mut sub = open_subscriber("tb_seq_native", &VTABLE_NATIVE);

    let mut buf = [0u8; 8 * PER_MSG_CAP];
    let mut lens = [0usize; 8];
    let count = sub
        .take_sequence(&mut buf, PER_MSG_CAP, 8, &mut lens)
        .expect("take_sequence");
    assert_eq!(count, QUEUE.len(), "expected all 8 messages in one call");
    assert_eq!(
        SEQ_CALLS_NATIVE.load(Ordering::SeqCst),
        1,
        "native slot should be called exactly once"
    );
    for (i, expected) in QUEUE.iter().enumerate() {
        assert_eq!(lens[i], expected.len(), "lens[{i}] mismatch");
        assert_eq!(
            &buf[i * PER_MSG_CAP..i * PER_MSG_CAP + lens[i]],
            *expected,
            "payload[{i}] mismatch"
        );
    }
}

#[test]
fn take_sequence_loop_fallback() {
    let _serial = common::serial();
    let _g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    RAW_CURSOR.store(0, Ordering::SeqCst);
    let mut sub = open_subscriber("tb_seq_fallback", &VTABLE_FALLBACK);

    let mut buf = [0u8; 8 * PER_MSG_CAP];
    let mut lens = [0usize; 8];
    let count = sub
        .take_sequence(&mut buf, PER_MSG_CAP, 8, &mut lens)
        .expect("take_sequence");
    assert_eq!(count, QUEUE.len(), "expected all 8 messages via loop");
    assert_eq!(
        RAW_CURSOR.load(Ordering::SeqCst),
        QUEUE.len(),
        "fallback should call take_serialized exactly 8 times (loop stops at max_msgs)"
    );
    for (i, expected) in QUEUE.iter().enumerate() {
        assert_eq!(lens[i], expected.len(), "lens[{i}] mismatch");
        assert_eq!(
            &buf[i * PER_MSG_CAP..i * PER_MSG_CAP + lens[i]],
            *expected,
            "payload[{i}] mismatch"
        );
    }
}

#[test]
fn take_serialized_no_data_maps_to_none() {
    let _serial = common::serial();
    let _g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let mut sub = open_subscriber("tb_seq_no_data", &VTABLE_NO_DATA);

    let mut buf = [0u8; PER_MSG_CAP];
    let received = sub
        .take_serialized(&mut buf)
        .expect("NO_DATA is not an error");

    assert_eq!(received, None);
}

#[test]
fn take_sequence_rejects_zero_per_msg_cap() {
    let _serial = common::serial();
    let _g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    RAW_CURSOR.store(0, Ordering::SeqCst);
    let mut sub = open_subscriber("tb_seq_zero_cap", &VTABLE_FALLBACK);

    let mut buf = [0u8; 64];
    let mut lens = [0usize; 4];
    let count = sub
        .take_sequence(&mut buf, 0, 4, &mut lens)
        .expect("zero cap returns Ok(0)");
    assert_eq!(count, 0, "per_msg_cap=0 should drain zero messages");

    // No `take_serialized` calls fired because the loop short-circuits.
    assert_eq!(RAW_CURSOR.load(Ordering::SeqCst), 0);
}

// `make_vtable` is the runtime constructor used by ad-hoc tests; we
// just need to ensure it stays compileable when const-eval isn't an
// option. Keeping the function around documents the alternative
// surface even though the active tests use the two `const fn`
// statics above.
#[allow(dead_code)]
fn _make_vtable_smoke() -> NrosRmwVtable {
    make_vtable(false)
}

/// Issue 0971 — a fallback drain that stops because a message did not fit
/// reports the count it earned, and the NEXT call reports why it stopped.
///
/// Before this, the loop was `self.take_serialized(slot)?`: the error went out
/// immediately and `count` went on the floor, so a caller could not tell how
/// many of the slots it can see are valid. The native Cyclone path answered the
/// same condition with `Ok(count)` and no reason. Neither could be acted on, and
/// they disagreed with each other — which is what made the vtable's "identical
/// observable behaviour" claim about this fallback untrue.
#[test]
fn take_sequence_fallback_parks_the_status() {
    let _serial = common::serial();
    let _g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    TOO_SMALL_CURSOR.store(0, Ordering::SeqCst);
    let mut sub = open_subscriber("tb_seq_too_small", &VTABLE_TOO_SMALL);

    let mut buf = [0u8; 8 * PER_MSG_CAP];
    let mut lens = [0usize; 8];

    // The two that fit are delivered and REPORTED, not lost to the failure of
    // the one behind them.
    let count = sub
        .take_sequence(&mut buf, PER_MSG_CAP, 8, &mut lens)
        .expect("a partial drain reports its count, it does not error out");
    assert_eq!(count, 2, "expected the two messages that fit");
    for (i, expected) in QUEUE.iter().take(2).enumerate() {
        assert_eq!(lens[i], expected.len(), "lens[{i}] mismatch");
        assert_eq!(
            &buf[i * PER_MSG_CAP..i * PER_MSG_CAP + lens[i]],
            *expected,
            "payload[{i}] mismatch"
        );
    }

    // ...and the reason the drain stopped arrives on the next call.
    let err = sub
        .take_sequence(&mut buf, PER_MSG_CAP, 8, &mut lens)
        .expect_err("the parked status must be delivered");
    assert_eq!(err, TransportError::BufferTooSmall);

    // The status is consumed by the call that reported it, so the subscription
    // is usable again rather than pinned to one error forever.
    let after = sub
        .take_sequence(&mut buf, PER_MSG_CAP, 8, &mut lens)
        .expect("the status is cleared once reported");
    assert_eq!(
        after, 0,
        "the stub queue is empty past the oversized sample"
    );
}

/// Issue 0971 — with nothing delivered yet there is no count worth protecting,
/// so the status goes out immediately. This is what keeps a one-message drain
/// answering exactly as `take_serialized` would.
#[test]
fn take_sequence_fallback_errors_when_nothing_was_taken() {
    let _serial = common::serial();
    let _g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    // Start the stub AT the oversized sample.
    TOO_SMALL_CURSOR.store(2, Ordering::SeqCst);
    let mut sub = open_subscriber("tb_seq_too_small_first", &VTABLE_TOO_SMALL);

    let mut buf = [0u8; 8 * PER_MSG_CAP];
    let mut lens = [0usize; 8];
    let err = sub
        .take_sequence(&mut buf, PER_MSG_CAP, 8, &mut lens)
        .expect_err("nothing was delivered, so the status is not deferred");
    assert_eq!(err, TransportError::BufferTooSmall);
}

/// Issue 1612 — a too-small take reaches the caller as `refused_sample_len`,
/// beside the error it always produced: the size when the backend wrote one,
/// UNKNOWN when it did not (a backend predating the rule), and UNKNOWN when
/// the number it wrote would have fit (a breach is not a size).
#[test]
fn a_refused_take_reports_the_size_the_sample_needed() {
    let _serial = common::serial();
    let _g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let mut sub = open_subscriber("tb_refused_len", &VTABLE_REFUSES);
    assert_eq!(sub.refused_sample_len(), None, "nothing refused yet");
    let mut buf = [0u8; 16];
    for (mode, want, why) in [
        (
            WRITES_SIZE,
            Some(REFUSED_SAMPLE_LEN),
            "the backend said the sample needed 500 bytes; the drop log can \
             only print what reaches here",
        ),
        (
            LEAVES_LEN,
            None,
            "a backend that never writes `len` must read as unknown",
        ),
        (
            WRITES_FITTING_LEN,
            None,
            "a `len` that would have fit is a breach, not a size",
        ),
    ] {
        REFUSAL_MODE.store(mode, Ordering::SeqCst);
        assert_eq!(
            sub.take_serialized(&mut buf),
            Err(TransportError::BufferTooSmall)
        );
        assert_eq!(sub.refused_sample_len(), want, "{why}");
    }
}
