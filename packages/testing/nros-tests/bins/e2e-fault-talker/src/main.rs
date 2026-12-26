//! E2E fault-injection talker (cross-process publisher fixture).
//!
//! Publishes `std_msgs/Int32` on `/chatter` every 200 ms, as the safety talker
//! does, and arms the fault named by its one argument (`corrupt`, `repeat`,
//! `reorder` or `loss`) for the sample whose data is [`FAULT_AT`], through the
//! zenoh backend's test-only `e2e_fault` hook. The safety listener's status
//! line for each sample then shows the fault: a CRC failure, a duplicate, a
//! gap then a duplicate, or a gap.
//!
//! With `companion` it stands in for a stock ROS 2 publisher with the E2E
//! companion library instead: each `Int32` goes out only as a companion frame
//! (`std_msgs/UInt8MultiArray` on `/si/e2e/chatter`, Data ID [`DATA_ID`]), and
//! the frames for data 10, 12, 14 and 16 are broken so a companion receiver
//! refuses them: a short header, a cut payload, a corrupted CRC and another
//! interface's Data ID. The odd data in between go out intact. Data 18 goes
//! out as frame 17 sent again, byte for byte (a replay: same counter, same
//! stamp), which a receiver judges repeated (GitHub #7719).
//!
//! Built with `cyclonedds` in place of `zenoh` (GitHub #7351), it publishes
//! over Cyclone DDS, and only `companion` runs: the fault modes arm the zenoh
//! backend's own hook.
//!
//! Paired with `tests/safety_e2e.rs`.

use log::{error, info};
use nros::prelude::*;
use nros_rmw::companion::{Header, TOPIC_PREFIX};
#[cfg(feature = "zenoh")]
use nros_rmw_zenoh::e2e_fault::{E2eFault, inject_next};
#[cfg(feature = "zenoh")]
use std_msgs::msg::Int32;

/// The data of the sample the fault is armed for. Late enough that the
/// listener has received samples before it, so its sequence tracker is
/// initialised and the fault is judged against it.
const FAULT_AT: i32 = 10;

/// The Data ID of `/chatter`'s companion frames.
// GitHub #7383.
const DATA_ID: u16 = 0x0101;

#[cfg(all(feature = "zenoh", feature = "cyclonedds"))]
compile_error!("pick one backend: `zenoh` or `cyclonedds`");

enum Mode {
    #[cfg(feature = "zenoh")]
    Fault(E2eFault),
    Companion,
}

fn main() {
    env_logger::init();
    let mode = match std::env::args().nth(1).as_deref() {
        #[cfg(feature = "zenoh")]
        Some("corrupt") => Mode::Fault(E2eFault::Corrupt),
        #[cfg(feature = "zenoh")]
        Some("repeat") => Mode::Fault(E2eFault::Repeat),
        #[cfg(feature = "zenoh")]
        Some("reorder") => Mode::Fault(E2eFault::Reorder),
        #[cfg(feature = "zenoh")]
        Some("loss") => Mode::Fault(E2eFault::Loss),
        Some("companion") => Mode::Companion,
        other => {
            eprintln!(
                "usage: e2e-fault-talker corrupt|repeat|reorder|loss|companion (got {other:?})"
            );
            std::process::exit(2);
        }
    };
    #[cfg(feature = "zenoh")]
    nros_rmw_zenoh::register().expect("register zenoh backend");
    #[cfg(feature = "cyclonedds")]
    nros_rmw_cyclonedds_sys::register().expect("register the Cyclone DDS backend");

    let ctx = nros::init().expect("nros::init failed");
    let cfg = ctx.config("talker");
    let mut executor: Executor = Executor::open(&cfg).expect("Failed to open session");

    match mode {
        #[cfg(feature = "zenoh")]
        Mode::Fault(fault) => {
            info!(
                "nros Native Talker (E2E fault {:?} at data {})",
                fault, FAULT_AT
            );
            let publisher = executor
                .create_node("talker")
                .expect("Failed to create node")
                .create_publisher::<Int32>("/chatter")
                .expect("Failed to create publisher");
            let mut count: i32 = 0;
            executor
                .register_timer(nros::TimerDuration::from_millis(200), move || {
                    if count == FAULT_AT {
                        inject_next("/chatter", fault);
                    }
                    let msg = Int32 { data: count };
                    match publisher.publish(&msg) {
                        Ok(()) => info!("Published: {}", count),
                        Err(e) => error!("Publish error: {:?}", e),
                    }
                    count = count.wrapping_add(1);
                })
                .expect("Failed to register publish timer");
        }
        Mode::Companion => {
            info!("nros Native Talker (E2E companion frames, Data ID {DATA_ID:#06x})");
            let companion = format!("{TOPIC_PREFIX}/chatter");
            let publisher = executor
                .create_node("talker")
                .expect("Failed to create node")
                .create_generic_publisher(
                    &companion,
                    "std_msgs::msg::dds_::UInt8MultiArray_",
                    "TypeHashNotSupported",
                )
                .expect("Failed to create the companion publisher");
            let mut count: i32 = 0;
            let mut counter: u8 = 0;
            let mut last: Vec<u8> = Vec::new();
            executor
                .register_timer(nros::TimerDuration::from_millis(200), move || {
                    // GitHub #7719 -- data 18 replays frame 17 exactly.
                    let replay = count == FAULT_AT + 8;
                    let frame = if replay {
                        last.clone()
                    } else {
                        companion_frame(count, counter)
                    };
                    // A refused frame does not move the receiver's counter, so
                    // only an intact one moves the sender's; nor does a replay.
                    if (count < FAULT_AT || count % 2 == 1 || count > FAULT_AT + 6) && !replay {
                        counter = counter.wrapping_add(1);
                    }
                    last.clone_from(&frame);
                    match publisher.publish_serialized(&uint8_multi_array(&frame)) {
                        Ok(()) => info!("Published: {}", count),
                        Err(e) => error!("Publish error: {:?}", e),
                    }
                    count = count.wrapping_add(1);
                })
                .expect("Failed to register publish timer");
        }
    }

    executor.spin(SpinOptions::default()).expect("spin error");
}

/// The companion frame for data `count`: intact, or broken one way for data
/// 10, 12, 14 and 16.
fn companion_frame(count: i32, counter: u8) -> Vec<u8> {
    // The message as `rmw_serialize` emits it: XCDR1 LE encapsulation, then
    // the `int32`.
    let mut payload = vec![0x00, 0x01, 0x00, 0x00];
    payload.extend_from_slice(&count.to_le_bytes());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let data_id = if count == FAULT_AT + 6 {
        DATA_ID + 1
    } else {
        DATA_ID
    };
    let header = Header::for_payload(data_id, counter, now, &payload).expect("a small payload");
    let mut frame = header.encode().to_vec();
    frame.extend_from_slice(&payload);
    match count {
        c if c == FAULT_AT => frame.truncate(5),
        c if c == FAULT_AT + 2 => {
            frame.pop();
        }
        c if c == FAULT_AT + 4 => {
            if let Some(last) = frame.last_mut() {
                *last ^= 0xFF;
            }
        }
        _ => {}
    }
    frame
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
