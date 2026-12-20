//! phase-521 W3 (RFC-0113 D3/D4) — a tier parks on its session's WAITABLE
//! handle and is woken by data arriving, with no wake callback installed.
//!
//! The backend is a stub registered under its own name. Its readiness is one
//! end of a Unix socket pair (`ReadinessSource::Waitable`), its
//! `set_wake_callback` slot is NULL, and its `drive_io` records the timeout it
//! was asked to block for and drains the socket. A writer thread puts a byte
//! on the other end partway through a long `spin_once`.
//!
//! What is asserted:
//!
//! 1. The spin returns after the write and long before its budget: the park
//!    ended on the handle, which only the platform's multiplexed park can
//!    see (nothing signals the executor's wake object).
//! 2. `drive_io` was only ever asked for a NON-blocking drive: the tier never
//!    waited inside the transport (RFC-0113 D2.6).
//! 3. (phase-521 W6, RFC-0113 D5) The same stub reporting no readiness form is
//!    refused at open, with its wake slot filled or not. The spin's lower
//!    bound in (1) is what keeps (2) from passing vacuously: the tier did
//!    wait, and not in the transport.
//!
//! phase-521 W4 adds a second stub that DOES fill `set_wake_callback`, the
//! shape XRCE has: the slot is always there, but only a transport whose stack
//! takes a receive notification (lwIP, NetX) ever calls it.
//!
//! 4. Reporting NOTIFY, a call of the installed callback (what the stack's
//!    receive notification does) ends the park, and the drive is still
//!    non-blocking.
//!
//! Run: `cargo nextest run -p nros-tests --features trigger-test --test readiness_park`.

#![cfg(all(feature = "trigger-test", unix))]

// The POSIX platform port (the wake object and its handle park) is force-linked
// by `nros_tests`'s own `lib.rs`; `as _` keeps that reference without a name.
use nros_tests as _;

