//! E2E companion frames over a live zenoh session: a subscription created
//! with a companion Data ID receives the original message out of each valid
//! frame, and reports every other frame once, in arrival order: a refused one,
//! and one whose message is repeated or late (withheld from a plain
//! subscription).
//!
//! The publishing session stands in for a stock ROS 2 node with the companion
//! library: it publishes `std_msgs/msg/UInt8MultiArray` frames on the companion
//! topic. Needs `rmw_zenohd` (an absent router is an unmet precondition, not a
//! pass). Runs in `just check required-features-tests`
//! (`.config/feature-lanes.toml`).
// GitHub #7325, #7719.
#![cfg(all(feature = "platform-posix", feature = "safety-e2e"))]

mod support;

use nros_rmw::{
    Publisher, QoSProfile, Session as _, SessionMode, Subscription as _, TopicInfo, Transport,
    TransportConfig,
    companion::{
        CompanionFault, FrameFault, Header, TOPIC_PREFIX, Verdict, receive_bytes, set_fault_hook,
    },
};
use nros_rmw_zenoh::ZenohTransport;
use nros_tests::fixtures::{ZenohRouter, or_unmet};
use std::{
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const DATA_ID: u16 = 0x0101;
const COMPANION_TYPE: &str = "std_msgs::msg::dds_::UInt8MultiArray_";

/// The companion type's hash as the stock node of this build's edition states
/// it (GitHub #7350). A companion subscription is created with Humble's
/// placeholder, as the executor states it; the backend declares it with the
/// edition's hash, and its data key matches any hash.
fn stock_hash() -> &'static str {
    #[cfg(any(feature = "ros-iron", feature = "ros-jazzy"))]
    {
        nros_rmw::type_hash::runtime_rihs01(COMPANION_TYPE).expect("the companion type's hash")
    }
    #[cfg(not(any(feature = "ros-iron", feature = "ros-jazzy")))]
    {
        nros_rmw::type_hash::PLACEHOLDER
    }
}

/// (topic, Data ID, verdict) per report.
static FAULTS: Mutex<Vec<(String, u16, Verdict)>> = Mutex::new(Vec::new());

fn record(f: &CompanionFault<'_>) {
    FAULTS
        .lock()
        .unwrap()
        .push((f.topic.to_string(), f.data_id, f.verdict));
}

fn router() -> ZenohRouter {
    if let Some(why) = nros_tests::process::zenohd_unavailable_reason() {
        nros_tests::unmet!("{why}");
    }
    or_unmet(ZenohRouter::start_unique())
}

/// `data` as a `std_msgs/msg/UInt8MultiArray` with an empty layout (XCDR1 LE).
fn uint8_multi_array(data: &[u8]) -> Vec<u8> {
    let mut cdr = vec![0x00, 0x01, 0x00, 0x00];
    cdr.extend_from_slice(&0u32.to_le_bytes()); // layout.dim: no dimensions
    cdr.extend_from_slice(&0u32.to_le_bytes()); // layout.data_offset
    cdr.extend_from_slice(&(data.len() as u32).to_le_bytes());
    cdr.extend_from_slice(data);
    cdr
}

/// The wall clock, ns since the Unix epoch.
fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64
}

/// A companion frame for `payload`, as the library builds it.
fn frame(data_id: u16, counter: u8, payload: &[u8]) -> Vec<u8> {
    frame_at(data_id, counter, now_ns(), payload)
}

/// A companion frame for `payload` stamped `stamp_ns`.
fn frame_at(data_id: u16, counter: u8, stamp_ns: u64, payload: &[u8]) -> Vec<u8> {
    let h = Header::for_payload(data_id, counter, stamp_ns, payload).unwrap();
    let mut f = h.encode().to_vec();
    f.extend_from_slice(payload);
    f
}

fn payload(tag: u8) -> Vec<u8> {
    vec![0x00, 0x01, 0x00, 0x00, tag, 0, 0, 0]
}

