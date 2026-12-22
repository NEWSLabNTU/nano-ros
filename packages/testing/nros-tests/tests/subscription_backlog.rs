//! Messages that arrive together are all delivered without a park between, on
//! every road a subscription is registered by, over zenoh.
//!
//! A pass takes from a subscription what its entry takes in one dispatch: one
//! message with its info, one at depth 1, a ring's worth, or everything. What
//! is left has used up its wake, so the executor has to ask for another pass,
//! or the rest waits out the park (up to the spin's whole budget).
//!
//! Each case publishes four messages, as many as zenoh's default ring keeps,
//! and spins with a budget far above the bound each delivery is held to. The
//! publisher is in the same image, so this is also the same-image road. The
//! random-schedule tests of `readiness_park.rs` cover the rest of the rule.
//!
//! Run: `cargo nextest run -p nros-tests --features subscription-backlog-test
//! --test subscription_backlog`.
// GitHub #7448.

#![cfg(feature = "subscription-backlog-test")]

// Force-link the zenoh-pico backend so its constructor registers the vtable.
use nros_rmw_zenoh as _;

use std::{
    ffi::c_void,
    sync::Mutex,
    time::{Duration, Instant},
};

use nros_node::{
    QoSProfile,
    companion::{COMPANION_TYPE_HASH, COMPANION_TYPE_NAME, CompanionTable, CompanionTopic},
    executor::{ffi::ExecutorFfi, *},
};
use nros_tests::fixtures::{ZenohRouter, require_zenohd, zenohd_unique};
use rstest::rstest;

const TYPE: &str = "std_msgs/msg/Empty";
/// A CDR encapsulation header and nothing else.
const MESSAGE: &[u8] = &[0, 1, 0, 0];
const BURST: usize = 4;
/// The spin's budget: a delivery that waits out a park is this late.
const BUDGET: Duration = Duration::from_secs(4);
/// The most a delivery may take, from before the first publish. Far below
/// `BUDGET`, and far above what four callbacks take on a loaded host.
const BOUND: Duration = Duration::from_secs(1);

/// The topic received as E2E companion frames.
const PROTECTED: &str = "/backlog/protected";
const DATA_ID: u16 = 7;
static COMPANIONS: CompanionTable = CompanionTable {
    topics: &[CompanionTopic {
        topic: PROTECTED,
        data_id: DATA_ID,
    }],
};

/// When each message reached its callback.
type Deliveries = Mutex<Vec<Instant>>;

fn delivered(ctx: *mut c_void) {
    // SAFETY: every registration below hands a leaked `Deliveries`.
    let d = unsafe { &*(ctx as *const Deliveries) };
    d.lock().unwrap().push(Instant::now());
}

unsafe extern "C" fn on_bytes(_: *const u8, _: usize, ctx: *mut c_void) {
    delivered(ctx);
}

unsafe extern "C" fn on_bytes_and_attachment(
    _: *const u8,
    _: usize,
    _: *const u8,
    _: usize,
    ctx: *mut c_void,
) {
    delivered(ctx);
}

unsafe extern "C" fn on_validated(
    _: *const u8,
    _: usize,
    _: i64,
    _: bool,
    _: i8,
    ctx: *mut c_void,
) {
    delivered(ctx);
}

unsafe extern "C" fn on_message(_: *const c_void, ctx: *mut c_void) {
    delivered(ctx);
}

unsafe extern "C" fn deserialize(_: *const u8, _: usize, _: *mut c_void) -> i32 {
    0
}

/// The registration calls: every one the C and C++ APIs make, and the Rust
/// builder's two.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Road {
    RustPlain,
    RustInfo,
    /// C's untyped callback.
    CBytes,
    /// C++'s one-argument callback.
    CppBytes,
    /// C's callback over a deserialised message.
    CTyped,
    /// C's and C++'s callbacks with the raw attachment.
    CAttachment,
    /// C's and C++'s callbacks with a message info.
    CInfo,
    /// C's and C++'s callbacks with an integrity status.
    CValidated,
}

fn register(
    exec: &mut Executor<'static>,
    node: NodeId,
    road: Road,
    topic: &str,
    depth: u32,
) -> &'static Deliveries {
    const RX: usize = 256;
    let deliveries: &'static Deliveries = Box::leak(Box::default());
    let ctx = deliveries as *const Deliveries as *mut c_void;
    let qos = QoSProfile {
        depth,
        ..QoSProfile::default()
    };
    let push = move || deliveries.lock().unwrap().push(Instant::now());
    let n = Some(node);
    match road {
        Road::RustPlain | Road::RustInfo => {
            let mut node = exec.node_mut(node);
            let builder = node
                .subscription(topic)
                .generic(TYPE, "")
                .qos(qos)
                .rx_buffer::<RX>();
            if road == Road::RustInfo {
                builder.message_info().build(move |_: &[u8], _| push())
            } else {
                builder.build(move |_: &[u8]| push())
            }
        }
        Road::CBytes => ExecutorFfi::add_arena_subscription_c_callback::<RX>(
            exec, n, topic, TYPE, "", qos, on_bytes, ctx, None, 0,
        ),
        Road::CppBytes => ExecutorFfi::add_arena_subscription_c_callback_with_capture::<RX>(
            exec, n, topic, TYPE, "", qos, on_bytes, ctx, None, 0, None, None,
        ),
        Road::CTyped => {
            let storage: &'static mut u64 = Box::leak(Box::default());
            // SAFETY: the storage is leaked and `deserialize` writes nothing.
            unsafe {
                ExecutorFfi::add_arena_subscription_c_typed_callback::<RX>(
                    exec,
                    n,
                    topic,
                    TYPE,
                    "",
                    qos,
                    core::ptr::NonNull::from(storage).cast(),
                    deserialize,
                    on_message,
                    ctx,
                    None,
                    0,
                )
            }
        }
        Road::CAttachment => ExecutorFfi::add_arena_subscription_c_info_callback::<RX>(
            exec,
            n,
            topic,
            TYPE,
            "",
            qos,
            on_bytes_and_attachment,
            ctx,
            0,
        ),
        Road::CInfo => exec.add_arena_subscription_msg_info_closure(
            n,
            topic,
            TYPE,
            "",
            qos,
            0,
            move |_: &[u8], _| push(),
        ),
        Road::CValidated => ExecutorFfi::add_arena_subscription_c_validated_callback::<RX>(
            exec,
            n,
            topic,
            TYPE,
            "",
            qos,
            SafetyCallbackC::Scalars(on_validated),
            ctx,
            0,
            None,
            0,
        ),
    }
    .expect("register the subscription");
    deliveries
}