use std::{
    io::Write,
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::{
        Mutex,
        atomic::{AtomicI32, AtomicU8, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use nros_node::executor::*;
use nros_rmw_cffi::{
    EMPTY_VTABLE, NROS_RMW_READINESS_NONE, NROS_RMW_READINESS_NOTIFY, NROS_RMW_READINESS_WAITABLE,
    NROS_RMW_RET_OK, NROS_RMW_RET_UNSUPPORTED, NrosRmwClient, NrosRmwNode, NrosRmwPublisher,
    NrosRmwQos, NrosRmwRet, NrosRmwService, NrosRmwSession, NrosRmwSessionOptions,
    NrosRmwSubscription, NrosRmwVtable, nros_rmw_cffi_register_named, rmw_session_t,
};

/// When the writer puts its byte on the socket, after the spin entered.
const WRITE_AFTER: Duration = Duration::from_millis(100);
/// The spin's budget: far longer than `WRITE_AFTER`, so returning near the
/// write cannot be the budget running out.
const BUDGET: Duration = Duration::from_secs(3);

/// The read end the stub reports as its readiness handle.
static READ_FD: AtomicI32 = AtomicI32::new(-1);
/// The kind `readiness_source` answers, so one stub serves both cases.
static KIND: AtomicU8 = AtomicU8::new(NROS_RMW_READINESS_WAITABLE as u8);
/// The largest timeout `drive_io` was asked to block for.
static MAX_DRIVE_MS: AtomicI32 = AtomicI32::new(-1);
/// Bytes the drives have read off the socket.
static DRAINED: AtomicUsize = AtomicUsize::new(0);
/// A byte that carries a message for an entity nothing registered a waker for
/// (one its program polls); every other byte is link traffic.
const MESSAGE: u8 = b'm';
/// A byte of link traffic with nothing in it for anybody.
const LINK_TRAFFIC: u8 = b'k';
/// What the process's stop query answers.
static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The wake callback the runtime installed on the notify stub (0 = none), and
/// its context, as a backend stores them.
static WAKE_CB: AtomicUsize = AtomicUsize::new(0);
static WAKE_CTX: AtomicUsize = AtomicUsize::new(0);
/// The link callback the runtime installed (0 = none); its context is the
/// wake callback's.
static LINK_CB: AtomicUsize = AtomicUsize::new(0);
/// The tests share the statics above; run them one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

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

// The entity slots the registry requires (issue 0332). Nothing here creates an
// entity; each refuses, as `nros-rmw-cffi`'s `ping_session` stubs do.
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
    _: *mut NrosRmwClient,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_destroy_client(_: *mut NrosRmwClient) -> NrosRmwRet {
    NROS_RMW_RET_OK
}

/// Record the requested timeout, block for it when asked to (the
/// receive-blocking shape), and drain whatever arrived.
unsafe extern "C" fn stub_drive_io(_: *mut NrosRmwSession, timeout_ms: i32) -> NrosRmwRet {
    MAX_DRIVE_MS.fetch_max(timeout_ms, Ordering::SeqCst);
    if timeout_ms > 0 {
        std::thread::sleep(Duration::from_millis(timeout_ms as u64));
    }
    let fd = READ_FD.load(Ordering::SeqCst);
    let mut buf = [0u8; 64];
    let mut delivered = false;
    loop {
        // SAFETY: `fd` is the non-blocking read end the test owns for its run.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
        DRAINED.fetch_add(n as usize, Ordering::SeqCst);
        delivered |= buf[..n as usize].contains(&MESSAGE);
    }
    if delivered {
        fire_installed_wake_callback();
    }
    NROS_RMW_RET_OK
}

unsafe extern "C" fn stub_readiness(
    _: *const rmw_session_t,
    out_kind: *mut u8,
    out_handle: *mut i32,
) -> NrosRmwRet {
    unsafe {
        *out_kind = KIND.load(Ordering::SeqCst);
        *out_handle = READ_FD.load(Ordering::SeqCst);
    }
    NROS_RMW_RET_OK
}

unsafe extern "C" fn stub_set_wake_callback(
    _: *mut NrosRmwSession,
    cb: Option<unsafe extern "C" fn(*mut core::ffi::c_void)>,
    ctx: *mut core::ffi::c_void,
) -> NrosRmwRet {
    WAKE_CB.store(cb.map_or(0, |f| f as usize), Ordering::SeqCst);
    WAKE_CTX.store(ctx as usize, Ordering::SeqCst);
    NROS_RMW_RET_OK
}

unsafe extern "C" fn stub_set_link_callback(
    _: *mut NrosRmwSession,
    cb: Option<unsafe extern "C" fn(*mut core::ffi::c_void)>,
    _: *mut core::ffi::c_void,
) -> NrosRmwRet {
    LINK_CB.store(cb.map_or(0, |f| f as usize), Ordering::SeqCst);
    NROS_RMW_RET_OK
}

/// What a network stack's receive notification does: call the installed
/// callback with its context, from the stack's own thread.
fn fire_installed_wake_callback() {
    fire(&WAKE_CB);
}

/// Call the installed callback `slot` holds with the runtime's context.
fn fire(slot: &AtomicUsize) {
    let cb = slot.load(Ordering::SeqCst);
    assert_ne!(
        cb, 0,
        "the runtime installed no wake callback on the notify stub"
    );
    // SAFETY: the value was stored from an `Option<unsafe extern "C" fn>` by
    // `stub_set_wake_callback`, and the executor is alive (it clears the
    // callback on drop, after this test's spin).
    let cb: unsafe extern "C" fn(*mut core::ffi::c_void) = unsafe { std::mem::transmute(cb) };
    unsafe { cb(WAKE_CTX.load(Ordering::SeqCst) as *mut core::ffi::c_void) };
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
    publish_on_demand: None,
    // No `set_wake_callback`: nothing but the handle can end the park.
    ..EMPTY_VTABLE
};

/// The XRCE shape: the same stub with the wake slot filled.
static VTABLE_WITH_WAKE_SLOT: NrosRmwVtable = NrosRmwVtable {
    set_wake_callback: Some(stub_set_wake_callback),
    ..VTABLE
};

/// And a backend that tells link traffic from a message.
static VTABLE_WITH_LINK_SLOT: NrosRmwVtable = NrosRmwVtable {
    set_link_callback: Some(stub_set_link_callback),
    ..VTABLE_WITH_WAKE_SLOT
};

const STUB: &str = "readiness_park_stub";
const STUB_WITH_WAKE_SLOT: &str = "readiness_park_stub_wake_slot";
const STUB_WITH_LINK_SLOT: &str = "readiness_park_stub_link_slot";

fn try_open(name: &str, vtable: &'static NrosRmwVtable) -> Result<Executor<'static>, NodeError> {
    let c_name = format!("{name}\0");
    // SAFETY: a NUL-terminated name and a vtable that lives for the process.
    let ret = unsafe { nros_rmw_cffi_register_named(c_name.as_ptr().cast(), vtable) };
    assert_eq!(ret, NROS_RMW_RET_OK, "register the stub backend");
    let config = ExecutorConfig::new("stub/0")
        .node_name("readiness_park")
        .rmw(name);
    Executor::open(&config)
}

fn open(name: &str, vtable: &'static NrosRmwVtable) -> Executor<'static> {
    try_open(name, vtable).expect("Executor::open over the stub")
}

/// One spin of `BUDGET`, with a byte written to the socket `WRITE_AFTER` in.
fn spin_across_a_write(kind: i32) -> (Duration, i32) {
    spin_across_an_arrival(kind, STUB, &VTABLE, false)
}

/// One spin of `BUDGET`, with an arrival `WRITE_AFTER` in: a byte on the
/// socket and, when `notify`, the installed wake callback called as a stack's
/// receive notification would.
fn spin_across_an_arrival(
    kind: i32,
    name: &str,
    vtable: &'static NrosRmwVtable,
    notify: bool,
) -> (Duration, i32) {
    let (rx, mut tx) = UnixStream::pair().expect("socketpair");
    rx.set_nonblocking(true).expect("non-blocking read end");
    READ_FD.store(rx.as_raw_fd(), Ordering::SeqCst);
    KIND.store(kind as u8, Ordering::SeqCst);

    let mut executor = open(name, vtable);
    // Settle: the first spins register nothing, but let the executor reach its
    // steady state before the measured one.
    executor.spin_once(Duration::ZERO);
    MAX_DRIVE_MS.store(-1, Ordering::SeqCst);

    // Read the clock BEFORE the writer exists (issue 2588). Its sleep starts
    // when the thread does, so a `start` taken after the spawn is up to the
    // spawn's cost late, and `elapsed >= WRITE_AFTER` failed by 83 µs.
    let start = Instant::now();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(WRITE_AFTER);
        tx.write_all(&[1]).expect("write");
        if notify {
            fire_installed_wake_callback();
        }
        tx
    });
    executor.spin_once(BUDGET);
    let elapsed = start.elapsed();
    let _tx = writer.join().expect("writer");
    let max_drive = MAX_DRIVE_MS.load(Ordering::SeqCst);
    drop(executor);
    READ_FD.store(-1, Ordering::SeqCst);
    (elapsed, max_drive)
}

/// Messages published on the loopback stub and not yet taken.
static LOOPBACK: AtomicUsize = AtomicUsize::new(0);
/// The subscription's new-message callback (0 = none) and its user data.
static ON_MESSAGE: AtomicUsize = AtomicUsize::new(0);
static ON_MESSAGE_USER: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn loopback_qos(_: *const NrosRmwSession, mask: *mut u32) -> NrosRmwRet {
    unsafe { *mask = u32::MAX };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn loopback_create_publisher(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::rmw_publisher_options_t,
    out: *mut NrosRmwPublisher,
) -> NrosRmwRet {
    unsafe { (*out).backend_data = std::ptr::dangling_mut::<core::ffi::c_void>() };
    NROS_RMW_RET_OK
}
/// Same-session loopback: the message is takeable at once, and its arrival is
/// announced on the subscription, as zenoh's local subscriber does.
unsafe extern "C" fn loopback_publish(
    _: *const NrosRmwPublisher,
    _: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    LOOPBACK.fetch_add(1, Ordering::SeqCst);
    let cb = ON_MESSAGE.load(Ordering::SeqCst);
    if cb != 0 {
        // SAFETY: stored from an `rmw_event_callback_t`; the executor that
        // owns its user data is alive while it publishes.
        let cb: unsafe extern "C" fn(*const core::ffi::c_void, usize) =
            unsafe { std::mem::transmute(cb) };
        unsafe { cb(ON_MESSAGE_USER.load(Ordering::SeqCst) as *const _, 1) };
    }
    NROS_RMW_RET_OK
}
unsafe extern "C" fn loopback_create_subscription(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::rmw_subscription_options_t,
    out: *mut NrosRmwSubscription,
) -> NrosRmwRet {
    unsafe { (*out).backend_data = std::ptr::dangling_mut::<core::ffi::c_void>() };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn loopback_has_data(_: *mut NrosRmwSubscription, out: *mut bool) -> NrosRmwRet {
    unsafe { *out = LOOPBACK.load(Ordering::SeqCst) > 0 };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn loopback_take(
    _: *const NrosRmwSubscription,
    out: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    taken: *mut bool,
) -> NrosRmwRet {
    let held = LOOPBACK.load(Ordering::SeqCst);
    unsafe { *taken = held > 0 };
    if held > 0 {
        LOOPBACK.store(held - 1, Ordering::SeqCst);
        unsafe {
            std::ptr::copy_nonoverlapping([0u8, 1, 0, 0].as_ptr(), (*out).data, 4);
            (*out).len = 4;
        }
    }
    NROS_RMW_RET_OK
}
unsafe extern "C" fn loopback_on_message(
    _: *mut NrosRmwSubscription,
    cb: nros_rmw_cffi::generated::rmw_event_callback_t,
    user: *const core::ffi::c_void,
) -> NrosRmwRet {
    ON_MESSAGE_USER.store(user as usize, Ordering::SeqCst);
    ON_MESSAGE.store(cb.map_or(0, |f| f as usize), Ordering::SeqCst);
    NROS_RMW_RET_OK
}

/// A backend whose publish reaches its own session's subscription at once.
static VTABLE_LOOPBACK: NrosRmwVtable = NrosRmwVtable {
    supported_qos_policies: Some(loopback_qos),
    create_publisher: Some(loopback_create_publisher),
    publish: Some(loopback_publish),
    create_subscription: Some(loopback_create_subscription),
    has_data: Some(loopback_has_data),
    take: Some(loopback_take),
    subscription_set_on_new_message_callback: Some(loopback_on_message),
    ..VTABLE_WITH_WAKE_SLOT
};

// GitHub #6866.
/// Two timers of one period, as two nodes launched A then B: A's timer
/// publishes, and node B has a subscription to it and a timer. In the pass
/// where both timers are due, B's subscription takes A's message before B's
/// timer runs, so B's timer reads data of this pass, not of the last one.
///
/// Every pass of this executor holds a subscription with no data at its start,
/// which is the case that fired the timers in a separate sweep: in slot order,
/// with nothing published meanwhile joining the pass.
#[test]
fn a_message_published_by_an_earlier_timer_is_taken_before_a_later_timer() {
    use std::sync::Arc;
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    KIND.store(NROS_RMW_READINESS_NOTIFY as u8, Ordering::SeqCst);
    LOOPBACK.store(0, Ordering::SeqCst);
    ON_MESSAGE.store(0, Ordering::SeqCst);
    let mut exec = open("readiness_park_stub_loopback", &VTABLE_LOOPBACK);
    let log: Arc<Mutex<Vec<&str>>> = Arc::new(Mutex::new(Vec::new()));

    let a = exec.node_builder("a").build().expect("node a");
    let publisher = exec
        .node_mut(a)
        .create_publisher_raw("/a_to_b", "T", "H")
        .expect("publisher");
    let l = log.clone();
    exec.register_timer(nros_node::TimerDuration::from_millis(20), move || {
        l.lock().unwrap().push("a publishes");
        publisher
            .publish_serialized(&[0, 1, 0, 0])
            .expect("publish");
    })
    .expect("timer a");

    let b = exec.node_builder("b").build().expect("node b");
    let l = log.clone();
    exec.node_mut(b)
        .subscription("/a_to_b")
        .generic("T", "H")
        .qos(nros_node::QoSProfile::default())
        .rx_buffer::<64>()
        .build(move |_: &[u8]| l.lock().unwrap().push("b takes"))
        .expect("subscription b");
    let l = log.clone();
    exec.register_timer(nros_node::TimerDuration::from_millis(20), move || {
        l.lock().unwrap().push("b's timer")
    })
    .expect("timer b");
    assert_ne!(
        ON_MESSAGE.load(Ordering::SeqCst),
        0,
        "the executor armed no waker on the subscription"
    );

    let start = Instant::now();
    while log.lock().unwrap().len() < 6 && start.elapsed() < Duration::from_secs(2) {
        exec.spin_once(Duration::from_millis(50));
    }
    let log = log.lock().unwrap();
    assert_eq!(
        log[..6],
        [
            "a publishes",
            "b takes",
            "b's timer",
            "a publishes",
            "b takes",
            "b's timer"
        ],
        "{log:?}"
    );
}

// GitHub #7317.
/// The producer-consumer pair of the test above, registered in either order,
/// with or without a precedence set `[a's timer, b's timer]`. Returns the
/// first six callbacks run.
fn producer_consumer_log(consumer_first: bool, precedence: bool) -> Vec<&'static str> {
    use std::sync::Arc;
    KIND.store(NROS_RMW_READINESS_NOTIFY as u8, Ordering::SeqCst);
    LOOPBACK.store(0, Ordering::SeqCst);
    ON_MESSAGE.store(0, Ordering::SeqCst);
    let mut exec = open("readiness_park_stub_loopback", &VTABLE_LOOPBACK);
    let log: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));

    let register_producer = |exec: &mut Executor<'static>| {
        let a = exec.node_builder("a").build().expect("node a");
        let publisher = exec
            .node_mut(a)
            .create_publisher_raw("/a_to_b", "T", "H")
            .expect("publisher");
        let l = log.clone();
        exec.register_timer(nros_node::TimerDuration::from_millis(20), move || {
            l.lock().unwrap().push("a publishes");
            publisher
                .publish_serialized(&[0, 1, 0, 0])
                .expect("publish");
        })
        .expect("timer a")
    };
    let register_consumer = |exec: &mut Executor<'static>| {
        let b = exec.node_builder("b").build().expect("node b");
        let l = log.clone();
        exec.node_mut(b)
            .subscription("/a_to_b")
            .generic("T", "H")
            .qos(nros_node::QoSProfile::default())
            .rx_buffer::<64>()
            .build(move |_: &[u8]| l.lock().unwrap().push("b takes"))
            .expect("subscription b");
        let l = log.clone();
        exec.register_timer(nros_node::TimerDuration::from_millis(20), move || {
            l.lock().unwrap().push("b's timer")
        })
        .expect("timer b")
    };
    let (a_timer, b_timer) = if consumer_first {
        let b = register_consumer(&mut exec);
        (register_producer(&mut exec), b)
    } else {
        let a = register_producer(&mut exec);
        (a, register_consumer(&mut exec))
    };
    if precedence {
        exec.bind_precedence(&[a_timer, b_timer])
            .expect("bind the precedence set");
    }

    let start = Instant::now();
    while log.lock().unwrap().len() < 6 && start.elapsed() < Duration::from_secs(2) {
        exec.spin_once(Duration::from_millis(50));
    }
    let log = log.lock().unwrap();
    log.iter().take(6).copied().collect()
}

// GitHub #7317.
/// RFC-0155 D10 case 12's runtime premise (P-precedence) on one worker
/// thread: with the precedence set `[a's timer, b's timer]`, the producer's
/// timer runs before the consumer's in the pass where both are due, whichever
/// was registered first, so b's timer reads the sample published in the same
/// release, not the one from a period before.
#[test]
fn a_precedence_set_runs_the_producer_first_in_either_registration_order() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let fresh = [
        "a publishes",
        "b takes",
        "b's timer",
        "a publishes",
        "b takes",
        "b's timer",
    ];
    for consumer_first in [false, true] {
        let log = producer_consumer_log(consumer_first, true);
        assert_eq!(
            log, fresh,
            "consumer registered first: {consumer_first}: b's timer must read the sample a \
             published in the same release"
        );
    }
    // Negative control: the consumer registered first, with no set, runs its
    // timer first and reads the previous release's sample. This is what the
    // set changes, so the case above is not passing for another reason.
    let log = producer_consumer_log(true, false);
    assert_eq!(
        log.first(),
        Some(&"b's timer"),
        "with no precedence set, registration order should run b's timer first: {log:?}"
    );
}

