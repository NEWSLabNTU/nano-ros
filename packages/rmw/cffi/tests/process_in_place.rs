//! Phase 231 Wave 1 (RFC-0038) — `process_raw_in_place` vtable slot routing.
//!
//! Exercises the two new in-place slots via a hand-written stub backend:
//!
//! - `subscription_supports_in_place` → `CffiSubscription::supports_process_in_place()`
//!   (cached at creation).
//! - `process_raw_in_place` → `CffiSubscription::process_raw_in_place(f)`: the stub
//!   hands canned CDR bytes to the marshalled Rust closure, then reports no-data.
//! - A vtable leaving both slots `None` → `supports_*` is false and the in-place
//!   call surfaces an `Err` (the runtime then uses the buffered path).
//!
//! Hermetic — no real backend, no zenohd. The CFFI marshalling
//! (`run_process_in_place` trampoline + the capability cache) is what's tested.
#![cfg(feature = "alloc")]

mod common;

use core::{
    ffi::c_void,
    sync::atomic::{AtomicI32, Ordering},
};
use std::sync::Mutex;

use nros_rmw::{QoSProfile, RmwConfig, Session, SessionMode, Subscription, TopicInfo};
use nros_rmw_cffi::{
    CffiRmw, CffiSubscription, EMPTY_VTABLE, NROS_RMW_RET_OK, NROS_RMW_RET_UNSUPPORTED,
    NrosRmwClient, NrosRmwEventCallback, NrosRmwEventKind, NrosRmwNode, NrosRmwPublisher,
    NrosRmwQos, NrosRmwRet, NrosRmwService, NrosRmwSession, NrosRmwSessionOptions,
    NrosRmwSubscription, NrosRmwVtable, nros_rmw_cffi_register_named,
};

// Serialize register→open→assert so the two tests don't race on the shared
// "default" registry slot + the global script atomics.
static GUARD: Mutex<()> = Mutex::new(());

const CANNED: &[u8] = &[0xDE, 0xAD, 0xBE, 0xEF, 0x01, 0x02, 0x03];
static SUPPORTS: AtomicI32 = AtomicI32::new(1);
static TAKE_REMAINING: AtomicI32 = AtomicI32::new(0);

// ---- stub vtable slots ----

