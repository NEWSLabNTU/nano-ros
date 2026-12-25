//! Phase 115.L.0 — Smoke test for `RustBackendAdapter`.
//!
//! Defines a `NoopRmw` fixture that implements every `nros_rmw` trait
//! with stub behaviour, exposes it through `RustBackendAdapter<NoopRmw>`,
//! drives the resulting vtable end-to-end via `CffiSession`, and
//! confirms each trampoline reached its trait counterpart.

#![cfg(feature = "alloc")]
#![allow(clippy::manual_c_str_literals)]

mod common;

use std::sync::{
    Mutex,
    atomic::{AtomicU32, Ordering},
};

use nros_rmw::{
    ClientTrait, EventCallback, EventKind, Publisher, QoSPolicyMask, QoSProfile, Rmw, RmwConfig,
    ServiceInfo, ServiceRequest, ServiceTrait, Session, Subscription, TopicInfo, TransportError,
};
use nros_rmw_cffi::{
    CffiRmw, NROS_RMW_RET_INVALID_ARGUMENT, NROS_RMW_RET_OK, NROS_RMW_RET_UNSUPPORTED,
    NrosRmwClient, NrosRmwEventKind, NrosRmwEventPayload, NrosRmwLivelinessChangedStatus,
    NrosRmwNode, NrosRmwQos, NrosRmwService, NrosRmwSession, RustBackendAdapter,
};

// ----------------------------------------------------------------------------
// Hit counters per trampoline.
// ----------------------------------------------------------------------------

static OPEN_HITS: AtomicU32 = AtomicU32::new(0);
static CLOSE_HITS: AtomicU32 = AtomicU32::new(0);
static DRIVE_IO_HITS: AtomicU32 = AtomicU32::new(0);
static CREATE_PUB_HITS: AtomicU32 = AtomicU32::new(0);
static PUBLISH_HITS: AtomicU32 = AtomicU32::new(0);
static DESTROY_PUB_HITS: AtomicU32 = AtomicU32::new(0);
static CREATE_SUB_HITS: AtomicU32 = AtomicU32::new(0);
static TRY_RECV_HITS: AtomicU32 = AtomicU32::new(0);
static HAS_DATA_HITS: AtomicU32 = AtomicU32::new(0);
static DESTROY_SUB_HITS: AtomicU32 = AtomicU32::new(0);
static CREATE_SRV_SERVER_HITS: AtomicU32 = AtomicU32::new(0);
static CREATE_SRV_CLIENT_HITS: AtomicU32 = AtomicU32::new(0);
static HAS_REQUEST_HITS: AtomicU32 = AtomicU32::new(0);
static TRY_RECV_REQUEST_HITS: AtomicU32 = AtomicU32::new(0);
static SEND_REPLY_HITS: AtomicU32 = AtomicU32::new(0);
static SEND_REQUEST_HITS: AtomicU32 = AtomicU32::new(0);
static TRY_RECV_REPLY_HITS: AtomicU32 = AtomicU32::new(0);
static SUB_EVENT_HITS: AtomicU32 = AtomicU32::new(0);
static PUB_EVENT_HITS: AtomicU32 = AtomicU32::new(0);
static ASSERT_LIVELINESS_HITS: AtomicU32 = AtomicU32::new(0);
static EVENT_CALLBACK_HITS: AtomicU32 = AtomicU32::new(0);
/// Issue 1612 — when non-zero, the next take refuses a sample of this many
/// bytes, and `refused_sample_len` says so. Only
/// `rust_backend_adapter_routes_every_slot` takes, so no other cell sees it.
static REFUSE_NEXT_TAKE_WITH: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static LAST_REFUSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Issue 1632 — the same, for the service server's `take_request` and the
/// client's `take_response`. Only the service-slot cell sets them.
static REFUSE_NEXT_REQUEST_WITH: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static REFUSE_NEXT_REPLY_WITH: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static LAST_REFUSED_REQUEST: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static LAST_REFUSED_REPLY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn known(n: usize) -> Option<usize> {
    (n != 0).then_some(n)
}

fn reset() {
    for c in [
        &OPEN_HITS,
        &CLOSE_HITS,
        &DRIVE_IO_HITS,
        &CREATE_PUB_HITS,
        &PUBLISH_HITS,
        &DESTROY_PUB_HITS,
        &CREATE_SUB_HITS,
        &TRY_RECV_HITS,
        &HAS_DATA_HITS,
        &DESTROY_SUB_HITS,
        &CREATE_SRV_SERVER_HITS,
        &CREATE_SRV_CLIENT_HITS,
        &HAS_REQUEST_HITS,
        &TRY_RECV_REQUEST_HITS,
        &SEND_REPLY_HITS,
        &SEND_REQUEST_HITS,
        &TRY_RECV_REPLY_HITS,
        &SUB_EVENT_HITS,
        &PUB_EVENT_HITS,
        &ASSERT_LIVELINESS_HITS,
        &EVENT_CALLBACK_HITS,
    ] {
        c.store(0, Ordering::SeqCst);
    }
}

// ----------------------------------------------------------------------------
// Fixture: minimal in-memory backend with side-effect counters.
// ----------------------------------------------------------------------------

#[derive(Default)]
struct NoopRmw;

struct NoopSession;
struct NoopPublisher;
struct NoopSubscriber;
struct NoopServer;
struct NoopClient;

#[derive(Default)]
struct IdentityRmw;

struct IdentitySession;

#[derive(Debug, PartialEq, Eq)]
struct IdentityRecord {
    kind: &'static str,
    node_name: Option<String>,
    namespace: String,
    locality: nros_rmw::Locality,
}

static IDENTITY_RECORDS: Mutex<Vec<IdentityRecord>> = Mutex::new(Vec::new());

impl Rmw for NoopRmw {
    type Session = NoopSession;
    type Error = TransportError;
    fn open(self, _config: &RmwConfig) -> Result<Self::Session, Self::Error> {
        OPEN_HITS.fetch_add(1, Ordering::SeqCst);
        Ok(NoopSession)
    }
}

impl Rmw for IdentityRmw {
    type Session = IdentitySession;
    type Error = TransportError;

    fn open(self, _config: &RmwConfig) -> Result<Self::Session, Self::Error> {
        Ok(IdentitySession)
    }
}

impl Session for IdentitySession {
    type Error = TransportError;
    type PublisherHandle = NoopPublisher;
    type SubscriptionHandle = NoopSubscriber;
    type ServiceHandle = NoopServer;
    type ClientHandle = NoopClient;