// GitHub #7317.
/// A precedence set is refused, and binds nothing, where it could not be
/// honoured or has no single order: a callback listed twice, a handle naming
/// no live callback, or a trigger whose failure fires timers in a slot-order sweep.
#[test]
fn a_precedence_set_that_cannot_be_honoured_is_refused() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    KIND.store(NROS_RMW_READINESS_NOTIFY as u8, Ordering::SeqCst);
    // A handle to a third slot, which the executor below never fills.
    let gone = {
        let mut other = open(STUB_WITH_WAKE_SLOT, &VTABLE_WITH_WAKE_SLOT);
        let mut last = None;
        for _ in 0..3 {
            last = Some(
                other
                    .register_timer(nros_node::TimerDuration::from_millis(20), || {})
                    .expect("timer"),
            );
        }
        last.expect("three timers")
    };
    let mut exec = open(STUB_WITH_WAKE_SLOT, &VTABLE_WITH_WAKE_SLOT);
    let t1 = exec
        .register_timer(nros_node::TimerDuration::from_millis(20), || {})
        .expect("timer 1");
    let t2 = exec
        .register_timer(nros_node::TimerDuration::from_millis(20), || {})
        .expect("timer 2");

    assert_eq!(
        exec.bind_precedence(&[t1, t1]),
        Err(NodeError::InvalidSchedContextBinding),
        "a callback listed twice"
    );
    assert_eq!(
        exec.bind_precedence(&[t1, gone]),
        Err(NodeError::InvalidSchedContextBinding),
        "a handle naming no live callback"
    );
    exec.set_trigger(Trigger::All);
    assert_eq!(
        exec.bind_precedence(&[t1, t2]),
        Err(NodeError::InvalidSchedContextBinding),
        "Trigger::All sweeps timers in slot order when it fails"
    );
    // Control: the same set binds under the default trigger.
    exec.set_trigger(Trigger::Any);
    assert_eq!(exec.bind_precedence(&[t1, t2]), Ok(()));
}

