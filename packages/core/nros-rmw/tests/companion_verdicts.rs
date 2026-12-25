//! Every companion frame that is not valid is reported to the fault hook
//! exactly once, with its topic, verdict and Data ID; a valid frame is not
//! reported; and a plain subscription is not handed a repeated or late
//! message.
// GitHub #7719.

use std::sync::Mutex;

use nros_rmw::{
    FRESHNESS_STAMP_FLOOR_NS,
    companion::{
        CompanionFault, CompanionReceiver, FrameFault, HEADER_LEN, Header, Judged, Received,
        TOPIC_PREFIX, Verdict, set_fault_hook,
    },
};

/// (topic, data_id, verdict, refused, reported) per report.
type Seen = (String, u16, Verdict, u32, u32);
static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
/// The hook is process-wide: one test at a time.
static SERIAL: Mutex<()> = Mutex::new(());

fn record(f: &CompanionFault<'_>) {
    SEEN.lock().unwrap().push((
        f.topic.to_string(),
        f.data_id,
        f.verdict,
        f.refused,
        f.reported,
    ));
}

const NOW: i64 = FRESHNESS_STAMP_FLOOR_NS + 1_000_000_000_000;
const MS: i64 = 1_000_000;
const DATA_ID: u16 = 0x0107;
const GID_A: [u8; 24] = [0xA; 24];
const GID_B: [u8; 24] = [0xB; 24];

fn frame(counter: u8, stamp_ns: i64) -> Vec<u8> {
    let payload = [1u8, 2, 3, 4];
    let h = Header::for_payload(DATA_ID, counter, stamp_ns as u64, &payload).unwrap();
    let mut out = h.encode().to_vec();
    out.extend_from_slice(&payload);
    assert_eq!(out.len(), HEADER_LEN + payload.len());
    out
}

fn judged(lost: u64, repeated: bool, late: bool, age_ms: Option<u32>, withheld: bool) -> Verdict {
    Verdict::Judged(Judged {
        lost,
        repeated,
        late,
        age_ms,
        publisher_changed: false,
        withheld,
    })
}

/// Feed `frames` (counter, stamp, gid) to a receiver; what each one yielded
/// (`'m'` message, `'w'` withheld, `'r'` refused) and what was reported.
fn run(
    plain: bool,
    max_latency_ms: Option<u32>,
    frames: &[(Vec<u8>, [u8; 24])],
) -> (String, Vec<Seen>) {
    SEEN.lock().unwrap().clear();
    set_fault_hook(Some(record));
    let topic = format!("{TOPIC_PREFIX}/planning/trajectory");
    let mut rx = CompanionReceiver::new(DATA_ID, &topic, max_latency_ms, plain);
    let mut out = String::new();
    for (f, gid) in frames {
        out.push(match rx.receive(f, Some(*gid), NOW) {
            Received::Message(..) => 'm',
            Received::Withheld(_) => 'w',
            Received::Refused(_) => 'r',
        });
    }
    set_fault_hook(None);
    (out, SEEN.lock().unwrap().clone())
}

#[test]
fn a_valid_stream_reports_nothing() {
    let _g = SERIAL.lock().unwrap();
    let frames: Vec<_> = (0..5u8).map(|c| (frame(c, NOW - 5 * MS), GID_A)).collect();
    let (out, seen) = run(true, Some(100), &frames);
    assert_eq!(out, "mmmmm");
    assert!(seen.is_empty(), "a valid frame is never reported: {seen:?}");
}