#[test]
fn a_companion_subscription_delivers_valid_frames_and_reports_the_rest_in_order() {
    let router = router();
    let locator = router.locator();
    let config = |node: &'static str| TransportConfig {
        locator: Some(locator.as_str()),
        mode: SessionMode::Client,
        properties: &[("multicast_scouting", "false")],
        node_name: node,
        namespace: "",
        domain_id: 0,
    };
    let _turn = support::session_turn();
    set_fault_hook(Some(record));

    let topic = "/companion_live/trajectory";
    let companion = format!("{TOPIC_PREFIX}{topic}");
    let mut rx = ZenohTransport::open(&config("companion_rx")).expect("open the receiving session");
    let mut tx = ZenohTransport::open(&config("companion_tx")).expect("open the sending session");
    let sub_topic = TopicInfo::new(&companion, COMPANION_TYPE, "TypeHashNotSupported")
        .with_rx_buffer_hint(receive_bytes(64))
        .with_companion_data_id(DATA_ID);
    let mut sub = rx
        .create_subscription(&sub_topic, QoSProfile::default())
        .expect("the companion subscription");
    let pub_topic = TopicInfo::new(&companion, COMPANION_TYPE, stock_hash());
    let publisher = tx
        .create_publisher(&pub_topic, QoSProfile::default())
        .expect("the companion publisher");

    // Wait until a probe frame gets through, so nothing below is lost to
    // discovery.
    let mut buf = [0u8; 256];
    let mut counter = 0u8;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            Instant::now() < deadline,
            "no companion frame arrived in 10 s"
        );
        publisher
            .publish_raw(&uint8_multi_array(&frame(DATA_ID, counter, &payload(0xAA))))
            .unwrap();
        counter = counter.wrapping_add(1);
        let _ = rx.drive_io(50);
        let _ = tx.drive_io(10);
        if let Ok(Some((n, _))) = sub.take_validated(&mut buf) {
            assert_eq!(&buf[..n], payload(0xAA).as_slice());
            break;
        }
    }
    while matches!(sub.take_validated(&mut buf), Ok(Some(_))) {}
    FAULTS.lock().unwrap().clear();

    // One valid frame, one corrupted in transit, one for another interface,
    // one valid: two messages, two refusals.
    let good1 = frame(DATA_ID, counter, &payload(1));
    let mut corrupt = frame(DATA_ID, counter.wrapping_add(1), &payload(2));
    *corrupt.last_mut().unwrap() ^= 0xFF;
    let other_id = frame(DATA_ID + 1, counter.wrapping_add(1), &payload(3));
    let good2 = frame(DATA_ID, counter.wrapping_add(1), &payload(4));
    for f in [&good1, &corrupt, &other_id, &good2] {
        publisher.publish_raw(&uint8_multi_array(f)).unwrap();
        let _ = tx.drive_io(10);
    }

    let mut got = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while got.len() < 2 && Instant::now() < deadline {
        let _ = rx.drive_io(50);
        match sub.take_validated(&mut buf) {
            Ok(Some((n, status))) => {
                assert_eq!(n, payload(0).len(), "the message, without the frame");
                assert_eq!(status.crc_valid, Some(true));
                assert_eq!(status.gap, 0, "no frame was lost: {status:?}");
                got.push(buf[4]);
            }
            Ok(None) => {}
            Err(e) => panic!("take_validated: {e:?}"),
        }
    }
    assert_eq!(got, vec![1, 4], "the two valid frames' messages, in order");
    let faults = FAULTS.lock().unwrap().clone();
    assert_eq!(
        faults,
        vec![
            (
                topic.to_string(),
                DATA_ID,
                Verdict::Refused(FrameFault::CrcMismatch)
            ),
            (
                topic.to_string(),
                DATA_ID,
                Verdict::Refused(FrameFault::WrongDataId {
                    carried: DATA_ID + 1,
                    expected: DATA_ID
                })
            ),
        ],
        "both refusals reported, in arrival order, against the original topic and Data ID"
    );
    set_fault_hook(None);
}