#[test]
fn a_waitable_session_wakes_the_park_with_no_wake_callback() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (elapsed, max_drive) = spin_across_a_write(NROS_RMW_READINESS_WAITABLE);

    assert!(
        elapsed >= WRITE_AFTER,
        "the spin returned after {elapsed:?}, before the byte was written at {WRITE_AFTER:?}: \
         it did not wait at all, which is the busy loop RFC-0113 D2.1 forbids"
    );
    assert!(
        elapsed < WRITE_AFTER + Duration::from_millis(500),
        "the spin returned after {elapsed:?} for a byte written at {WRITE_AFTER:?}: the park \
         was not ended by the session's handle"
    );
    assert_eq!(
        max_drive, 0,
        "drive_io was asked to block for {max_drive} ms: a tier with a waitable session must \
         park on the handle and drain the transport non-blockingly (RFC-0113 D2.6)"
    );
}

/// phase-521 W6 (RFC-0113 D5) — a session that states no readiness form is
/// REFUSED at open, by name. It could only be drained by blocking inside its
/// own receive, which neither a deadline nor another session can end, so
/// nano-ros cannot keep its real-time wait promise over it. This replaced the
/// control that asserted the receive-blocking wait it used to get.
#[test]
fn a_session_with_no_readiness_form_is_refused_at_open() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    KIND.store(NROS_RMW_READINESS_NONE as u8, Ordering::SeqCst);
    for (name, vtable) in [
        (STUB, &VTABLE),
        (STUB_WITH_WAKE_SLOT, &VTABLE_WITH_WAKE_SLOT),
    ] {
        let Err(err) = try_open(name, vtable) else {
            panic!(
                "{name}: a session with no readiness form opened: RFC-0113 D5 refuses it at \
                 open, whatever slots its vtable fills"
            );
        };
        assert!(
            matches!(
                err,
                NodeError::Transport(nros_node::TransportError::Unsupported)
            ),
            "{name}: refused with {err:?}, expected Transport(Unsupported)"
        );
    }
    // Negative control: the same stub stating a form opens.
    KIND.store(NROS_RMW_READINESS_NOTIFY as u8, Ordering::SeqCst);
    assert!(
        try_open(STUB_WITH_WAKE_SLOT, &VTABLE_WITH_WAKE_SLOT).is_ok(),
        "the same stub stating NOTIFY must open"
    );
}