    fn create_publisher(
        &mut self,
        topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::PublisherHandle, Self::Error> {
        IDENTITY_RECORDS.lock().unwrap().push(IdentityRecord {
            kind: "publisher",
            node_name: topic.node_name.map(str::to_owned),
            namespace: topic.namespace.to_owned(),
            locality: topic.locality,
        });
        Ok(NoopPublisher)
    }

    fn create_subscription(
        &mut self,
        topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::SubscriptionHandle, Self::Error> {
        IDENTITY_RECORDS.lock().unwrap().push(IdentityRecord {
            kind: "subscriber",
            node_name: topic.node_name.map(str::to_owned),
            namespace: topic.namespace.to_owned(),
            locality: topic.locality,
        });
        Ok(NoopSubscriber)
    }

    fn create_service(
        &mut self,
        service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ServiceHandle, Self::Error> {
        IDENTITY_RECORDS.lock().unwrap().push(IdentityRecord {
            kind: "service_server",
            node_name: service.node_name.map(str::to_owned),
            namespace: service.namespace.to_owned(),
            locality: service.locality,
        });
        Ok(NoopServer)
    }

    fn create_client(
        &mut self,
        service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ClientHandle, Self::Error> {
        IDENTITY_RECORDS.lock().unwrap().push(IdentityRecord {
            kind: "service_client",
            node_name: service.node_name.map(str::to_owned),
            namespace: service.namespace.to_owned(),
            locality: service.locality,
        });
        Ok(NoopClient)
    }

    fn close(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }

    fn drive_io(&mut self, _timeout_ms: i32) -> Result<(), Self::Error> {
        Ok(())
    }
    /// phase-521 W6 (RFC-0113 D5) — a session stating no readiness form is
    /// refused at open; this test double states `Notify`.
    fn readiness_source(&self) -> nros_rmw::ReadinessSource {
        nros_rmw::ReadinessSource::Notify
    }
}

impl Session for NoopSession {
    type Error = TransportError;
    type PublisherHandle = NoopPublisher;
    type SubscriptionHandle = NoopSubscriber;
    type ServiceHandle = NoopServer;
    type ClientHandle = NoopClient;

    fn create_publisher(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::PublisherHandle, Self::Error> {
        CREATE_PUB_HITS.fetch_add(1, Ordering::SeqCst);
        Ok(NoopPublisher)
    }
    fn create_subscription(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::SubscriptionHandle, Self::Error> {
        CREATE_SUB_HITS.fetch_add(1, Ordering::SeqCst);
        Ok(NoopSubscriber)
    }
    fn create_service(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ServiceHandle, Self::Error> {
        CREATE_SRV_SERVER_HITS.fetch_add(1, Ordering::SeqCst);
        Ok(NoopServer)
    }
    fn create_client(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ClientHandle, Self::Error> {
        CREATE_SRV_CLIENT_HITS.fetch_add(1, Ordering::SeqCst);
        Ok(NoopClient)
    }
    fn close(&mut self) -> Result<(), Self::Error> {
        CLOSE_HITS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn drive_io(&mut self, _timeout_ms: i32) -> Result<(), Self::Error> {
        DRIVE_IO_HITS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    /// phase-521 W6 (RFC-0113 D5) — a session stating no readiness form is
    /// refused at open; this test double states `Notify`.
    fn readiness_source(&self) -> nros_rmw::ReadinessSource {
        nros_rmw::ReadinessSource::Notify
    }
    fn supported_qos_policies(&self) -> QoSPolicyMask {
        QoSPolicyMask::CORE
    }
    // Issue 1978 — distinct counts so a trampoline wired to the wrong method
    // reads the wrong number.
    fn count_clients(&mut self, service_name: &str) -> Result<usize, Self::Error> {
        assert_eq!(service_name, "/svc", "the service name must cross the seam");
        Ok(NOOP_CLIENTS)
    }
    fn count_services(&mut self, service_name: &str) -> Result<usize, Self::Error> {
        assert_eq!(service_name, "/svc", "the service name must cross the seam");
        Ok(NOOP_SERVICES)
    }
    fn event_type_is_supported(kind: EventKind) -> bool {
        kind == EventKind::LivelinessLost
    }
}

const NOOP_CLIENTS: usize = 4;
const NOOP_SERVICES: usize = 6;

impl Drop for NoopPublisher {
    fn drop(&mut self) {
        DESTROY_PUB_HITS.fetch_add(1, Ordering::SeqCst);
    }
}
impl Drop for NoopSubscriber {
    fn drop(&mut self) {
        DESTROY_SUB_HITS.fetch_add(1, Ordering::SeqCst);
    }
}

impl Publisher for NoopPublisher {
    type Error = TransportError;
    fn publish_raw(&self, _data: &[u8]) -> Result<(), Self::Error> {
        PUBLISH_HITS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn buffer_error(&self) -> Self::Error {
        TransportError::BufferTooSmall
    }
    fn serialization_error(&self) -> Self::Error {
        TransportError::Backend("ser")
    }
    fn supports_event(&self, _kind: EventKind) -> bool {
        true
    }
    unsafe fn register_event_callback(
        &mut self,
        kind: EventKind,
        _deadline_ms: u32,
        cb: EventCallback,
        user_ctx: *mut core::ffi::c_void,
    ) -> Result<(), Self::Error> {
        PUB_EVENT_HITS.fetch_add(1, Ordering::SeqCst);
        // Fire callback immediately with a synthetic LivelinessLost
        // (Publisher-side event uses `CountStatus` payload).
        let payload = nros_rmw::CountStatus {
            total_count: 7,
            total_count_change: 1,
        };
        unsafe {
            cb(
                kind,
                &payload as *const _ as *const core::ffi::c_void,
                user_ctx,
            );
        }
        Ok(())
    }
    fn assert_liveliness(&self) -> Result<(), Self::Error> {
        ASSERT_LIVELINESS_HITS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    /// The phase-467 RMW gap-closure design study's Q1 — a Rust backend with a
    /// publisher identity NARROWER than 24 bytes, which is the shape zenoh has
    /// (a 16-byte attachment gid). Zero-extends through the one spelling of
    /// the padding, so the assertion below is about the trampoline carrying
    /// all 24 bytes and not about this fixture's own arithmetic.
    fn get_gid(&self) -> Result<[u8; nros_rmw::PUBLISHER_GID_SIZE], Self::Error> {
        Ok(nros_rmw::pad_publisher_gid(&NARROW_GID))
    }
}

/// A 16-byte identity, the width zenoh's attachment actually carries.
const NARROW_GID: [u8; 16] = [
    0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x01,
];

impl Subscription for NoopSubscriber {
    type Error = TransportError;
    fn take_serialized(&mut self, _buf: &mut [u8]) -> Result<Option<usize>, Self::Error> {
        TRY_RECV_HITS.fetch_add(1, Ordering::SeqCst);
        let refuse = REFUSE_NEXT_TAKE_WITH.swap(0, Ordering::SeqCst);
        if refuse != 0 {
            LAST_REFUSED.store(refuse, Ordering::SeqCst);
            return Err(TransportError::BufferTooSmall);
        }
        Ok(None)
    }
    fn refused_sample_len(&self) -> Option<usize> {
        match LAST_REFUSED.load(Ordering::SeqCst) {
            0 => None,
            n => Some(n),
        }
    }
    fn has_data(&self) -> bool {
        HAS_DATA_HITS.fetch_add(1, Ordering::SeqCst);
        false
    }
    fn deserialization_error(&self) -> Self::Error {
        TransportError::Backend("deser")
    }
    fn supports_event(&self, _kind: EventKind) -> bool {
        true
    }
    unsafe fn register_event_callback(
        &mut self,
        kind: EventKind,
        _deadline_ms: u32,
        cb: EventCallback,
        user_ctx: *mut core::ffi::c_void,
    ) -> Result<(), Self::Error> {
        SUB_EVENT_HITS.fetch_add(1, Ordering::SeqCst);
        // Fire callback with a synthetic LivelinessChangedStatus
        // payload. Matches `EventPayload::LivelinessChanged` shape.
        let payload = nros_rmw::LivelinessChangedStatus {
            alive_count: 1,
            not_alive_count: 0,
            alive_count_change: 1,
            not_alive_count_change: 0,
        };
        unsafe {
            cb(
                kind,
                &payload as *const _ as *const core::ffi::c_void,
                user_ctx,
            );
        }
        Ok(())
    }
}

impl ServiceTrait for NoopServer {
    type Error = TransportError;
    fn has_request(&self) -> bool {
        HAS_REQUEST_HITS.fetch_add(1, Ordering::SeqCst);
        true
    }
    fn take_request<'a>(
        &mut self,
        buf: &'a mut [u8],
    ) -> Result<Option<ServiceRequest<'a>>, Self::Error> {
        TRY_RECV_REQUEST_HITS.fetch_add(1, Ordering::SeqCst);
        let refuse = REFUSE_NEXT_REQUEST_WITH.swap(0, Ordering::SeqCst);
        if refuse != 0 {
            LAST_REFUSED_REQUEST.store(refuse, Ordering::SeqCst);
            return Err(TransportError::BufferTooSmall);
        }
        // Synthetic request: 4 bytes of payload at offset 0, seq=42.
        let payload = [0xde, 0xad, 0xbe, 0xef];
        let n = payload.len().min(buf.len());
        buf[..n].copy_from_slice(&payload[..n]);
        Ok(Some(ServiceRequest {
            sequence_number: 42,
            data: &buf[..n],
        }))
    }
    fn refused_request_len(&self) -> Option<usize> {
        known(LAST_REFUSED_REQUEST.load(Ordering::SeqCst))
    }
    fn send_response(&mut self, _sequence_number: i64, _data: &[u8]) -> Result<(), Self::Error> {
        SEND_REPLY_HITS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

impl ClientTrait for NoopClient {
    type Error = TransportError;
    fn send_request_raw(&mut self, _data: &[u8]) -> Result<i64, Self::Error> {
        // Issue 0778 — the id the backend assigned. Counting hits, so the
        // count doubles as a monotonic id here.
        Ok(SEND_REQUEST_HITS.fetch_add(1, Ordering::SeqCst) as i64)
    }
    fn take_response_raw(&mut self, _buf: &mut [u8]) -> Result<Option<(usize, i64)>, Self::Error> {
        TRY_RECV_REPLY_HITS.fetch_add(1, Ordering::SeqCst);
        let refuse = REFUSE_NEXT_REPLY_WITH.swap(0, Ordering::SeqCst);
        if refuse != 0 {
            LAST_REFUSED_REPLY.store(refuse, Ordering::SeqCst);
            return Err(TransportError::BufferTooSmall);
        }
        Ok(None)
    }
    fn refused_response_len(&self) -> Option<usize> {
        known(LAST_REFUSED_REPLY.load(Ordering::SeqCst))
    }
    // Issue 1978 — the client's own identity, through `get_gid_for_client`.
    fn get_gid(&self) -> Result<[u8; nros_rmw::PUBLISHER_GID_SIZE], Self::Error> {
        Ok(nros_rmw::pad_publisher_gid(&NARROW_GID))
    }
}

// ----------------------------------------------------------------------------
// Tests
// ----------------------------------------------------------------------------

#[test]
fn rust_backend_adapter_routes_every_slot() {
    let _serial = common::serial();
    reset();

    // Install vtable.
    let rc = RustBackendAdapter::<NoopRmw>::register();
    assert_eq!(rc, NROS_RMW_RET_OK, "register failed: {rc}");

    // Open a session manually via the vtable; the adapter's
    // monomorphised `VTABLE` is the same one the runtime now holds.
    let vt = &RustBackendAdapter::<NoopRmw>::VTABLE;
    let mut sess = NrosRmwSession {
        node_name: b"test-node\0".as_ptr().cast(),
        namespace_: b"/\0".as_ptr().cast(),
        _reserved: [0u8; 8],
        backend_data: core::ptr::null_mut(),
    };

    // Phase 376 W5/B1 — the four `create_*` slots take the NODE now: it
    // carries its own identity plus the route to its session (upstream's
    // `context`). Declared beside the session so every create in this
    // scope can reach it.
    let node = NrosRmwNode {
        name: b"test-node\0".as_ptr().cast(),
        namespace_: b"/\0".as_ptr().cast(),
        session: &raw mut sess,
        _reserved: [0u8; 8],
        backend_data: core::ptr::null_mut(),
    };
    let rc = unsafe {
        (vt.create_session.expect("vtable slot"))(
            b"tcp/127.0.0.1:7447\0".as_ptr().cast(),
            0,
            0,
            b"test-node\0".as_ptr().cast(),
            core::ptr::null(),
            &mut sess,
        )
    };
    assert_eq!(rc, NROS_RMW_RET_OK);
    assert!(!sess.backend_data.is_null());
    assert_eq!(OPEN_HITS.load(Ordering::SeqCst), 1);

    // Drive I/O once.
    let rc = unsafe { (vt.drive_io.expect("vtable slot"))(&mut sess, 0) };
    assert_eq!(rc, NROS_RMW_RET_OK);
    assert_eq!(DRIVE_IO_HITS.load(Ordering::SeqCst), 1);

    // Create + use + destroy publisher.
    let qos = NrosRmwQos {
        reliability: 1,
        durability: 0,
        history: 0,
        liveliness_kind: 1,
        depth: 10,
        _reserved0: 0,
        deadline_ms: 0,
        lifespan_ms: 0,
        liveliness_lease_ms: 0,
        avoid_ros_namespace_conventions: 0,
        _reserved1: [0; 3],
    };
    let mut pubr = nros_rmw_cffi::NrosRmwPublisher {
        topic_name: b"/chatter\0".as_ptr().cast(),
        type_name: b"std_msgs/String\0".as_ptr().cast(),
        qos,
        can_loan_messages: false,
        _reserved: [0; 7],
        backend_data: core::ptr::null_mut(),
    };
    let rc = unsafe {
        (vt.create_publisher.expect("vtable slot"))(
            &node,
            &nros_rmw_cffi::generated::rmw_message_type_support_t {
                type_name: b"std_msgs/String\0".as_ptr().cast(),
                type_hash: b"abc123\0".as_ptr().cast(),
            },
            b"/chatter\0".as_ptr().cast(),
            0,
            &qos,
            core::ptr::null(),
            &mut pubr,
        )
    };
    assert_eq!(rc, NROS_RMW_RET_OK);
    assert_eq!(CREATE_PUB_HITS.load(Ordering::SeqCst), 1);
    let payload = b"hello";
    let rc = unsafe {
        (vt.publish.expect("vtable slot"))(
            &mut pubr,
            nros_rmw_cffi::generated::rmw_byte_span_t {
                data: payload.as_ptr(),
                len: payload.len(),
            },
        )
    };
    assert_eq!(rc, NROS_RMW_RET_OK);
    assert_eq!(PUBLISH_HITS.load(Ordering::SeqCst), 1);
    unsafe { (vt.destroy_publisher.expect("vtable slot"))(&mut pubr) };
    assert_eq!(DESTROY_PUB_HITS.load(Ordering::SeqCst), 1);

    // Create + use + destroy subscriber.
    let mut subr = nros_rmw_cffi::NrosRmwSubscription {
        topic_name: b"/chatter\0".as_ptr().cast(),
        type_name: b"std_msgs/String\0".as_ptr().cast(),
        qos,
        can_loan_messages: false,
        _reserved: [0; 7],
        backend_data: core::ptr::null_mut(),
    };
    let rc = unsafe {
        (vt.create_subscription.expect("vtable slot"))(
            &node,
            &nros_rmw_cffi::generated::rmw_message_type_support_t {
                type_name: b"std_msgs/String\0".as_ptr().cast(),
                type_hash: b"abc123\0".as_ptr().cast(),
            },
            b"/chatter\0".as_ptr().cast(),
            0,
            &qos,
            core::ptr::null(),
            &mut subr,
        )
    };
    assert_eq!(rc, NROS_RMW_RET_OK);
    assert_eq!(CREATE_SUB_HITS.load(Ordering::SeqCst), 1);
    let mut has = false;
    let rc = unsafe { (vt.has_data.expect("vtable slot"))(&mut subr, &mut has) };
    assert_eq!(rc, NROS_RMW_RET_OK);
    assert!(
        !has,
        "the scripted backend starts with an empty subscription"
    );
    assert_eq!(HAS_DATA_HITS.load(Ordering::SeqCst), 1);
    let mut recv_buf = [0u8; 64];
    // Phase 376 W3.d step A — "nothing to take" is OK with `taken = false`,
    // not a negative sentinel. The old assertion (`n < 0`) accepted ANY error
    // as the expected answer, so a backend failing for an unrelated reason
    // passed this line.
    let mut recv_span = nros_rmw_cffi::generated::rmw_mut_byte_span_t {
        data: recv_buf.as_mut_ptr(),
        capacity: recv_buf.len(),
        len: 0,
    };
    let mut recv_taken = true;
    let rc = unsafe { (vt.take.expect("vtable slot"))(&mut subr, &mut recv_span, &mut recv_taken) };
    assert_eq!(rc, NROS_RMW_RET_OK);
    assert!(!recv_taken, "an empty subscription takes nothing");
    assert_eq!(TRY_RECV_HITS.load(Ordering::SeqCst), 1);

    // Issue 1612 — a Rust backend's refusal crosses the C ABI WITH its size:
    // the status says the sample did not fit, `len` says how big it was.
    REFUSE_NEXT_TAKE_WITH.store(300, Ordering::SeqCst);
    let mut refused_span = nros_rmw_cffi::generated::rmw_mut_byte_span_t {
        data: recv_buf.as_mut_ptr(),
        capacity: recv_buf.len(),
        len: nros_rmw_cffi::generated::NROS_RMW_TAKE_LEN_UNKNOWN as usize,
    };
    let mut refused_taken = true;
    let rc = unsafe {
        (vt.take.expect("vtable slot"))(&mut subr, &mut refused_span, &mut refused_taken)
    };
    assert_eq!(rc, nros_rmw_cffi::NROS_RMW_RET_BUFFER_TOO_SMALL);
    assert_eq!(
        refused_span.len, 300,
        "the Rust backend knew the sample's size; the adapter dropped it"
    );
    unsafe { (vt.destroy_subscription.expect("vtable slot"))(&mut subr) };
    assert_eq!(DESTROY_SUB_HITS.load(Ordering::SeqCst), 1);

    // Close.
    let rc = unsafe { (vt.destroy_session.expect("vtable slot"))(&mut sess) };
    assert_eq!(rc, NROS_RMW_RET_OK);
    assert_eq!(CLOSE_HITS.load(Ordering::SeqCst), 1);
}

#[test]
fn rust_backend_adapter_preserves_session_identity() {
    let _serial = common::serial();
    IDENTITY_RECORDS.lock().unwrap().clear();

    let vt = &RustBackendAdapter::<IdentityRmw>::VTABLE;
    let mut sess = NrosRmwSession {
        node_name: b"talker\0".as_ptr().cast(),
        namespace_: b"/demo\0".as_ptr().cast(),
        _reserved: [0u8; 8],
        backend_data: core::ptr::null_mut(),
    };

    // Phase 376 W5/B1 — the four `create_*` slots take the NODE now: it
    // carries its own identity plus the route to its session (upstream's
    // `context`). Declared beside the session so every create in this
    // scope can reach it.
    let node = NrosRmwNode {
        name: b"talker\0".as_ptr().cast(),
        namespace_: b"/demo\0".as_ptr().cast(),
        session: &raw mut sess,
        _reserved: [0u8; 8],
        backend_data: core::ptr::null_mut(),
    };
    assert_eq!(
        unsafe {
            (vt.create_session.expect("vtable slot"))(
                b"tcp/127.0.0.1:7447\0".as_ptr().cast(),
                0,
                7,
                b"talker\0".as_ptr().cast(),
                core::ptr::null(),
                &mut sess,
            )
        },
        NROS_RMW_RET_OK
    );

    let qos = NrosRmwQos {
        reliability: 1,
        durability: 0,
        history: 0,
        liveliness_kind: 1,
        depth: 10,
        _reserved0: 0,
        deadline_ms: 0,
        lifespan_ms: 0,
        liveliness_lease_ms: 0,
        avoid_ros_namespace_conventions: 0,
        _reserved1: [0; 3],
    };

    let mut pubr = nros_rmw_cffi::NrosRmwPublisher {
        topic_name: b"/chatter\0".as_ptr().cast(),
        type_name: b"std_msgs/String\0".as_ptr().cast(),
        qos,
        can_loan_messages: false,
        _reserved: [0; 7],
        backend_data: core::ptr::null_mut(),
    };
    assert_eq!(
        unsafe {
            (vt.create_publisher.expect("vtable slot"))(
                &node,
                &nros_rmw_cffi::generated::rmw_message_type_support_t {
                    type_name: b"std_msgs/String\0".as_ptr().cast(),
                    type_hash: b"abc123\0".as_ptr().cast(),
                },
                b"/chatter\0".as_ptr().cast(),
                7,
                &qos,
                core::ptr::null(),
                &mut pubr,
            )
        },
        NROS_RMW_RET_OK
    );

    let mut subr = nros_rmw_cffi::NrosRmwSubscription {
        topic_name: b"/chatter\0".as_ptr().cast(),
        type_name: b"std_msgs/String\0".as_ptr().cast(),
        qos,
        can_loan_messages: false,
        _reserved: [0; 7],
        backend_data: core::ptr::null_mut(),
    };
    assert_eq!(
        unsafe {
            (vt.create_subscription.expect("vtable slot"))(
                &node,
                &nros_rmw_cffi::generated::rmw_message_type_support_t {
                    type_name: b"std_msgs/String\0".as_ptr().cast(),
                    type_hash: b"abc123\0".as_ptr().cast(),
                },
                b"/chatter\0".as_ptr().cast(),
                7,
                &qos,
                core::ptr::null(),
                &mut subr,
            )
        },
        NROS_RMW_RET_OK
    );

    let mut srv = NrosRmwService {
        service_name: b"/add_two_ints\0".as_ptr().cast(),
        type_name: b"example/AddTwoInts\0".as_ptr().cast(),
        _reserved: [0; 8],
        backend_data: core::ptr::null_mut(),
    };
    assert_eq!(
        unsafe {
            (vt.create_service.expect("vtable slot"))(
                &node,
                &nros_rmw_cffi::generated::rmw_service_type_support_t {
                    type_name: b"example/AddTwoInts\0".as_ptr().cast(),
                    type_hash: b"def456\0".as_ptr().cast(),
                },
                b"/add_two_ints\0".as_ptr().cast(),
                7,
                &NrosRmwQos::try_from(QoSProfile::services_default()).unwrap(),
                core::ptr::null(),
                &mut srv,
            )
        },
        NROS_RMW_RET_OK
    );

    let mut cli = NrosRmwClient {
        service_name: b"/add_two_ints\0".as_ptr().cast(),
        type_name: b"example/AddTwoInts\0".as_ptr().cast(),
        _reserved: [0; 8],
        backend_data: core::ptr::null_mut(),
    };
    assert_eq!(
        unsafe {
            (vt.create_client.expect("vtable slot"))(
                &node,
                &nros_rmw_cffi::generated::rmw_service_type_support_t {
                    type_name: b"example/AddTwoInts\0".as_ptr().cast(),
                    type_hash: b"def456\0".as_ptr().cast(),
                },
                b"/add_two_ints\0".as_ptr().cast(),
                7,
                &NrosRmwQos::try_from(QoSProfile::services_default()).unwrap(),
                core::ptr::null(),
                &mut cli,
            )
        },
        NROS_RMW_RET_OK
    );

    assert_eq!(
        *IDENTITY_RECORDS.lock().unwrap(),
        [
            IdentityRecord {
                kind: "publisher",
                node_name: Some("talker".to_owned()),
                namespace: "/demo".to_owned(),
                locality: nros_rmw::Locality::Unknown,
            },
            IdentityRecord {
                kind: "subscriber",
                node_name: Some("talker".to_owned()),
                namespace: "/demo".to_owned(),
                locality: nros_rmw::Locality::Unknown,
            },
            IdentityRecord {
                kind: "service_server",
                node_name: Some("talker".to_owned()),
                namespace: "/demo".to_owned(),
                locality: nros_rmw::Locality::Unknown,
            },
            IdentityRecord {
                kind: "service_client",
                node_name: Some("talker".to_owned()),
                namespace: "/demo".to_owned(),
                locality: nros_rmw::Locality::Unknown,
            },
        ]
    );

    unsafe {
        (vt.destroy_publisher.expect("vtable slot"))(&mut pubr);
        (vt.destroy_subscription.expect("vtable slot"))(&mut subr);
        (vt.destroy_service.expect("vtable slot"))(&mut srv);
        (vt.destroy_client.expect("vtable slot"))(&mut cli);
        let _ = (vt.destroy_session.expect("vtable slot"))(&mut sess);
    }
}

// ----------------------------------------------------------------------------
// Phase 115.L.0.events — confirm the NrosRmwEventCallback ↔
// trait-EventCallback bridge round-trips through the adapter.
// ----------------------------------------------------------------------------

unsafe extern "C" fn capture_event(
    kind: NrosRmwEventKind,
    payload: *const NrosRmwEventPayload,
    user_ctx: *mut core::ffi::c_void,
) {
    EVENT_CALLBACK_HITS.fetch_add(1, Ordering::SeqCst);
    // SAFETY: user_ctx is a `&AtomicU32` cast set by the test below.
    let last_kind = unsafe { &*(user_ctx as *const AtomicU32) };
    last_kind.store(kind, Ordering::SeqCst);
    // Sanity: dereference the payload according to `kind`. The adapter
    // bridge transmuted a `LivelinessChangedStatus` ptr into the cffi
    // shape; reading the matching union member should yield the
    // synthetic values written by the fixture.
    if kind == nros_rmw_cffi::rmw_event_type_t::NROS_RMW_EVENT_LIVELINESS_CHANGED {
        // SAFETY: payload points to a fixture-built
        // LivelinessChangedStatus whose layout matches the cffi mirror.
        let p: &NrosRmwLivelinessChangedStatus =
            unsafe { &*(payload as *const NrosRmwLivelinessChangedStatus) };
        assert_eq!(p.alive_count, 1);
        assert_eq!(p.alive_count_change, 1);
    }
}

#[test]
fn rust_backend_adapter_routes_events_and_services() {
    let _serial = common::serial();
    reset();
    let rc = RustBackendAdapter::<NoopRmw>::register();
    assert_eq!(rc, NROS_RMW_RET_OK);
    let vt = &RustBackendAdapter::<NoopRmw>::VTABLE;
    let mut sess = NrosRmwSession {
        node_name: b"e\0".as_ptr().cast(),
        namespace_: b"/\0".as_ptr().cast(),
        _reserved: [0u8; 8],
        backend_data: core::ptr::null_mut(),
    };

    // Phase 376 W5/B1 — the four `create_*` slots take the NODE now: it
    // carries its own identity plus the route to its session (upstream's
    // `context`). Declared beside the session so every create in this
    // scope can reach it.
    let node = NrosRmwNode {
        name: b"e\0".as_ptr().cast(),
        namespace_: b"/\0".as_ptr().cast(),
        session: &raw mut sess,
        _reserved: [0u8; 8],
        backend_data: core::ptr::null_mut(),
    };
    assert_eq!(
        unsafe {
            (vt.create_session.expect("vtable slot"))(
                b"\0".as_ptr().cast(),
                0,
                0,
                b"e\0".as_ptr().cast(),
                core::ptr::null(),
                &mut sess,
            )
        },
        NROS_RMW_RET_OK
    );

    // -- Service server flow --
    let mut srv = NrosRmwService {
        service_name: b"/svc\0".as_ptr().cast(),
        type_name: b"T\0".as_ptr().cast(),
        _reserved: [0; 8],
        backend_data: core::ptr::null_mut(),
    };
    assert_eq!(
        unsafe {
            (vt.create_service.expect("vtable slot"))(
                &node,
                &nros_rmw_cffi::generated::rmw_service_type_support_t {
                    type_name: b"T\0".as_ptr().cast(),
                    type_hash: b"H\0".as_ptr().cast(),
                },
                b"/svc\0".as_ptr().cast(),
                0,
                &NrosRmwQos::try_from(QoSProfile::services_default()).unwrap(),
                core::ptr::null(),
                &mut srv,
            )
        },
        NROS_RMW_RET_OK
    );
    assert_eq!(CREATE_SRV_SERVER_HITS.load(Ordering::SeqCst), 1);
    let mut has_req = false;
    assert_eq!(
        unsafe { (vt.has_request.expect("vtable slot"))(&mut srv, &mut has_req) },
        NROS_RMW_RET_OK
    );
    assert!(has_req, "the scripted backend reports a pending request");
    assert_eq!(HAS_REQUEST_HITS.load(Ordering::SeqCst), 1);
    let mut rbuf = [0u8; 64];
    let mut seq: i64 = 0;
    // Phase 376 W3.b/W3.d step A — status returned, length and `taken` out.
    let mut req_span = nros_rmw_cffi::generated::rmw_mut_byte_span_t {
        data: rbuf.as_mut_ptr(),
        capacity: rbuf.len(),
        len: 0,
    };
    let mut req_taken = false;
    let rc = unsafe {
        (vt.take_request.expect("vtable slot"))(&mut srv, &mut req_span, &mut seq, &mut req_taken)
    };
    let req_len = req_span.len;
    assert_eq!(rc, NROS_RMW_RET_OK);
    assert!(req_taken, "the scripted backend has a request pending");
    assert_eq!(req_len, 4, "expected 4-byte payload, got {req_len}");
    assert_eq!(seq, 42);
    assert_eq!(&rbuf[..4], &[0xde, 0xad, 0xbe, 0xef]);
    assert_eq!(TRY_RECV_REQUEST_HITS.load(Ordering::SeqCst), 1);
    let reply = b"ok";
    assert_eq!(
        unsafe {
            (vt.send_response.expect("vtable slot"))(
                &mut srv,
                seq,
                nros_rmw_cffi::generated::rmw_byte_span_t {
                    data: reply.as_ptr(),
                    len: reply.len(),
                },
            )
        },
        NROS_RMW_RET_OK
    );
    assert_eq!(SEND_REPLY_HITS.load(Ordering::SeqCst), 1);

    // Issue 1632 — a refused REQUEST crosses the C ABI with its size, as a
    // refused sample does (1612).
    REFUSE_NEXT_REQUEST_WITH.store(900, Ordering::SeqCst);
    let mut refused_req = nros_rmw_cffi::generated::rmw_mut_byte_span_t {
        data: rbuf.as_mut_ptr(),
        capacity: rbuf.len(),
        len: nros_rmw_cffi::generated::NROS_RMW_TAKE_LEN_UNKNOWN as usize,
    };
    let rc = unsafe {
        (vt.take_request.expect("vtable slot"))(
            &mut srv,
            &mut refused_req,
            &mut seq,
            &mut req_taken,
        )
    };
    assert_eq!(rc, nros_rmw_cffi::NROS_RMW_RET_BUFFER_TOO_SMALL);
    assert_eq!(
        refused_req.len, 900,
        "the Rust backend knew the request's size; the adapter dropped it"
    );
    unsafe { (vt.destroy_service.expect("vtable slot"))(&mut srv) };

    // -- Service client flow --
    let mut cli = NrosRmwClient {
        service_name: b"/svc\0".as_ptr().cast(),
        type_name: b"T\0".as_ptr().cast(),
        _reserved: [0; 8],
        backend_data: core::ptr::null_mut(),
    };
    assert_eq!(
        unsafe {
            (vt.create_client.expect("vtable slot"))(
                &node,
                &nros_rmw_cffi::generated::rmw_service_type_support_t {
                    type_name: b"T\0".as_ptr().cast(),
                    type_hash: b"H\0".as_ptr().cast(),
                },
                b"/svc\0".as_ptr().cast(),
                0,
                &NrosRmwQos::try_from(QoSProfile::services_default()).unwrap(),
                core::ptr::null(),
                &mut cli,
            )
        },
        NROS_RMW_RET_OK
    );
    assert_eq!(CREATE_SRV_CLIENT_HITS.load(Ordering::SeqCst), 1);

    // Issue 1978 — the four Jazzy slots route to their trait counterparts.
    let mut gid = nros_rmw_cffi::NrosRmwGid {
        implementation_identifier: core::ptr::null(),
        data: [0xA5u8; nros_rmw::PUBLISHER_GID_SIZE],
    };
    assert_eq!(
        unsafe { (vt.get_gid_for_client.expect("vtable slot"))(&cli, &mut gid) },
        NROS_RMW_RET_OK
    );
    assert_eq!(gid.data, nros_rmw::pad_publisher_gid(&NARROW_GID));
    let mut n: usize = 0;
    assert_eq!(
        unsafe { (vt.count_clients.expect("vtable slot"))(&sess, c"/svc".as_ptr(), &mut n) },
        NROS_RMW_RET_OK
    );
    assert_eq!(n, NOOP_CLIENTS);
    assert_eq!(
        unsafe { (vt.count_services.expect("vtable slot"))(&sess, c"/svc".as_ptr(), &mut n) },
        NROS_RMW_RET_OK
    );
    assert_eq!(n, NOOP_SERVICES);
    {
        use nros_rmw_cffi::rmw_event_type_t as k;
        let f = vt.event_type_is_supported.expect("vtable slot");
        assert!(unsafe { f(k::NROS_RMW_EVENT_LIVELINESS_LOST) });
        assert!(!unsafe { f(k::NROS_RMW_EVENT_MESSAGE_LOST) });
        // An out-of-range discriminant is `false`, not whatever kind the
        // lossy converter folds it into.
        assert!(!unsafe { f(99) });
        // A backend that states nothing keeps the trait default: `false`.
        let silent = RustBackendAdapter::<UorbLikeRmw>::VTABLE
            .event_type_is_supported
            .expect("vtable slot");
        assert!(!unsafe { silent(k::NROS_RMW_EVENT_LIVELINESS_LOST) });
    }

    // Issue 1632 — and a refused REPLY.
    REFUSE_NEXT_REPLY_WITH.store(1100, Ordering::SeqCst);
    let mut reply_buf = [0u8; 64];
    let mut refused_reply = nros_rmw_cffi::generated::rmw_mut_byte_span_t {
        data: reply_buf.as_mut_ptr(),
        capacity: reply_buf.len(),
        len: nros_rmw_cffi::generated::NROS_RMW_TAKE_LEN_UNKNOWN as usize,
    };
    let mut reply_seq: i64 = 0;
    let mut reply_taken = true;
    let rc = unsafe {
        (vt.take_response.expect("vtable slot"))(
            &mut cli,
            &mut refused_reply,
            &mut reply_seq,
            &mut reply_taken,
        )
    };
    assert_eq!(rc, nros_rmw_cffi::NROS_RMW_RET_BUFFER_TOO_SMALL);
    assert_eq!(
        refused_reply.len, 1100,
        "the Rust backend knew the reply's size; the adapter dropped it"
    );
    unsafe { (vt.destroy_client.expect("vtable slot"))(&mut cli) };

    // -- Event slots --
    // Create a publisher/subscriber pair so we have valid entities to
    // attach events to.
    let qos = NrosRmwQos {
        reliability: 1,
        durability: 0,
        history: 0,
        liveliness_kind: 1,
        depth: 10,
        _reserved0: 0,
        deadline_ms: 0,
        lifespan_ms: 0,
        liveliness_lease_ms: 0,
        avoid_ros_namespace_conventions: 0,
        _reserved1: [0; 3],
    };
    let mut pubr = nros_rmw_cffi::NrosRmwPublisher {
        topic_name: b"/t\0".as_ptr().cast(),
        type_name: b"T\0".as_ptr().cast(),
        qos,
        can_loan_messages: false,
        _reserved: [0; 7],
        backend_data: core::ptr::null_mut(),
    };
    assert_eq!(
        unsafe {
            (vt.create_publisher.expect("vtable slot"))(
                &node,
                &nros_rmw_cffi::generated::rmw_message_type_support_t {
                    type_name: b"T\0".as_ptr().cast(),
                    type_hash: b"H\0".as_ptr().cast(),
                },
                b"/t\0".as_ptr().cast(),
                0,
                &qos,
                core::ptr::null(),
                &mut pubr,
            )
        },
        NROS_RMW_RET_OK
    );
    let mut subr = nros_rmw_cffi::NrosRmwSubscription {
        topic_name: b"/t\0".as_ptr().cast(),
        type_name: b"T\0".as_ptr().cast(),
        qos,
        can_loan_messages: false,
        _reserved: [0; 7],
        backend_data: core::ptr::null_mut(),
    };
    assert_eq!(
        unsafe {
            (vt.create_subscription.expect("vtable slot"))(
                &node,
                &nros_rmw_cffi::generated::rmw_message_type_support_t {
                    type_name: b"T\0".as_ptr().cast(),
                    type_hash: b"H\0".as_ptr().cast(),
                },
                b"/t\0".as_ptr().cast(),
                0,
                &qos,
                core::ptr::null(),
                &mut subr,
            )
        },
        NROS_RMW_RET_OK
    );

    // assert_publisher_liveliness routes to Publisher::assert_liveliness.
    assert_eq!(
        unsafe { (vt.publisher_assert_liveliness.expect("vtable slot"))(&mut pubr) },
        NROS_RMW_RET_OK
    );
    assert_eq!(ASSERT_LIVELINESS_HITS.load(Ordering::SeqCst), 1);

    // get_gid_for_publisher routes to Publisher::get_gid — the phase-467 RMW
    // gap-closure design study's Q1. This slot was NULL on the adapter table
    // until that study, so a Rust backend that HAD an identity could not
    // report it through any language surface. The tail must be the eight zero
    // bytes the padding wrote, not whatever the caller's struct held: the
    // sentinel below is non-zero for exactly that reason.
    let mut gid = nros_rmw_cffi::NrosRmwGid {
        implementation_identifier: core::ptr::null(),
        data: [0xA5u8; nros_rmw::PUBLISHER_GID_SIZE],
    };
    assert_eq!(
        unsafe { (vt.get_gid_for_publisher.expect("vtable slot"))(&pubr, &mut gid) },
        NROS_RMW_RET_OK
    );
    assert_eq!(gid.data, nros_rmw::pad_publisher_gid(&NARROW_GID));
    assert_eq!(&gid.data[..16], &NARROW_GID[..]);
    assert_eq!(&gid.data[16..], &[0u8; 8][..]);

    // next_deadline_ms: the trampoline forwards to
    // `Session::next_deadline_ms`, whose default body returns None. The
    // NoopSession does not override it, so the slot reports OK with
    // `has_deadline = false` — phase 376 W3.d step A replaced the old `-1`
    // sentinel, which could not be told apart from a failed probe.
    let mut nd_ms: u32 = 7;
    let mut nd_has = true;
    let nd = unsafe { (vt.next_deadline_ms.unwrap())(&sess, &mut nd_ms, &mut nd_has) };
    assert_eq!(nd, NROS_RMW_RET_OK);
    assert!(!nd_has, "the noop session schedules no internal deadline");

    // Subscription event registration — fixture fires callback inline.
    let last_kind: AtomicU32 = AtomicU32::new(0xffff_ffff);
    let user_ctx = &last_kind as *const _ as *mut core::ffi::c_void;
    let rc = unsafe {
        (vt.subscription_event_init.expect("vtable slot"))(
            &mut subr,
            nros_rmw_cffi::rmw_event_type_t::NROS_RMW_EVENT_LIVELINESS_CHANGED,
            0,
            Some(capture_event),
            user_ctx,
        )
    };
    assert_eq!(rc, NROS_RMW_RET_OK);
    assert_eq!(SUB_EVENT_HITS.load(Ordering::SeqCst), 1);
    assert_eq!(EVENT_CALLBACK_HITS.load(Ordering::SeqCst), 1);
    assert_eq!(
        last_kind.load(Ordering::SeqCst),
        nros_rmw_cffi::rmw_event_type_t::NROS_RMW_EVENT_LIVELINESS_CHANGED,
        "kind enum should round-trip via transmute"
    );

    // Publisher event registration — fires Count payload via
    // OfferedDeadlineMissed kind.
    let rc = unsafe {
        (vt.publisher_event_init.expect("vtable slot"))(
            &mut pubr,
            nros_rmw_cffi::rmw_event_type_t::NROS_RMW_EVENT_OFFERED_DEADLINE_MISSED,
            500,
            Some(capture_event),
            user_ctx,
        )
    };
    assert_eq!(rc, NROS_RMW_RET_OK);
    assert_eq!(PUB_EVENT_HITS.load(Ordering::SeqCst), 1);
    assert_eq!(EVENT_CALLBACK_HITS.load(Ordering::SeqCst), 2);
    assert_eq!(
        last_kind.load(Ordering::SeqCst),
        nros_rmw_cffi::rmw_event_type_t::NROS_RMW_EVENT_OFFERED_DEADLINE_MISSED
    );

    unsafe { (vt.destroy_subscription.expect("vtable slot"))(&mut subr) };
    unsafe { (vt.destroy_publisher.expect("vtable slot"))(&mut pubr) };
    assert_eq!(
        unsafe { (vt.destroy_session.expect("vtable slot"))(&mut sess) },
        NROS_RMW_RET_OK
    );
}

#[test]
fn rust_backend_adapter_rejects_null_pointers() {
    let _serial = common::serial();
    reset();
    let _ = RustBackendAdapter::<NoopRmw>::register();
    let vt = &RustBackendAdapter::<NoopRmw>::VTABLE;
    let mut sess = NrosRmwSession {
        node_name: b"x\0".as_ptr().cast(),
        namespace_: b"/\0".as_ptr().cast(),
        _reserved: [0u8; 8],
        backend_data: core::ptr::null_mut(),
    };

    // Phase 376 W5/B1 — the four `create_*` slots take the NODE now: it
    // carries its own identity plus the route to its session (upstream's
    // `context`). Declared beside the session so every create in this
    // scope can reach it.
    let _node = NrosRmwNode {
        name: b"x\0".as_ptr().cast(),
        namespace_: b"/\0".as_ptr().cast(),
        session: &raw mut sess,
        _reserved: [0u8; 8],
        backend_data: core::ptr::null_mut(),
    };
    // open with null `out` → INVALID_ARGUMENT.
    let rc = unsafe {
        (vt.create_session.expect("vtable slot"))(
            b"\0".as_ptr().cast(),
            0,
            0,
            b"x\0".as_ptr().cast(),
            core::ptr::null(),
            core::ptr::null_mut(),
        )
    };
    // Phase 376 W3.d — assert the NAMED status, not merely "negative". The old
    // `rc < 0` accepted any error as the expected one, and it stops meaning
    // anything at all once step B makes error codes positive.
    assert_eq!(rc, NROS_RMW_RET_INVALID_ARGUMENT);
    // drive_io on uninitialised session (backend_data still null) →
    // INVALID_ARGUMENT.
    let rc = unsafe { (vt.drive_io.expect("vtable slot"))(&mut sess, 0) };
    assert_eq!(rc, NROS_RMW_RET_INVALID_ARGUMENT);
}

// Silence "unused import" if a future trim removes one of these
// items — they're held to document the cffi surface the bridge
// touches.
#[allow(dead_code)]
fn _exports_sanity_check() {
    let _ = NROS_RMW_RET_UNSUPPORTED;
}

// ----------------------------------------------------------------------------
// RFC-0088 D4 / phase-421 W2 — the format slot is monomorphised per backend.
// ----------------------------------------------------------------------------

/// A Rust backend that speaks something other than CDR, like uORB does.
///
/// Reuses the `Noop*` handle types: nothing here exercises the data plane, only
/// which STRING `RustBackendAdapter::<R>::VTABLE` bakes into the format slot.
#[derive(Default)]
struct UorbLikeRmw;

struct UorbLikeSession;

impl Rmw for UorbLikeRmw {
    type Session = UorbLikeSession;
    type Error = TransportError;
    fn open(self, _config: &RmwConfig) -> Result<Self::Session, Self::Error> {
        Ok(UorbLikeSession)
    }
}

impl Session for UorbLikeSession {
    // A real backend overrides BOTH consts together — the string is the
    // cross-image identity, the id is the image-local discriminant (RFC-0088
    // D2). Only the string is overridden here, because the vtable slot under
    // test carries only the string and `nros-rmw-cffi` does not depend on
    // `nros-serdes`, so this test crate cannot name `SerializationFormatId`.
    // Nothing in tree is shaped like this fixture: uORB, the one backend that
    // answers something other than `"cdr"`, is C++ and has no Rust `Session`.
    const SERIALIZATION_FORMAT: &'static str = "uorb";

    type Error = TransportError;
    type PublisherHandle = NoopPublisher;
    type SubscriptionHandle = NoopSubscriber;
    type ServiceHandle = NoopServer;
    type ClientHandle = NoopClient;

    fn create_publisher(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::PublisherHandle, Self::Error> {
        Ok(NoopPublisher)
    }
    fn create_subscription(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::SubscriptionHandle, Self::Error> {
        Ok(NoopSubscriber)
    }
    fn create_service(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ServiceHandle, Self::Error> {
        Ok(NoopServer)
    }
    fn create_client(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ClientHandle, Self::Error> {
        Ok(NoopClient)
    }
    fn close(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn drive_io(&mut self, _timeout_ms: i32) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn format_of(vt: &nros_rmw_cffi::NrosRmwVtable) -> &'static str {
    let f = vt
        .get_serialization_format
        .expect("adapter must fill get_serialization_format (RFC-0088 D4)");
    let ptr = unsafe { f() };
    assert!(!ptr.is_null());
    unsafe { core::ffi::CStr::from_ptr(ptr) }
        .to_str()
        .expect("format name is UTF-8")
}

/// The slot is generated from `R::Session::SERIALIZATION_FORMAT`, so two
/// backends that declare different formats get different answers from the same
/// adapter — the property a bridge image depends on, and the one a global
/// constant cannot provide.
#[test]
fn adapter_bakes_each_backends_own_format() {
    let _serial = common::serial();
    let cdr = format_of(&RustBackendAdapter::<NoopRmw>::VTABLE);
    let uorb = format_of(&RustBackendAdapter::<UorbLikeRmw>::VTABLE);

    // `NoopSession` overrides neither const, so it gets the `Session` trait
    // default. That default being CDR is the reason only uORB needs an
    // override in tree.
    assert_eq!(cdr, "cdr");
    assert_eq!(uorb, "uorb");
    assert_ne!(cdr, uorb);
}

/// The slot's `const char *` must outlive the call. The adapter promotes a
/// per-`R` const array to static storage precisely so that is true; a body that
/// built the string per call would return a dangling pointer here.
#[test]
fn the_adapters_format_string_is_static() {
    let _serial = common::serial();
    let vt = &RustBackendAdapter::<UorbLikeRmw>::VTABLE;
    let f = vt.get_serialization_format.expect("vtable slot");
    assert_eq!(unsafe { f() }, unsafe { f() });
}

// ----------------------------------------------------------------------------
// Issue 1444 — `RmwConfig::namespace` must survive the C seam, both ways
// ----------------------------------------------------------------------------
//
// The ABI never had a gap: `rmw_vtable.h` promises `create_session` an
// `rmw_session_t` "with `node_name` / `namespace_` already filled", and
// `Executor::open` has always built `RmwConfig { namespace, .. }`. The runtime
// filled one of the two. `CffiRmw::open` read every other field of the config
// and not that one, so `CffiSession::namespace_buf` stayed zeroed — its own
// doc-comment said "reserved for future use" — and `create_session_trampoline`
// then hardcoded `namespace: ""` when rebuilding the config on the far side.
//
// Two halves, and EITHER alone leaves the value unobservable, which is why the
// test below drives the whole chain rather than one seam:
//
//   RmwConfig -> CffiRmw::open_with_rmw -> open_named_with_properties
//             -> open_with_vtable -> namespace_buf -> NrosRmwSession view
//             -> create_session_trampoline -> RmwConfig -> backend
//
// What the defect cost was invisible rather than loud: the session declares its
// own liveliness token before any node exists, so a namespaced image advertised
// THAT token at `/` while its per-node entities went where they belonged, and
// `ros2 node list` printed both lines with neither looking wrong.

/// A backend whose only job is to record the namespace its `open` was handed.
///
/// Its own type, not `NoopRmw`: that one bumps `OPEN_HITS`, which three tests
/// above assert exact values of.
#[derive(Default)]
struct NsRecordingRmw;

static SEEN_OPEN_NAMESPACE: Mutex<String> = Mutex::new(String::new());

/// `SEEN_OPEN_NAMESPACE` is ONE slot and `cargo test` runs this file's tests as
/// threads of one process, so the open and the readback must be atomic against
/// each other. Without this the negative case reads whichever open finished
/// last and fails with a namespace it never passed — a flake shaped exactly
/// like the bug under test, and it did fail that way before the lock went in.
/// (`cargo nextest` gives each test its own process and would have hidden it.)
static NS_SEAM_LOCK: Mutex<()> = Mutex::new(());

impl Rmw for NsRecordingRmw {
    type Session = NoopSession;
    type Error = TransportError;
    fn open(self, config: &RmwConfig) -> Result<Self::Session, Self::Error> {
        *SEEN_OPEN_NAMESPACE.lock().unwrap() = config.namespace.to_owned();
        Ok(NoopSession)
    }
}

/// Open through the production chain and report (what the backend saw, what the
/// session stored).
fn open_through_the_seam(namespace: &str) -> (String, String) {
    let _guard = NS_SEAM_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: NUL-terminated literal; registration is idempotent.
    let rc = unsafe { RustBackendAdapter::<NsRecordingRmw>::register_named(c"ns-seam".as_ptr()) };
    assert_eq!(rc, NROS_RMW_RET_OK, "register_named");
    *SEEN_OPEN_NAMESPACE.lock().unwrap() = "<never opened>".to_owned();

    let config = RmwConfig {
        locator: "tcp/127.0.0.1:7447",
        mode: nros_rmw::SessionMode::Client,
        domain_id: 0,
        node_name: "probe",
        namespace,
        properties: &[],
    };
    let mut session = CffiRmw::open_with_rmw("ns-seam", &config).expect("open_with_rmw");
    let seen = SEEN_OPEN_NAMESPACE.lock().unwrap().clone();
    let stored = session.namespace().to_owned();
    let _ = Session::close(&mut session);
    (seen, stored)
}

/// The positive direction: a declared namespace reaches the backend intact, and
/// the session's own storage agrees.
#[test]
fn a_declared_namespace_survives_the_session_seam() {
    let _serial = common::serial();
    assert_eq!(
        open_through_the_seam("/island"),
        ("/island".to_owned(), "/island".to_owned())
    );
}

/// A nested namespace crosses verbatim — nothing at this seam parses or rejoins
/// it.
#[test]
fn a_nested_namespace_crosses_the_seam_verbatim() {
    let _serial = common::serial();
    assert_eq!(
        open_through_the_seam("/island/west"),
        ("/island/west".to_owned(), "/island/west".to_owned())
    );
}

/// The negative direction, which matters as much: an image that declares none
/// arrives EMPTY and is never given an invented default.
///
/// Empty is what the backends already read as the root (`shim/session.rs`,
/// "Treat empty namespace as root"), so normalising it here would put a second
/// default in the tree for the first one to disagree with.
#[test]
fn an_undeclared_namespace_arrives_empty_and_is_not_defaulted() {
    let _serial = common::serial();
    let (seen, stored) = open_through_the_seam("");
    assert_eq!(
        seen, "",
        "an undeclared namespace must cross as \"\" — the backend owns the empty-is-root rule"
    );
    assert_eq!(stored, "");
    assert_ne!(seen, "/", "the seam must not invent a root");
}

// ----------------------------------------------------------------------------
// Issue 1942 — a Rust backend's per-request `ServiceInfo` crosses the seam.
//
// The C `take_request` slot carries only the reply-correlation token, so the
// metadata rides the adapter's side channel. This drives the production chain
// (`CffiRmw::open_with_rmw` -> `Session::create_service` -> `CffiService`) and
// asserts the consumer reads back exactly what the backend reported — and
// `NOT_REPORTED`, never a stale value, for a request that reported nothing.
// ----------------------------------------------------------------------------

#[derive(Default)]
struct InfoRmw;
struct InfoSession;
struct InfoServer {
    taken: u32,
    info: nros_rmw::ServiceRequestInfo,
}

/// What `InfoServer` reports for its FIRST request; the second reports nothing.
const SEAM_REQUEST_INFO: nros_rmw::ServiceRequestInfo = nros_rmw::ServiceRequestInfo {
    source_timestamp: Some(nros_rmw::Time::new(77, 5)),
    received_timestamp: Some(nros_rmw::Time::new(78, 6)),
    request_id: Some(nros_rmw::RequestId {
        writer_guid: [0x5A; nros_rmw::REQUEST_WRITER_GUID_SIZE],
        sequence_number: 1234,
    }),
};

impl Rmw for InfoRmw {
    type Session = InfoSession;
    type Error = TransportError;
    fn open(self, _config: &RmwConfig) -> Result<Self::Session, Self::Error> {
        Ok(InfoSession)
    }
}

impl Session for InfoSession {
    type Error = TransportError;
    type PublisherHandle = NoopPublisher;
    type SubscriptionHandle = NoopSubscriber;
    type ServiceHandle = InfoServer;
    type ClientHandle = InfoClient;

    fn create_publisher(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::PublisherHandle, Self::Error> {
        Ok(NoopPublisher)
    }
    fn create_subscription(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::SubscriptionHandle, Self::Error> {
        Ok(NoopSubscriber)
    }
    fn create_service(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ServiceHandle, Self::Error> {
        Ok(InfoServer {
            taken: 0,
            info: nros_rmw::ServiceRequestInfo::NOT_REPORTED,
        })
    }
    fn create_client(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ClientHandle, Self::Error> {
        Ok(InfoClient {
            taken: 0,
            info: nros_rmw::ServiceRequestInfo::NOT_REPORTED,
        })
    }
    fn close(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn drive_io(&mut self, _timeout_ms: i32) -> Result<(), Self::Error> {
        Ok(())
    }
    /// phase-521 W6 (RFC-0113 D5) — a session stating no readiness form is
    /// refused at open; this test double states `Notify`.
    fn readiness_source(&self) -> nros_rmw::ReadinessSource {
        nros_rmw::ReadinessSource::Notify
    }
}

impl ServiceTrait for InfoServer {
    type Error = TransportError;
    fn has_request(&self) -> bool {
        true
    }
    fn take_request<'a>(
        &mut self,
        buf: &'a mut [u8],
    ) -> Result<Option<ServiceRequest<'a>>, Self::Error> {
        self.taken += 1;
        self.info = if self.taken == 1 {
            SEAM_REQUEST_INFO
        } else {
            nros_rmw::ServiceRequestInfo::NOT_REPORTED
        };
        buf[0] = 0xAB;
        Ok(Some(ServiceRequest {
            data: &buf[..1],
            sequence_number: i64::from(self.taken),
        }))
    }
    fn request_info(&self) -> nros_rmw::ServiceRequestInfo {
        self.info
    }
    fn send_response(&mut self, _sequence_number: i64, _data: &[u8]) -> Result<(), Self::Error> {
        Ok(())
    }
}

#[test]
fn a_rust_backends_request_info_crosses_the_seam() {
    let _serial = common::serial();
    // SAFETY: NUL-terminated literal; registration is idempotent.
    let rc = unsafe { RustBackendAdapter::<InfoRmw>::register_named(c"svc-info-seam".as_ptr()) };
    assert_eq!(rc, NROS_RMW_RET_OK, "register_named");
    let config = RmwConfig {
        locator: "tcp/127.0.0.1:7447",
        mode: nros_rmw::SessionMode::Client,
        domain_id: 0,
        node_name: "probe",
        namespace: "",
        properties: &[],
    };
    let mut session = CffiRmw::open_with_rmw("svc-info-seam", &config).expect("open_with_rmw");
    let descriptor = ServiceInfo::new("/svc_info", "T", "H");
    let mut server = session
        .create_service(&descriptor, QoSProfile::services_default())
        .expect("create_service");

    // Before any take there is nothing to report.
    assert_eq!(
        server.request_info(),
        nros_rmw::ServiceRequestInfo::NOT_REPORTED
    );

    let mut buf = [0u8; 16];
    let req = server.take_request(&mut buf).unwrap().expect("a request");
    assert_eq!(req.data, &[0xAB]);
    assert_eq!(server.request_info(), SEAM_REQUEST_INFO);

    // The second request reported nothing: it must read NOT_REPORTED, not the
    // first request's metadata left in the side table.
    let _ = server.take_request(&mut buf).unwrap().expect("a request");
    assert_eq!(
        server.request_info(),
        nros_rmw::ServiceRequestInfo::NOT_REPORTED
    );

    drop(server);
    let _ = Session::close(&mut session);
}

// ----------------------------------------------------------------------------
// Issue 2136 — a Rust backend's per-REPLY `ServiceInfo` crosses the seam too,
// through the adapter's `take_response_with_info` trampoline (no side table:
// the slot has a struct to write).
// ----------------------------------------------------------------------------

struct InfoClient {
    taken: u32,
    info: nros_rmw::ServiceRequestInfo,
}

/// What `InfoClient` reports for its FIRST reply; the second reports nothing.
const SEAM_RESPONSE_INFO: nros_rmw::ServiceRequestInfo = nros_rmw::ServiceRequestInfo {
    source_timestamp: Some(nros_rmw::Time::new(91, 7)),
    received_timestamp: Some(nros_rmw::Time::new(92, 8)),
    request_id: Some(nros_rmw::RequestId {
        writer_guid: [0xC3; nros_rmw::REQUEST_WRITER_GUID_SIZE],
        sequence_number: 1,
    }),
};

impl ClientTrait for InfoClient {
    type Error = TransportError;
    fn send_request_raw(&mut self, _data: &[u8]) -> Result<i64, Self::Error> {
        Ok(1)
    }
    fn take_response_raw(&mut self, buf: &mut [u8]) -> Result<Option<(usize, i64)>, Self::Error> {
        self.taken += 1;
        self.info = if self.taken == 1 {
            SEAM_RESPONSE_INFO
        } else {
            nros_rmw::ServiceRequestInfo::NOT_REPORTED
        };
        buf[0] = 0xCD;
        Ok(Some((1, i64::from(self.taken))))
    }
    fn response_info(&self) -> nros_rmw::ServiceRequestInfo {
        self.info
    }
}

#[test]
fn a_rust_backends_response_info_crosses_the_seam() {
    let _serial = common::serial();
    // SAFETY: NUL-terminated literal; registration is idempotent.
    let rc = unsafe { RustBackendAdapter::<InfoRmw>::register_named(c"cli-info-seam".as_ptr()) };
    assert_eq!(rc, NROS_RMW_RET_OK, "register_named");
    let config = RmwConfig {
        locator: "tcp/127.0.0.1:7447",
        mode: nros_rmw::SessionMode::Client,
        domain_id: 0,
        node_name: "probe",
        namespace: "",
        properties: &[],
    };
    let mut session = CffiRmw::open_with_rmw("cli-info-seam", &config).expect("open_with_rmw");
    let descriptor = ServiceInfo::new("/cli_info", "T", "H");
    let mut client = session
        .create_client(&descriptor, QoSProfile::services_default())
        .expect("create_client");

    assert_eq!(
        client.response_info(),
        nros_rmw::ServiceRequestInfo::NOT_REPORTED
    );

    let mut buf = [0u8; 16];
    assert_eq!(client.take_response_raw(&mut buf).unwrap(), Some((1, 1)));
    assert_eq!(buf[0], 0xCD);
    assert_eq!(client.response_info(), SEAM_RESPONSE_INFO);

    // The second reply reported nothing: NOT_REPORTED, not the first's.
    assert_eq!(client.take_response_raw(&mut buf).unwrap(), Some((1, 2)));
    assert_eq!(
        client.response_info(),
        nros_rmw::ServiceRequestInfo::NOT_REPORTED
    );

    drop(client);
    let _ = Session::close(&mut session);
}

// ---------------------------------------------------------------------------
// phase-521 W4 — a Rust backend's wake support survives the adapter
// ---------------------------------------------------------------------------
//
// `RustBackendAdapter` always fills the `readiness_source` slot, and since W4
// the runtime believes that slot over `set_wake_callback`'s presence. The
// slot's answer is the trait default, which reads `supports_wake_callback()`.
// zenoh, the in-tree backend on this road, did not override it, so every
// zenoh session stated `None` and fell from the park to the receive-blocking
// wait. These two pin both directions of the contract at the seam the runtime
// reads.

#[derive(Default)]
struct NotifyingRmw;

struct NotifyingSession;

impl Rmw for NotifyingRmw {
    type Session = NotifyingSession;
    type Error = TransportError;
    fn open(self, _config: &RmwConfig) -> Result<Self::Session, Self::Error> {
        Ok(NotifyingSession)
    }
}

impl Session for NotifyingSession {
    type Error = TransportError;
    type PublisherHandle = NoopPublisher;
    type SubscriptionHandle = NoopSubscriber;
    type ServiceHandle = NoopServer;
    type ClientHandle = NoopClient;

    fn create_publisher(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::PublisherHandle, Self::Error> {
        Ok(NoopPublisher)
    }
    fn create_subscription(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::SubscriptionHandle, Self::Error> {
        Ok(NoopSubscriber)
    }
    fn create_service(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ServiceHandle, Self::Error> {
        Ok(NoopServer)
    }
    fn create_client(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ClientHandle, Self::Error> {
        Ok(NoopClient)
    }
    fn close(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn drive_io(&mut self, _timeout_ms: i32) -> Result<(), Self::Error> {
        Ok(())
    }
    fn supports_wake_callback(&self) -> bool {
        true
    }
}

fn wake_support_through_the_seam<R: nros_rmw_cffi::RustBackend>(
    name: &'static core::ffi::CStr,
) -> (bool, nros_rmw::ReadinessSource) {
    // SAFETY: NUL-terminated literal; registration is idempotent.
    let rc = unsafe { RustBackendAdapter::<R>::register_named(name.as_ptr()) };
    assert_eq!(rc, NROS_RMW_RET_OK, "register_named");
    let config = RmwConfig {
        locator: "tcp/127.0.0.1:7447",
        mode: nros_rmw::SessionMode::Client,
        domain_id: 0,
        node_name: "probe",
        namespace: "",
        properties: &[],
    };
    // The seam itself, below the runtime's refusal (RFC-0113 D5), which
    // `CffiRmw` applies: a backend stating none never opens through it.
    let mut session = nros_rmw_cffi::CffiSession::open_named_with_properties(
        name.to_str().unwrap(),
        config.locator,
        0,
        config.domain_id,
        config.node_name,
        config.namespace,
        config.properties,
    )
    .expect("open through the seam");
    let answer = (session.supports_wake_callback(), session.readiness_source());
    let _ = Session::close(&mut session);
    answer
}

#[test]
fn a_rust_backend_that_honours_the_wake_callback_parks_through_the_adapter() {
    let _serial = common::serial();
    assert_eq!(
        wake_support_through_the_seam::<NotifyingRmw>(c"wake-notify"),
        (true, nros_rmw::ReadinessSource::Notify),
    );
}

#[test]
fn a_rust_backend_on_the_wake_default_states_no_readiness_through_the_adapter() {
    let _serial = common::serial();
    assert_eq!(
        wake_support_through_the_seam::<UorbLikeRmw>(c"wake-none"),
        (false, nros_rmw::ReadinessSource::None),
    );
    // phase-521 W6 (RFC-0113 D5) — and the runtime's open refuses it.
    let config = RmwConfig {
        locator: "tcp/127.0.0.1:7447",
        mode: nros_rmw::SessionMode::Client,
        domain_id: 0,
        node_name: "probe",
        namespace: "",
        properties: &[],
    };
    assert!(matches!(
        CffiRmw::open_with_rmw("wake-none", &config),
        Err(TransportError::Unsupported)
    ));
}

// ----------------------------------------------------------------------------
// Graph introspection (`[image.<id>.knobs.rmw] graph_introspection`).
// ----------------------------------------------------------------------------

/// A backend whose session HAS a graph: it reports one node and one
/// publisher, so "the slot answered" and "the slot was empty" differ.
#[derive(Default)]
struct GraphRmw;

struct GraphSession;

impl Rmw for GraphRmw {
    type Session = GraphSession;
    type Error = TransportError;
    fn open(self, _config: &RmwConfig) -> Result<Self::Session, Self::Error> {
        Ok(GraphSession)
    }
}

impl Session for GraphSession {
    type Error = TransportError;
    type PublisherHandle = NoopPublisher;
    type SubscriptionHandle = NoopSubscriber;
    type ServiceHandle = NoopServer;
    type ClientHandle = NoopClient;

    fn create_publisher(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::PublisherHandle, Self::Error> {
        Ok(NoopPublisher)
    }
    fn create_subscription(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::SubscriptionHandle, Self::Error> {
        Ok(NoopSubscriber)
    }
    fn create_service(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ServiceHandle, Self::Error> {
        Ok(NoopServer)
    }
    fn create_client(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ClientHandle, Self::Error> {
        Ok(NoopClient)
    }
    fn close(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn drive_io(&mut self, _timeout_ms: i32) -> Result<(), Self::Error> {
        Ok(())
    }
    fn readiness_source(&self) -> nros_rmw::ReadinessSource {
        nros_rmw::ReadinessSource::Notify
    }
    fn get_node_names(
        &mut self,
        visit: &mut dyn FnMut(&str, &str, Option<&str>) -> bool,
    ) -> Result<(), Self::Error> {
        visit("peer", "/", None);
        Ok(())
    }
    fn count_publishers(&mut self, _topic_name: &str) -> Result<usize, Self::Error> {
        Ok(1)
    }
}

fn graph_config() -> RmwConfig<'static> {
    RmwConfig {
        locator: "tcp/127.0.0.1:7447",
        mode: nros_rmw::SessionMode::Client,
        domain_id: 0,
        node_name: "graph_probe",
        namespace: "",
        properties: &[],
    }
}

/// The twelve graph slots are filled exactly when the image keeps graph
/// introspection (the default), and empty when it states
/// `graph_introspection = false`.
#[test]
fn the_graph_slots_follow_the_graph_introspection_knob() {
    let _serial = common::serial();
    let vt = RustBackendAdapter::<GraphRmw>::VTABLE;
    let on = cfg!(nros_graph_introspection);
    let slots = [
        ("get_node_names", vt.get_node_names.is_some()),
        ("count_publishers", vt.count_publishers.is_some()),
        ("count_subscribers", vt.count_subscribers.is_some()),
        (
            "get_topic_names_and_types",
            vt.get_topic_names_and_types.is_some(),
        ),
        (
            "get_service_names_and_types",
            vt.get_service_names_and_types.is_some(),
        ),
        (
            "get_publisher_names_and_types_by_node",
            vt.get_publisher_names_and_types_by_node.is_some(),
        ),
        (
            "get_subscriber_names_and_types_by_node",
            vt.get_subscriber_names_and_types_by_node.is_some(),
        ),
        (
            "get_service_names_and_types_by_node",
            vt.get_service_names_and_types_by_node.is_some(),
        ),
        (
            "get_client_names_and_types_by_node",
            vt.get_client_names_and_types_by_node.is_some(),
        ),
        (
            "get_publishers_info_by_topic",
            vt.get_publishers_info_by_topic.is_some(),
        ),
        (
            "get_subscriptions_info_by_topic",
            vt.get_subscriptions_info_by_topic.is_some(),
        ),
        (
            "node_get_graph_guard_condition",
            vt.node_get_graph_guard_condition.is_some(),
        ),
    ];
    for (name, filled) in slots {
        assert_eq!(filled, on, "graph slot `{name}`");
    }
}

/// With graph introspection off, a graph query answers "cannot tell"
/// (`Unsupported`), never an empty answer that would read as "no peers" --
/// even though the backend underneath has a graph to report.
#[test]
fn a_graph_query_with_introspection_off_answers_cannot_tell() {
    let _serial = common::serial();
    // The vtable an image with `graph_introspection = false` registers: the
    // adapter's, with every graph slot empty.
    static OFF: nros_rmw_cffi::NrosRmwVtable = nros_rmw_cffi::NrosRmwVtable {
        get_node_names: None,
        count_publishers: None,
        count_subscribers: None,
        get_topic_names_and_types: None,
        get_service_names_and_types: None,
        get_publisher_names_and_types_by_node: None,
        get_subscriber_names_and_types_by_node: None,
        get_service_names_and_types_by_node: None,
        get_client_names_and_types_by_node: None,
        get_publishers_info_by_topic: None,
        get_subscriptions_info_by_topic: None,
        node_get_graph_guard_condition: None,
        ..RustBackendAdapter::<GraphRmw>::VTABLE
    };
    let rc = unsafe { nros_rmw_cffi::nros_rmw_cffi_register_named(c"graph-off".as_ptr(), &OFF) };
    assert_eq!(rc, NROS_RMW_RET_OK, "register_named");
    let mut session = CffiRmw::open_with_rmw("graph-off", &graph_config()).expect("open");
    let mut seen = 0;
    assert_eq!(
        Session::get_node_names(&mut session, &mut |_, _, _| {
            seen += 1;
            true
        }),
        Err(TransportError::Unsupported)
    );
    assert_eq!(seen, 0, "no node may be reported");
    assert_eq!(
        Session::count_publishers(&mut session, "/t"),
        Err(TransportError::Unsupported)
    );
    let _ = Session::close(&mut session);

    // The same backend with its slots installed does answer, so the refusal
    // above is the empty slot's, not the backend's.
    if cfg!(nros_graph_introspection) {
        let rc = unsafe { RustBackendAdapter::<GraphRmw>::register_named(c"graph-on".as_ptr()) };
        assert_eq!(rc, NROS_RMW_RET_OK, "register_named");
        let mut session = CffiRmw::open_with_rmw("graph-on", &graph_config()).expect("open");
        let mut names = Vec::new();
        assert_eq!(
            Session::get_node_names(&mut session, &mut |n, _, _| {
                names.push(n.to_owned());
                true
            }),
            Ok(())
        );
        assert_eq!(names, ["peer"]);
        assert_eq!(Session::count_publishers(&mut session, "/t"), Ok(1));
        let _ = Session::close(&mut session);
    }
}

/// GitHub #7695 -- the locality byte of each entity's options reaches a Rust
/// backend as `TopicInfo::locality` / `ServiceInfo::locality`: `LOCAL` as
/// `Local`, and a value this build does not know as `Unknown`, never `Local`.
#[test]
fn rust_backend_adapter_carries_the_locality_mark() {
    let _serial = common::serial();
    use nros_rmw::Locality;
    use nros_rmw_cffi::generated::{
        rmw_client_options_t, rmw_publisher_options_t, rmw_service_options_t,
        rmw_subscription_options_t,
    };
    IDENTITY_RECORDS.lock().unwrap().clear();

    let vt = &RustBackendAdapter::<IdentityRmw>::VTABLE;
    let mut sess = NrosRmwSession {
        node_name: c"talker".as_ptr(),
        namespace_: c"/".as_ptr(),
        _reserved: [0u8; 8],
        backend_data: core::ptr::null_mut(),
    };
    let node = NrosRmwNode {
        name: c"talker".as_ptr(),
        namespace_: c"/".as_ptr(),
        session: &raw mut sess,
        _reserved: [0u8; 8],
        backend_data: core::ptr::null_mut(),
    };
    let rc = unsafe {
        (vt.create_session.expect("vtable slot"))(
            c"tcp/127.0.0.1:7447".as_ptr(),
            0,
            7,
            c"talker".as_ptr(),
            core::ptr::null(),
            &mut sess,
        )
    };
    assert_eq!(rc, NROS_RMW_RET_OK);
    let qos = NrosRmwQos::try_from(QoSProfile::default()).unwrap();
    let mts = nros_rmw_cffi::generated::rmw_message_type_support_t {
        type_name: c"std_msgs/Int32".as_ptr(),
        type_hash: c"".as_ptr(),
    };
    let sts = nros_rmw_cffi::generated::rmw_service_type_support_t {
        type_name: c"example/AddTwoInts".as_ptr(),
        type_hash: c"".as_ptr(),
    };

    // `[LOCAL, 7]`: the second is a value this build does not know.
    for byte in [1u8, 7] {
        let pub_opts = rmw_publisher_options_t {
            tx_express: 0,
            on_demand: 0,
            locality: byte,
            _reserved: 0,
            e2e_companion: 0,
        };
        let sub_opts = rmw_subscription_options_t {
            rx_buffer_hint: 0,
            arrival_rate_mhz: 0,
            e2e_companion: 0,
            e2e_max_latency_ms: 0,
            locality: byte,
            _reserved: [0; 3],
        };
        let srv_opts = rmw_service_options_t {
            locality: byte,
            _reserved: [0; 7],
        };
        let cli_opts = rmw_client_options_t {
            locality: byte,
            _reserved: [0; 7],
        };
        let mut pubr: nros_rmw_cffi::NrosRmwPublisher = unsafe { core::mem::zeroed() };
        let mut subr: nros_rmw_cffi::NrosRmwSubscription = unsafe { core::mem::zeroed() };
        let mut srv: NrosRmwService = unsafe { core::mem::zeroed() };
        let mut cli: NrosRmwClient = unsafe { core::mem::zeroed() };
        unsafe {
            let topic = c"/count".as_ptr();
            let svc = c"/add".as_ptr();
            assert_eq!(
                (vt.create_publisher.unwrap())(&node, &mts, topic, 7, &qos, &pub_opts, &mut pubr),
                NROS_RMW_RET_OK
            );
            assert_eq!(
                (vt.create_subscription.unwrap())(
                    &node, &mts, topic, 7, &qos, &sub_opts, &mut subr
                ),
                NROS_RMW_RET_OK
            );
            assert_eq!(
                (vt.create_service.unwrap())(&node, &sts, svc, 7, &qos, &srv_opts, &mut srv),
                NROS_RMW_RET_OK
            );
            assert_eq!(
                (vt.create_client.unwrap())(&node, &sts, svc, 7, &qos, &cli_opts, &mut cli),
                NROS_RMW_RET_OK
            );
            (vt.destroy_publisher.unwrap())(&mut pubr);
            (vt.destroy_subscription.unwrap())(&mut subr);
            (vt.destroy_service.unwrap())(&mut srv);
            (vt.destroy_client.unwrap())(&mut cli);
        }
        let want = if byte == 1 {
            Locality::Local
        } else {
            Locality::Unknown
        };
        let got: Vec<_> = IDENTITY_RECORDS
            .lock()
            .unwrap()
            .drain(..)
            .map(|r| (r.kind, r.locality))
            .collect();
        assert_eq!(
            got,
            [
                ("publisher", want),
                ("subscriber", want),
                ("service_server", want),
                ("service_client", want),
            ],
            "locality byte {byte}"
        );
    }
    let _ = unsafe { (vt.destroy_session.expect("vtable slot"))(&mut sess) };
}
