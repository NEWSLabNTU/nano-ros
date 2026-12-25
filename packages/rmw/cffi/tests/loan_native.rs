//! Phase 124.A.8 — native zero-copy loan path test.
//!
//! Counterpart to `loan_fallback.rs`. Verifies that a backend exposing
//! the `borrow_loaned_message` / `publish_loaned_message` /
//! `return_loaned_message_from_publisher` vtable slots (`pub_loan` /
//! `pub_commit` / ~~`pub_discard`~~ before phase 376) routes
//! `SlotLending::try_lend_slot` through them instead of falling back
//! to the arena. Together the two test files cover the "native" and
//! "fallback" halves of the loan path.

#![cfg(feature = "lending")]

mod common;

use core::{
    ffi::c_void,
    sync::atomic::{AtomicUsize, Ordering},
};

use nros_rmw::{QoSProfile, RmwConfig, Session as _, SessionMode, SlotLending, TopicInfo};
use nros_rmw_cffi::{
    CffiRmw, EMPTY_VTABLE, NROS_RMW_RET_ERROR, NROS_RMW_RET_OK, NROS_RMW_RET_UNSUPPORTED,
    NrosRmwClient, NrosRmwEventCallback, NrosRmwEventKind, NrosRmwNode, NrosRmwPublisher,
    NrosRmwQos, NrosRmwRet, NrosRmwService, NrosRmwSession, NrosRmwSessionOptions,
    NrosRmwSubscription, NrosRmwVtable, nros_rmw_cffi_register_named,
};