/// phase-521 W6 (RFC-0113 D2) — an entry asks the executor for its spin
/// budget. A session whose handle ends the park lets the entry park until its
/// next deadline. (A session with no readiness form no longer opens.)
#[test]
fn the_entry_budget_is_long_only_when_every_session_ends_the_park() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (rx, _tx) = UnixStream::pair().expect("socketpair");
    rx.set_nonblocking(true).expect("non-blocking read end");
    READ_FD.store(rx.as_raw_fd(), Ordering::SeqCst);

    KIND.store(NROS_RMW_READINESS_WAITABLE as u8, Ordering::SeqCst);
    let executor = open(STUB, &VTABLE);
    assert_eq!(executor.entry_spin_budget(), nros_node::ENTRY_IDLE_BUDGET);
    drop(executor);

    READ_FD.store(-1, Ordering::SeqCst);
}

/// phase-521 W6 — a component whose `tick` does work keeps the slice: a tick
/// runs once per spin, so a long park would slow the service reply it polls.
#[test]
fn a_ticking_component_keeps_the_entry_slice() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (rx, _tx) = UnixStream::pair().expect("socketpair");
    rx.set_nonblocking(true).expect("non-blocking read end");
    READ_FD.store(rx.as_raw_fd(), Ordering::SeqCst);
    KIND.store(NROS_RMW_READINESS_WAITABLE as u8, Ordering::SeqCst);

    unsafe extern "C" fn tick(_: *mut core::ffi::c_void, _: *mut core::ffi::c_void) {}
    unsafe extern "C" fn drop_state(_: *mut core::ffi::c_void) {}

    let mut executor = open(STUB, &VTABLE);
    // SAFETY: a null state the no-op tick and drop never read.
    unsafe {
        executor
            .enroll_component_ticking(core::ptr::null_mut(), tick, drop_state, false)
            .expect("enroll");
    }
    assert_eq!(
        executor.entry_spin_budget(),
        nros_node::ENTRY_IDLE_BUDGET,
        "a component with no tick must not hold the entry to the slice"
    );
    // SAFETY: as above.
    unsafe {
        executor
            .enroll_component_ticking(core::ptr::null_mut(), tick, drop_state, true)
            .expect("enroll");
    }
    assert_eq!(executor.entry_spin_budget(), nros_node::ENTRY_POLL_BUDGET);
    drop(executor);
    READ_FD.store(-1, Ordering::SeqCst);
}

/// phase-521 W6 — `cancel()` from another thread ends a park, not only a
/// backend wait. An entry parks until its next deadline now, so a cancel that
/// only raised a flag would wait out that park.
#[test]
fn cancel_from_another_thread_ends_a_long_park() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (rx, _tx) = UnixStream::pair().expect("socketpair");
    rx.set_nonblocking(true).expect("non-blocking read end");
    READ_FD.store(rx.as_raw_fd(), Ordering::SeqCst);
    KIND.store(NROS_RMW_READINESS_WAITABLE as u8, Ordering::SeqCst);

    let mut executor = open(STUB, &VTABLE);
    executor.spin_once(Duration::ZERO);
    struct SendPtr(*const Executor<'static>);
    // SAFETY: `cancel` is documented safe from another thread; the executor
    // outlives the canceller (joined below, before the drop).
    unsafe impl Send for SendPtr {}
    let ptr = SendPtr(&executor as *const _);
    let start = Instant::now();
    let canceller = std::thread::spawn(move || {
        let ptr = ptr;
        std::thread::sleep(Duration::from_millis(100));
        // SAFETY: see `SendPtr`.
        unsafe { &*ptr.0 }.cancel();
    });
    executor.spin_once(Duration::from_secs(5));
    let elapsed = start.elapsed();
    canceller.join().expect("canceller");
    assert!(
        elapsed >= Duration::from_millis(100),
        "the spin returned after {elapsed:?}, before the cancel at 100 ms"
    );
    assert!(
        elapsed < Duration::from_secs(1),
        "a cancel at 100 ms ended a 5 s park only after {elapsed:?}"
    );
    drop(executor);
    READ_FD.store(-1, Ordering::SeqCst);
}

#[test]
fn a_notify_session_wakes_the_park_from_its_wake_callback() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (elapsed, max_drive) = spin_across_an_arrival(
        NROS_RMW_READINESS_NOTIFY,
        STUB_WITH_WAKE_SLOT,
        &VTABLE_WITH_WAKE_SLOT,
        true,
    );

    assert!(
        elapsed >= WRITE_AFTER,
        "the spin returned after {elapsed:?}, before the arrival at {WRITE_AFTER:?}"
    );
    assert!(
        elapsed < WRITE_AFTER + Duration::from_millis(500),
        "the spin returned after {elapsed:?} for an arrival notified at {WRITE_AFTER:?}: the \
         wake callback did not end the park"
    );
    assert_eq!(
        max_drive, 0,
        "drive_io was asked to block for {max_drive} ms: a Notify session must be drained \
         non-blockingly once its callback has woken the tier (RFC-0113 D2.6)"
    );
}

/// The requests the service stub holds: how many, for the service whose name
/// ends so, and what the taken one says.
static REQUESTS: AtomicUsize = AtomicUsize::new(0);
static ASKED: Mutex<(&str, &[u8])> = Mutex::new(("", &[]));
/// The new-request callback registered on that service (0 = none), and its
/// user data.
static ON_REQUEST: AtomicUsize = AtomicUsize::new(0);
static ON_REQUEST_USER: AtomicUsize = AtomicUsize::new(0);
/// Replies sent.
static ANSWERED: AtomicUsize = AtomicUsize::new(0);

/// `backend_data` of the service in [`ASKED`], and of every other entity.
const THE_ASKED_SERVICE: usize = 16;
const ANY_OTHER: usize = 8;