/// A plain subscription (one never told a verdict) with a latency bound is
/// handed only the messages that are neither repeated nor late; each withheld
/// frame, and a frame after a loss, is reported once with its verdict, in
/// arrival order.
// GitHub #7719.
#[test]
fn a_plain_companion_subscription_has_repeated_and_late_messages_withheld() {
    let router = router();
    let locator = router.locator();
    let config = |node: &'static str| TransportConfig {
        locator: Some(locator.as_str()),
        mode: SessionMode::Client,
        properties: &[("multicast_scouting", "false")],
        node_name: node,
        namespace: "",
        domain_id: 0,
    };
    let _turn = support::session_turn();

    let topic = "/companion_plain/trajectory";
    let companion = format!("{TOPIC_PREFIX}{topic}");
    let mut rx = ZenohTransport::open(&config("plain_rx")).expect("open the receiving session");
    let mut tx = ZenohTransport::open(&config("plain_tx")).expect("open the sending session");
    let sub_topic = TopicInfo::new(&companion, COMPANION_TYPE, "TypeHashNotSupported")
        .with_rx_buffer_hint(receive_bytes(64))
        .with_companion_data_id(DATA_ID)
        .with_companion_receive(Some(1_000), true);
    let mut sub = rx
        .create_subscription(&sub_topic, QoSProfile::default())
        .expect("the companion subscription");
    let pub_topic = TopicInfo::new(&companion, COMPANION_TYPE, stock_hash());
    let publisher = tx
        .create_publisher(&pub_topic, QoSProfile::default())
        .expect("the companion publisher");

    let mut buf = [0u8; 256];
    let mut counter = 0u8;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            Instant::now() < deadline,
            "no companion frame arrived in 10 s"
        );
        publisher
            .publish_raw(&uint8_multi_array(&frame(DATA_ID, counter, &payload(0xAA))))
            .unwrap();
        counter = counter.wrapping_add(1);
        let _ = rx.drive_io(50);
        let _ = tx.drive_io(10);
        if let Ok(Some(_)) = sub.take_serialized(&mut buf) {
            break;
        }
    }
    while matches!(sub.take_serialized(&mut buf), Ok(Some(_))) {}
    FAULTS.lock().unwrap().clear();
    set_fault_hook(Some(record));

    // message, the same frame again (a replay: same counter, same stamp), late
    // (10 s old under a 1 s bound), message after two lost, message. A repeat
    // stamped LATER would read as a re-sync, not a duplicate.
    let c = counter;
    let stale = now_ns() - 10_000_000_000;
    let first = frame(DATA_ID, c, &payload(1));
    let sent = [
        (first.clone(), true),
        (first, false),
        (
            frame_at(DATA_ID, c.wrapping_add(1), stale, &payload(3)),
            false,
        ),
        (frame(DATA_ID, c.wrapping_add(4), &payload(4)), true),
        (frame(DATA_ID, c.wrapping_add(5), &payload(5)), true),
    ];
    // One frame at a time, so the ring never decides the order.
    let mut got = Vec::new();
    for (f, delivered) in &sent {
        let before = FAULTS.lock().unwrap().len();
        publisher.publish_raw(&uint8_multi_array(f)).unwrap();
        let _ = tx.drive_io(10);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(
                Instant::now() < deadline,
                "frame {} never came up",
                got.len()
            );
            let _ = rx.drive_io(50);
            match sub.take_serialized(&mut buf) {
                Ok(Some(n)) => {
                    assert_eq!(n, payload(0).len(), "the message, without the frame");
                    got.push(buf[4]);
                    break;
                }
                Ok(None) if !delivered && FAULTS.lock().unwrap().len() > before => break,
                Ok(None) => {}
                Err(e) => panic!("take_serialized: {e:?}"),
            }
        }
    }
    set_fault_hook(None);
    assert_eq!(
        got,
        vec![1, 4, 5],
        "only the fresh, new messages are handed on"
    );
    let verdicts: Vec<_> = FAULTS
        .lock()
        .unwrap()
        .iter()
        .map(|(t, id, v)| {
            assert_eq!((t.as_str(), *id), (topic, DATA_ID));
            match v {
                Verdict::Judged(j) => (j.lost, j.repeated, j.late, j.withheld),
                other => panic!("no frame was refused: {other:?}"),
            }
        })
        .collect();
    assert_eq!(
        verdicts,
        vec![
            (0, true, false, true),
            (0, false, true, true),
            (2, false, false, false),
        ],
        "repeated and late withheld, the loss reported with its message delivered"
    );
}

