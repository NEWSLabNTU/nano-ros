//! GitHub #7485 -- an executor's entities are dropped while traffic for them
//! is still arriving on the session's other threads, over and over.
//!
//! `Executor::drop` frees every entity (its arena entry, and the cffi host
//! entry its waker points at) while the session -- and the read task that runs
//! arrival callbacks -- stays up: the session closes last, and an executor
//! that JOINED another's session (the sched-task shape) does not close it at
//! all. Each arrival hook takes the entity's waker out of an `AtomicWaker` and
//! wakes it, and that wake dereferences the host entry. So the question this
//! test asks is whether a wake that is already under way when the entity is
//! dropped can reach freed memory. #7483 was the deterministic form of it for
//! a service client (the get's dropper ran after the client was gone).
//!
//! An owner executor opens the session for the whole run, and a flooder thread
//! publishes on [`TOPIC`] and sends requests to [`SERVICE`] through it as fast
//! as it can. The test thread then opens member executors on the owner's
//! session, spins each briefly, and drops it:
//!
//! - first, [`TABLE_LAPS`] times the subscriber table's size, members that
//!   register a subscription on [`TOPIC`], a server on [`SERVICE`] and a
//!   client that sends a request to [`ABSENT`] (which nobody serves, so the get
//!   is outstanding);
//! - then [`CLIENT_ROUNDS`] members with only that client.
//!
//! GitHub #7500 -- a dropped member gives its subscriber and service table
//! slots back, so the first rounds run past the table size, and the members
//! after the first lap must still receive: every one of them sits in a slot a
//! dropped member used, which is where a write from the old owner would land.
//!
//! The test fails if the traffic never reached the executors it drops
//! (counted below), so a quiet run cannot pass. Whether a wake read freed
//! memory is answered by AddressSanitizer: `just check address-sanitizer` runs
//! this target with `-Zsanitizer=address`. Without the sanitizer a freed read
//! usually still sees the old bytes, so a plain run shows only a crash.
//!
//! Run: `cargo nextest run -p nros-tests --features trigger-test --test entity_drop_under_traffic`.

#![cfg(feature = "trigger-test")]

// Force-link the zenoh-pico backend so its ctor registers the vtable before
// `Executor::open` runs.
use nros_rmw_zenoh as _;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use nros_node::{
    QoSProfile,
    executor::{ffi::ExecutorFfi, *},
};
use nros_rmw::ClientTrait;
use nros_tests::fixtures::{ZenohRouter, require_zenohd, zenohd_unique};
use rstest::rstest;

const TOPIC: &str = "/drop_stress/topic";
/// The owner's own topic, which tells the test the flood reached the session.
const WARM_TOPIC: &str = "/drop_stress/warm";
const SERVICE: &str = "/drop_stress/service";
/// Served by nobody: a request to it stays outstanding until zenoh ends it.
const ABSENT: &str = "/drop_stress/absent";
const MSG_TYPE: &str = "std_msgs/msg/Empty";
const SRV_TYPE: &str = "example_interfaces/srv/AddTwoInts";
/// A CDR encapsulation header and nothing else: raw entities take any bytes.
const PAYLOAD: &[u8] = &[0, 1, 0, 0];

/// Members with only a client, opened and dropped under traffic.
const CLIENT_ROUNDS: usize = 200;

/// How many times over the subscriber table the full members run (GitHub
/// #7500: their slots are reused after the first lap).
const TABLE_LAPS: usize = 3;
/// How long a member with only a client spins before it is dropped.
const SPIN: Duration = Duration::from_millis(5);
/// How long a member with a subscription and a server spins: long enough for
/// traffic to be arriving on both when it is dropped.
const TABLE_SPIN: Duration = Duration::from_millis(50);
/// How long the flooder may take to start reaching the session.
const WARMUP: Duration = Duration::from_secs(10);