unsafe extern "C" fn every_qos_policy(_: *const NrosRmwSession, mask: *mut u32) -> NrosRmwRet {
    unsafe { *mask = u32::MAX };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn publisher_create(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::rmw_publisher_options_t,
    out: *mut NrosRmwPublisher,
) -> NrosRmwRet {
    unsafe { (*out).backend_data = std::ptr::without_provenance_mut(ANY_OTHER) };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn publish_ok(
    _: *const NrosRmwPublisher,
    _: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn service_create(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_service_type_support_t,
    name: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    out: *mut NrosRmwService,
) -> NrosRmwRet {
    let name = unsafe { std::ffi::CStr::from_ptr(name) };
    let asked = name
        .to_bytes()
        .ends_with(ASKED.lock().unwrap().0.as_bytes());
    let tag = if asked { THE_ASKED_SERVICE } else { ANY_OTHER };
    unsafe { (*out).backend_data = std::ptr::without_provenance_mut(tag) };
    NROS_RMW_RET_OK
}
fn is_asked(service: *const NrosRmwService) -> bool {
    // SAFETY: the runtime passes its own live service struct.
    unsafe { (*service).backend_data }.addr() == THE_ASKED_SERVICE
}
unsafe extern "C" fn service_has_request(s: *mut NrosRmwService, out: *mut bool) -> NrosRmwRet {
    unsafe { *out = is_asked(s) && REQUESTS.load(Ordering::SeqCst) > 0 };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn service_take(
    s: *const NrosRmwService,
    request: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    sequence: *mut i64,
    taken: *mut bool,
) -> NrosRmwRet {
    let held = REQUESTS.load(Ordering::SeqCst);
    let some = is_asked(s) && held > 0;
    unsafe { *taken = some };
    if some {
        REQUESTS.store(held - 1, Ordering::SeqCst);
        let mut bytes = ASKED.lock().unwrap().1.to_vec();
        // Goals differ by their id, whose first byte this is.
        if let Some(b) = bytes.get_mut(4) {
            *b += if bytes_are_a_goal() { held as u8 } else { 0 };
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), (*request).data, bytes.len());
            (*request).len = bytes.len();
            *sequence = held as i64;
        }
    }
    NROS_RMW_RET_OK
}
static GOALS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn bytes_are_a_goal() -> bool {
    GOALS.load(Ordering::SeqCst)
}
unsafe extern "C" fn service_respond(
    _: *const NrosRmwService,
    _: i64,
    _: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    ANSWERED.fetch_add(1, Ordering::SeqCst);
    NROS_RMW_RET_OK
}
unsafe extern "C" fn service_on_request(
    s: *mut NrosRmwService,
    cb: nros_rmw_cffi::generated::rmw_event_callback_t,
    user: *const core::ffi::c_void,
) -> NrosRmwRet {
    if is_asked(s) {
        ON_REQUEST_USER.store(user as usize, Ordering::SeqCst);
        ON_REQUEST.store(cb.map_or(0, |f| f as usize), Ordering::SeqCst);
    }
    NROS_RMW_RET_OK
}

/// A backend with services that names the entity a request is for.
static VTABLE_WITH_SERVICES: NrosRmwVtable = NrosRmwVtable {
    supported_qos_policies: Some(every_qos_policy),
    create_publisher: Some(publisher_create),
    publish: Some(publish_ok),
    create_service: Some(service_create),
    has_request: Some(service_has_request),
    take_request: Some(service_take),
    send_response: Some(service_respond),
    service_set_on_new_request_callback: Some(service_on_request),
    ..VTABLE_WITH_WAKE_SLOT
};

/// Three requests arrive together on the service whose name ends in `service`,
/// which `register` creates. How long the executor takes to answer them all,
/// when each of its parks may last [`BUDGET`].
fn answer_a_burst(
    service: &'static str,
    request: &'static [u8],
    register: impl FnOnce(&mut Executor<'static>, NodeId),
) -> Duration {
    const BURST: usize = 3;
    KIND.store(NROS_RMW_READINESS_NOTIFY as u8, Ordering::SeqCst);
    *ASKED.lock().unwrap() = (service, request);
    ON_REQUEST.store(0, Ordering::SeqCst);
    REQUESTS.store(0, Ordering::SeqCst);
    let mut exec = open("readiness_park_stub_services", &VTABLE_WITH_SERVICES);
    let node = exec.node_builder("burst").build().expect("node");
    register(&mut exec, node);
    for _ in 0..3 {
        exec.spin_once(Duration::ZERO);
    }
    ANSWERED.store(0, Ordering::SeqCst);

    REQUESTS.store(BURST, Ordering::SeqCst);
    match ON_REQUEST.load(Ordering::SeqCst) {
        // No waker on the entity: the backend wakes the session.
        0 => fire_installed_wake_callback(),
        cb => {
            // SAFETY: stored from an `rmw_event_callback_t` by
            // `service_on_request`; the executor, which owns its context, is
            // alive.
            let cb: unsafe extern "C" fn(*const core::ffi::c_void, usize) =
                unsafe { std::mem::transmute(cb) };
            unsafe { cb(ON_REQUEST_USER.load(Ordering::SeqCst) as *const _, 1) };
        }
    }
    let start = Instant::now();
    for _ in 0..BURST {
        exec.spin_once(BUDGET);
    }
    let took = start.elapsed();
    assert_eq!(ANSWERED.load(Ordering::SeqCst), BURST, "{service}");
    took
}

// GitHub #6860.
/// A pass answers one request of a service. Requests that arrived together
/// are answered one pass after another: what a pass left behind does not wait
/// for the next wake, which on a quiet link is the whole park.
#[test]
fn a_burst_of_requests_is_answered_without_a_park_between() {
    unsafe extern "C" fn answer(
        _: *const u8,
        _: usize,
        _: *mut RawRequestId,
        reply: *mut u8,
        _: usize,
        reply_len: *mut usize,
        _: *mut core::ffi::c_void,
    ) -> bool {
        unsafe {
            std::ptr::copy_nonoverlapping([0u8, 1, 0, 0].as_ptr(), reply, 4);
            *reply_len = 4;
        }
        true
    }
    unsafe extern "C" fn accept(
        _: *const nros_core::GoalUuid,
        _: *const u8,
        _: usize,
        _: *mut core::ffi::c_void,
    ) -> nros_core::GoalResponse {
        nros_core::GoalResponse::AcceptAndExecute
    }
    unsafe extern "C" fn cancel(
        _: *const nros_core::GoalUuid,
        _: nros_core::GoalStatusCode,
        _: *mut core::ffi::c_void,
    ) -> nros_core::CancelResponse {
        nros_core::CancelResponse::Accept
    }
    // No `get_result` is sent here, so the unknown-goal reply is never asked for.
    unsafe fn default_response(
        _: *mut core::ffi::c_void,
        _: &mut [u8],
    ) -> Result<usize, nros_node::NodeError> {
        Ok(0)
    }
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());

    let service = answer_a_burst("/burst", &[0, 1, 0, 0], |exec, node| {
        exec.register_service_raw_with_request_id_sized::<64, 64>(
            Some(node),
            "/burst",
            "T",
            "H",
            nros_node::QoSProfile::services_default(),
            answer,
            core::ptr::null_mut(),
            None,
            None,
        )
        .expect("service");
    });
    GOALS.store(true, Ordering::SeqCst);
    let goals = answer_a_burst(
        "/send_goal",
        &[
            0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
        |exec, node| {
            exec.register_action_server_raw_sized::<64, 64, 64, 4>(RawActionServerSpec {
                node_id: Some(node),
                action_name: "/burst",
                type_name: "T",
                type_hash: "H",
                hashes: nros_rmw::ActionEndpointHashes::uniform("H"),
                qos: nros_node::QoSProfile::services_default(),
                goal_callback: accept,
                cancel_callback: cancel,
                accepted_callback: None,
                default_response,
                context: core::ptr::null_mut(),
            })
            .expect("action server");
        },
    );
    GOALS.store(false, Ordering::SeqCst);
    // `names`, an empty sequence.
    let parameters = answer_a_burst("/get_parameters", &[0, 1, 0, 0, 0, 0, 0, 0], |exec, _| {
        exec.register_parameter_services()
            .expect("parameter services");
    });
    let lifecycle = answer_a_burst("/get_state", &[0, 1, 0, 0], |exec, node| {
        exec.register_lifecycle_services_on(node)
            .expect("lifecycle services");
    });

    for (what, took) in [
        ("service requests", service),
        ("goals", goals),
        ("parameter requests", parameters),
        ("lifecycle requests", lifecycle),
    ] {
        assert!(
            took < Duration::from_secs(1),
            "three {what} took {took:?}: one a pass left behind waited out a park"
        );
    }
}

static LEVEL_WAKES: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

unsafe extern "C" fn level_wake(ctx: *mut core::ffi::c_void) {
    LEVEL_WAKES[ctx as usize].fetch_add(1, Ordering::SeqCst);
}

unsafe extern "C" fn level_wait(_: *mut core::ffi::c_void, _: u64) -> i32 {
    0
}

fn level_wakes() -> [usize; 2] {
    [0, 1].map(|i| LEVEL_WAKES[i].load(Ordering::SeqCst))
}

// GitHub #6832.
/// On an executor that levels share, a guard condition's trigger wakes the
/// level it was registered on and no other, and one registered while the
/// levels are parked wakes them once, to read their slots again.
#[test]
fn a_guard_condition_wakes_its_own_level_only() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the contexts are plain indices `level_wake` decodes.
    static WAITERS: [BandWaiter; 2] = unsafe {
        [
            BandWaiter::new(level_wake, level_wake, level_wait, core::ptr::null_mut()),
            BandWaiter::new(
                level_wake,
                level_wake,
                level_wait,
                core::ptr::without_provenance_mut(1),
            ),
        ]
    };
    KIND.store(NROS_RMW_READINESS_NOTIFY as u8, Ordering::SeqCst);
    let mut exec = open(STUB_WITH_WAKE_SLOT, &VTABLE_WITH_WAKE_SLOT);
    let mut workers =
        [0u8, 1].map(|l| BandWorker::new(l, Band::ALL).with_waiter(&WAITERS[l as usize]));
    assert!(exec.set_level(2));
    let mut guards = [0u8, 1].map(|level| {
        exec.set_registering_level(level);
        exec.register_guard_condition(|| {}).expect("a guard").1
    });
    for w in &workers {
        exec.attach_band_worker(w);
    }
    for w in &mut workers {
        // SAFETY: one thread, and no borrow of the executor is live.
        unsafe { Executor::spin_band_once(&mut exec, w, Duration::ZERO) };
    }
    let start = level_wakes();
    guards[1].trigger();
    assert_eq!(level_wakes(), [start[0], start[1] + 1], "level 1's alone");
    guards[0].trigger();
    assert_eq!(
        level_wakes(),
        [start[0] + 1, start[1] + 1],
        "level 0's alone"
    );

    exec.set_registering_level(1);
    guards[1] = exec
        .register_guard_condition(|| {})
        .expect("a late guard")
        .1;
    assert_eq!(
        level_wakes(),
        [start[0] + 2, start[1] + 2],
        "a late registration wakes every parked level once"
    );
    for w in &mut workers {
        // SAFETY: one thread, and no borrow of the executor is live.
        unsafe { Executor::spin_band_once(&mut exec, w, Duration::ZERO) };
    }
    let before = level_wakes();
    guards[1].trigger();
    assert_eq!(level_wakes(), [before[0], before[1] + 1]);
}

/// A level's wake object: a counting semaphore.
static LEVEL_SEM: (Mutex<u32>, std::sync::Condvar) = (Mutex::new(0), std::sync::Condvar::new());

unsafe extern "C" fn sem_post(_: *mut core::ffi::c_void) {
    *LEVEL_SEM.0.lock().unwrap() += 1;
    LEVEL_SEM.1.notify_all();
}

unsafe extern "C" fn level_sem_wait(_: *mut core::ffi::c_void, us: u64) -> i32 {
    let g = LEVEL_SEM.0.lock().unwrap();
    let (mut g, _) = LEVEL_SEM
        .1
        .wait_timeout_while(g, Duration::from_micros(us), |n| *n == 0)
        .unwrap();
    if *g == 0 {
        return 1;
    }
    *g -= 1;
    0
}

// GitHub #6832.
/// Link traffic wakes every parked level when nothing says which callback it
/// is for. A level with nothing to run parks again; only a runner that stops
/// its levels ends the park, and not only when it does so mid-park.
#[test]
fn a_parked_level_ignores_link_traffic_and_leaves_for_a_stop() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    KIND.store(NROS_RMW_READINESS_NOTIFY as u8, Ordering::SeqCst);
    // SAFETY: the functions use a static and ignore the context.
    static WAITER: BandWaiter =
        unsafe { BandWaiter::new(sem_post, sem_post, level_sem_wait, core::ptr::null_mut()) };
    let mut exec = open(STUB_WITH_WAKE_SLOT, &VTABLE_WITH_WAKE_SLOT);
    assert!(exec.set_level(1));
    // The executor's own worker installs the session's wake callback.
    exec.spin_once(Duration::ZERO);
    let mut level = BandWorker::new(0, Band::ALL).with_waiter(&WAITER);
    exec.attach_band_worker(&level);
    let exec = &mut exec as *mut Executor<'static>;
    struct Remote(*const Executor<'static>);
    // SAFETY: `wake_all_workers` is documented safe from any thread, and the
    // executor outlives the thread (scoped below).
    unsafe impl Send for Remote {}
    let remote = Remote(exec);
    let start = Instant::now();
    let took = std::thread::scope(|sc| {
        sc.spawn(move || {
            let remote = remote;
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(10));
                fire_installed_wake_callback();
            }
            std::thread::sleep(Duration::from_millis(50));
            // SAFETY: see `Remote`.
            unsafe { &*remote.0 }.wake_all_workers();
        });
        // SAFETY: this thread alone spins the executor.
        unsafe { Executor::spin_band_once(exec, &mut level, BUDGET) };
        // Before the scope waits for the helper.
        start.elapsed()
    });
    assert!(
        took >= Duration::from_millis(145),
        "link traffic ended the park: {took:?}"
    );
    assert!(
        took < Duration::from_secs(1),
        "the stop did not end it: {took:?}"
    );

    // A stop raised before the level parks, its signal already used up.
    // SAFETY: as above; nothing else runs now.
    unsafe { &*exec }.wake_all_workers();
    *LEVEL_SEM.0.lock().unwrap() = 0;
    let start = Instant::now();
    // SAFETY: as above.
    unsafe { Executor::spin_band_once(exec, &mut level, BUDGET) };
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "the earlier stop was missed"
    );
}

