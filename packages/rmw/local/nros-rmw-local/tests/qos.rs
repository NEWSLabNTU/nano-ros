//! The local backend's QoS behaviour, through the Rust traits. Each test pairs
//! what must happen with the case that must not (its negative control).
//!
//! The backend's state is one static for the process, and the clock is this
//! file's, so the tests take turns ([`turn`]) and use their own topic names.
// GitHub #7695.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

use nros_rmw::{
    ClientTrait, EventKind, Publisher, QoSLivelinessPolicy, QoSPolicyMask, QoSProfile, Rmw,
    RmwConfig, ServiceInfo, ServiceTrait, Session, Subscription, TopicInfo, TransportError,
};
use nros_rmw_local::{LocalRmw, LocalSession};

static CLOCK_NS: AtomicU64 = AtomicU64::new(1_000_000_000);
#[unsafe(no_mangle)]
extern "C" fn nros_platform_clock_ns() -> u64 {
    CLOCK_NS.load(Ordering::Relaxed)
}
fn advance(ms: u64) {
    CLOCK_NS.fetch_add(ms * 1_000_000, Ordering::Relaxed);
}

static TURN: Mutex<()> = Mutex::new(());
fn turn() -> std::sync::MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

const TY: &str = "std_msgs::msg::dds_::String_";
fn topic(name: &str) -> TopicInfo<'_> {
    TopicInfo::new(name, TY, "")
}
fn session() -> LocalSession {
    LocalRmw.open(&RmwConfig::default()).unwrap()
}
fn drain(sub: &mut impl Subscription<Error = TransportError>) -> Vec<u8> {
    let mut buf = [0u8; 8];
    core::iter::from_fn(|| sub.take_serialized(&mut buf).unwrap().map(|_| buf[0])).collect()
}

static EVENTS: [AtomicU32; 16] = [const { AtomicU32::new(0) }; 16];
unsafe extern "C" fn on_event(
    kind: EventKind,
    _p: *const core::ffi::c_void,
    _c: *mut core::ffi::c_void,
) {
    EVENTS[kind as usize].fetch_add(1, Ordering::Relaxed);
}
fn ev(k: EventKind) -> u32 {
    EVENTS[k as usize].load(Ordering::Relaxed)
}

#[test]
fn keep_last_keeps_the_newest_and_a_deeper_request_is_refused() {
    let _t = turn();
    let mut s = session();
    let qos = QoSProfile::QOS_PROFILE_DEFAULT.keep_last(3);
    let p = s.create_publisher(&topic("/depth"), qos).unwrap();
    let mut sub = s.create_subscription(&topic("/depth"), qos).unwrap();
    for i in 0..5u8 {
        p.publish_raw(&[i]).unwrap();
    }
    assert_eq!(
        drain(&mut sub),
        vec![2, 3, 4],
        "KEEP_LAST(3) keeps the newest three"
    );
    // Deeper than the image's rings: refused, never clamped.
    let deep = QoSProfile::QOS_PROFILE_DEFAULT.keep_last(nros_rmw_local::sizes::DEPTH as u32 + 1);
    match s.create_subscription(&topic("/depth"), deep) {
        Err(TransportError::IncompatibleQos(m)) => assert_eq!(m, QoSPolicyMask::DEPTH),
        Err(e) => panic!("refused for the wrong reason: {e:?}"),
        Ok(_) => panic!("a depth past the sized ring must be refused"),
    }
}

#[test]
fn keep_all_refuses_a_publish_into_a_full_ring_and_never_drops() {
    let _t = turn();
    let mut s = session();
    let qos = QoSProfile::QOS_PROFILE_DEFAULT.keep_all();
    let p = s.create_publisher(&topic("/all"), qos).unwrap();
    let mut sub = s.create_subscription(&topic("/all"), qos).unwrap();
    let depth = nros_rmw_local::sizes::DEPTH;
    for i in 0..depth {
        p.publish_raw(&[i as u8]).unwrap();
    }
    assert_eq!(p.publish_raw(&[0xFF]), Err(TransportError::WouldBlock));
    let got = drain(&mut sub);
    assert_eq!(got.len(), depth, "every accepted sample is still there");
    assert!(!got.contains(&0xFF), "the refused sample was not delivered");
    // Room again: accepted.
    p.publish_raw(&[7]).unwrap();
    assert_eq!(drain(&mut sub), vec![7]);
}

