//! Zenoh stress-test binary for large message and throughput testing.
//!
//! Multi-mode binary controlled by `MODE` env var:
//! - `MODE=talker`: publishes raw byte payloads
//! - `MODE=listener`: subscribes and validates payload integrity
//! - `MODE=ping` / `MODE=pong`: round-trip latency, both sides spinning
//! - `MODE=source` / `MODE=sink`: open-loop saturation throughput, both sides
//!   spinning, so a single-threaded build is measured on equal terms
//!
//! # Usage
//!
//! ```bash
//! # Terminal 1: zenohd
//! ZENOH_CONFIG_OVERRIDE='listen/endpoints=["tcp/127.0.0.1:7447"];scouting/multicast/enabled=false' ros2 run rmw_zenoh_cpp rmw_zenohd
//!
//! # Terminal 2: listener
//! MODE=listener PAYLOAD_SIZE=512 EXPECTED_COUNT=20 \
//!     cargo run -p native-rs-zenoh-stress-test
//!
//! # Terminal 3: talker
//! MODE=talker PAYLOAD_SIZE=512 PUBLISH_COUNT=20 \
//!     cargo run -p native-rs-zenoh-stress-test
//! ```

use nros::prelude::*;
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
    // CDR header (little-endian)
    buf[0] = 0x00;
    buf[1] = 0x01;
    buf[2] = 0x00;
    buf[3] = 0x00;
    // Sequence number
    buf[4..8].copy_from_slice(&seq.to_le_bytes());
    // Total size marker
    buf[8..12].copy_from_slice(&(size as u32).to_le_bytes());
    // Fill pattern
    for (i, byte) in buf[12..size].iter_mut().enumerate() {
        *byte = (i & 0xFF) as u8;
    }
}

/// Validate a received payload. Returns (seq, valid).
fn validate_payload(data: &[u8], expected_size: usize) -> (u32, bool) {
    if data.len() < 16 {
        return (0, false);
    }
    // Check CDR header
    if data[0] != 0x00 || data[1] != 0x01 || data[2] != 0x00 || data[3] != 0x00 {
        return (0, false);
    }
    let seq = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    let size_marker = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
    if size_marker != expected_size || data.len() != expected_size {
        return (seq, false);
    }
    // Check fill pattern
    for (i, &byte) in data[12..].iter().enumerate() {
        if byte != (i & 0xFF) as u8 {
            return (seq, false);
        }
    }
    (seq, true)
}

// Every publisher here is RAW. The payloads are bytes of any size, typed
// `Int32` on the wire only so the two ends match, and a typed publisher refuses
// a sample past its type's bound (12 bytes for `Int32`).
// GitHub #7303, #7460.
fn run_talker() {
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

    // Phase 282 W3 (#145) — TX_EXPRESS=1 marks the publisher express: its
    // samples bypass tx batching (wire EXPRESS flag) in a batching image.
    let tx_express = std::env::var("TX_EXPRESS")
        .map(|v| v == "1")
        .unwrap_or(false);

    let actual_size = payload_size.max(16);

    eprintln!(
        "Stress Talker: size={} count={} interval={}ms express={}",
        actual_size, publish_count, interval_ms, tx_express
    );

    let config = ExecutorConfig::from_env().node_name("stress_talker");
    // Phase 115.L.5 — install zenoh-pico C-vtable backend.

    // Phase 104.A — explicit RMW backend registration. The auto-ctor
    // in `.init_array` doesn't survive Rust's archive-walk linkage
    // when no symbol from the rlib is otherwise referenced.
    // GitHub #6985 -- no board here, so nothing else installs a log sink.
    nros_platform_cffi::log::init_default_if_none();
    nros_rmw_zenoh::register().expect("Failed to register RMW backend");
    let mut executor: Executor = Executor::open(&config).expect("Failed to open session");

    let mut node = executor
        .create_node("stress_talker")
        .expect("Failed to create node");

    let publisher = node
        .create_publisher_raw_with_qos(
            "/stress_test",
            <std_msgs::msg::Int32 as RosMessage>::TYPE_NAME,
            <std_msgs::msg::Int32 as RosMessage>::TYPE_HASH,
            nros::QoSProfile::RELIABLE.tx_express(tx_express),
        )
        .expect("Failed to create publisher");

    // Stabilize connection
    std::thread::sleep(std::time::Duration::from_secs(1));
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
}