/// `MESSAGE` as the `n`th companion frame of the protected topic, inside its
/// `std_msgs/msg/UInt8MultiArray`.
fn companion_frame(n: u8) -> Vec<u8> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    let header = nros_rmw::companion::Header::for_payload(DATA_ID, n, now, MESSAGE)
        .unwrap()
        .encode();
    let mut cdr = vec![0, 1, 0, 0];
    // An empty layout: no dimensions, no data offset.
    cdr.extend([0u8; 8]);
    cdr.extend(((header.len() + MESSAGE.len()) as u32).to_le_bytes());
    cdr.extend(header);
    cdr.extend(MESSAGE);
    cdr
}

/// Four messages published together reach their callback within `BOUND`, on the
/// executor's own worker and on a spawned level's.
#[rstest]
#[case(Road::RustPlain, "/backlog/plain", 1)]
#[case(Road::RustPlain, "/backlog/plain", 10)]
#[case(Road::RustInfo, "/backlog/plain", 1)]
#[case(Road::RustInfo, "/backlog/plain", 10)]
#[case(Road::CBytes, "/backlog/plain", 1)]
#[case(Road::CppBytes, "/backlog/plain", 1)]
#[case(Road::CTyped, "/backlog/plain", 1)]
#[case(Road::CTyped, "/backlog/plain", 2)]
#[case(Road::CAttachment, "/backlog/plain", 10)]
#[case(Road::CInfo, "/backlog/plain", 10)]
#[case(Road::CValidated, "/backlog/plain", 10)]
#[case(Road::RustPlain, PROTECTED, 1)]
#[case(Road::CBytes, PROTECTED, 1)]
#[case(Road::CppBytes, PROTECTED, 1)]
#[case(Road::CTyped, PROTECTED, 1)]
#[case(Road::CValidated, PROTECTED, 1)]
fn messages_that_arrive_together_are_delivered_without_a_park_between(
    zenohd_unique: ZenohRouter,
    #[case] road: Road,
    #[case] topic: &str,
    #[case] depth: u32,
    #[values(false, true)] spawned_level: bool,
) {
    require_zenohd();
    nros_node::companion::set_companion_table(&COMPANIONS);
    let locator = zenohd_unique.locator();
    let config = ExecutorConfig::new(&locator)
        .node_name("backlog")
        .domain_id(u32::from(nros_tests::unique_ros_domain_id()));
    let mut exec = Executor::open(&config).expect("Executor::open failed");
    let node = exec.node_builder("backlog").build().expect("node");
    assert!(exec.set_level(1));
    exec.set_registering_level(if spawned_level { 0 } else { 1 });
    let deliveries = register(&mut exec, node, road, topic, depth);

    let protected = topic == PROTECTED;
    let publisher = if protected {
        exec.node_mut(node).create_publisher_raw(
            &format!("{}{topic}", nros_rmw::companion::TOPIC_PREFIX),
            COMPANION_TYPE_NAME,
            COMPANION_TYPE_HASH,
        )
    } else {
        exec.node_mut(node).create_publisher_raw(topic, TYPE, "")
    }
    .expect("publisher");

    let waiter = BandWaiter::platform().expect("the POSIX port has a wake object");
    let mut level = BandWorker::new(0, Band::ALL).with_waiter(waiter);
    exec.attach_band_worker(&level);
    let mut spin = |budget| {
        if spawned_level {
            // SAFETY: one thread, and no borrow of the executor is live.
            unsafe { Executor::spin_band_once(&mut exec, &mut level, budget) };
        } else {
            exec.spin_once(budget);
        }
    };
    // Nothing has arrived: what a fresh subscription is asked for is done.
    for _ in 0..3 {
        spin(Duration::from_millis(5));
    }
    assert!(deliveries.lock().unwrap().is_empty());

    let start = Instant::now();
    for n in 0..BURST {
        if protected {
            publisher.publish_serialized(&companion_frame(n as u8))
        } else {
            publisher.publish_serialized(MESSAGE)
        }
        .expect("publish");
    }
    while deliveries.lock().unwrap().len() < BURST && start.elapsed() < BUDGET * 2 {
        spin(BUDGET);
    }
    let late: Vec<Duration> = deliveries
        .lock()
        .unwrap()
        .iter()
        .map(|t| *t - start)
        .collect();
    assert_eq!(late.len(), BURST, "delivered after {late:?}");
    assert!(
        late.iter().all(|d| *d < BOUND),
        "delivered after {late:?}: a message waited out a park of up to {BUDGET:?}"
    );
}