/// `byte` arrives on the link: the socket turns readable and, on a session
/// that is notified, its stack's receive notification fires.
fn arrive(kind: i32, tx: &mut UnixStream, byte: u8) {
    tx.write_all(&[byte]).expect("write");
    if kind == NROS_RMW_READINESS_NOTIFY {
        fire(&LINK_CB);
    }
}

/// The two ways a session learns of link traffic.
const KINDS: [i32; 2] = [NROS_RMW_READINESS_WAITABLE, NROS_RMW_READINESS_NOTIFY];

/// One spin of `budget` over a session of readiness `kind` that tells link
/// traffic from a message, with `during` running beside it on the socket's other end. The
/// spin's length.
fn spin_beside(
    kind: i32,
    budget: Duration,
    during: impl FnOnce(&mut UnixStream) + Send + 'static,
) -> Duration {
    let (rx, mut tx) = UnixStream::pair().expect("socketpair");
    rx.set_nonblocking(true).expect("non-blocking read end");
    READ_FD.store(rx.as_raw_fd(), Ordering::SeqCst);
    KIND.store(kind as u8, Ordering::SeqCst);
    let mut executor = open(STUB_WITH_LINK_SLOT, &VTABLE_WITH_LINK_SLOT);
    executor.spin_once(Duration::ZERO);
    DRAINED.store(0, Ordering::SeqCst);
    MAX_DRIVE_MS.store(-1, Ordering::SeqCst);
    let start = Instant::now();
    let writer = std::thread::spawn(move || {
        during(&mut tx);
        tx
    });
    executor.spin_once(budget);
    let elapsed = start.elapsed();
    let _tx = writer.join().expect("writer");
    drop(executor);
    READ_FD.store(-1, Ordering::SeqCst);
    elapsed
}