/// The same receiver opened through the C vtable (`nros-rmw-cffi`), which is
/// how an executor reaches the backend: the companion Data ID must cross it,
/// or the backend opens an ordinary subscription on the companion topic and
/// hands up frames nobody can decode -- nothing delivered, nothing reported.
// GitHub #7325, reported by the L4 interop run on the executor path.
#[test]
fn a_companion_subscription_through_the_c_vtable_unwraps_its_frames() {
    let router = router();
    let locator = router.locator();
    let _turn = support::session_turn();
    nros_rmw_zenoh::register().expect("register the zenoh backend");
    let topic = "/companion_cffi/trajectory";
    let companion = format!("{TOPIC_PREFIX}{topic}");
    let mut rx =
        nros_rmw_cffi::CffiSession::open(&locator, /* client */ 0, 0, "companion_rx", "")
            .expect("open the receiving session through the C vtable");
    let config = TransportConfig {
        locator: Some(locator.as_str()),
        mode: SessionMode::Client,
        properties: &[("multicast_scouting", "false")],
        node_name: "companion_tx",
        namespace: "",
        domain_id: 0,
    };
    let mut tx = ZenohTransport::open(&config).expect("open the sending session");
    let sub_topic = TopicInfo::new(&companion, COMPANION_TYPE, "TypeHashNotSupported")
        .with_rx_buffer_hint(receive_bytes(64))
        .with_companion_data_id(DATA_ID);
    let mut sub = rx
        .create_subscription(&sub_topic, QoSProfile::default())
        .expect("the companion subscription");
    let pub_topic = TopicInfo::new(&companion, COMPANION_TYPE, stock_hash());
    let publisher = tx
        .create_publisher(&pub_topic, QoSProfile::default())
        .expect("the companion publisher");
    let mut buf = [0u8; 256];
    let mut counter = 0u8;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            Instant::now() < deadline,
            "no message came out of a companion frame through the C vtable in 10 s"
        );
        publisher
            .publish_raw(&uint8_multi_array(&frame(DATA_ID, counter, &payload(0x5A))))
            .unwrap();
        counter = counter.wrapping_add(1);
        let _ = rx.drive_io(50);
        let _ = tx.drive_io(10);
        if let Ok(Some(n)) = sub.take_serialized(&mut buf) {
            assert_eq!(
                &buf[..n],
                payload(0x5A).as_slice(),
                "the message, unwrapped"
            );
            break;
        }
    }
}

