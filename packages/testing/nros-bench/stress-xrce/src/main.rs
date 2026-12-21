//! XRCE-DDS stress-test binary for large message and throughput testing.
//!
//! Dual-mode binary controlled by `MODE` env var:
//! - `MODE=talker`: publishes raw byte payloads
//! - `MODE=listener`: subscribes and validates payload integrity
//!
//! Environment variables:
//!   XRCE_AGENT_ADDR     — Agent UDP address (default: "127.0.0.1:2019")
//!   MODE                — "talker" or "listener" (default: "talker")
//!   PAYLOAD_SIZE        — Payload size in bytes (default: 64, minimum 16)
//!   PUBLISH_COUNT       — Number of messages to publish (default: 100)
//!   PUBLISH_INTERVAL_MS — Interval between publishes in ms (default: 10)
//!   EXPECTED_COUNT      — Messages to receive before exiting (default: 50)
//!   TIMEOUT_SECS        — Listener timeout in seconds (default: 30)

use nros::{Executor, ExecutorConfig};
use std::time::Instant;

/// Build a test payload with integrity markers.
///
/// Layout:
///   [0..4]   CDR header: 0x00, 0x01, 0x00, 0x00 (little-endian)
///   [4..8]   Sequence number (u32 LE)
///   [8..12]  Total payload size (u32 LE, including CDR header)
///   [12..N]  Fill pattern: byte[i] = ((i - 12) & 0xFF) as u8
fn build_payload(buf: &mut [u8], seq: u32, size: usize) {
    assert!(size >= 16 && size <= buf.len());
    buf[0] = 0x00;
    buf[1] = 0x01;
    buf[2] = 0x00;
    buf[3] = 0x00;
    buf[4..8].copy_from_slice(&seq.to_le_bytes());
    buf[8..12].copy_from_slice(&(size as u32).to_le_bytes());
    for (i, byte) in buf[12..size].iter_mut().enumerate() {
        *byte = (i & 0xFF) as u8;
    }
}

/// Validate a received payload. Returns (seq, valid).
fn validate_payload(data: &[u8], expected_size: usize) -> (u32, bool) {
    if data.len() < 16 {
        return (0, false);
    }
    if data[0] != 0x00 || data[1] != 0x01 || data[2] != 0x00 || data[3] != 0x00 {
        return (0, false);
    }
    let seq = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    let size_marker = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
    if size_marker != expected_size || data.len() != expected_size {
        return (seq, false);
    }
    for (i, &byte) in data[12..].iter().enumerate() {
        if byte != (i & 0xFF) as u8 {
            return (seq, false);
        }
    }
    (seq, true)
}

/// Issue 0470 — the topic this run publishes/subscribes on.
///
/// Was the hardcoded `/stress_test` for every mode of every test. Each XRCE
/// test starts its OWN agent, but an agent bridges its clients onto DDS, so on
/// one host at one domain a shared topic name is a shared bus: a 64-byte
/// talker's samples arrived in the 512-byte listener's subscription and were
/// reported `valid=false`. The distinct agent ports isolated the transport and
/// nothing above it.
fn topic() -> String {
    std::env::var("STRESS_TOPIC").unwrap_or_else(|_| "/stress_test".to_string())
}

