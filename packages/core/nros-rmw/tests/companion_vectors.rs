//! Every case of the companion-frame vector file gives its stated verdict.
//!
//! The file is play_launch's `src/play_launch_e2e/tests/vectors/e2e_companion.json`
//! at play_launch main 2952320b (sha256
//! 953ce1509a61081ca78ce08c6d1e114c3c9934dbc550787af6153a18937be9ea), copied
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
    assert_eq!(cases.len(), 24, "the file this test was written against");

    let mut failures = Vec::new();
    let mut frames_seen = 0;
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let data_id = u16::try_from(case["data_id"].as_u64().unwrap()).unwrap();
        let max_latency = u32::try_from(case["max_latency_ms"].as_u64().unwrap()).unwrap();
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
            let r = v.verify(&received, source, now, Some(max_latency));
            let got = verdict(&r);
            let want = f["verdict"].as_str().unwrap();
            if got != want {
                failures.push(format!("{name} frame {i}: got {got}, want {want}"));
            }
            if let Ok((p, _)) = r {
                if p != payload.as_slice() {
                    failures.push(format!("{name} frame {i}: delivered payload differs"));
                }
            }
        }
    }
    assert_eq!(frames_seen, 59, "the file this test was written against");
    assert!(
        failures.is_empty(),
        "{} frame(s) disagree:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