/// Through the C vtable (the executor's road), `take_validated_event` hands
/// up every refused frame in its place among the messages -- each of the four
/// reasons -- while `take_validated` would skip them, and the fault hook still
/// hears each one.
// GitHub #7383.
#[test]
fn refused_frames_come_up_through_the_c_vtable_in_arrival_order() {
    use nros_rmw::ValidatedTake;
    let router = router();
    let locator = router.locator();
    let _turn = support::session_turn();
    nros_rmw_zenoh::register().expect("register the zenoh backend");
    let topic = "/companion_events/objects";
    let companion = format!("{TOPIC_PREFIX}{topic}");
    let mut rx =
        nros_rmw_cffi::CffiSession::open(&locator, /* client */ 0, 0, "events_rx", "")
            .expect("open the receiving session through the C vtable");
    let config = TransportConfig {
        locator: Some(locator.as_str()),
        mode: SessionMode::Client,
        properties: &[("multicast_scouting", "false")],
        node_name: "events_tx",
        namespace: "",
        domain_id: 0,
    };
    let mut tx = ZenohTransport::open(&config).expect("open the sending session");
    let sub_topic = TopicInfo::new(&companion, COMPANION_TYPE, "TypeHashNotSupported")
        .with_rx_buffer_hint(receive_bytes(64))
        .with_companion_data_id(DATA_ID);
    let mut sub = rx
        .create_subscription(&sub_topic, QoSProfile::default())
        .expect("the companion subscription");
    let pub_topic = TopicInfo::new(&companion, COMPANION_TYPE, stock_hash());
    let publisher = tx
        .create_publisher(&pub_topic, QoSProfile::default())
        .expect("the companion publisher");

    // Probe until discovery has settled, then drain.
    let mut buf = [0u8; 256];
    let mut counter = 0u8;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            Instant::now() < deadline,
            "no companion frame arrived in 10 s"
        );
        publisher
            .publish_raw(&uint8_multi_array(&frame(DATA_ID, counter, &payload(0xAA))))
            .unwrap();
        counter = counter.wrapping_add(1);
        let _ = rx.drive_io(50);
        let _ = tx.drive_io(10);
        if let Ok(Some(ValidatedTake::Message { .. })) = sub.take_validated_event(&mut buf) {
            break;
        }
    }
    while matches!(sub.take_validated_event(&mut buf), Ok(Some(_))) {}
    FAULTS.lock().unwrap().clear();
    set_fault_hook(Some(record));

    // message, short header, message, cut payload, CRC, other interface, message.
    let good = |c: u8, tag: u8| frame(DATA_ID, c, &payload(tag));
    let short = vec![0u8; 5];
    let mut cut = good(counter.wrapping_add(1), 9);
    cut.pop();
    let mut corrupt = good(counter.wrapping_add(1), 9);
    *corrupt.last_mut().unwrap() ^= 0xFF;
    let other_id = frame(DATA_ID + 1, counter.wrapping_add(1), &payload(9));
    let sent = [
        good(counter, 1),
        short,
        good(counter.wrapping_add(1), 2),
        cut,
        corrupt,
        other_id,
        good(counter.wrapping_add(2), 3),
    ];
    #[derive(Debug, PartialEq)]
    enum Seen {
        Message(u8),
        Refused(FrameFault),
    }
    // One frame at a time, each taken before the next is sent: the receive
    // ring (4) must not be what decides the order.
    let mut seen = Vec::new();
    for f in &sent {
        publisher.publish_raw(&uint8_multi_array(f)).unwrap();
        let _ = tx.drive_io(10);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(
                Instant::now() < deadline,
                "frame {} never came up",
                seen.len()
            );
            let _ = rx.drive_io(50);
            match sub.take_validated_event(&mut buf) {
                Ok(Some(ValidatedTake::Message { len, status })) => {
                    assert_eq!(len, payload(0).len(), "the message, without the frame");
                    assert_eq!(status.crc_valid, Some(true));
                    seen.push(Seen::Message(buf[4]));
                    break;
                }
                Ok(Some(ValidatedTake::Refused(fault))) => {
                    seen.push(Seen::Refused(fault));
                    break;
                }
                Ok(None) => {}
                Err(e) => panic!("take_validated_event: {e:?}"),
            }
        }
    }
    let declared = payload(0).len() as u32;
    assert_eq!(
        seen,
        vec![
            Seen::Message(1),
            Seen::Refused(FrameFault::ShortHeader { received: 5 }),
            Seen::Message(2),
            Seen::Refused(FrameFault::LengthMismatch {
                declared,
                received: declared as usize - 1
            }),
            Seen::Refused(FrameFault::CrcMismatch),
            Seen::Refused(FrameFault::WrongDataId {
                carried: DATA_ID + 1,
                expected: DATA_ID
            }),
            Seen::Message(3),
        ],
        "every frame, refusals in their place among the messages"
    );
    assert_eq!(
        FAULTS.lock().unwrap().len(),
        4,
        "the fault hook still hears each refusal"
    );
    set_fault_hook(None);
}

/// The original message `tag` as `std_msgs/msg/UInt8MultiArray` bytes nobody
/// decodes: any CDR will do, the frame carries it as it is.
fn original(tag: u8) -> Vec<u8> {
    vec![0x00, 0x01, 0x00, 0x00, tag, 0x11, 0x22, 0x33, 0x44]
}