fn run_talker() {
    let agent_addr =
        std::env::var("XRCE_AGENT_ADDR").unwrap_or_else(|_| "127.0.0.1:2019".to_string());
    let payload_size: usize = std::env::var("PAYLOAD_SIZE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(64);
    let publish_count: u32 = std::env::var("PUBLISH_COUNT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(100);
    let interval_ms: u64 = std::env::var("PUBLISH_INTERVAL_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(10);

    let actual_size = payload_size.max(16);

    eprintln!(
        "XRCE Stress Talker: agent={} size={} count={} interval={}ms",
        agent_addr, actual_size, publish_count, interval_ms
    );

    let config = ExecutorConfig::new(&agent_addr).node_name("xrce_stress_talker");
    // Phase 104.A — explicit RMW backend registration. The auto-ctor
    // in `.init_array` doesn't survive Rust's archive-walk linkage
    // when no symbol from the rlib is otherwise referenced.
    // GitHub #6985 -- no board here, so nothing else installs a log sink.
    nros_platform_cffi::log::init_default_if_none();
    nros_rmw_xrce_cffi::register().expect("Failed to register RMW backend");
    let mut executor = Executor::open(&config).expect("Failed to open XRCE session");

    let mut node = executor
        .create_node("xrce_stress_talker")
        .expect("Failed to create node");
    let topic = topic();
    let publisher = node
        // RAW: the payload is bytes of any size, typed `Int32` on the wire only,
        // and a typed publisher refuses a sample past its type's bound (#7460).
        .create_publisher_raw(
            &topic,
            <std_msgs::msg::Int32 as nros::RosMessage>::TYPE_NAME,
            <std_msgs::msg::Int32 as nros::RosMessage>::TYPE_HASH,
        )
        .expect("Failed to create publisher");

    // Stabilize connection
    executor.spin_once(core::time::Duration::from_millis(500));
    // How long to wait after creating the publisher before the first
    // publish. The Agent matches this writer to the listener's reader inside
    // its DDS stack, and a VOLATILE writer keeps nothing for a reader that
    // matches later, so a sample written before the match is lost. XRCE gives
    // the client no match status to wait on. Under load the match took longer
    // than the old fixed 500 ms: 6 of 32 loaded runs lost their samples, and 0
    // of 24 with a 3 s wait (issue 2978). 2000 ms keeps this bench measuring
    // the transport, not discovery.
    let startup_delay_ms: u64 = std::env::var("STARTUP_DELAY_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2000);
    std::thread::sleep(std::time::Duration::from_millis(startup_delay_ms));
    println!("Publishing...");

    let mut buf = vec![0u8; actual_size];
    let start = Instant::now();

    for seq in 0..publish_count {
        build_payload(&mut buf, seq, actual_size);
        match publisher.publish_serialized(&buf[..actual_size]) {
            Ok(()) => {
                println!("Published: seq={} size={}", seq, actual_size);
            }
            Err(e) => {
                eprintln!("Publish error: seq={} size={}: {:?}", seq, actual_size, e);
            }
        }
        executor.spin_once(core::time::Duration::from_millis(50));
        if interval_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(interval_ms));
        }
    }

    let elapsed = start.elapsed();
    println!(
        "PUBLISH_DONE: sent={} elapsed_ms={}",
        publish_count,
        elapsed.as_millis()
    );

    // Phase 160.H.1 — drain the reliable output stream + agent forward
    // queue before tearing down the XRCE session. Without this the
    // talker exits as soon as the last `uxr_buffer_topic` enqueues
    // locally; XRCE's session_delete is observed by the agent (TCP
    // FIN) before the reliable stream's outbound submessages cross to
    // the agent, dropping every queued PUBLISH at the agent's "client
    // gone" cleanup. With this drain, the burst-100 test reliably
    // delivers ≥3 samples (test threshold) instead of the trailing
    // sample only.
    for _ in 0..200 {
        executor.spin_once(core::time::Duration::from_millis(10));
    }

    let _ = executor.close();
}

fn run_listener() {
    let agent_addr =
        std::env::var("XRCE_AGENT_ADDR").unwrap_or_else(|_| "127.0.0.1:2019".to_string());
    let expected_count: usize = std::env::var("EXPECTED_COUNT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(50);
    let timeout_secs: u64 = std::env::var("TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(30);
    let payload_size: usize = std::env::var("PAYLOAD_SIZE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(64);

    let actual_size = payload_size.max(16);

    eprintln!(
        "XRCE Stress Listener: agent={} expected={} timeout={}s payload_size={}",
        agent_addr, expected_count, timeout_secs, actual_size
    );

    // Phase 574 W2 -- the receive buffer is a const generic, so the listener
    // picks the smallest class that holds the payload, and runs on a thread
    // whose stack holds that buffer (the subscription keeps it inline).
    let need = actual_size + 256;
    let stack = 4 * need + (8 << 20);
    let run = move || match need {
        n if n <= 16384 => listen::<16384>(agent_addr, expected_count, timeout_secs, actual_size),
        n if n <= 65536 => listen::<65536>(agent_addr, expected_count, timeout_secs, actual_size),
        n if n <= (256 << 10) + 256 => {
            listen::<{ (256 << 10) + 256 }>(agent_addr, expected_count, timeout_secs, actual_size)
        }
        n if n <= (1 << 20) + 256 => {
            listen::<{ (1 << 20) + 256 }>(agent_addr, expected_count, timeout_secs, actual_size)
        }
        n if n <= (4 << 20) + 256 => {
            listen::<{ (4 << 20) + 256 }>(agent_addr, expected_count, timeout_secs, actual_size)
        }
        _ => panic!("PAYLOAD_SIZE={actual_size} is above the largest receive class (4 MiB)"),
    };
    std::thread::Builder::new()
        .stack_size(stack)
        .spawn(run)
        .expect("spawning the listener thread")
        .join()
        .expect("the listener thread panicked");
}

fn listen<const RX: usize>(
    agent_addr: String,
    expected_count: usize,
    timeout_secs: u64,
    actual_size: usize,
) {
    let config = ExecutorConfig::new(&agent_addr).node_name("xrce_stress_listener");
    // Phase 104.A — explicit RMW backend registration. The auto-ctor
    // in `.init_array` doesn't survive Rust's archive-walk linkage
    // when no symbol from the rlib is otherwise referenced.
    // GitHub #6985 -- no board here, so nothing else installs a log sink.
    nros_platform_cffi::log::init_default_if_none();
    nros_rmw_xrce_cffi::register().expect("Failed to register RMW backend");
    let mut executor = Executor::open(&config).expect("Failed to open XRCE session");

    let mut node = executor
        .create_node("xrce_stress_listener")
        .expect("Failed to create node");
    let mut subscription = node
        .create_polling_subscription_sized::<std_msgs::msg::Int32, RX>(&topic())
        .expect("Failed to create subscriber");

    println!("Ready: listening");

    let start = Instant::now();
    let timeout = std::time::Duration::from_secs(timeout_secs);
    let mut received: usize = 0;
    let mut valid: usize = 0;
    let mut invalid: usize = 0;

    while received < expected_count && start.elapsed() < timeout {
        executor.spin_once(core::time::Duration::from_millis(50));

        // Phase 160.H.1 — drain all queued messages per spin tick.
        // Pair to the XRCE subscriber's N-deep ring (`XRCE_SUBSCRIBER_
        // RING_DEPTH`): a single `take_serialized` per outer iteration
        // would only pull the head and the rest of the ring would sit
        // until the next 50ms spin elapsed, which under a 100 Hz
        // publisher (~10 msgs per spin window) means the listener
        // can't keep up with the producer's burst.
        loop {
            match subscription.take_serialized() {
                Ok(Some(len)) => {
                    let (seq, is_valid) =
                        validate_payload(&subscription.buffer()[..len], actual_size);
                    received += 1;
                    if is_valid {
                        valid += 1;
                    } else {
                        invalid += 1;
                    }
                    println!("Received: seq={} size={} valid={}", seq, len, is_valid);
                    if received >= expected_count {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    eprintln!("Receive error: {:?}", e);
                    break;
                }
            }
        }
    }

    let elapsed = start.elapsed();
    println!(
        "RECV_DONE: received={} valid={} invalid={} elapsed_ms={}",
        received,
        valid,
        invalid,
        elapsed.as_millis()
    );

    let _ = executor.close();
}

fn main() {
    let mode = std::env::var("MODE").unwrap_or_else(|_| "talker".to_string());
    match mode.as_str() {
        "talker" => run_talker(),
        "listener" => run_listener(),
        other => {
            eprintln!("Unknown MODE={}, expected 'talker' or 'listener'", other);
            std::process::exit(1);
        }
    }
}