#[test]
fn a_late_transient_local_subscription_gets_the_cache_and_a_volatile_one_does_not() {
    let _t = turn();
    let mut s = session();
    let tl = QoSProfile::QOS_PROFILE_DEFAULT
        .keep_last(1)
        .transient_local();
    let p = s.create_publisher(&topic("/latched"), tl).unwrap();
    p.publish_raw(&[7]).unwrap();
    p.publish_raw(&[8]).unwrap();
    let mut late = s.create_subscription(&topic("/latched"), tl).unwrap();
    assert_eq!(drain(&mut late), vec![8], "the last retained sample");
    let mut volatile = s
        .create_subscription(
            &topic("/latched"),
            QoSProfile::QOS_PROFILE_DEFAULT.keep_last(1),
        )
        .unwrap();
    assert_eq!(
        drain(&mut volatile),
        Vec::<u8>::new(),
        "a volatile joiner gets nothing old"
    );
    drop(p);
}

#[test]
fn an_incompatible_reliability_pair_never_matches_and_a_compatible_one_does() {
    let _t = turn();
    let mut s = session();
    let be = s
        .create_publisher(
            &topic("/rxo"),
            QoSProfile::QOS_PROFILE_DEFAULT.keep_last(1).best_effort(),
        )
        .unwrap();
    let mut rel = s
        .create_subscription(&topic("/rxo"), QoSProfile::QOS_PROFILE_DEFAULT.keep_last(1))
        .unwrap();
    be.publish_raw(&[1]).unwrap();
    assert_eq!(
        drain(&mut rel),
        Vec::<u8>::new(),
        "reliable request, best-effort offer"
    );
    assert_eq!(rel.count_matched_publishers().unwrap(), 0);
    let mut be_sub = s
        .create_subscription(
            &topic("/rxo"),
            QoSProfile::QOS_PROFILE_DEFAULT.keep_last(1).best_effort(),
        )
        .unwrap();
    be.publish_raw(&[2]).unwrap();
    assert_eq!(drain(&mut be_sub), vec![2]);
    assert_eq!(be_sub.count_matched_publishers().unwrap(), 1);
}

#[test]
fn a_type_mismatch_raises_the_incompatible_type_event_and_delivers_nothing() {
    let _t = turn();
    let mut s = session();
    let qos = QoSProfile::QOS_PROFILE_DEFAULT.keep_last(2);
    let p = s.create_publisher(&topic("/typed"), qos).unwrap();
    let mut odd = s
        .create_subscription(
            &TopicInfo::new("/typed", "other::msg::dds_::Type_", ""),
            qos,
        )
        .unwrap();
    let before = ev(EventKind::SubscriptionIncompatibleType);
    unsafe {
        odd.register_event_callback(
            EventKind::SubscriptionIncompatibleType,
            0,
            on_event,
            core::ptr::null_mut(),
        )
        .unwrap()
    };
    s.drive_io(0).unwrap();
    assert_eq!(ev(EventKind::SubscriptionIncompatibleType), before + 1);
    p.publish_raw(&[1]).unwrap();
    assert_eq!(drain(&mut odd), Vec::<u8>::new());
    s.drive_io(0).unwrap();
    assert_eq!(
        ev(EventKind::SubscriptionIncompatibleType),
        before + 1,
        "raised once"
    );
}

#[test]
fn a_requested_deadline_is_missed_only_after_it_passes() {
    let _t = turn();
    let mut s = session();
    let qos = QoSProfile::QOS_PROFILE_DEFAULT.keep_last(2);
    let p = s.create_publisher(&topic("/dl"), qos).unwrap();
    let mut sub = s.create_subscription(&topic("/dl"), qos).unwrap();
    let before = ev(EventKind::RequestedDeadlineMissed);
    unsafe {
        sub.register_event_callback(
            EventKind::RequestedDeadlineMissed,
            100,
            on_event,
            core::ptr::null_mut(),
        )
        .unwrap()
    };
    advance(50);
    p.publish_raw(&[9]).unwrap();
    s.drive_io(0).unwrap();
    assert_eq!(
        ev(EventKind::RequestedDeadlineMissed),
        before,
        "an arrival inside the deadline"
    );
    assert!(s.next_deadline_ms().is_some_and(|ms| ms <= 100));
    advance(150);
    s.drive_io(0).unwrap();
    assert_eq!(ev(EventKind::RequestedDeadlineMissed), before + 1);
    drop((p, sub));
}