/// A nano-ros publisher created with a companion Data ID sends every sample
/// twice: unchanged on its topic, which a plain subscriber receives, and as a
/// frame on the companion topic, which a companion subscription verifies with
/// no loss and a raw subscriber sees byte for byte as `CompanionSender` writes
/// it (one counter from 0, the wall clock as the stamp).
// GitHub #7382.
#[test]
fn a_companion_publisher_sends_the_topic_and_its_frames() {
    use nros_rmw::companion::{CompanionSender, UINT8_MULTI_ARRAY_PREFIX, frame_in, parse};
    let router = router();
    let locator = router.locator();
    let config = |node: &'static str| TransportConfig {
        locator: Some(locator.as_str()),
        mode: SessionMode::Client,
        properties: &[("multicast_scouting", "false")],
        node_name: node,
        namespace: "",
        domain_id: 0,
    };
    let _turn = support::session_turn();
    const ID: u16 = 0x0301;
    let topic = "/companion_emit/state";
    let companion = format!("{TOPIC_PREFIX}{topic}");
    let mut rx = ZenohTransport::open(&config("emit_rx")).expect("open the receiving session");
    let mut tx = ZenohTransport::open(&config("emit_tx")).expect("open the sending session");

    let mut verified = rx
        .create_subscription(
            &TopicInfo::new(&companion, COMPANION_TYPE, "TypeHashNotSupported")
                .with_rx_buffer_hint(receive_bytes(64))
                .with_companion_data_id(ID),
            QoSProfile::default(),
        )
        .expect("the companion subscription");
    let mut raw = rx
        .create_subscription(
            &TopicInfo::new(&companion, COMPANION_TYPE, stock_hash())
                .with_rx_buffer_hint(receive_bytes(64)),
            QoSProfile::default(),
        )
        .expect("a raw subscription on the companion topic");
    let mut plain = rx
        .create_subscription(
            &TopicInfo::new(topic, "test::msg::dds_::Blob_", "TypeHashNotSupported")
                .with_rx_buffer_hint(64),
            QoSProfile::default(),
        )
        .expect("a plain subscription on the topic");
    let publisher = tx
        .create_publisher(
            &TopicInfo::new(topic, "test::msg::dds_::Blob_", "TypeHashNotSupported")
                .with_companion_data_id(ID),
            QoSProfile::default(),
        )
        .expect("the publisher with its companion");

    // Probe until all three subscriptions have heard from the publisher, so
    // nothing below is lost to discovery. Every probe is a frame too.
    let mut buf = [0u8; 256];
    let mut seen = [false; 3];
    let mut sent = 0u32;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !seen.iter().all(|s| *s) {
        assert!(
            Instant::now() < deadline,
            "not every subscription heard the publisher in 10 s: {seen:?}"
        );
        publisher.publish_raw(&original(0xAA)).unwrap();
        sent += 1;
        let _ = tx.drive_io(10);
        let _ = rx.drive_io(50);
        while let Ok(Some(_)) = verified.take_validated(&mut buf) {
            seen[0] = true;
        }
        while let Ok(Some(_)) = raw.take_serialized(&mut buf) {
            seen[1] = true;
        }
        while let Ok(Some(_)) = plain.take_serialized(&mut buf) {
            seen[2] = true;
        }
    }
    let _ = rx.drive_io(50);
    while matches!(verified.take_validated(&mut buf), Ok(Some(_))) {}
    while matches!(raw.take_serialized(&mut buf), Ok(Some(_))) {}
    while matches!(plain.take_serialized(&mut buf), Ok(Some(_))) {}

    // Five samples, one at a time.
    for tag in 1..=5u8 {
        publisher.publish_raw(&original(tag)).unwrap();
        let _ = tx.drive_io(10);
        let mut got = [false; 3];
        let deadline = Instant::now() + Duration::from_secs(10);
        while !got.iter().all(|g| *g) {
            assert!(Instant::now() < deadline, "sample {tag}: {got:?} in 10 s");
            let _ = rx.drive_io(50);
            if let Ok(Some((n, status))) = verified.take_validated(&mut buf) {
                assert_eq!(
                    &buf[..n],
                    original(tag).as_slice(),
                    "the message out of the frame"
                );
                assert_eq!(status.crc_valid, Some(true));
                assert_eq!(status.gap, 0, "sample {tag}: {status:?}");
                assert!(!status.duplicate, "sample {tag}: {status:?}");
                got[0] = true;
            }
            if let Ok(Some(n)) = raw.take_serialized(&mut buf) {
                let msg = &buf[..n];
                let range = frame_in(msg).expect("an empty-layout UInt8MultiArray");
                assert_eq!(range.start, UINT8_MULTI_ARRAY_PREFIX);
                let (h, payload) = parse(&msg[range]).expect("an intact frame");
                assert_eq!(h.data_id, ID);
                assert_eq!(payload, original(tag).as_slice());
                // The counter is the publisher's frame count: the probes, then
                // this sample. Rebuilt with the same inputs, byte for byte.
                let counter = (sent + u32::from(tag) - 1) as u8;
                assert_eq!(h.counter, counter, "sample {tag}");
                let mut sender = CompanionSender::new(ID);
                let mut scratch = [0u8; 64];
                for _ in 0..counter {
                    sender.write_message(0, &[], &mut scratch).unwrap();
                }
                let mut want = vec![0u8; msg.len()];
                sender
                    .write_message(h.timestamp_ns, payload, &mut want)
                    .unwrap();
                assert_eq!(msg, want.as_slice(), "sample {tag}: the bytes on the wire");
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos() as u64;
                assert!(
                    h.timestamp_ns <= now && now - h.timestamp_ns < 60_000_000_000,
                    "the stamp is the wall clock: {} vs {now}",
                    h.timestamp_ns
                );
                got[1] = true;
            }
            if let Ok(Some(n)) = plain.take_serialized(&mut buf) {
                assert_eq!(&buf[..n], original(tag).as_slice(), "the topic, unchanged");
                got[2] = true;
            }
        }
    }
}

