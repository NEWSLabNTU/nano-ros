//! Phase 104.C.7 — two simultaneous sessions across two registered
//! backends. Exercises the named-registry session-routing path:
//! `CffiRmw::open_with_rmw("name", ...)` must return a `CffiSession`
//! whose subsequent calls (drive_io, publish, etc.) dispatch to the
//! correct backend's vtable, not the first-registered one.

mod common;

use core::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use nros_rmw::{RmwConfig, Session as _, SessionMode, TopicInfo};
use nros_rmw_cffi::{
    CffiRmw, EMPTY_VTABLE, NROS_RMW_RET_ERROR, NROS_RMW_RET_OK, NROS_RMW_RET_UNSUPPORTED,
    NrosRmwClient, NrosRmwEventCallback, NrosRmwEventKind, NrosRmwNode, NrosRmwPublisher,
    NrosRmwQos, NrosRmwRet, NrosRmwService, NrosRmwSession, NrosRmwSessionOptions,
    NrosRmwSubscription, NrosRmwVtable, nros_rmw_cffi_register_named,
};

// ---- Backend A ----------------------------------------------------------

static A_OPEN_CALLS: AtomicUsize = AtomicUsize::new(0);
static A_DRIVE_CALLS: AtomicUsize = AtomicUsize::new(0);
static A_PUBLISH_CALLS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn a_open(
    _locator: *const core::ffi::c_char,
    _mode: u8,
    _domain_id: u32,
    _node_name: *const core::ffi::c_char,
    _options: *const NrosRmwSessionOptions,
    out: *mut NrosRmwSession,
) -> NrosRmwRet {
    A_OPEN_CALLS.fetch_add(1, Ordering::SeqCst);
    // Tag the session so the per-backend fn pointers can spot a
    // routing bug if the runtime ever crossed the wires.
    unsafe { (*out).backend_data = 0xA000_0000usize as *mut c_void };
    NROS_RMW_RET_OK
}

unsafe extern "C" fn a_drive_io(session: *mut NrosRmwSession, _timeout_ms: i32) -> NrosRmwRet {
    assert_eq!(unsafe { (*session).backend_data } as usize, 0xA000_0000);
    A_DRIVE_CALLS.fetch_add(1, Ordering::SeqCst);
    NROS_RMW_RET_OK
}

unsafe extern "C" fn a_create_publisher(
    _session: *const NrosRmwNode,
    _type_name: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _topic_name: *const core::ffi::c_char,
    _domain_id: u32,
    _qos: *const NrosRmwQos,
    _options: *const nros_rmw_cffi::rmw_publisher_options_t,
    out: *mut NrosRmwPublisher,
) -> NrosRmwRet {
    unsafe {
        (*out).backend_data = 0xA000_0001usize as *mut c_void;
        (*out).can_loan_messages = false;
    }
    NROS_RMW_RET_OK
}

unsafe extern "C" fn a_publish_raw(
    publisher: *const NrosRmwPublisher,
    _data: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    let (_data, _len) = (_data.data, _data.len);
    assert_eq!(unsafe { (*publisher).backend_data } as usize, 0xA000_0001);
    A_PUBLISH_CALLS.fetch_add(1, Ordering::SeqCst);
    NROS_RMW_RET_OK
}

// ---- Backend B ----------------------------------------------------------

static B_OPEN_CALLS: AtomicUsize = AtomicUsize::new(0);
static B_DRIVE_CALLS: AtomicUsize = AtomicUsize::new(0);
static B_PUBLISH_CALLS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn b_open(
    _locator: *const core::ffi::c_char,
    _mode: u8,
    _domain_id: u32,
    _node_name: *const core::ffi::c_char,
    _options: *const NrosRmwSessionOptions,
    out: *mut NrosRmwSession,
) -> NrosRmwRet {
    B_OPEN_CALLS.fetch_add(1, Ordering::SeqCst);
    unsafe { (*out).backend_data = 0xB000_0000usize as *mut c_void };
    NROS_RMW_RET_OK
}