#[test]
fn an_expired_sample_is_dropped_at_take_and_a_fresh_one_is_not() {
    let _t = turn();
    let mut s = session();
    let qos = QoSProfile {
        lifespan_ms: 20,
        ..QoSProfile::QOS_PROFILE_DEFAULT.keep_last(4)
    };
    let p = s.create_publisher(&topic("/life"), qos).unwrap();
    let mut sub = s.create_subscription(&topic("/life"), qos).unwrap();
    p.publish_raw(&[1]).unwrap();
    advance(30);
    p.publish_raw(&[2]).unwrap();
    assert_eq!(drain(&mut sub), vec![2], "the expired sample is dropped");
}

#[test]
fn a_manual_liveliness_lease_is_lost_without_an_assert_and_kept_with_one() {
    let _t = turn();
    let mut s = session();
    let qos = QoSProfile {
        liveliness_kind: QoSLivelinessPolicy::ManualByTopic,
        liveliness_lease_ms: 100,
        ..QoSProfile::QOS_PROFILE_DEFAULT.keep_last(1)
    };
    let mut p = s.create_publisher(&topic("/live"), qos).unwrap();
    let before = ev(EventKind::LivelinessLost);
    unsafe {
        p.register_event_callback(
            EventKind::LivelinessLost,
            0,
            on_event,
            core::ptr::null_mut(),
        )
        .unwrap()
    };
    advance(80);
    p.assert_liveliness().unwrap();
    advance(80);
    s.drive_io(0).unwrap();
    assert_eq!(
        ev(EventKind::LivelinessLost),
        before,
        "asserted inside the lease"
    );
    advance(150);
    s.drive_io(0).unwrap();
    assert_eq!(ev(EventKind::LivelinessLost), before + 1);
}

#[test]
fn one_publish_feeds_every_matched_subscription_from_one_slot() {
    let _t = turn();
    let mut s = session();
    let qos = QoSProfile::QOS_PROFILE_DEFAULT.keep_last(2);
    let p = s.create_publisher(&topic("/fan"), qos).unwrap();
    let mut a = s.create_subscription(&topic("/fan"), qos).unwrap();
    let mut b = s.create_subscription(&topic("/fan"), qos).unwrap();
    p.publish_raw(&[5, 6, 7]).unwrap();
    let mut seen = Vec::new();
    assert!(a.process_raw_in_place(|d| seen.push(d.to_vec())).unwrap());
    assert!(b.process_raw_in_place(|d| seen.push(d.to_vec())).unwrap());
    assert_eq!(seen, vec![vec![5, 6, 7], vec![5, 6, 7]]);
    assert!(!a.process_raw_in_place(|_| panic!("nothing left")).unwrap());
    // A too-large sample is refused, not cut.
    let big = vec![0u8; nros_rmw_local::sizes::SLOT_BYTES + 1];
    assert_eq!(p.publish_raw(&big), Err(TransportError::MessageTooLarge));
}