// GitHub #6832.
/// Link traffic with nothing in it for a callback is drained off the link, and
/// is no turn: the spin goes on waiting. The peer decides how often it comes.
#[test]
fn link_traffic_is_drained_and_does_not_end_the_spin() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for kind in KINDS {
        let budget = Duration::from_millis(400);
        let elapsed = spin_beside(kind, budget, move |tx| {
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(10));
                arrive(kind, tx, LINK_TRAFFIC);
            }
        });
        assert_eq!(
            DRAINED.load(Ordering::SeqCst),
            20,
            "the traffic stayed on the link while the spin waited"
        );
        assert!(
            elapsed >= budget,
            "link traffic ended the spin after {elapsed:?}"
        );
        assert_eq!(
            MAX_DRIVE_MS.load(Ordering::SeqCst),
            0,
            "a drain blocked inside the transport"
        );
    }
}

/// A message does end it, also one for an entity the executor does not know:
/// a program that waits for a reply between spins must not wait out the
/// budget.
#[test]
fn a_delivered_message_ends_the_spin() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for kind in KINDS {
        let elapsed = spin_beside(kind, BUDGET, move |tx| {
            std::thread::sleep(Duration::from_millis(50));
            arrive(kind, tx, LINK_TRAFFIC);
            std::thread::sleep(Duration::from_millis(50));
            arrive(kind, tx, MESSAGE);
        });
        assert!(
            elapsed >= Duration::from_millis(100),
            "the link traffic at 50 ms ended the spin: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "the message at 100 ms did not end the spin: {elapsed:?}"
        );
    }
}

/// A port that turns a termination signal into a flag can only wake the
/// executor. The wake carries no work, and the spin must still return, or the
/// loop around it sees the flag a whole budget late.
#[test]
fn a_requested_stop_ends_the_spin() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for kind in KINDS {
        set_spin_stop_query(|| STOP.load(Ordering::SeqCst));
        let elapsed = spin_beside(kind, BUDGET, move |tx| {
            std::thread::sleep(Duration::from_millis(100));
            STOP.store(true, Ordering::SeqCst);
            arrive(kind, tx, LINK_TRAFFIC);
        });
        STOP.store(false, Ordering::SeqCst);
        assert!(
            elapsed >= Duration::from_millis(100) && elapsed < Duration::from_secs(1),
            "a stop asked at 100 ms ended the spin after {elapsed:?}"
        );
    }
}