unsafe extern "C" fn b_drive_io(session: *mut NrosRmwSession, _timeout_ms: i32) -> NrosRmwRet {
    assert_eq!(unsafe { (*session).backend_data } as usize, 0xB000_0000);
    B_DRIVE_CALLS.fetch_add(1, Ordering::SeqCst);
    NROS_RMW_RET_OK
}

unsafe extern "C" fn b_create_publisher(
    _session: *const NrosRmwNode,
    _type_name: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _topic_name: *const core::ffi::c_char,
    _domain_id: u32,
    _qos: *const NrosRmwQos,
    _options: *const nros_rmw_cffi::rmw_publisher_options_t,
    out: *mut NrosRmwPublisher,
) -> NrosRmwRet {
    unsafe {
        (*out).backend_data = 0xB000_0001usize as *mut c_void;
        (*out).can_loan_messages = false;
    }
    NROS_RMW_RET_OK
}

unsafe extern "C" fn b_publish_raw(
    publisher: *const NrosRmwPublisher,
    _data: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    let (_data, _len) = (_data.data, _data.len);
    assert_eq!(unsafe { (*publisher).backend_data } as usize, 0xB000_0001);
    B_PUBLISH_CALLS.fetch_add(1, Ordering::SeqCst);
    NROS_RMW_RET_OK
}

// ---- Shared no-op stubs (close + every other slot) ----------------------