/// Rounds started so far.
static ROUND: AtomicUsize = AtomicUsize::new(0);
/// Samples the dropped executors' subscriptions took, across every round.
static DELIVERED: AtomicUsize = AtomicUsize::new(0);
/// Requests the dropped executors' servers answered, across every round.
static SERVED: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn serve(
    _req: *const u8,
    _req_len: usize,
    resp: *mut u8,
    resp_cap: usize,
    resp_len: *mut usize,
    _ctx: *mut core::ffi::c_void,
) -> bool {
    if resp_cap < PAYLOAD.len() {
        return false;
    }
    // SAFETY: `resp` is writable for `resp_cap` bytes and `resp_len` is valid,
    // per `RawServiceCallback`'s contract.
    unsafe {
        core::ptr::copy_nonoverlapping(PAYLOAD.as_ptr(), resp, PAYLOAD.len());
        *resp_len = PAYLOAD.len();
    }
    SERVED.fetch_add(1, Ordering::Relaxed);
    true
}

unsafe extern "C" fn on_reply(_data: *const u8, _len: usize, _ctx: *mut core::ffi::c_void) {}

fn open(locator: &str, name: &str, domain: u32) -> Executor<'static> {
    let config = ExecutorConfig::new(locator)
        .node_name(name)
        .domain_id(domain);
    Executor::open(&config).expect("Executor::open failed")
}

/// One round: an executor with a subscription, a server and a client with a
/// request outstanding, spun briefly and dropped.
fn one_round(session: SessionHandle, domain: u32, with_tables: bool) {
    ROUND.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the owner, whose session this is, outlives every round and is
    // not moved while one runs.
    let mut exec = unsafe { Executor::open_with_session_handle(session) };
    // A member opened on a handle carries no config, so it would declare on
    // domain 0, a different key space from the owner's.
    exec.set_domain_id(domain);
    let node = exec
        .node_builder("drop_stress_victim")
        .build()
        .expect("node");
    if with_tables {
        exec.node_mut(node)
            .subscription(TOPIC)
            .generic(MSG_TYPE, "")
            .qos(QoSProfile::default())
            .rx_buffer::<256>()
            .build(|_data: &[u8]| {
                DELIVERED.fetch_add(1, Ordering::Relaxed);
            })
            .unwrap_or_else(|e| {
                panic!(
                    "register subscription in round {}: {e:?}",
                    ROUND.load(Ordering::Relaxed)
                )
            });
        ExecutorFfi::register_service_raw_sized_on::<64, 64>(
            &mut exec,
            node,
            SERVICE,
            SRV_TYPE,
            "",
            QoSProfile::services_default(),
            serve,
            core::ptr::null_mut(),
        )
        .expect("register service");
    }
    let client = ExecutorFfi::register_service_client_raw_sized_on::<
        { nros_node::config::DEFAULT_RX_BUF_SIZE },
    >(
        &mut exec,
        node,
        ABSENT,
        SRV_TYPE,
        "",
        QoSProfile::services_default(),
        Some(on_reply),
        core::ptr::null_mut(),
    )
    .expect("register client");
    let slot = exec.resolve_handle(client).expect("client slot");
    // SAFETY: `slot` is the service-client entry just registered; the borrow
    // ends at the end of the block.
    {
        let entry = unsafe { ExecutorFfi::service_client_entry_mut(&mut exec, slot) }
            .expect("client entry");
        if let Ok(seq) = entry.handle.send_request_raw(PAYLOAD) {
            entry.record_send(seq, false);
            entry.pending = true;
        }
    }
    let end = Instant::now() + if with_tables { TABLE_SPIN } else { SPIN };
    while Instant::now() < end {
        let _ = exec.spin_once(Duration::from_millis(1));
    }
    drop(exec);
}

/// The owner's publisher and client, moved to the flooder thread. The owner
/// outlives the thread (it is joined first) and nothing else uses them.
struct Flood(
    nros_node::EmbeddedRawPublisher,
    nros_node::EmbeddedRawPublisher,
    RawServiceClient,
);
// SAFETY: see `Flood`; each handle is used by the flooder thread alone.
unsafe impl Send for Flood {}

