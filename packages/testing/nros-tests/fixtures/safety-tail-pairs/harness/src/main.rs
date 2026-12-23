//! One side of a safety-tail pair (`tests/safety_tail_pairs.rs`).
//!
//!   tailpair pub <locator>   publish 60 std_msgs/Int32 CDR frames on
//!                            /safety_tail_pair, 50 ms apart, after 2 s
//!   tailpair sub <locator>   print `ready` on stderr once its subscription is
//!                            declared, then take until all 60 arrived (plus
//!                            300 ms for any extra), or no frame came for 10 s
//!                            (30 s before the first), then print one summary
//!                            line on stdout
//!
//! The receiver's patience is counted from its last frame, not from its start
//! (GitHub #6223, #5363): a fixed window from start ran out under a loaded
//! runner while the sender was still sending, and the summary read as frames
//! lost (`received=41`). The test starts the sender only after `ready`.
//!
//! Built three times by `build.sh`: against the previous release (old wire
//! format) and this tree, both with `safety-e2e` (`--features safety`), and
//! against this tree without it. With `safety` the receiver counts
//! `take_validated` results by `crc_valid` and sums the gaps; without it,
//! samples whose message info carries a publication sequence number.
use nros_rmw::{
    Publisher, QoSProfile, Session as _, SessionMode, Subscription as _, TopicInfo, Transport,
    TransportConfig,
};
use nros_rmw_zenoh::ZenohTransport;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (role, locator) = (args[1].as_str(), args[2].as_str());
    let config = TransportConfig {
        locator: Some(locator),
        mode: SessionMode::Client,
        properties: &[("multicast_scouting", "false")],
        node_name: if role == "pub" {
            "tail_pub"
        } else {
            "tail_sub"
        },
        namespace: "",
        domain_id: 0,
    };
    let mut s = ZenohTransport::open(&config).expect("open");
    let topic = TopicInfo::new(
        "/safety_tail_pair",
        "std_msgs::msg::dds_::Int32_",
        "TypeHashNotSupported",
    );
    if role == "pub" {
        let p = s
            .create_publisher(&topic, QoSProfile::default())
            .expect("publisher");
        std::thread::sleep(Duration::from_secs(2));
        for i in 0..60i32 {
            let mut cdr = vec![0x00, 0x01, 0x00, 0x00];
            cdr.extend_from_slice(&i.to_le_bytes());
            p.publish_raw(&cdr).expect("publish");
            let _ = s.drive_io(10);
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_secs(1));
        return;
    }
    let mut sub = s
        .create_subscription(&topic, QoSProfile::default())
        .expect("subscription");
    let _ = s.drive_io(10);
    eprintln!("ready");
    // How long to wait for the next frame: 30 s for the first (the sender
    // starts after `ready`, waits 2 s and may be slow to open), 10 s after
    // each one.
    let mut deadline = Instant::now() + Duration::from_secs(30);
    let mut buf = [0u8; 64];
    // Once all 60 arrived, 300 ms more, so a duplicate would still be counted.
    let mut all_at: Option<Instant> = None;
    fn done_at(at: &mut Option<Instant>) -> Instant {
        *at.get_or_insert_with(|| Instant::now() + Duration::from_millis(300))
    }
    #[cfg(feature = "safety")]
    {
        let (mut ok, mut bad, mut none, mut gaps, mut n) = (0, 0, 0, 0i64, 0);
        while Instant::now() < deadline {
            let _ = s.drive_io(50);
            if n >= 60 && Instant::now() >= done_at(&mut all_at) {
                break;
            }
            while let Ok(Some((_, st))) = sub.take_validated(&mut buf) {
                n += 1;
                deadline = Instant::now() + Duration::from_secs(10);
                gaps += st.gap as i64;
                match st.crc_valid {
                    Some(true) => ok += 1,
                    Some(false) => bad += 1,
                    None => none += 1,
                }
            }
        }
        println!("received={n} crc_ok={ok} crc_bad={bad} crc_unchecked={none} gaps={gaps}");
    }
    #[cfg(not(feature = "safety"))]
    {
        let (mut n, mut with_seq) = (0, 0);
        while Instant::now() < deadline {
            let _ = s.drive_io(50);
            if n >= 60 && Instant::now() >= done_at(&mut all_at) {
                break;
            }
            while let Ok(Some((_, info))) = sub.take_serialized_with_info(&mut buf) {
                n += 1;
                deadline = Instant::now() + Duration::from_secs(10);
                if info.is_some_and(|i| i.publication_sequence_number() > 0) {
                    with_seq += 1;
                }
            }
        }
        println!("received={n} with_sequence_number={with_seq}");
    }
}
