//! Every case of the companion-frame vector file gives its stated verdict.
//!
//! The file is the L4 contract's vectors, as play_launch carries them at
//! `src/play_launch_e2e/tests/vectors/e2e_companion.json` (play_launch main
//! 239b4bf0, sha256
//! 583492b53567e0903f668363469934a3254c5d74d269c161e799831b02b9a5ce), copied
//! here unchanged: the sender (the preloaded library on a stock ROS 2 node) is
//! tested against the same file, so a frame both sides agree on is the wire
//! format. Each case is one subscription; its frames arrive in order.
// GitHub #7325.

use nros_rmw::{
    PUBLISHER_GID_SIZE,
    companion::{CompanionVerifier, FrameFault, Header},
};
use serde_json::Value;

const VECTORS: &str = include_str!("vectors/e2e_companion.json");

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

/// A publisher GID per source label: one label, one publisher.
fn gid(label: &str) -> [u8; PUBLISHER_GID_SIZE] {
    let mut g = [0u8; PUBLISHER_GID_SIZE];
    for (i, b) in label.bytes().enumerate().take(PUBLISHER_GID_SIZE) {
        g[i] = b;
    }
    g[PUBLISHER_GID_SIZE - 1] = 0xA5;
    g
}

/// The verdict name the file uses for what the verifier returned.
fn verdict(r: &Result<(&[u8], nros_rmw::IntegrityStatus), FrameFault>) -> String {
    match r {
        Err(FrameFault::ShortHeader { .. }) => "short_header".into(),
        Err(FrameFault::LengthMismatch { .. }) => "length_mismatch".into(),
        Err(FrameFault::CrcMismatch) => "crc_mismatch".into(),
        Err(FrameFault::WrongDataId { .. }) => "wrong_data_id".into(),
        Ok((_, s)) if s.duplicate => "repeated".into(),
        Ok((_, s)) if s.gap > 0 => format!("lost:{}", s.gap),
        Ok((_, s)) if s.late => "late".into(),
        Ok(_) => "valid".into(),
    }
}