#[rstest]
fn entities_dropped_under_traffic_leave_no_wake_behind(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let locator = zenohd_unique.locator();
    let domain = u32::from(nros_tests::unique_ros_domain_id());

    let mut owner = open(&locator, "drop_stress_owner", domain);
    let node = owner
        .node_builder("drop_stress_owner")
        .build()
        .expect("owner node");
    let publisher = owner
        .node_mut(node)
        .create_publisher_raw(TOPIC, MSG_TYPE, "")
        .expect("owner publisher");
    let warm_publisher = owner
        .node_mut(node)
        .create_publisher_raw(WARM_TOPIC, MSG_TYPE, "")
        .expect("owner warm-up publisher");
    let client = owner
        .node_mut(node)
        .create_client_raw(SERVICE, SRV_TYPE, "")
        .expect("owner client");

    let stop = Arc::new(AtomicBool::new(false));
    let flooder = {
        let stop = stop.clone();
        let flood = Flood(publisher, warm_publisher, client);
        std::thread::spawn(move || {
            // The whole `Flood`, not its fields: a closure captures disjoint
            // fields, and only `Flood` is `Send`.
            let flood = flood;
            let Flood(publisher, warm_publisher, mut client) = flood;
            let mut sent = 0usize;
            while !stop.load(Ordering::Relaxed) {
                let _ = publisher.publish_serialized(PAYLOAD);
                let _ = warm_publisher.publish_serialized(PAYLOAD);
                // Keep a request outstanding most of the time; take whatever
                // came back so the client's slots recycle.
                let _ = client.take_response_raw();
                if sent.is_multiple_of(4) {
                    let _ = client.send_request_raw(PAYLOAD);
                }
                sent += 1;
                std::thread::sleep(Duration::from_micros(200));
            }
        })
    };

    // Warm up on the owner's own subscription: the route is up once it sees
    // a sample. (Warming up with members would spend table slots.)
    let warm = Instant::now();
    owner
        .node_mut(node)
        .subscription(WARM_TOPIC)
        .generic(MSG_TYPE, "")
        .qos(QoSProfile::default())
        .rx_buffer::<256>()
        .build(|_data: &[u8]| {})
        .expect("owner subscription");
    while owner.take_entity_ready_bits() == 0 {
        assert!(
            warm.elapsed() < WARMUP,
            "the owner saw no sample within {WARMUP:?}: the flood never started"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // Past the cap: before #7500 the round after the table filled could not
    // create its subscription.
    let table = nros_rmw_zenoh::zpico::ZPICO_MAX_SUBSCRIBERS;
    let table_rounds = table * TABLE_LAPS;
    let started = Instant::now();
    let mut reused = (0, 0);
    for round in 0..table_rounds {
        if round == table {
            reused = (
                DELIVERED.load(Ordering::Relaxed),
                SERVED.load(Ordering::Relaxed),
            );
        }
        one_round(
            owner
                .session_handle()
                .expect("the owner's session is shared"),
            domain,
            true,
        );
    }
    let (delivered, served) = (
        DELIVERED.load(Ordering::Relaxed),
        SERVED.load(Ordering::Relaxed),
    );
    // Members in reused slots received too.
    assert!(
        delivered > reused.0 && served > reused.1,
        "the {} members after the first lap of {table} took {} samples and served {} \
         requests: a reused slot did not receive",
        table_rounds - table,
        delivered - reused.0,
        served - reused.1,
    );
    for _ in 0..CLIENT_ROUNDS {
        one_round(
            owner
                .session_handle()
                .expect("the owner's session is shared"),
            domain,
            false,
        );
    }
    let took = started.elapsed();
    stop.store(true, Ordering::Relaxed);
    flooder.join().expect("flooder thread");

    eprintln!(
        "entity_drop_under_traffic: {table_rounds} members with a subscription, a server and a \
         client, then {CLIENT_ROUNDS} with a client, in {took:?}: {delivered} samples taken and \
         {served} requests served by members that were then dropped"
    );
    // Not vacuous: the dropped members were receiving while they lived.
    assert!(
        delivered > 0 && served > 0,
        "{delivered} samples and {served} requests reached {table_rounds} members: the traffic \
         did not overlap the drops"
    );
    drop(owner);
}
