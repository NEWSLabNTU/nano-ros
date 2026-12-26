//! A C/C++ backend that does not verify E2E companion frames still serves a
//! companion subscription: it refuses one (`NROS_RMW_RET_UNSUPPORTED`, as
//! `rmw_entity.h` obliges it to), and the cffi layer opens the companion topic
//! as an ordinary subscription and verifies every frame itself, with the same
//! receiver the zenoh backend uses. Each frame that is not valid is refused
//! at exactly that frame and reported to the fault hook in arrival order.
//!
//! The stub backend stands in for Cyclone DDS: it refuses a companion
//! subscription and hands back whatever messages are queued on its "wire".
// GitHub #7351.
#![cfg(all(feature = "alloc", feature = "safety-e2e"))]

mod common;

use core::ffi::c_void;
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use nros_rmw::{
    QoSProfile, RmwConfig, Session as _, SessionMode, Subscription as _, TopicInfo, ValidatedTake,
    companion::{
        CompanionFault, FrameFault, Header, TOPIC_PREFIX, Verdict, receive_bytes, set_fault_hook,
    },
};
use nros_rmw_cffi::{
    CffiRmw, EMPTY_VTABLE, NROS_RMW_RET_ERROR, NROS_RMW_RET_OK, NROS_RMW_RET_UNSUPPORTED,
    NrosRmwClient, NrosRmwEventCallback, NrosRmwEventKind, NrosRmwNode, NrosRmwPublisher,
    NrosRmwQos, NrosRmwRet, NrosRmwService, NrosRmwSession, NrosRmwSessionOptions,
    NrosRmwSubscription, NrosRmwVtable, nros_rmw_cffi_register_named,
};

const DATA_ID: u16 = 0x0101;
const COMPANION_TYPE: &str = "std_msgs::msg::dds_::UInt8MultiArray_";
const WRITER_GID: [u8; 24] = [
    0x01, 0x10, 0x9a, 0x2b, 0x3c, 0x4d, 0x5e, 0x6f, 0x70, 0x81, 0x92, 0xa3, 0x00, 0x00, 0x01, 0x03,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

/// The messages the stub backend's next takes return, in order.
static WIRE: Mutex<VecDeque<Vec<u8>>> = Mutex::new(VecDeque::new());
/// Whether each `create_subscription` call asked for a companion one.
static CREATES: Mutex<Vec<bool>> = Mutex::new(Vec::new());
/// Whether the stub verifies companion frames itself (accepts the request).
static VERIFIES: AtomicBool = AtomicBool::new(false);
/// (topic, Data ID, verdict) per report.
static FAULTS: Mutex<Vec<(String, u16, Verdict)>> = Mutex::new(Vec::new());

fn record(f: &CompanionFault<'_>) {
    FAULTS
        .lock()
        .unwrap()
        .push((f.topic.to_string(), f.data_id, f.verdict));
}

/// `data` as a `std_msgs/msg/UInt8MultiArray` with an empty layout (XCDR1 LE).
fn uint8_multi_array(data: &[u8]) -> Vec<u8> {
    let mut cdr = vec![0x00, 0x01, 0x00, 0x00];
    cdr.extend_from_slice(&0u32.to_le_bytes());
    cdr.extend_from_slice(&0u32.to_le_bytes());
    cdr.extend_from_slice(&(data.len() as u32).to_le_bytes());
    cdr.extend_from_slice(data);
    cdr
}

fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64
}

/// A companion frame for `payload`, as the companion library builds it.
fn frame(data_id: u16, counter: u8, payload: &[u8]) -> Vec<u8> {
    let h = Header::for_payload(data_id, counter, now_ns(), payload).unwrap();
    let mut f = h.encode().to_vec();
    f.extend_from_slice(payload);
    f
}

fn payload(tag: u8) -> Vec<u8> {
    vec![0x00, 0x01, 0x00, 0x00, tag, 0, 0, 0]
}

// ---- minimal backend plumbing (as in publisher_gid.rs) ------------------

