//! A contracted image whose backend cannot carry `/diagnostics`' type still
//! registers its primary node.
//!
//! The contract reporter's publisher opens when the primary node registers,
//! and a failed open fails that registration. A Cyclone DDS image with no
//! descriptor linked for `diagnostic_msgs/msg/DiagnosticArray` answers that
//! open `Unsupported`, so every such image whose contract has a rate or age
//! rule stopped at setup. This drives the REAL arming path
//! (`nros::contract::arm_reporter`) over a stub backend that answers the
//! publisher exactly as Cyclone does, and asserts the node registers, no
//! reporter is armed, and one log line names the topic, the type and the
//! remedy.
//!
//! Run: `cargo nextest run -p nros-tests --features trigger-test --test contract_reporter_unsupported_type`.

#![cfg(all(feature = "trigger-test", unix))]

// The POSIX platform port is force-linked by `nros_tests`'s own `lib.rs`.
use nros_tests as _;

use std::sync::Mutex;

use nros_node::executor::*;
use nros_rmw_cffi::{
    EMPTY_VTABLE, NROS_RMW_READINESS_NOTIFY, NROS_RMW_RET_OK, NROS_RMW_RET_UNSUPPORTED,
    NrosRmwClient, NrosRmwNode, NrosRmwPublisher, NrosRmwQos, NrosRmwRet, NrosRmwService,
    NrosRmwSession, NrosRmwSessionOptions, NrosRmwSubscription, NrosRmwVtable,
    nros_rmw_cffi_register_named, rmw_session_t,
};

unsafe extern "C" fn stub_open(
    _: *const core::ffi::c_char,
    _: u8,
    _: u32,
    _: *const core::ffi::c_char,
    _: *const NrosRmwSessionOptions,
    out: *mut NrosRmwSession,
) -> NrosRmwRet {
    unsafe { (*out).backend_data = std::ptr::dangling_mut::<core::ffi::c_void>() };
    NROS_RMW_RET_OK
}

unsafe extern "C" fn stub_close(_: *mut NrosRmwSession) -> NrosRmwRet {
    NROS_RMW_RET_OK
}

unsafe extern "C" fn stub_drive_io(_: *mut NrosRmwSession, _: i32) -> NrosRmwRet {
    NROS_RMW_RET_OK
}

/// What Cyclone answers for a type it has no descriptor for: `/diagnostics`
/// is refused, every other publisher (the ones the image itself opens) is
/// created.
unsafe extern "C" fn stub_create_publisher(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    topic: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::rmw_publisher_options_t,
    _: *mut NrosRmwPublisher,
) -> NrosRmwRet {
    // SAFETY: the shim hands a NUL-terminated topic name.
    let topic = unsafe { core::ffi::CStr::from_ptr(topic) }.to_string_lossy();
    if topic.ends_with(nros::contract::DIAG_TOPIC) {
        NROS_RMW_RET_UNSUPPORTED
    } else {
        NROS_RMW_RET_OK
    }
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
    _: *mut NrosRmwSubscription,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_destroy_subscription(_: *mut NrosRmwSubscription) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_take(
    _: *const NrosRmwSubscription,
    _: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    taken: *mut bool,
) -> NrosRmwRet {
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

unsafe extern "C" fn stub_readiness(
    _: *const rmw_session_t,
    out_kind: *mut u8,
    out_handle: *mut i32,
) -> NrosRmwRet {
    unsafe {
        *out_kind = NROS_RMW_READINESS_NOTIFY as u8;
        *out_handle = -1;
    }
    NROS_RMW_RET_OK
}

unsafe extern "C" fn stub_set_wake_callback(
    _: *mut NrosRmwSession,
    _: Option<unsafe extern "C" fn(*mut core::ffi::c_void)>,
    _: *mut core::ffi::c_void,
) -> NrosRmwRet {
    NROS_RMW_RET_OK
}

static VTABLE: NrosRmwVtable = NrosRmwVtable {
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
    readiness_source: Some(stub_readiness),
    set_wake_callback: Some(stub_set_wake_callback),
    ..EMPTY_VTABLE
};

const STUB: &str = "diag_unsupported_stub";

/// Every log line, so the test can find the reporter's.
struct Capture(Mutex<Vec<String>>);
impl nros_log::LogSink for Capture {
    fn log(&self, record: &nros_log::Record<'_>) {
        self.0.lock().unwrap().push(record.message.to_string());
    }
}
static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));

#[test]
fn a_contracted_image_whose_backend_cannot_carry_diagnostics_registers_its_node() {
    assert!(nros_log::add_sink(&CAPTURE), "install the capturing sink");
    let c_name = format!("{STUB}\0");
    // SAFETY: a NUL-terminated name and a vtable that lives for the process.
    let ret = unsafe { nros_rmw_cffi_register_named(c_name.as_ptr().cast(), &VTABLE) };
    assert_eq!(ret, NROS_RMW_RET_OK, "register the stub backend");
    let config = ExecutorConfig::new("stub/0")
        .node_name("contracted")
        .rmw(STUB);
    let mut executor = Executor::open(&config).expect("Executor::open over the stub");

    // Armed before any node exists, as every generated entry arms it.
    let slot: &'static mut Option<nros::contract::DiagSink> = Box::leak(Box::new(None));
    // SAFETY: `slot` is leaked, so it never moves and outlives the executor.
    let armed = unsafe { nros::contract::arm_reporter(&mut executor, 0, slot) };
    assert!(armed, "the open waits for the primary node");

    executor
        .node_builder("talker")
        .build()
        .expect("the primary node registers although /diagnostics cannot be opened");
    assert!(
        slot.is_none(),
        "no reporter: the backend cannot carry its type"
    );

    let lines = CAPTURE.0.lock().unwrap();
    let line = lines
        .iter()
        .find(|l| l.contains(nros::contract::DIAG_TOPIC))
        .unwrap_or_else(|| panic!("no log line names /diagnostics; saw {lines:#?}"));
    assert!(
        line.contains("diagnostic_msgs/msg/DiagnosticArray"),
        "names the type: {line}"
    );
    assert!(
        line.contains("diagnostic_msgs type linked"),
        "names the remedy: {line}"
    );
    assert!(
        line.contains("violations stay in the log only"),
        "says what the image keeps: {line}"
    );
}