#[test]
fn each_bad_frame_is_reported_once_with_topic_verdict_and_data_id() {
    let _g = SERIAL.lock().unwrap();
    let mut corrupt = frame(1, NOW - 5 * MS);
    *corrupt.last_mut().unwrap() ^= 0xFF;
    let mut cut = frame(1, NOW - 5 * MS);
    cut.pop();
    let other_id = {
        let p = [1u8, 2, 3, 4];
        let h = Header::for_payload(0xFEFE, 1, (NOW - 5 * MS) as u64, &p).unwrap();
        let mut v = h.encode().to_vec();
        v.extend_from_slice(&p);
        v
    };
    let frames = vec![
        (frame(0, NOW - 5 * MS), GID_A),   // valid
        (corrupt, GID_A),                  // CRC
        (cut, GID_A),                      // length
        (other_id, GID_A),                 // wrong Data ID
        (vec![0u8; 3], GID_A),             // short header
        (frame(0, NOW - 5 * MS), GID_A),   // repeated
        (frame(3, NOW - 5 * MS), GID_A),   // after two lost
        (frame(4, NOW - 500 * MS), GID_A), // late
        (frame(5, 0), GID_A),              // age unknown under a bound
        (frame(9, NOW - 5 * MS), GID_B),   // another publisher
        (frame(10, NOW - 5 * MS), GID_B),  // valid
    ];
    let (out, seen) = run(true, Some(100), &frames);
    assert_eq!(out, "mrrrrwmwwmm");
    let topic = "/planning/trajectory".to_string();
    let expect: Vec<Seen> = vec![
        (
            topic.clone(),
            DATA_ID,
            Verdict::Refused(FrameFault::CrcMismatch),
            1,
            1,
        ),
        (
            topic.clone(),
            DATA_ID,
            Verdict::Refused(FrameFault::LengthMismatch {
                declared: 4,
                received: 3,
            }),
            2,
            2,
        ),
        (
            topic.clone(),
            DATA_ID,
            Verdict::Refused(FrameFault::WrongDataId {
                carried: 0xFEFE,
                expected: DATA_ID,
            }),
            3,
            3,
        ),
        (
            topic.clone(),
            DATA_ID,
            Verdict::Refused(FrameFault::ShortHeader { received: 3 }),
            4,
            4,
        ),
        (
            topic.clone(),
            DATA_ID,
            judged(0, true, false, Some(5), true),
            4,
            5,
        ),
        (
            topic.clone(),
            DATA_ID,
            judged(2, false, false, Some(5), false),
            4,
            6,
        ),
        (
            topic.clone(),
            DATA_ID,
            judged(0, false, true, Some(500), true),
            4,
            7,
        ),
        (
            topic.clone(),
            DATA_ID,
            judged(0, false, true, None, true),
            4,
            8,
        ),
        (
            topic.clone(),
            DATA_ID,
            Verdict::Judged(Judged {
                lost: 0,
                repeated: false,
                late: false,
                age_ms: Some(5),
                publisher_changed: true,
                withheld: false,
            }),
            4,
            9,
        ),
    ];
    assert_eq!(seen, expect);
}

#[test]
fn a_subscription_told_verdicts_is_handed_every_message() {
    let _g = SERIAL.lock().unwrap();
    let frames = vec![
        (frame(0, NOW - 5 * MS), GID_A),
        (frame(0, NOW - 5 * MS), GID_A),   // repeated
        (frame(1, NOW - 500 * MS), GID_A), // late
    ];
    let (out, seen) = run(false, Some(100), &frames);
    assert_eq!(
        out, "mmm",
        "only a plain subscription has messages withheld"
    );
    let verdicts: Vec<_> = seen.into_iter().map(|s| s.2).collect();
    assert_eq!(
        verdicts,
        vec![
            judged(0, true, false, Some(5), false),
            judged(0, false, true, Some(500), false),
        ]
    );
}

#[test]
fn with_no_bound_nothing_is_late() {
    let _g = SERIAL.lock().unwrap();
    let frames = vec![(frame(0, NOW - 500 * MS), GID_A), (frame(1, 0), GID_A)];
    let (out, seen) = run(true, None, &frames);
    assert_eq!(out, "mm");
    assert!(seen.is_empty(), "{seen:?}");
}