unsafe extern "C" fn stub_open(
    _: *const core::ffi::c_char,
    _: u8,
    _: u32,
    _: *const core::ffi::c_char,
    _options: *const NrosRmwSessionOptions,
    out: *mut NrosRmwSession,
) -> NrosRmwRet {
    unsafe {
        (*out).backend_data = std::ptr::dangling_mut::<c_void>();
    }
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
    unsafe {
        (*out).backend_data = 0x99usize as *mut c_void;
    }
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_destroy_subscription(_: *mut NrosRmwSubscription) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_take(
    _: *const NrosRmwSubscription,
    _: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    taken: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — NO_DATA retires: "nothing to take" is
    // `taken = false` with OK.
    unsafe { *taken = false };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_has_data(
    _: *mut NrosRmwSubscription,
    out_has_data: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — flag out, status returned.
    unsafe { *out_has_data = false };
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
// ---- the slots under test ----

unsafe extern "C" fn scripted_supports(
    _: *mut NrosRmwSubscription,
    out_supports: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — capability out, status returned. `SUPPORTS` is
    // still an i32 so a NEGATIVE value can script the ERROR path, which the old
    // shape could not distinguish from "does not support in place".
    let scripted = SUPPORTS.load(Ordering::SeqCst);
    if scripted < 0 {
        return scripted;
    }
    unsafe { *out_supports = scripted != 0 };
    NROS_RMW_RET_OK
}

unsafe extern "C" fn scripted_process(
    _: *mut NrosRmwSubscription,
    ctx: *mut c_void,
    cb: Option<
        unsafe extern "C" fn(ctx: *mut c_void, message: nros_rmw_cffi::generated::rmw_byte_span_t),
    >,
    out_processed: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — "processed one" out, status returned. The empty
    // case is OK with false, not the NO_DATA sentinel.
    let cb = cb.expect("vtable slot");
    let processed = TAKE_REMAINING.fetch_sub(1, Ordering::SeqCst) > 0;
    if processed {
        unsafe {
            cb(
                ctx,
                nros_rmw_cffi::generated::rmw_byte_span_t {
                    data: CANNED.as_ptr(),
                    len: CANNED.len(),
                },
            )
        };
    }
    unsafe { *out_processed = processed };
    NROS_RMW_RET_OK
}

fn base_vtable() -> NrosRmwVtable {
    NrosRmwVtable {
        create_session: Some(stub_open),
        readiness_source: Some(notify_readiness),
        publish_on_demand: None,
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

fn open_subscriber(topic: &str) -> CffiSubscription {
    use nros_rmw::Rmw;
    let mut session = CffiRmw
        .open(&RmwConfig {
            locator: "tcp/127.0.0.1:7447",
            mode: SessionMode::Client,
            domain_id: 0,
            node_name: "stub_node",
            namespace: "/",
            properties: &[],
        })
        .expect("open");
    let info = TopicInfo::new(topic, "example/Stub", "RIHS01_stub");
    let sub = session
        .create_subscription(&info, QoSProfile::default())
        .expect("create_subscription");
    // Leak the session: its `close` would drop through the stub vtable whose
    // `backend_data` is a bare sentinel, not a `Box`. The process exits after.
    core::mem::forget(session);
    sub
}

#[test]
fn in_place_delivers_bytes_then_drains() {
    let _serial = common::serial();
    let _g = GUARD.lock().unwrap();
    SUPPORTS.store(1, Ordering::SeqCst);
    TAKE_REMAINING.store(1, Ordering::SeqCst);

    let mut vt = base_vtable();
    vt.subscription_supports_in_place = Some(scripted_supports);
    vt.process_raw_in_place = Some(scripted_process);
    let vt: &'static NrosRmwVtable = Box::leak(Box::new(vt));
    let ret = unsafe { nros_rmw_cffi_register_named(c"default".as_ptr(), vt) };
    assert_eq!(ret, NROS_RMW_RET_OK);

    let mut sub = open_subscriber("/inplace_ok");

    // Capability cached from the slot at creation.
    assert!(
        Subscription::supports_process_in_place(&sub),
        "supports_process_in_place should be true when the slot reports 1"
    );

    // The marshalled closure receives the canned bytes in place.
    let mut captured: Vec<u8> = Vec::new();
    let r = Subscription::process_raw_in_place(&mut sub, |raw| captured.extend_from_slice(raw));
    assert!(r.unwrap(), "first take should process a message");
    assert_eq!(
        captured, CANNED,
        "in-place bytes must match what the slot delivered"
    );

    // Second take: slot reports no-data → Ok(false), callback not invoked.
    let r2 = Subscription::process_raw_in_place(&mut sub, |_| {
        panic!("callback must not fire on no-data")
    });
    assert!(!r2.unwrap(), "drained subscriber should report no message");
}

#[test]
fn in_place_unsupported_when_slots_null() {
    let _serial = common::serial();
    let _g = GUARD.lock().unwrap();
    let vt: &'static NrosRmwVtable = Box::leak(Box::new(base_vtable())); // both slots None
    let ret = unsafe { nros_rmw_cffi_register_named(c"default".as_ptr(), vt) };
    assert_eq!(ret, NROS_RMW_RET_OK);

    let mut sub = open_subscriber("/inplace_null");
    assert!(
        !Subscription::supports_process_in_place(&sub),
        "NULL capability slot → unsupported"
    );
    assert!(
        Subscription::process_raw_in_place(&mut sub, |_| {}).is_err(),
        "NULL process slot → Err (runtime falls back to buffered)"
    );
}

// ---- issue 0781: the capability is the CONJUNCTION of probe and slot ----
//
// Neither mechanism subsumes the other, so both arms need a test. 0781 proposed
// deleting the probe and deriving the capability from `process_raw_in_place`
// nullity; `nros-rmw-metadata` is the counterexample, and the first test below
// is its shape reduced to a stub.

#[test]
fn in_place_unsupported_when_probe_says_no_behind_a_live_slot() {
    let _serial = common::serial();
    let _g = GUARD.lock().unwrap();
    SUPPORTS.store(0, Ordering::SeqCst);
    TAKE_REMAINING.store(1, Ordering::SeqCst);

    // The `RustBackendAdapter` shape: `VTABLE` is a `const`, so
    // `process_raw_in_place` is installed for EVERY `R: RustBackend` while the
    // answer stays a runtime method. `nros-rmw-zenoh` returns true here and
    // `nros-rmw-metadata` takes the `false` default — same nullity, different
    // capability. Deriving from nullity would route metadata into in-place
    // dispatch, where the trait default returns `MessageTooLarge` on every take.
    let mut vt = base_vtable();
    vt.subscription_supports_in_place = Some(scripted_supports);
    vt.process_raw_in_place = Some(scripted_process);
    let vt: &'static NrosRmwVtable = Box::leak(Box::new(vt));
    let ret = unsafe { nros_rmw_cffi_register_named(c"default".as_ptr(), vt) };
    assert_eq!(ret, NROS_RMW_RET_OK);

    let sub = open_subscriber("/inplace_probe_no");
    assert!(
        !Subscription::supports_process_in_place(&sub),
        "a non-NULL process_raw_in_place must not override a probe that says no"
    );

    SUPPORTS.store(1, Ordering::SeqCst);
}

#[test]
fn in_place_unsupported_when_probe_says_yes_over_a_null_slot() {
    let _serial = common::serial();
    let _g = GUARD.lock().unwrap();
    SUPPORTS.store(1, Ordering::SeqCst);

    // The other arm: the probe was the whole answer before 0781, so this
    // backend chose in-place dispatch and then failed every take against a
    // slot that was never there.
    let mut vt = base_vtable();
    vt.subscription_supports_in_place = Some(scripted_supports);
    vt.process_raw_in_place = None;
    let vt: &'static NrosRmwVtable = Box::leak(Box::new(vt));
    let ret = unsafe { nros_rmw_cffi_register_named(c"default".as_ptr(), vt) };
    assert_eq!(ret, NROS_RMW_RET_OK);

    let mut sub = open_subscriber("/inplace_slot_null");
    assert!(
        !Subscription::supports_process_in_place(&sub),
        "a probe answering yes must not promise a slot the vtable does not carry"
    );
    assert!(
        Subscription::process_raw_in_place(&mut sub, |_| {}).is_err(),
        "and the call itself still errors, so the buffered path is the only route"
    );
}

/// phase-521 W6 (RFC-0113 D5) — the runtime refuses a session that states no
/// readiness form at open, so this stub states `Notify`.
unsafe extern "C" fn notify_readiness(
    _: *const nros_rmw_cffi::rmw_session_t,
    out_kind: *mut u8,
    out_handle: *mut i32,
) -> nros_rmw_cffi::NrosRmwRet {
    // SAFETY: the runtime passes valid out-pointers.
    unsafe {
        *out_kind = nros_rmw_cffi::NROS_RMW_READINESS_NOTIFY as u8;
        *out_handle = -1;
    }
    nros_rmw_cffi::NROS_RMW_RET_OK
}