#[test]
fn a_service_round_trip_reaches_the_calling_client_only() {
    let _t = turn();
    let mut s = session();
    let si = ServiceInfo::new("/srv", "pkg::srv::dds_::X_", "");
    let mut srv = s
        .create_service(&si, QoSProfile::QOS_PROFILE_SERVICES_DEFAULT)
        .unwrap();
    let mut a = s
        .create_client(&si, QoSProfile::QOS_PROFILE_SERVICES_DEFAULT)
        .unwrap();
    let mut b = s
        .create_client(&si, QoSProfile::QOS_PROFILE_SERVICES_DEFAULT)
        .unwrap();
    assert!(a.service_is_ready().unwrap());
    let seq = a.send_request_raw(&[42]).unwrap();
    let mut rb = [0u8; 8];
    let (rs, rd) = {
        let req = srv.take_request(&mut rb).unwrap().unwrap();
        (req.sequence_number, req.data[0])
    };
    srv.send_response(rs, &[rd + 1]).unwrap();
    let mut out = [0u8; 8];
    assert_eq!(
        b.take_response_raw(&mut out).unwrap(),
        None,
        "not the caller"
    );
    assert_eq!(a.take_response_raw(&mut out).unwrap(), Some((1, seq)));
    assert_eq!(out[0], 43);
    // No server for a name: the request fails rather than waiting forever.
    let mut none = s
        .create_client(
            &ServiceInfo::new("/nobody", "pkg::srv::dds_::X_", ""),
            QoSProfile::QOS_PROFILE_SERVICES_DEFAULT,
        )
        .unwrap();
    assert!(!none.service_is_ready().unwrap());
    assert_eq!(
        none.send_request_raw(&[1]),
        Err(TransportError::ServiceRequestFailed)
    );
}

#[test]
fn dropped_endpoints_return_every_pool_slot() {
    let _t = turn();
    let mut s = session();
    let qos = QoSProfile::QOS_PROFILE_DEFAULT.keep_last(nros_rmw_local::sizes::DEPTH as u32);
    // Many rounds of fill-and-drop: a leaked slot would exhaust the pool.
    for round in 0..50u8 {
        let p = s.create_publisher(&topic("/churn"), qos).unwrap();
        let sub = s.create_subscription(&topic("/churn"), qos).unwrap();
        for i in 0..nros_rmw_local::sizes::DEPTH as u8 {
            p.publish_raw(&[round, i]).unwrap();
        }
        drop((p, sub));
    }
}

#[test]
fn a_volatile_publisher_takes_any_depth_and_a_transient_local_one_does_not() {
    // GitHub #7833 -- a publisher holds no ring, so the runtime's
    // `/parameter_events` (KEEP_LAST(1000)) must be granted.
    let _t = turn();
    let mut s = session();
    let deep = QoSProfile::QOS_PROFILE_DEFAULT.keep_last(1000);
    let p = s.create_publisher(&topic("/deep_pub"), deep);
    assert!(
        p.is_ok(),
        "a volatile publisher's depth bounds nothing: {:?}",
        p.err()
    );
    // Negative control: a transient-local cache is storage, so its depth is
    // still held to what the image sized.
    let tl = deep.transient_local();
    match s.create_publisher(&topic("/deep_tl_pub"), tl) {
        Err(TransportError::IncompatibleQos(m)) => assert_eq!(m, QoSPolicyMask::DEPTH),
        Err(e) => panic!("refused for the wrong reason: {e:?}"),
        Ok(_) => panic!("a transient-local depth past the sized cache must be refused"),
    }
}

#[test]
fn an_oversize_publish_is_refused_when_matched_and_stores_nothing_when_not() {
    // GitHub #7833 -- the runtime's writers publish messages wider than any
    // contract row. With no subscriber in the image nothing holds the sample.
    let _t = turn();
    let mut s = session();
    let qos = QoSProfile::QOS_PROFILE_DEFAULT;
    let big = vec![7u8; nros_rmw_local::sizes::SLOT_BYTES + 1];
    let p = s.create_publisher(&topic("/oversize"), qos).unwrap();
    // Unmatched: accepted, and stores nothing. Far more publishes than the
    // pool has slots, so a slot taken by any of them would exhaust it.
    for _ in 0..1000 {
        p.publish_raw(&big)
            .expect("an unmatched publish copies nothing");
    }
    // Matched: the slot must hold it, so the publish is refused, loudly.
    let mut sub = s.create_subscription(&topic("/oversize"), qos).unwrap();
    assert!(
        matches!(p.publish_raw(&big), Err(TransportError::MessageTooLarge)),
        "a matched publish wider than the slot must be refused"
    );
    // And the pool is whole: a fitting sample still goes through.
    p.publish_raw(&[1])
        .expect("no slot leaked to the unmatched publishes");
    assert_eq!(drain(&mut sub), vec![1]);
}