fn run_listener() {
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
        "Stress Listener: expected={} timeout={}s payload_size={}",
        expected_count, timeout_secs, actual_size
    );

    // Phase 574 W2 -- the receive buffer is a const generic, so the listener
    // picks the smallest class that holds the payload, and runs on a thread
    // whose stack holds that buffer (the subscription keeps it inline).
    let slack = 256;
    let need = actual_size + slack;
    let stack = 4 * need + (8 << 20);
    let run = move || match need {
        n if n <= 65536 => listen::<65536>(expected_count, timeout_secs, actual_size),
        n if n <= (256 << 10) + 256 => {
            listen::<{ (256 << 10) + 256 }>(expected_count, timeout_secs, actual_size)
        }
        n if n <= (1 << 20) + 256 => {
            listen::<{ (1 << 20) + 256 }>(expected_count, timeout_secs, actual_size)
        }
        n if n <= (4 << 20) + 256 => {
            listen::<{ (4 << 20) + 256 }>(expected_count, timeout_secs, actual_size)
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

fn listen<const RX: usize>(expected_count: usize, timeout_secs: u64, actual_size: usize) {
    let config = ExecutorConfig::from_env().node_name("stress_listener");
    // Phase 104.A — explicit RMW backend registration. The auto-ctor
    // in `.init_array` doesn't survive Rust's archive-walk linkage
    // when no symbol from the rlib is otherwise referenced.
    // GitHub #6985 -- no board here, so nothing else installs a log sink.
    nros_platform_cffi::log::init_default_if_none();
    nros_rmw_zenoh::register().expect("Failed to register RMW backend");
    let mut executor: Executor = Executor::open(&config).expect("Failed to open session");

    let mut node = executor
        .create_node("stress_listener")
        .expect("Failed to create node");

    let mut subscription = node
        .create_polling_subscription_with_qos::<std_msgs::msg::Int32, RX>(
            "/stress_test",
            nros::QoSProfile::RELIABLE,
        )
        .expect("Failed to create subscription");

    println!("Ready: listening");

    let start = Instant::now();
    let timeout = std::time::Duration::from_secs(timeout_secs);
    let mut received: usize = 0;
    let mut valid: usize = 0;
    let mut invalid: usize = 0;
    // Phase 282 W3 (#145) — arrival-gap accounting: a batched publisher
    // delivers in flush-cadence bursts (many inter-arrival gaps ≈ the flush
    // period), an express publisher delivers continuously (no such gaps).
    // GAP_THRESHOLD_MS (default 25 = half the default 50 ms flush cadence)
    // sets the "quantized" cutoff.
    let gap_threshold_ms: u128 = std::env::var("GAP_THRESHOLD_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(25);
    let mut last_arrival: Option<Instant> = None;
    let mut gaps_over: usize = 0;
    let mut max_gap_ms: u128 = 0;

    while received < expected_count && start.elapsed() < timeout {
        match subscription.take_serialized() {
            Ok(Some(len)) => {
                let now = Instant::now();
                if let Some(prev) = last_arrival {
                    let gap = now.duration_since(prev).as_millis();
                    max_gap_ms = max_gap_ms.max(gap);
                    if gap > gap_threshold_ms {
                        gaps_over += 1;
                    }
                }
                last_arrival = Some(now);
                let (seq, is_valid) = validate_payload(&subscription.buffer()[..len], actual_size);
                received += 1;
                if is_valid {
                    valid += 1;
                } else {
                    invalid += 1;
                }
                println!("Received: seq={} size={} valid={}", seq, len, is_valid);
            }
            Ok(None) => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(e) => {
                eprintln!("Receive error: {:?}", e);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }

    let elapsed = start.elapsed();
    let overflow_drops = nros_rmw_zenoh::overflow_drops_total();
    println!(
        "RECV_DONE: received={} valid={} invalid={} overflow_drops={} elapsed_ms={} \
         gaps_over_{}ms={} max_gap_ms={}",
        received,
        valid,
        invalid,
        overflow_drops,
        elapsed.as_millis(),
        gap_threshold_ms,
        gaps_over,
        max_gap_ms
    );
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

/// CPU time this process has used (user + system), from `/proc/self/stat`.
fn cpu_time() -> std::time::Duration {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    // Fields after the `)` that ends the command name: utime is the 12th,
    // stime the 13th (fields 14 and 15 of the whole line).
    let rest = stat.rsplit_once(')').map(|(_, r)| r).unwrap_or("");
    // Field 3 (the state letter) is the first after the `)`, so every field
    // keeps its position; a non-number parses as 0.
    let f: Vec<u64> = rest
        .split_whitespace()
        .map(|x| x.parse().unwrap_or(0))
        .collect();
    let ticks = f.get(11).copied().unwrap_or(0) + f.get(12).copied().unwrap_or(0);
    // Linux reports these in clock ticks of 1/100 s (USER_HZ).
    std::time::Duration::from_millis(ticks * 10)
}

/// Round-trip latency over zenoh, for RFC-0151 D18's threading-mode
/// comparison (#6456): `MODE=ping` publishes a sequence number on
/// `/nros_ping` every `PERIOD_MS`, `MODE=pong` echoes it on `/nros_pong`, and
/// ping prints the round-trip distribution. Both drive the executor with
/// `spin_once(SPIN_MS)` the same way in either mode, so a single-threaded
/// build (`NROS_ZENOH_MULTI_THREAD=0`, the read inside the spin) and a
/// threaded one (`zpico_exec` reads) are compared on equal terms.
fn run_ping() {
    let samples = env_u64("SAMPLES", 2000) as usize;
    let warmup = env_u64("WARMUP", 100) as usize;
    let period = std::time::Duration::from_millis(env_u64("PERIOD_MS", 10));
    let spin = std::time::Duration::from_millis(env_u64("SPIN_MS", 10));
    let size = (env_u64("PAYLOAD_SIZE", 64) as usize).max(16);
    assert!(
        size <= FLOOD_MAX,
        "PAYLOAD_SIZE={size} is above {FLOOD_MAX}"
    );
    // How long a ping waits for its echo before counting it lost.
    let reply_timeout = std::time::Duration::from_millis(env_u64("REPLY_TIMEOUT_MS", 1000));
    let config = ExecutorConfig::from_env().node_name("bench_ping");
    // GitHub #6985 -- no board here, so nothing else installs a log sink.
    nros_platform_cffi::log::init_default_if_none();
    nros_rmw_zenoh::register().expect("Failed to register RMW backend");
    let mut executor: Executor = Executor::open(&config).expect("Failed to open session");
    let mut node = executor.create_node("bench_ping").expect("create node");
    let publisher = node
        .create_publisher_raw_with_qos(
            "/nros_ping",
            <std_msgs::msg::Int32 as RosMessage>::TYPE_NAME,
            <std_msgs::msg::Int32 as RosMessage>::TYPE_HASH,
            nros::QoSProfile::RELIABLE,
        )
        .expect("ping publisher");
    let mut pong = node
        .create_polling_subscription_raw_sized::<FLOOD_MAX>(
            "/nros_pong",
            <std_msgs::msg::Int32 as RosMessage>::TYPE_NAME,
            <std_msgs::msg::Int32 as RosMessage>::TYPE_HASH,
        )
        .expect("pong subscription");
    let settle = Instant::now();
    while settle.elapsed() < std::time::Duration::from_secs(1) {
        executor.spin_once(spin);
    }
    println!("Ready: ping");

    let mut buf = vec![0u8; size];
    let mut rtts: Vec<u64> = Vec::with_capacity(samples);
    let mut lost = 0usize;
    // GitHub #7201 -- a put on a session whose link is down (a router
    // restart) fails, and that sample is lost like one whose echo never came.
    let mut publish_failed = 0usize;
    // The longest stretch between two measured pings that got their echo: the
    // outage a reconnect costs, as ping saw it.
    let mut prev_reply: Option<Instant> = None;
    let mut max_gap = std::time::Duration::ZERO;
    // The last measured ping that got its echo: after a long callback on the
    // echo side, echoes resume only if the session survived it.
    let mut last_reply: Option<u32> = None;
    let cpu0 = cpu_time();
    let wall0 = Instant::now();
    for seq in 0..(warmup + samples) as u32 {
        let release = Instant::now();
        build_payload(&mut buf, seq, size);
        if publisher.publish_serialized(&buf).is_err() {
            if seq as usize >= warmup {
                lost += 1;
                publish_failed += 1;
            }
            // Keep driving the session so it can reconnect, for one period.
            while release.elapsed() < period {
                executor.spin_once(spin);
            }
            continue;
        }
        let mut got = false;
        while release.elapsed() < reply_timeout {
            executor.spin_once(spin);
            while let Ok(Some(len)) = pong.take_serialized() {
                let (s, _) = validate_payload(&pong.buffer()[..len], size);
                if s == seq {
                    got = true;
                }
            }
            if got {
                break;
            }
        }
        let rtt = release.elapsed();
        if seq as usize >= warmup {
            if got {
                rtts.push(rtt.as_micros() as u64);
                last_reply = Some(seq - warmup as u32);
                if let Some(prev) = prev_reply {
                    max_gap = max_gap.max(release.duration_since(prev));
                }
                prev_reply = Some(release);
            } else {
                lost += 1;
            }
        }
        if let Some(rest) = period.checked_sub(release.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    let wall = wall0.elapsed();
    let cpu = cpu_time().saturating_sub(cpu0);
    rtts.sort_unstable();
    let q = |p: f64| {
        rtts.get(((rtts.len() as f64 - 1.0) * p).round() as usize)
            .copied()
            .unwrap_or(0)
    };
    println!(
        "PING_DONE: samples={} lost={} publish_failed={} max_gap_ms={} rtt_us_min={} median={} \
         p99={} max={} cpu_ms={} wall_ms={} last_reply={}",
        rtts.len(),
        lost,
        publish_failed,
        max_gap.as_millis(),
        q(0.0),
        q(0.5),
        q(0.99),
        q(1.0),
        cpu.as_millis(),
        wall.as_millis(),
        last_reply.map_or("none".to_string(), |s| s.to_string())
    );
}

/// The echo side of [`run_ping`]. `BUSY_US` spins that long inside each echo,
/// a stand-in for a long callback (the lease-starvation question of #6456).
/// `BUSY_ONCE_US` spins that long once more, inside echo number `BUSY_AT`, so
/// a single long callback can be set against the session's keep-alives: if
/// the session survives it, echoes resume, and ping's `last_reply` reaches
/// its last samples.
fn run_pong() {
    let spin = std::time::Duration::from_millis(env_u64("SPIN_MS", 10));
    let busy = std::time::Duration::from_micros(env_u64("BUSY_US", 0));
    let busy_once = std::time::Duration::from_micros(env_u64("BUSY_ONCE_US", 0));
    let busy_at = env_u64("BUSY_AT", 50);
    let secs = env_u64("DURATION_SECS", 60);
    let config = ExecutorConfig::from_env().node_name("bench_pong");
    // GitHub #6985 -- no board here, so nothing else installs a log sink.
    nros_platform_cffi::log::init_default_if_none();
    nros_rmw_zenoh::register().expect("Failed to register RMW backend");
    let mut executor: Executor = Executor::open(&config).expect("Failed to open session");
    let mut node = executor.create_node("bench_pong").expect("create node");
    let publisher = node
        .create_publisher_raw_with_qos(
            "/nros_pong",
            <std_msgs::msg::Int32 as RosMessage>::TYPE_NAME,
            <std_msgs::msg::Int32 as RosMessage>::TYPE_HASH,
            nros::QoSProfile::RELIABLE,
        )
        .expect("pong publisher");
    let mut ping = node
        .create_polling_subscription_raw_sized::<FLOOD_MAX>(
            "/nros_ping",
            <std_msgs::msg::Int32 as RosMessage>::TYPE_NAME,
            <std_msgs::msg::Int32 as RosMessage>::TYPE_HASH,
        )
        .expect("ping subscription");
    println!("Ready: pong");
    let start = Instant::now();
    let cpu0 = cpu_time();
    let mut echoed = 0u64;
    let mut publish_errors = 0u64;
    while start.elapsed() < std::time::Duration::from_secs(secs) {
        executor.spin_once(spin);
        while let Ok(Some(len)) = ping.take_serialized() {
            let msg = ping.buffer()[..len].to_vec();
            let cost = if echoed == busy_at {
                busy + busy_once
            } else {
                busy
            };
            let t = Instant::now();
            while t.elapsed() < cost {
                core::hint::spin_loop();
            }
            // A dropped session shows as publish errors here, not a panic.
            if publisher.publish_serialized(&msg).is_err() {
                publish_errors += 1;
            }
            echoed += 1;
        }
    }
    println!(
        "PONG_DONE: echoed={} publish_errors={} cpu_ms={} wall_ms={}",
        echoed,
        publish_errors,
        cpu_time().saturating_sub(cpu0).as_millis(),
        start.elapsed().as_millis()
    );
}

/// The largest payload `MODE=source` / `MODE=sink` and `MODE=ping` /
/// `MODE=pong` carry: each receive buffer is sized for it. A payload above
/// the zenoh fragment cap (`NROS_ZENOH_FRAG_MAX_BYTES`, 2048 by default) also needs
/// that cap raised at build time on both sides.
// The flood and ping/pong payloads are raw bytes up to this size on topics
// typed `Int32`, so their subscriptions are RAW and state this size to the
// backend: a typed subscription now hints the type's 12-byte bound, which
// would put them in the small class and drop every sample above it
// (GitHub #6984; the size class is #6456's).
const FLOOD_MAX: usize = 4096 + 256;

/// Open-loop publisher for the saturation-throughput half of the threading-mode
/// comparison (#6456): publishes `COUNT` payloads on `/nros_flood` back to back.
/// It drives the executor with a zero-timeout `spin_once` after every publish,
/// because in a single-threaded build nothing else services the session
/// (keep-alives, the read of the link); `MODE=talker` never spins, so it could
/// not stand in for this.
fn run_source() {
    let count = env_u64("COUNT", 200_000);
    let size = (env_u64("PAYLOAD_SIZE", 64) as usize).max(16);
    assert!(
        size <= FLOOD_MAX,
        "PAYLOAD_SIZE={size} is above {FLOOD_MAX}"
    );
    let config = ExecutorConfig::from_env().node_name("bench_source");
    // GitHub #6985 -- no board here, so nothing else installs a log sink.
    nros_platform_cffi::log::init_default_if_none();
    nros_rmw_zenoh::register().expect("Failed to register RMW backend");
    let mut executor: Executor = Executor::open(&config).expect("Failed to open session");
    let mut node = executor.create_node("bench_source").expect("create node");
    let publisher = node
        .create_publisher_raw_with_qos(
            "/nros_flood",
            <std_msgs::msg::Int32 as RosMessage>::TYPE_NAME,
            <std_msgs::msg::Int32 as RosMessage>::TYPE_HASH,
            nros::QoSProfile::RELIABLE,
        )
        .expect("flood publisher");
    let settle = Instant::now();
    while settle.elapsed() < std::time::Duration::from_secs(1) {
        executor.spin_once(std::time::Duration::from_millis(10));
    }
    println!("Ready: source");

    let mut buf = vec![0u8; size];
    let mut errors = 0u64;
    let cpu0 = cpu_time();
    let wall0 = Instant::now();
    for seq in 0..count as u32 {
        build_payload(&mut buf, seq, size);
        if publisher.publish_serialized(&buf).is_err() {
            errors += 1;
        }
        executor.spin_once(std::time::Duration::ZERO);
    }
    let wall = wall0.elapsed();
    println!(
        "SOURCE_DONE: sent={} errors={} size={} wall_ms={} cpu_ms={}",
        count,
        errors,
        size,
        wall.as_millis(),
        cpu_time().saturating_sub(cpu0).as_millis()
    );
}

/// The receiving side of [`run_source`]. It spins the executor and takes every
/// arrival, so in either threading mode it measures what the session delivers.
/// The rate is measured from the first arrival to the last; the run ends
/// `IDLE_SECS` after the last arrival, or after `DURATION_SECS`. Losses are
/// the sequence numbers missing between the lowest and highest seen.
fn run_sink() {
    let spin = std::time::Duration::from_millis(env_u64("SPIN_MS", 10));
    let size = (env_u64("PAYLOAD_SIZE", 64) as usize).max(16);
    assert!(
        size <= FLOOD_MAX,
        "PAYLOAD_SIZE={size} is above {FLOOD_MAX}"
    );
    let idle = std::time::Duration::from_secs(env_u64("IDLE_SECS", 2));
    let secs = env_u64("DURATION_SECS", 120);
    let config = ExecutorConfig::from_env().node_name("bench_sink");
    // GitHub #6985 -- no board here, so nothing else installs a log sink.
    nros_platform_cffi::log::init_default_if_none();
    nros_rmw_zenoh::register().expect("Failed to register RMW backend");
    let mut executor: Executor = Executor::open(&config).expect("Failed to open session");
    let mut node = executor.create_node("bench_sink").expect("create node");
    let mut flood = node
        .create_polling_subscription_raw_sized::<FLOOD_MAX>(
            "/nros_flood",
            <std_msgs::msg::Int32 as RosMessage>::TYPE_NAME,
            <std_msgs::msg::Int32 as RosMessage>::TYPE_HASH,
        )
        .expect("flood subscription");
    println!("Ready: sink");

    let start = Instant::now();
    let mut first: Option<Instant> = None;
    let mut last = start;
    let mut received = 0u64;
    let mut invalid = 0u64;
    let mut lo = u32::MAX;
    let mut hi = 0u32;
    let mut cpu0 = cpu_time();
    while start.elapsed() < std::time::Duration::from_secs(secs) {
        executor.spin_once(spin);
        while let Ok(Some(len)) = flood.take_serialized() {
            let now = Instant::now();
            if first.is_none() {
                first = Some(now);
                cpu0 = cpu_time();
            }
            last = now;
            let (seq, valid) = validate_payload(&flood.buffer()[..len], size);
            received += 1;
            if valid {
                lo = lo.min(seq);
                hi = hi.max(seq);
            } else {
                invalid += 1;
            }
        }
        if first.is_some() && last.elapsed() > idle {
            break;
        }
    }
    let cpu = cpu_time().saturating_sub(cpu0);
    let window = first.map(|f| last.duration_since(f)).unwrap_or_default();
    let valid = received - invalid;
    let span = if valid > 0 { u64::from(hi - lo) + 1 } else { 0 };
    let rate = if window.as_micros() > 0 {
        received as f64 * 1e6 / window.as_micros() as f64
    } else {
        0.0
    };
    println!(
        "SINK_DONE: received={} invalid={} lost={} msgs_per_s={:.0} window_ms={} cpu_ms={} \
         ring_drops={}",
        received,
        invalid,
        span.saturating_sub(valid),
        rate,
        window.as_millis(),
        cpu.as_millis(),
        // GitHub #6626 -- the samples this process's KEEP_LAST receive ring
        // evicted because the sink fell behind a burst. With a RELIABLE link
        // these are the only losses there should be, so a reader can check
        // `received + ring_drops == sent`.
        nros_rmw_zenoh::ring_full_drops_total()
    );
}

// GitHub #7203.
/// How long each `spin_once(SPIN_MS)` takes while the router comes and goes.
/// The executor holds one subscription, so its session has a declaration to
/// replay on reconnect. Every 500 ms it prints the longest spin of the last
/// window and how many spins in it took longer than `LONG_US` (default four
/// spin periods): `SPIN_PROBE: t_ms=<since start> max_us=<longest> long=<n>`.
/// At the end it prints `SPIN_PROBE_DONE: spins=<n>`.
fn run_spin_probe() {
    let spin = std::time::Duration::from_millis(env_u64("SPIN_MS", 10));
    let secs = env_u64("DURATION_SECS", 10);
    let long = std::time::Duration::from_micros(env_u64("LONG_US", 4 * spin.as_micros() as u64));
    let config = ExecutorConfig::from_env().node_name("bench_spin_probe");
    nros_platform_cffi::log::init_default_if_none();
    nros_rmw_zenoh::register().expect("Failed to register RMW backend");
    let mut executor: Executor = Executor::open(&config).expect("Failed to open session");
    let mut node = executor
        .create_node("bench_spin_probe")
        .expect("create node");
    let _sub = node
        .create_polling_subscription_raw_sized::<64>(
            "/nros_spin_probe",
            <std_msgs::msg::Int32 as RosMessage>::TYPE_NAME,
            <std_msgs::msg::Int32 as RosMessage>::TYPE_HASH,
        )
        .expect("probe subscription");
    println!("Ready: spin-probe");
    let start = Instant::now();
    let mut window = Instant::now();
    let mut worst = std::time::Duration::ZERO;
    let mut longs = 0u32;
    let mut spins = 0u64;
    while start.elapsed() < std::time::Duration::from_secs(secs) {
        let t0 = Instant::now();
        executor.spin_once(spin);
        let took = t0.elapsed();
        worst = worst.max(took);
        longs += u32::from(took > long);
        spins += 1;
        if window.elapsed() >= std::time::Duration::from_millis(500) {
            println!(
                "SPIN_PROBE: t_ms={} max_us={} long={}",
                start.elapsed().as_millis(),
                worst.as_micros(),
                longs
            );
            worst = std::time::Duration::ZERO;
            longs = 0;
            window = Instant::now();
        }
    }
    println!("SPIN_PROBE_DONE: spins={spins}");
}

fn main() {
    let mode = std::env::var("MODE").unwrap_or_else(|_| "talker".to_string());
    match mode.as_str() {
        "talker" => run_talker(),
        "listener" => run_listener(),
        "ping" => run_ping(),
        "pong" => run_pong(),
        "source" => run_source(),
        "sink" => run_sink(),
        "spin-probe" => run_spin_probe(),
        other => {
            eprintln!(
                "Unknown MODE={}, expected talker, listener, ping, pong, source, sink or spin-probe",
                other
            );
            std::process::exit(1);
        }
    }
}