/// The same publisher created through the C vtable (`nros-rmw-cffi`), the way
/// an executor reaches the backend: the companion Data ID must cross it, or
/// the backend publishes the topic alone and no frame ever arrives.
// GitHub #7382.
#[test]
fn a_companion_publisher_through_the_c_vtable_sends_its_frames() {
    let router = router();
    let locator = router.locator();
    let _turn = support::session_turn();
    nros_rmw_zenoh::register().expect("register the zenoh backend");
    const ID: u16 = 0x0302;
    let topic = "/companion_emit_cffi/state";
    let companion = format!("{TOPIC_PREFIX}{topic}");
    let mut tx = nros_rmw_cffi::CffiSession::open(&locator, /* client */ 0, 0, "emit_tx", "")
        .expect("open the sending session through the C vtable");
    let config = TransportConfig {
        locator: Some(locator.as_str()),
        mode: SessionMode::Client,
        properties: &[("multicast_scouting", "false")],
        node_name: "emit_rx",
        namespace: "",
        domain_id: 0,
    };
    let mut rx = ZenohTransport::open(&config).expect("open the receiving session");
    let mut sub = rx
        .create_subscription(
            &TopicInfo::new(&companion, COMPANION_TYPE, "TypeHashNotSupported")
                .with_rx_buffer_hint(receive_bytes(64))
                .with_companion_data_id(ID),
            QoSProfile::default(),
        )
        .expect("the companion subscription");
    let publisher = tx
        .create_publisher(
            &TopicInfo::new(topic, "test::msg::dds_::Blob_", "TypeHashNotSupported")
                .with_companion_data_id(ID),
            QoSProfile::default(),
        )
        .expect("the publisher with its companion, through the C vtable");
    let mut buf = [0u8; 256];
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            Instant::now() < deadline,
            "no frame from a publisher created through the C vtable in 10 s"
        );
        publisher.publish_raw(&original(0x5A)).unwrap();
        let _ = tx.drive_io(10);
        let _ = rx.drive_io(50);
        if let Ok(Some((n, status))) = sub.take_validated(&mut buf) {
            assert_eq!(&buf[..n], original(0x5A).as_slice());
            assert_eq!(status.crc_valid, Some(true));
            break;
        }
    }
}