// GitHub #7832 -- the streamed publish fills a pool slot in chunks rather
// than staging the message on the stack.
struct Stream {
    data: Vec<u8>,
    at: usize,
    /// End the stream early after this many bytes (a malformed stream).
    stop_at: usize,
    max_cap: usize,
}
unsafe extern "C" fn stream_size(out: *mut usize, ctx: *mut core::ffi::c_void) {
    let s = unsafe { &*(ctx as *const Stream) };
    unsafe { *out = s.data.len() };
}
unsafe extern "C" fn stream_chunk(
    buf: *mut u8,
    cap: usize,
    written: *mut usize,
    ctx: *mut core::ffi::c_void,
) {
    let s = unsafe { &mut *(ctx as *mut Stream) };
    s.max_cap = s.max_cap.max(cap);
    let n = cap
        .min(s.data.len() - s.at)
        .min(s.stop_at.saturating_sub(s.at));
    unsafe { core::ptr::copy_nonoverlapping(s.data.as_ptr().add(s.at), buf, n) };
    s.at += n;
    unsafe { *written = n };
}
fn publish_stream(
    p: &impl Publisher<Error = TransportError>,
    data: Vec<u8>,
    stop_at: usize,
) -> (Result<(), TransportError>, usize) {
    let mut st = Stream {
        data,
        at: 0,
        stop_at,
        max_cap: 0,
    };
    let r = unsafe {
        p.publish_streamed(
            stream_size,
            stream_chunk,
            &mut st as *mut Stream as *mut core::ffi::c_void,
        )
    };
    (r, st.max_cap)
}

#[test]
fn a_streamed_publish_delivers_the_whole_message_in_small_chunks() {
    let _t = turn();
    let mut s = session();
    let qos = QoSProfile::QOS_PROFILE_DEFAULT;
    let p = s.create_publisher(&topic("/streamed"), qos).unwrap();
    let mut sub = s.create_subscription(&topic("/streamed"), qos).unwrap();
    let len = nros_rmw_local::sizes::SLOT_BYTES.min(700);
    let msg: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
    let (r, max_cap) = publish_stream(&p, msg.clone(), usize::MAX);
    r.unwrap();
    assert!(
        max_cap < len,
        "filled in chunks, not one message-sized buffer"
    );
    let mut buf = vec![0u8; nros_rmw_local::sizes::SLOT_BYTES];
    let n = sub.take_serialized(&mut buf).unwrap().expect("one sample");
    assert_eq!(&buf[..n], &msg[..], "the sample arrives byte for byte");
    assert!(
        sub.take_serialized(&mut buf).unwrap().is_none(),
        "exactly one"
    );
    // Negative control: a message past the slot is refused, never truncated.
    let (r, _) = publish_stream(
        &p,
        vec![0; nros_rmw_local::sizes::SLOT_BYTES + 1],
        usize::MAX,
    );
    assert!(matches!(r, Err(TransportError::MessageTooLarge)), "{r:?}");
}

#[test]
fn an_unmatched_or_broken_streamed_publish_returns_its_slot() {
    let _t = turn();
    let mut s = session();
    let qos = QoSProfile::QOS_PROFILE_DEFAULT;
    let p = s.create_publisher(&topic("/streamed-free"), qos).unwrap();
    // Far more rounds than the pool has slots (it is sized from the rings):
    // a reserved slot that is never released would exhaust it.
    for _ in 0..1000 {
        let (r, _) = publish_stream(&p, vec![1; 300], usize::MAX);
        r.unwrap();
        let (r, _) = publish_stream(&p, vec![1; 300], 100);
        assert!(matches!(r, Err(TransportError::BufferTooSmall)), "{r:?}");
    }
    // Unmatched, a stream wider than a slot keeps nothing and refuses
    // nothing, as an unmatched `publish_raw` (GitHub #7833).
    let (r, _) = publish_stream(
        &p,
        vec![2; nros_rmw_local::sizes::SLOT_BYTES + 1],
        usize::MAX,
    );
    r.unwrap();
    // The pool still serves a matched publish.
    let mut sub = s
        .create_subscription(&topic("/streamed-free"), qos)
        .unwrap();
    let (r, _) = publish_stream(&p, vec![9; 4], usize::MAX);
    r.unwrap();
    assert_eq!(drain(&mut sub), vec![9]);
}