#[test]
fn every_vector_case_gives_its_stated_verdict() {
    let doc: Value = serde_json::from_str(VECTORS).expect("vector file parses");
    assert_eq!(doc["header_bytes"], 19);
    assert_eq!(doc["crc"]["name"], "CRC-32/ISO-HDLC");
    let cases = doc["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), 28, "the file this test was written against");

    let mut failures = Vec::new();
    let mut frames_seen = 0;
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let data_id = u16::try_from(case["data_id"].as_u64().unwrap()).unwrap();
        // `null` states no bound.
        let max_latency = case["max_latency_ms"]
            .as_u64()
            .map(|ms| u32::try_from(ms).unwrap());
        assert_eq!(
            case["companion_topic"].as_str().unwrap(),
            format!(
                "{}{}",
                nros_rmw::companion::TOPIC_PREFIX,
                case["topic"].as_str().unwrap()
            ),
            "{name}: the companion topic is the prefix plus the topic"
        );
        let mut v = CompanionVerifier::new(data_id);
        for (i, f) in case["frames"].as_array().unwrap().iter().enumerate() {
            frames_seen += 1;
            let sent = hex(f["frame_hex"].as_str().unwrap());
            let payload = hex(f["payload_hex"].as_str().unwrap());
            // The sender side: inputs give exactly `frame_hex`, unless the
            // case declares another length (a sender fault).
            if f.get("length").is_none() {
                let h = Header::for_payload(
                    u16::try_from(f["data_id"].as_u64().unwrap()).unwrap(),
                    u8::try_from(f["counter"].as_u64().unwrap()).unwrap(),
                    f["timestamp_ns"].as_u64().unwrap(),
                    &payload,
                )
                .unwrap();
                let mut built = h.encode().to_vec();
                built.extend_from_slice(&payload);
                assert_eq!(
                    built, sent,
                    "{name} frame {i}: the frame built from its inputs"
                );
            }
            let received = f
                .get("received_hex")
                .map(|r| hex(r.as_str().unwrap()))
                .unwrap_or_else(|| sent.clone());
            let now = i64::try_from(f["received_ns"].as_u64().unwrap()).unwrap();
            let source = Some(gid(f["source"].as_str().unwrap()));
            let r = v.verify(&received, source, now, max_latency);
            let got = verdict(&r);
            let want = f["verdict"].as_str().unwrap();
            if got != want {
                failures.push(format!("{name} frame {i}: got {got}, want {want}"));
            }
            if let Ok((p, status)) = r {
                if p != payload.as_slice() {
                    failures.push(format!("{name} frame {i}: delivered payload differs"));
                }
                // GitHub #7407 -- an age the receiver cannot judge is told apart
                // from a measured one (`age_unknown` in the file).
                let want_unknown = f.get("age_unknown").and_then(Value::as_bool) == Some(true);
                if status.age_ms.is_none() != want_unknown {
                    failures.push(format!(
                        "{name} frame {i}: age {:?}, want age_unknown {want_unknown}",
                        status.age_ms
                    ));
                }
            }
        }
    }
    assert_eq!(frames_seen, 69, "the file this test was written against");
    assert!(
        failures.is_empty(),
        "{} frame(s) disagree:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The vector file is the one play_launch pins: the same bytes on both sides.
#[test]
fn the_vector_file_is_the_one_play_launch_pins() {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(VECTORS.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        hex, "583492b53567e0903f668363469934a3254c5d74d269c161e799831b02b9a5ce",
        "the vector file changed: play_launch's copy must change with it"
    );
}

/// A nano-ros companion publisher sends every frame of the file byte for byte.
///
/// Each frame's sender inputs (Data ID, counter, timestamp, payload) go
/// through [`CompanionSender::write_message`], brought to the frame's counter
/// by sending frames before it, and the message's `data` must be the frame's
/// `frame_hex`. A frame that declares another length than its payload's is a
/// sender FAULT, which a correct sender cannot produce, so it is skipped.
// GitHub #7382.
#[test]
fn the_sender_reproduces_every_frame_of_the_file() {
    use nros_rmw::companion::{CompanionSender, UINT8_MULTI_ARRAY_PREFIX, message_bytes};
    let doc: Value = serde_json::from_str(VECTORS).expect("vector file parses");
    let mut checked = 0;
    for case in doc["cases"].as_array().expect("cases") {
        for f in case["frames"].as_array().expect("frames") {
            if f.get("length").is_some() {
                continue;
            }
            let data_id = f["data_id"].as_u64().unwrap() as u16;
            let counter = f["counter"].as_u64().unwrap() as u8;
            let ts = f["timestamp_ns"].as_u64().unwrap();
            let payload = hex(f["payload_hex"].as_str().unwrap());
            let want = hex(f["frame_hex"].as_str().unwrap());

            let mut sender = CompanionSender::new(data_id);
            let mut scratch = [0u8; 64];
            for _ in 0..counter {
                sender.write_message(0, &[], &mut scratch).unwrap();
            }
            assert_eq!(sender.counter(), counter);
            let mut out = vec![0u8; message_bytes(payload.len())];
            let n = sender.write_message(ts, &payload, &mut out).unwrap();
            assert_eq!(n, out.len());
            assert_eq!(&out[..4], &[0x00, 0x01, 0x00, 0x00], "{}", case["name"]);
            assert_eq!(&out[4..12], &[0u8; 8], "{}: empty layout", case["name"]);
            assert_eq!(
                u32::from_le_bytes(out[12..16].try_into().unwrap()) as usize,
                want.len(),
                "{}: data length",
                case["name"]
            );
            assert_eq!(
                &out[UINT8_MULTI_ARRAY_PREFIX..],
                &want[..],
                "{}: counter {counter}",
                case["name"]
            );
            assert_eq!(
                nros_rmw::companion::frame_in(&out).unwrap(),
                UINT8_MULTI_ARRAY_PREFIX..out.len(),
                "the receiver finds the frame where the sender put it"
            );
            assert_eq!(sender.counter(), counter.wrapping_add(1));
            checked += 1;
        }
    }
    assert!(checked > 40, "only {checked} frames checked");
}

/// A buffer too small leaves the counter where it was.
#[test]
fn a_frame_that_does_not_fit_is_not_counted() {
    use nros_rmw::companion::{CompanionSender, message_bytes};
    let mut sender = CompanionSender::new(0x0101);
    let mut out = vec![0u8; message_bytes(8) - 1];
    assert_eq!(sender.write_message(1, &[0u8; 8], &mut out), None);
    assert_eq!(sender.counter(), 0);
}