// GitHub #6038.
/// A native frame (not a companion frame) is valid only under the Data ID its
/// publisher states: over a live session, one publisher stating 0x0707 and two
/// subscriptions on its topic, one stating 0x0707 and one stating 0x0808, see
/// every frame as `crc_valid = Some(true)` and `Some(false)` respectively.
#[test]
fn a_native_frame_is_valid_only_under_the_data_id_its_publisher_states() {
    let router = router();
    let locator = router.locator();
    let config = |node: &'static str| TransportConfig {
        locator: Some(locator.as_str()),
        mode: SessionMode::Client,
        properties: &[("multicast_scouting", "false")],
        node_name: node,
        namespace: "",
        domain_id: 0,
    };
    let _turn = support::session_turn();

    let topic = "/data_id_live/chatter";
    let type_name = "std_msgs::msg::dds_::Int32_";
    let mut rx = ZenohTransport::open(&config("data_id_rx")).expect("open the receiving session");
    let mut tx = ZenohTransport::open(&config("data_id_tx")).expect("open the sending session");
    let sub_topic = |data_id| {
        TopicInfo::new(topic, type_name, "TypeHashNotSupported")
            .with_rx_buffer_hint(64)
            .with_data_id(data_id)
    };
    let mut same = rx
        .create_subscription(&sub_topic(0x0707), QoSProfile::default())
        .expect("the subscription stating the publisher's Data ID");
    let mut other = rx
        .create_subscription(&sub_topic(0x0808), QoSProfile::default())
        .expect("the subscription stating another Data ID");
    let publisher = tx
        .create_publisher(
            &TopicInfo::new(topic, type_name, "TypeHashNotSupported").with_data_id(0x0707),
            QoSProfile::default(),
        )
        .expect("the publisher");

    let mut buf = [0u8; 64];
    let mut verdicts = (None, None);
    let deadline = Instant::now() + Duration::from_secs(10);
    while (verdicts.0.is_none() || verdicts.1.is_none()) && Instant::now() < deadline {
        publisher.publish_raw(&payload(0x2a)).unwrap();
        let _ = tx.drive_io(10);
        let _ = rx.drive_io(50);
        if let Ok(Some((n, status))) = same.take_validated(&mut buf) {
            assert_eq!(&buf[..n], payload(0x2a).as_slice());
            verdicts.0 = Some(status.crc_valid);
        }
        if let Ok(Some((_, status))) = other.take_validated(&mut buf) {
            verdicts.1 = Some(status.crc_valid);
        }
    }
    assert_eq!(
        verdicts,
        (Some(Some(true)), Some(Some(false))),
        "(the same Data ID, another Data ID): no frame reached both in 10 s if None"
    );
}

/// How many publishers `make` creates, on distinct topics of one session,
/// before the backend refuses one. Every one is dropped before returning, so
/// the pools are empty again for the next count.
fn publishers_until_refused(
    session: &mut nros_rmw_zenoh::ZenohSession,
    tag: &str,
    durability: nros_rmw::QoSDurabilityPolicy,
    companion: bool,
) -> usize {
    let qos = QoSProfile {
        durability,
        ..QoSProfile::default()
    };
    let mut held = Vec::new();
    for i in 0..256usize {
        let topic = format!("/companion_pool/{tag}/t{i}");
        let mut info = TopicInfo::new(&topic, "test::msg::dds_::Blob_", "TypeHashNotSupported");
        if companion {
            info = info.with_companion_data_id(0x0401);
        }
        match session.create_publisher(&info, qos) {
            Ok(p) => held.push(p),
            Err(_) => return held.len(),
        }
    }
    panic!("no pool refused a publisher in 256: the count would mean nothing");
}

/// GitHub #7603 follow-up -- the allocation the build's derivation counts
/// against: a publisher carried as companion frames takes TWO publishers'
/// worth of the session's pools (`attach_companion` opens the companion
/// topic's publisher with the same QoS). Measured by exhaustion, so the
/// answer is whatever the backend really does, at whatever pool sizes this
/// binary was built with: half as many companion publishers fit as plain
/// ones, volatile and transient-local alike (a transient-local one also
/// claims a retention slot and a cache queryable each time).
#[test]
fn a_companion_publisher_takes_two_publishers_of_the_session_pools() {
    let router = router();
    let locator = router.locator();
    let _turn = support::session_turn();
    let mut s = ZenohTransport::open(&TransportConfig {
        locator: Some(locator.as_str()),
        mode: SessionMode::Client,
        properties: &[("multicast_scouting", "false")],
        node_name: "companion_pool",
        namespace: "",
        domain_id: 0,
    })
    .expect("open the session");
    for (tag, durability) in [
        ("vol", nros_rmw::QoSDurabilityPolicy::Volatile),
        ("tl", nros_rmw::QoSDurabilityPolicy::TransientLocal),
    ] {
        let plain = publishers_until_refused(&mut s, &format!("{tag}_plain"), durability, false);
        let carried = publishers_until_refused(&mut s, &format!("{tag}_carried"), durability, true);
        assert!(plain >= 2, "{tag}: the pools hold {plain} publisher(s)");
        assert_eq!(
            carried,
            plain / 2,
            "{tag}: {plain} plain publishers fit and {carried} companion ones"
        );
    }
}
