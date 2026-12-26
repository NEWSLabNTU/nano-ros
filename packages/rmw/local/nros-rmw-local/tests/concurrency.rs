//! The local backend's state is one lock for the process, reached from every
//! thread that publishes or takes. Two levels of a multi-level image, or a
//! level and an application task, do exactly that; so does this test, with
//! real threads.
//!
//! Before the lock was the port's mutex, it was whatever `nros_rmw::sync`
//! feature the build graph happened to select: a `spin::Mutex` (a more urgent
//! level spinning on a lock a preempted one holds never yields, so one core
//! hangs) or a `RefCell` marked `Sync` (a data race). The race shows here as a
//! lost or corrupted message, or as a `RefCell` borrow panic.
// GitHub #7896.

use nros_rmw::{Publisher, QoSProfile, Rmw, RmwConfig, Session, Subscription, TopicInfo};
use nros_rmw_local::LocalRmw;

const TY: &str = "std_msgs::msg::dds_::UInt32_";
const PUBLISHERS: u32 = 3;
const PER_PUBLISHER: u32 = 20_000;

/// Three threads publish tagged counters while a fourth takes. Every message
/// a publisher sent arrives exactly once, intact and in its own order, and
/// none is dropped: the subscription is KEEP_ALL, so a full ring refuses the
/// publish and the publisher retries.
#[test]
fn concurrent_publishers_and_a_taker_lose_and_corrupt_nothing() {
    let mut s = LocalRmw.open(&RmwConfig::default()).unwrap();
    let qos = QoSProfile::QOS_PROFILE_DEFAULT.keep_all();
    let topic = TopicInfo::new("/stress", TY, "");
    let mut sub = s.create_subscription(&topic, qos).unwrap();
    let pubs: Vec<_> = (0..PUBLISHERS)
        .map(|_| s.create_publisher(&topic, qos).unwrap())
        .collect();

    std::thread::scope(|sc| {
        for (id, p) in pubs.iter().enumerate() {
            sc.spawn(move || {
                for n in 0..PER_PUBLISHER {
                    let mut msg = [0u8; 8];
                    msg[..4].copy_from_slice(&(id as u32).to_le_bytes());
                    msg[4..].copy_from_slice(&n.to_le_bytes());
                    // KEEP_ALL into a full ring is refused, never dropped:
                    // retry until the taker makes room.
                    while p.publish_raw(&msg).is_err() {
                        std::thread::yield_now();
                    }
                }
            });
        }
        let mut next = [0u32; PUBLISHERS as usize];
        let mut buf = [0u8; 16];
        let total = PUBLISHERS * PER_PUBLISHER;
        let mut got = 0;
        // A publisher that died (a panic under the old lock) leaves the taker
        // waiting forever: fail on a stall instead of timing out.
        let mut last_progress = std::time::Instant::now();
        while got < total {
            assert!(
                last_progress.elapsed() < std::time::Duration::from_secs(10),
                "no message for 10 s after {got} of {total}: a publisher stopped"
            );
            match sub.take_serialized(&mut buf).unwrap() {
                Some(len) => {
                    assert_eq!(len, 8, "a message came back with the wrong length");
                    let id = u32::from_le_bytes(buf[..4].try_into().unwrap()) as usize;
                    let n = u32::from_le_bytes(buf[4..8].try_into().unwrap());
                    assert!(id < PUBLISHERS as usize, "a corrupted publisher tag: {id}");
                    assert_eq!(n, next[id], "publisher {id}: lost or reordered message");
                    next[id] += 1;
                    got += 1;
                    last_progress = std::time::Instant::now();
                }
                None => std::thread::yield_now(),
            }
        }
        assert_eq!(next, [PER_PUBLISHER; PUBLISHERS as usize]);
    });
}