unsafe extern "C" fn noop_close(_session: *mut NrosRmwSession) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_destroy_pub(_p: *mut NrosRmwPublisher) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_create_sub(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::rmw_subscription_options_t,
    _: *mut NrosRmwSubscription,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn noop_destroy_sub(_: *mut NrosRmwSubscription) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_take(
    _: *const NrosRmwSubscription,
    _: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    _: *mut bool,
) -> NrosRmwRet {
    NROS_RMW_RET_ERROR
}
unsafe extern "C" fn noop_has_data(
    _: *mut NrosRmwSubscription,
    out_has_data: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — flag out, status returned.
    unsafe { *out_has_data = false };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_create_srv(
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
unsafe extern "C" fn noop_destroy_srv(_: *mut NrosRmwService) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_take_request(
    _: *const NrosRmwService,
    _: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    _: *mut i64,
    _: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — this stub always FAILED; still does, named.
    NROS_RMW_RET_ERROR
}
unsafe extern "C" fn noop_has_request(
    _: *mut NrosRmwService,
    out_has_request: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — flag out, status returned.
    unsafe { *out_has_request = false };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_send_response(
    _: *const NrosRmwService,
    _: i64,
    _: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn noop_create_client(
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
unsafe extern "C" fn noop_destroy_client(_: *mut NrosRmwClient) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_reg_sub_event(
    _: *const NrosRmwSubscription,
    _: NrosRmwEventKind,
    _: u32,
    _: NrosRmwEventCallback,
    _: *mut c_void,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn noop_reg_pub_event(
    _: *const NrosRmwPublisher,
    _: NrosRmwEventKind,
    _: u32,
    _: NrosRmwEventCallback,
    _: *mut c_void,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn noop_assert_liveliness(_: *const NrosRmwPublisher) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}

static A_VTABLE: NrosRmwVtable = NrosRmwVtable {
    create_session: Some(a_open),
    readiness_source: Some(notify_readiness),
    publish_on_demand: None,
    destroy_session: Some(noop_close),
    drive_io: Some(a_drive_io),
    create_publisher: Some(a_create_publisher),
    destroy_publisher: Some(noop_destroy_pub),
    publish: Some(a_publish_raw),
    create_subscription: Some(noop_create_sub),
    destroy_subscription: Some(noop_destroy_sub),
    take: Some(noop_take),
    has_data: Some(noop_has_data),
    create_service: Some(noop_create_srv),
    destroy_service: Some(noop_destroy_srv),
    take_request: Some(noop_take_request),
    has_request: Some(noop_has_request),
    send_response: Some(noop_send_response),
    create_client: Some(noop_create_client),
    destroy_client: Some(noop_destroy_client),
    subscription_event_init: Some(noop_reg_sub_event),
    publisher_event_init: Some(noop_reg_pub_event),
    publisher_assert_liveliness: Some(noop_assert_liveliness),
    ..EMPTY_VTABLE
};

static B_VTABLE: NrosRmwVtable = NrosRmwVtable {
    create_session: Some(b_open),
    readiness_source: Some(notify_readiness),
    publish_on_demand: None,
    destroy_session: Some(noop_close),
    drive_io: Some(b_drive_io),
    create_publisher: Some(b_create_publisher),
    destroy_publisher: Some(noop_destroy_pub),
    publish: Some(b_publish_raw),
    create_subscription: Some(noop_create_sub),
    destroy_subscription: Some(noop_destroy_sub),
    take: Some(noop_take),
    has_data: Some(noop_has_data),
    create_service: Some(noop_create_srv),
    destroy_service: Some(noop_destroy_srv),
    take_request: Some(noop_take_request),
    has_request: Some(noop_has_request),
    send_response: Some(noop_send_response),
    create_client: Some(noop_create_client),
    destroy_client: Some(noop_destroy_client),
    subscription_event_init: Some(noop_reg_sub_event),
    publisher_event_init: Some(noop_reg_pub_event),
    publisher_assert_liveliness: Some(noop_assert_liveliness),
    ..EMPTY_VTABLE
};

#[test]
fn two_sessions_route_to_correct_vtable() {
    let _serial = common::serial();
    // Issue #6376 -- the counters are file statics, and the other test in this
    // binary opens `tb_a` too, so assert what THIS test added: an absolute
    // count passed only when libtest happened to run this test first.
    let base = |c: &AtomicUsize| c.load(Ordering::SeqCst);
    let a_open_calls0 = base(&A_OPEN_CALLS);
    let b_open_calls0 = base(&B_OPEN_CALLS);
    let a_drive_calls0 = base(&A_DRIVE_CALLS);
    let b_drive_calls0 = base(&B_DRIVE_CALLS);
    let a_publish_calls0 = base(&A_PUBLISH_CALLS);
    let b_publish_calls0 = base(&B_PUBLISH_CALLS);
    // Register both backends under distinct names.
    let ra = unsafe { nros_rmw_cffi_register_named(c"tb_a".as_ptr(), &A_VTABLE) };
    let rb = unsafe { nros_rmw_cffi_register_named(c"tb_b".as_ptr(), &B_VTABLE) };
    assert_eq!(ra, NROS_RMW_RET_OK);
    assert_eq!(rb, NROS_RMW_RET_OK);

    let cfg_a = RmwConfig {
        mode: SessionMode::Client,
        locator: "tcp/127.0.0.1:7447",
        domain_id: 0,
        node_name: "tb_a_node",
        namespace: "",
        properties: &[],
    };
    let cfg_b = RmwConfig {
        mode: SessionMode::Client,
        locator: "tcp/127.0.0.1:7448",
        domain_id: 0,
        node_name: "tb_b_node",
        namespace: "",
        properties: &[],
    };

    let mut session_a = CffiRmw::open_with_rmw("tb_a", &cfg_a).expect("open tb_a");
    let mut session_b = CffiRmw::open_with_rmw("tb_b", &cfg_b).expect("open tb_b");

    assert_eq!(A_OPEN_CALLS.load(Ordering::SeqCst) - a_open_calls0, 1);
    assert_eq!(B_OPEN_CALLS.load(Ordering::SeqCst) - b_open_calls0, 1);

    // Drive each session — counter for the wrong backend must stay flat.
    session_a.drive_io(0).expect("drive_io a");
    assert_eq!(A_DRIVE_CALLS.load(Ordering::SeqCst) - a_drive_calls0, 1);
    assert_eq!(B_DRIVE_CALLS.load(Ordering::SeqCst) - b_drive_calls0, 0);

    session_b.drive_io(0).expect("drive_io b");
    assert_eq!(A_DRIVE_CALLS.load(Ordering::SeqCst) - a_drive_calls0, 1);
    assert_eq!(B_DRIVE_CALLS.load(Ordering::SeqCst) - b_drive_calls0, 1);

    // Publish: create_publisher tags the publisher; publish_raw asserts
    // the tag matches the publisher's backend. Routing bug would trip
    // the in-stub assert.
    let topic_a = TopicInfo::new("/tb_a", "std_msgs/msg/Int32", "RIHS01_a");
    let topic_b = TopicInfo::new("/tb_b", "std_msgs/msg/Int32", "RIHS01_b");
    let qos = nros_rmw::QoSProfile::default();
    let pub_a = session_a.create_publisher(&topic_a, qos).expect("pub a");
    let pub_b = session_b.create_publisher(&topic_b, qos).expect("pub b");
    use nros_rmw::Publisher as _;
    pub_a.publish_raw(&[1u8]).expect("publish a");
    pub_b.publish_raw(&[2u8, 3]).expect("publish b");
    pub_a.publish_raw(&[4u8]).expect("publish a #2");

    assert_eq!(A_PUBLISH_CALLS.load(Ordering::SeqCst) - a_publish_calls0, 2);
    assert_eq!(B_PUBLISH_CALLS.load(Ordering::SeqCst) - b_publish_calls0, 1);

    // Quiet the lints — the loops above keep the publishers alive
    // through the asserts; explicit drops document intent.
    drop(pub_a);
    drop(pub_b);
    let _ = ptr::null::<()>(); // suppress unused-use
}

/// Issue 1050 defect (3) — the UNNAMED open must refuse an ambiguous registry.
///
/// `CffiSession::open` / `CffiRmw::open` resolve "which backend?" through
/// `get_vtable()`, which took **registry slot 0** — whoever registered first.
/// On a hosted target that is not a choice anyone made: a Rust backend compiled
/// into `libnros_cpp.a` registers from its `.init_array` ctor, i.e. before
/// `main`, and therefore before the image's own generated
/// `nros_app_register_backends()` runs. A PX4 module declaring `BACKENDS uorb`
/// against a zenoh-carrying archive got zenoh in slot 0 and opened it.
///
/// `Executor::open_in` never showed the defect because it calls
/// `resolve_backend` FIRST and refuses `Ambiguous` — so the C++ surface was
/// already safe and the C surface (`nros::internals::open_session` →
/// `CffiRmw::open`) was not. Two selection policies for one question is the
/// class; there is one now, and it lives here.
///
/// The positive control is in the same test on purpose: a refusal is trivially
/// satisfiable by an open that never works.
#[test]
fn unnamed_open_refuses_an_ambiguous_registry() {
    let _serial = common::serial();
    // Registration is idempotent per name, so this test is independent of
    // whether the runner gave it a fresh process.
    assert_eq!(
        unsafe { nros_rmw_cffi_register_named(c"tb_a".as_ptr(), &A_VTABLE) },
        NROS_RMW_RET_OK
    );
    assert_eq!(
        unsafe { nros_rmw_cffi_register_named(c"tb_b".as_ptr(), &B_VTABLE) },
        NROS_RMW_RET_OK
    );

    let err = nros_rmw_cffi::CffiSession::open("tcp/127.0.0.1:7447", 0, 0, "amb_node", "")
        .err()
        .expect("two backends registered and no selector: the open must be REFUSED");
    assert_eq!(
        err,
        nros_rmw::TransportError::InvalidConfig,
        "an unresolvable selection is a CONFIG failure, not a transport one — \
         reporting it as a connection problem is what sent issue 1050 chasing a router"
    );

    // Positive control: naming one still opens, so the refusal above is about
    // ambiguity and not about the stubs being unopenable.
    let named =
        nros_rmw_cffi::CffiSession::open_named("tb_a", "tcp/127.0.0.1:7447", 0, 0, "amb_a", "")
            .expect("naming a registered backend still opens");
    drop(named);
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