unsafe extern "C" fn open(
    _: *const core::ffi::c_char,
    _: u8,
    _: u32,
    _: *const core::ffi::c_char,
    _: *const NrosRmwSessionOptions,
    out: *mut NrosRmwSession,
) -> NrosRmwRet {
    unsafe { (*out).backend_data = 0x6110_0001usize as *mut c_void };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn close(_: *mut NrosRmwSession) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn drive_io(_: *mut NrosRmwSession, _: i32) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn create_publisher(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::rmw_publisher_options_t,
    out: *mut NrosRmwPublisher,
) -> NrosRmwRet {
    unsafe {
        (*out).backend_data = 0x6110_0002usize as *mut c_void;
        (*out).can_loan_messages = false;
    }
    NROS_RMW_RET_OK
}
unsafe extern "C" fn destroy_publisher(_: *mut NrosRmwPublisher) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn publish_raw(
    _: *const NrosRmwPublisher,
    _: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_csub(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    options: *const nros_rmw_cffi::rmw_subscription_options_t,
    out: *mut NrosRmwSubscription,
) -> NrosRmwRet {
    // A backend that does not verify companion frames MUST refuse a companion
    // subscription (`rmw_entity.h`), unless this one is told it can.
    let companion = unsafe { options.as_ref() }.is_some_and(|o| o.e2e_companion != 0);
    CREATES.lock().unwrap().push(companion);
    if companion && !VERIFIES.load(Ordering::SeqCst) {
        return NROS_RMW_RET_UNSUPPORTED;
    }
    unsafe {
        (*out).backend_data = 0x1495_0003usize as *mut c_void;
        (*out).can_loan_messages = false;
    }
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_dsub(_: *mut NrosRmwSubscription) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn noop_recv(
    _: *const NrosRmwSubscription,
    span: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    taken: *mut bool,
) -> NrosRmwRet {
    unsafe { deliver(span, taken) }
}

/// The next queued message, as the backend takes it from the wire.
unsafe fn deliver(
    span: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    taken: *mut bool,
) -> NrosRmwRet {
    let Some(msg) = WIRE.lock().unwrap().pop_front() else {
        unsafe { *taken = false };
        return NROS_RMW_RET_OK;
    };
    unsafe {
        assert!(
            msg.len() <= (*span).capacity,
            "the take buffer holds the frame"
        );
        core::ptr::copy_nonoverlapping(msg.as_ptr(), (*span).data, msg.len());
        (*span).len = msg.len();
        *taken = true;
    }
    NROS_RMW_RET_OK
}

unsafe extern "C" fn take_with_info(
    sub: *const NrosRmwSubscription,
    span: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    taken: *mut bool,
    info: *mut nros_rmw_cffi::generated::rmw_message_info_t,
) -> NrosRmwRet {
    unsafe {
        (*info).source_timestamp = 0;
        (*info).received_timestamp = 0;
        (*info).publication_sequence_number = u64::MAX;
        (*info).reception_sequence_number = u64::MAX;
        (*info).publisher_gid.data = WRITER_GID;
        (*info).from_intra_process = false;
        noop_recv(sub, span, taken)
    }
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

const BASE: NrosRmwVtable = NrosRmwVtable {
    create_session: Some(open),
    readiness_source: Some(notify_readiness),
    publish_on_demand: None,
    destroy_session: Some(close),
    drive_io: Some(drive_io),
    create_publisher: Some(create_publisher),
    destroy_publisher: Some(destroy_publisher),
    publish: Some(publish_raw),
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
    ..EMPTY_VTABLE
};

static VTABLE: NrosRmwVtable = NrosRmwVtable {
    take_with_info: Some(take_with_info),
    ..BASE
};

fn config(node_name: &'static str) -> RmwConfig<'static> {
    RmwConfig {
        mode: SessionMode::Client,
        locator: "tcp/127.0.0.1:7447",
        domain_id: 0,
        node_name,
        namespace: "",
        properties: &[],
    }
}

fn companion_topic(topic: &str) -> String {
    format!("{TOPIC_PREFIX}{topic}")
}

/// One valid frame; then one corrupted in transit, one for another
/// interface, a message that is no companion frame at all, and one whose
/// declared length lies; then one valid frame after a loss. The messages come
/// out in order, every refusal comes out at exactly its frame, and the hook
/// hears each frame that is not valid once, in arrival order, against the
/// original topic.
#[test]
fn a_refusing_backend_gets_its_companion_frames_verified_here() {
    let _serial = common::serial();
    VERIFIES.store(false, Ordering::SeqCst);
    CREATES.lock().unwrap().clear();
    FAULTS.lock().unwrap().clear();
    set_fault_hook(Some(record));
    assert_eq!(
        unsafe { nros_rmw_cffi_register_named(c"shim_refusing".as_ptr(), &VTABLE) },
        NROS_RMW_RET_OK,
    );
    let mut session = CffiRmw::open_with_rmw("shim_refusing", &config("shim_node")).expect("open");
    let topic = "/shim/trajectory";
    let companion = companion_topic(topic);
    let mut sub = session
        .create_subscription(
            &TopicInfo::new(&companion, COMPANION_TYPE, "TypeHashNotSupported")
                .with_rx_buffer_hint(receive_bytes(64))
                .with_companion_data_id(DATA_ID),
            QoSProfile::default(),
        )
        .expect("a refusing backend still serves the companion subscription");
    assert_eq!(
        *CREATES.lock().unwrap(),
        [true, false],
        "asked once as a companion subscription, then opened as an ordinary one"
    );
    assert!(
        !sub.supports_process_in_place(),
        "a frame unwrapped here is never handed out in place"
    );

    let mut corrupt = frame(DATA_ID, 1, &payload(2));
    *corrupt.last_mut().unwrap() ^= 0xFF;
    let mut lying = frame(DATA_ID, 1, &payload(5));
    lying.truncate(lying.len() - 2);
    {
        let mut wire = WIRE.lock().unwrap();
        wire.clear();
        wire.push_back(uint8_multi_array(&frame(DATA_ID, 0, &payload(1))));
        wire.push_back(uint8_multi_array(&corrupt));
        wire.push_back(uint8_multi_array(&frame(DATA_ID + 1, 1, &payload(3))));
        wire.push_back(vec![0x00, 0x01, 0x00, 0x00, 0x2a]);
        wire.push_back(uint8_multi_array(&lying));
        // Counter 3: frames 1 and 2 never arrived.
        wire.push_back(uint8_multi_array(&frame(DATA_ID, 3, &payload(4))));
    }

    let mut buf = [0u8; 256];
    let mut seen = Vec::new();
    while let Some(t) = sub.take_validated_event(&mut buf).expect("take") {
        seen.push(match t {
            ValidatedTake::Message { len, status } => {
                assert_eq!(len, payload(0).len(), "the message, without the frame");
                assert_eq!(status.crc_valid, Some(true));
                format!("message {} lost {}", buf[4], status.gap)
            }
            ValidatedTake::Refused(fault) => format!("refused {fault:?}"),
        });
    }
    let short_len = 5;
    assert_eq!(
        seen,
        [
            "message 1 lost 0".to_string(),
            format!("refused {:?}", FrameFault::CrcMismatch),
            format!(
                "refused {:?}",
                FrameFault::WrongDataId {
                    carried: DATA_ID + 1,
                    expected: DATA_ID
                }
            ),
            format!(
                "refused {:?}",
                FrameFault::ShortHeader {
                    received: short_len
                }
            ),
            format!("refused {:?}", lying_fault(&lying)),
            "message 4 lost 2".to_string(),
        ],
        "each frame's verdict at exactly its place in the stream"
    );
    let faults: Vec<_> = FAULTS
        .lock()
        .unwrap()
        .iter()
        .map(|(t, id, v)| {
            assert_eq!(
                (t.as_str(), *id),
                (topic, DATA_ID),
                "the original topic and Data ID"
            );
            *v
        })
        .collect();
    assert_eq!(faults.len(), 5, "four refusals and one loss: {faults:?}");
    assert!(matches!(
        faults[0],
        Verdict::Refused(FrameFault::CrcMismatch)
    ));
    assert!(matches!(
        faults[1],
        Verdict::Refused(FrameFault::WrongDataId { .. })
    ));
    assert!(matches!(
        faults[2],
        Verdict::Refused(FrameFault::ShortHeader { .. })
    ));
    assert!(matches!(faults[3], Verdict::Refused(_)));
    assert!(
        matches!(faults[4], Verdict::Judged(j) if j.lost == 2 && !j.withheld),
        "{:?}",
        faults[4]
    );
    set_fault_hook(None);
}

/// What the verifier says about a frame whose payload was cut short of the
/// length its header declares.
fn lying_fault(frame: &[u8]) -> FrameFault {
    match nros_rmw::companion::parse(frame) {
        Err(f) => f,
        Ok(_) => panic!("a cut frame parsed"),
    }
}

/// The plain takes see only the messages: `take_serialized` and
/// `take_serialized_with_info` skip every refused frame and hand back the
/// original message, with the backend's metadata.
#[test]
fn the_plain_takes_unwrap_and_skip_refused_frames() {
    let _serial = common::serial();
    VERIFIES.store(false, Ordering::SeqCst);
    assert_eq!(
        unsafe { nros_rmw_cffi_register_named(c"shim_plain".as_ptr(), &VTABLE) },
        NROS_RMW_RET_OK,
    );
    let mut session = CffiRmw::open_with_rmw("shim_plain", &config("shim_plain_node")).unwrap();
    let companion = companion_topic("/shim/plain");
    let mut sub = session
        .create_subscription(
            &TopicInfo::new(&companion, COMPANION_TYPE, "TypeHashNotSupported")
                .with_rx_buffer_hint(receive_bytes(64))
                .with_companion_data_id(DATA_ID),
            QoSProfile::default(),
        )
        .unwrap();
    let mut corrupt = frame(DATA_ID, 1, &payload(2));
    *corrupt.last_mut().unwrap() ^= 0xFF;
    {
        let mut wire = WIRE.lock().unwrap();
        wire.clear();
        wire.push_back(uint8_multi_array(&frame(DATA_ID, 0, &payload(1))));
        wire.push_back(uint8_multi_array(&corrupt));
        wire.push_back(uint8_multi_array(&frame(DATA_ID, 1, &payload(3))));
    }
    let mut buf = [0u8; 256];
    let n = sub
        .take_serialized(&mut buf)
        .unwrap()
        .expect("the first message");
    assert_eq!(&buf[..n], payload(1).as_slice());
    let (n, info) = sub
        .take_serialized_with_info(&mut buf)
        .unwrap()
        .expect("the corrupt frame skipped, the third message taken");
    assert_eq!(&buf[..n], payload(3).as_slice());
    assert_eq!(
        info.expect("the backend's metadata").publisher_gid(),
        &WRITER_GID
    );
    assert!(sub.take_serialized(&mut buf).unwrap().is_none());
}

/// A backend that verifies companion frames itself is left to: the layer
/// installs nothing, and the backend's messages pass through untouched. An
/// ordinary subscription a backend refuses is refused, never retried.
#[test]
fn a_verifying_backend_and_an_ordinary_subscription_are_left_alone() {
    let _serial = common::serial();
    VERIFIES.store(true, Ordering::SeqCst);
    CREATES.lock().unwrap().clear();
    assert_eq!(
        unsafe { nros_rmw_cffi_register_named(c"shim_verifying".as_ptr(), &VTABLE) },
        NROS_RMW_RET_OK,
    );
    let mut session =
        CffiRmw::open_with_rmw("shim_verifying", &config("shim_verifying_node")).unwrap();
    let companion = companion_topic("/shim/native");
    let mut sub = session
        .create_subscription(
            &TopicInfo::new(&companion, COMPANION_TYPE, "TypeHashNotSupported")
                .with_companion_data_id(DATA_ID),
            QoSProfile::default(),
        )
        .unwrap();
    assert_eq!(*CREATES.lock().unwrap(), [true], "one create, accepted");
    // The backend says it verified this; it is handed on as it came.
    WIRE.lock().unwrap().push_back(payload(7));
    let mut buf = [0u8; 64];
    let n = sub.take_serialized(&mut buf).unwrap().unwrap();
    assert_eq!(&buf[..n], payload(7).as_slice());
    VERIFIES.store(false, Ordering::SeqCst);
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