// Backend-owned buffer + counter state. The loan trampolines return
// pointers into this static buffer so the test can verify zero-copy
// semantics (no extra alloc). UnsafeCell because the backend mutates
// the buffer via the loan slot.
use core::cell::UnsafeCell;
struct LoanBuf(UnsafeCell<[u8; 256]>);
unsafe impl Sync for LoanBuf {}
static LOAN_BUF: LoanBuf = LoanBuf(UnsafeCell::new([0u8; 256]));
static LOAN_CALLS: AtomicUsize = AtomicUsize::new(0);
static COMMIT_CALLS: AtomicUsize = AtomicUsize::new(0);
static DISCARD_CALLS: AtomicUsize = AtomicUsize::new(0);
static LAST_COMMIT_LEN: AtomicUsize = AtomicUsize::new(0);
static LAST_COMMIT_BYTE0: AtomicUsize = AtomicUsize::new(0);
static FALLBACK_PUBLISH_CALLS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn ln_open(
    _: *const core::ffi::c_char,
    _: u8,
    _: u32,
    _: *const core::ffi::c_char,
    _options: *const NrosRmwSessionOptions,
    out: *mut NrosRmwSession,
) -> NrosRmwRet {
    unsafe { (*out).backend_data = 0xAB00usize as *mut c_void };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_close(_: *mut NrosRmwSession) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_drive(_: *mut NrosRmwSession, _: i32) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn ln_create_publisher(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::rmw_publisher_options_t,
    out: *mut NrosRmwPublisher,
) -> NrosRmwRet {
    unsafe {
        (*out).backend_data = 0x5EEDusize as *mut c_void;
        // issue 0814 — deliberately FALSE while `VTABLE` fills
        // `borrow_loaned_message`. This models the zenoh case exactly: its
        // publishers are created by `RustBackendAdapter`'s generic
        // trampoline, which writes only `backend_data`, so the field keeps
        // the runtime's pre-zero even though the backend's loans work.
        (*out).can_loan_messages = false;
    }
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_destroy_pub(_: *mut NrosRmwPublisher) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn ln_publish_raw(
    _: *const NrosRmwPublisher,
    _: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    FALLBACK_PUBLISH_CALLS.fetch_add(1, Ordering::SeqCst);
    NROS_RMW_RET_OK
}

unsafe extern "C" fn ln_pub_loan(
    _: *const NrosRmwPublisher,
    requested_len: usize,
    out_slot: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    out_token: *mut *mut nros_rmw_cffi::generated::rmw_loan_token_t,
) -> NrosRmwRet {
    LOAN_CALLS.fetch_add(1, Ordering::SeqCst);
    if requested_len > 256 {
        return NROS_RMW_RET_UNSUPPORTED;
    }
    unsafe {
        let buf = LOAN_BUF.0.get();
        (*out_slot).data = (*buf).as_mut_ptr();
        (*out_slot).capacity = (*buf).len();
        (*out_slot).len = 0;
        // Encode the requested length in the token for the commit-side
        // assertion. Any non-null sentinel works for the test.
        *out_token =
            (requested_len | 0x4242_0000) as *mut nros_rmw_cffi::generated::rmw_loan_token_t;
    }
    NROS_RMW_RET_OK
}

unsafe extern "C" fn ln_pub_commit(
    _: *const NrosRmwPublisher,
    token: *mut nros_rmw_cffi::generated::rmw_loan_token_t,
    actual_len: usize,
) -> NrosRmwRet {
    COMMIT_CALLS.fetch_add(1, Ordering::SeqCst);
    LAST_COMMIT_LEN.store(actual_len, Ordering::SeqCst);
    LAST_COMMIT_BYTE0.store(unsafe { (*LOAN_BUF.0.get())[0] } as usize, Ordering::SeqCst);
    // Sanity-check the token tag.
    assert_eq!(
        (token as usize) & 0xFFFF_0000,
        0x4242_0000,
        "commit must receive the same token issued by pub_loan",
    );
    NROS_RMW_RET_OK
}

unsafe extern "C" fn ln_pub_discard(
    _: *const NrosRmwPublisher,
    token: *mut nros_rmw_cffi::generated::rmw_loan_token_t,
) -> NrosRmwRet {
    DISCARD_CALLS.fetch_add(1, Ordering::SeqCst);
    assert_eq!(
        (token as usize) & 0xFFFF_0000,
        0x4242_0000,
        "discard must receive the same token issued by pub_loan",
    );

    NROS_RMW_RET_OK
}

// Shared no-op stubs for the unused vtable slots.
unsafe extern "C" fn noop_csub(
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
unsafe extern "C" fn noop_dsub(_: *mut NrosRmwSubscription) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_recv(
    _: *const NrosRmwSubscription,
    _: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    _: *mut bool,
) -> NrosRmwRet {
    NROS_RMW_RET_ERROR
}
unsafe extern "C" fn noop_hasd(_: *mut NrosRmwSubscription, has: *mut bool) -> NrosRmwRet {
    unsafe { *has = false };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_csrv(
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
unsafe extern "C" fn noop_dsrv(_: *mut NrosRmwService) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_recvreq(
    _: *const NrosRmwService,
    _: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    _: *mut i64,
    _: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — this stub always FAILED; still does, named.
    NROS_RMW_RET_ERROR
}
unsafe extern "C" fn noop_hasreq(_: *mut NrosRmwService, has: *mut bool) -> NrosRmwRet {
    unsafe { *has = false };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_reply(
    _: *const NrosRmwService,
    _: i64,
    _: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn noop_ccli(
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
unsafe extern "C" fn noop_dcli(_: *mut NrosRmwClient) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_regsubev(
    _: *const NrosRmwSubscription,
    _: NrosRmwEventKind,
    _: u32,
    _: NrosRmwEventCallback,
    _: *mut c_void,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn noop_regpubev(
    _: *const NrosRmwPublisher,
    _: NrosRmwEventKind,
    _: u32,
    _: NrosRmwEventCallback,
    _: *mut c_void,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn noop_alv(_: *const NrosRmwPublisher) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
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

static VTABLE: NrosRmwVtable = NrosRmwVtable {
    create_session: Some(ln_open),
    readiness_source: Some(notify_readiness),
    publish_on_demand: None,
    destroy_session: Some(noop_close),
    drive_io: Some(noop_drive),
    create_publisher: Some(ln_create_publisher),
    destroy_publisher: Some(noop_destroy_pub),
    publish: Some(ln_publish_raw),
    create_subscription: Some(noop_csub),
    destroy_subscription: Some(noop_dsub),
    take: Some(noop_recv),
    has_data: Some(noop_hasd),
    create_service: Some(noop_csrv),
    destroy_service: Some(noop_dsrv),
    take_request: Some(noop_recvreq),
    has_request: Some(noop_hasreq),
    send_response: Some(noop_reply),
    create_client: Some(noop_ccli),
    destroy_client: Some(noop_dcli),
    subscription_event_init: Some(noop_regsubev),
    publisher_event_init: Some(noop_regpubev),
    publisher_assert_liveliness: Some(noop_alv),
    // Phase 124.A — native loan: backend exposes the 3 publisher slots,
    // forcing the runtime to route through them instead of the arena
    // fallback.
    borrow_loaned_message: Some(ln_pub_loan),
    publish_loaned_message: Some(ln_pub_commit),
    return_loaned_message_from_publisher: Some(ln_pub_discard),
    ..EMPTY_VTABLE
};

fn open_session() -> nros_rmw_cffi::CffiSession {
    let ret = unsafe { nros_rmw_cffi_register_named(c"ln_native".as_ptr(), &VTABLE) };
    assert_eq!(ret, NROS_RMW_RET_OK);
    let cfg = RmwConfig {
        mode: SessionMode::Client,
        locator: "tcp/127.0.0.1:7447",
        domain_id: 0,
        node_name: "ln_native_node",
        namespace: "",
        properties: &[],
    };
    CffiRmw::open_with_rmw("ln_native", &cfg).expect("open")
}

/// issue 0814 — a backend that CAN loan advertises that it can, even when
/// it never wrote the flag.
///
/// `ln_create_publisher` writes `can_loan_messages = false` while `VTABLE`
/// fills `borrow_loaned_message`, which is the zenoh shape: the Rust
/// adapter's generic trampoline writes only `backend_data`, so the field
/// keeps the runtime's pre-zero. Before the fix the runtime believed the
/// zero, and the one backend in the tree whose loans actually work reported
/// that it could not loan.
#[test]
fn a_filled_loan_slot_advertises_itself() {
    let _serial = common::serial();
    let mut session = open_session();
    let topic = TopicInfo::new("/ln_flag", "std_msgs/msg/Int32", "RIHS01_ln");
    let publisher = session
        .create_publisher(&topic, QoSProfile::default())
        .expect("create publisher");

    assert!(
        publisher.can_loan_messages(),
        "the vtable fills borrow_loaned_message, so this publisher CAN loan; \
         reporting otherwise is what made a lending zenoh build advertise \
         `false` while its loans worked"
    );

    // And the advertisement is not decorative: the loan it promises works.
    let slot = publisher.try_lend_slot(8).expect("try_lend_slot");
    assert!(slot.is_some(), "advertised loan must actually be servable");
}

#[test]
fn native_loan_routes_through_vtable() {
    let _serial = common::serial();
    let mut session = open_session();
    let topic = TopicInfo::new("/ln", "std_msgs/msg/Int32", "RIHS01_ln");
    let publisher = session
        .create_publisher(&topic, QoSProfile::default())
        .expect("create publisher");

    let pre_loan = LOAN_CALLS.load(Ordering::SeqCst);
    let pre_commit = COMMIT_CALLS.load(Ordering::SeqCst);
    let pre_publish = FALLBACK_PUBLISH_CALLS.load(Ordering::SeqCst);

    let mut slot = publisher
        .try_lend_slot(8)
        .expect("loan")
        .expect("backend exposes native loan → Some");
    // Write into the loaned buffer.
    slot.as_mut()[..5].copy_from_slice(b"ABCDE");
    slot.set_len(5);
    publisher.commit_slot(slot).expect("commit");

    assert_eq!(
        LOAN_CALLS.load(Ordering::SeqCst),
        pre_loan + 1,
        "pub_loan must fire exactly once",
    );
    assert_eq!(
        COMMIT_CALLS.load(Ordering::SeqCst),
        pre_commit + 1,
        "pub_commit must fire exactly once",
    );
    assert_eq!(LAST_COMMIT_LEN.load(Ordering::SeqCst), 5);
    assert_eq!(LAST_COMMIT_BYTE0.load(Ordering::SeqCst), b'A' as usize);
    assert_eq!(
        FALLBACK_PUBLISH_CALLS.load(Ordering::SeqCst),
        pre_publish,
        "native loan path must NOT trip the publish_raw fallback",
    );
}

#[test]
fn native_loan_drop_calls_discard() {
    let _serial = common::serial();
    let mut session = open_session();
    let topic = TopicInfo::new("/ln2", "std_msgs/msg/Int32", "RIHS01_ln").with_domain(0);
    let publisher = session
        .create_publisher(&topic, QoSProfile::default())
        .expect("create publisher");

    let pre_loan = LOAN_CALLS.load(Ordering::SeqCst);
    let pre_commit = COMMIT_CALLS.load(Ordering::SeqCst);
    let pre_discard = DISCARD_CALLS.load(Ordering::SeqCst);

    {
        let mut slot = publisher
            .try_lend_slot(16)
            .expect("loan")
            .expect("native loan Some");
        slot.as_mut()[0] = 0x42;
        // Drop without commit → pub_discard fires.
    }

    assert_eq!(LOAN_CALLS.load(Ordering::SeqCst), pre_loan + 1);
    assert_eq!(
        COMMIT_CALLS.load(Ordering::SeqCst),
        pre_commit,
        "drop must NOT commit",
    );
    assert_eq!(
        DISCARD_CALLS.load(Ordering::SeqCst),
        pre_discard + 1,
        "drop MUST discard the unsent loan",
    );
}
