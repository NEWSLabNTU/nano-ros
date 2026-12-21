//! GitHub #6693: the census records which callback group the executor placed
//! each subscription and timer in.
//!
//! Membership comes from the code, observed where the executor records it:
//! every subscription and timer registration passes through one group funnel,
//! which reports the group it placed the callback in. These register through
//! the imperative `Node` methods on an executor opened over the transport-free
//! `metadata` backend and read the sidecar's `registered_group` keys.

use nros::{CdrReader, CdrWriter, DeserError, RosMessage, SerError, TimerDuration};

// The posix C port DEFINES the `nros_platform_*` symbols the executor calls.
extern crate nros_platform_cffi as _;

/// The recorder is process-global, so the tests here take turns.
static RECORDER: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Debug, Clone, Copy, Default)]
struct TestMsg;

impl nros::Serialize for TestMsg {
    fn serialize(&self, _writer: &mut CdrWriter) -> Result<(), SerError> {
        Ok(())
    }
}

impl nros::Deserialize for TestMsg {
    fn deserialize(_reader: &mut CdrReader) -> Result<Self, DeserError> {
        Ok(Self)
    }
}

impl RosMessage for TestMsg {
    const TYPE_NAME: &'static str = "test_msgs::msg::dds_::Test_";
    const TYPE_HASH: &'static str = "test_hash";
}

impl nros_serdes::schema::Message for TestMsg {
    const TYPE_NAME: &'static str = "test_msgs/msg/Test";
    const FIELDS: &'static [nros_serdes::schema::Field] = &[];
}

/// Every `registered_group` object in `json`, in order.
fn groups(json: &str) -> Vec<String> {
    json.match_indices("\"registered_group\":{")
        .map(|(at, _)| {
            let rest = &json[at + "\"registered_group\":".len()..];
            rest[..=rest.find('}').expect("closed")].to_owned()
        })
        .collect()
}

#[test]
fn every_subscription_and_timer_reports_the_group_it_was_placed_in() {
    let _turn = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    let _ = nros_rmw_metadata::nros_rmw_metadata_register();
    nros::metadata_mode::reset();
    nros::metadata_mode::listen_for_registrations();

    let config = nros::ExecutorConfig::new("").rmw("metadata");
    let ms = TimerDuration::from_millis;
    let mut exec = nros::Executor::open(&config).expect("the metadata backend must open");
    let id = exec
        .node_builder("planner")
        .namespace("/demo")
        .build()
        .expect("node planner registers");
    {
        let mut node = exec.node_mut(id);
        let ctrl = node.create_callback_group("ctrl");
        node.create_timer_in_group(&ctrl, ms(10), || {})
            .expect("timer in ctrl");
        node.create_timer_repeating(ms(20), || {})
            .expect("timer in the default group");
        node.create_subscription_in_group::<TestMsg, _>(&ctrl, "/in_ctrl", |_| {})
            .expect("subscription in ctrl");
    }

    let export = nros::node_metadata::SourceMetadataExport::new("fixture_pkg", "grouped")
        .executable("grouped")
        .language("rust");
    let json = nros::metadata_mode::to_json(&export).expect("serialize");

    let mut got = groups(&json);
    got.sort();
    let mut want = vec![
        r#"{"node":"/demo/planner","group":"ctrl"}"#.to_owned(),
        r#"{"node":"/demo/planner","group":"ctrl"}"#.to_owned(),
        r#"{"node":"/demo/planner","group":null}"#.to_owned(),
    ];
    want.sort();
    assert_eq!(
        got, want,
        "one placement per subscription and timer, as the executor recorded it: {json}"
    );
}

// #7404 -- the row a subscription files carries the topic as the code WROTE
// it; the placement names the topic as the executor RESOLVED it. A relative
// or private name differs between the two, and its placement must still land
// on its own row.
#[test]
fn a_relative_or_private_subscription_name_still_gets_its_group() {
    let _turn = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    let _ = nros_rmw_metadata::nros_rmw_metadata_register();
    nros::metadata_mode::reset();
    nros::metadata_mode::listen_for_registrations();

    let config = nros::ExecutorConfig::new("").rmw("metadata");
    let mut exec = nros::Executor::open(&config).expect("the metadata backend must open");
    let id = exec
        .node_builder("gate")
        .namespace("/control")
        .build()
        .expect("node gate registers");
    {
        let mut node = exec.node_mut(id);
        let cmd = node.create_callback_group("cmd");
        node.create_subscription_in_group::<TestMsg, _>(&cmd, "input/relative", |_| {})
            .expect("relative subscription in cmd");
        node.create_subscription_in_group::<TestMsg, _>(&cmd, "~/private", |_| {})
            .expect("private subscription in cmd");
        node.create_subscription::<TestMsg, _>("input/default", |_| {})
            .expect("relative subscription in the default group");
    }

    let export = nros::node_metadata::SourceMetadataExport::new("fixture_pkg", "gate")
        .executable("gate")
        .language("rust");
    let json = nros::metadata_mode::to_json(&export).expect("serialize");

    let mut got = groups(&json);
    got.sort();
    let mut want = vec![
        r#"{"node":"/control/gate","group":"cmd"}"#.to_owned(),
        r#"{"node":"/control/gate","group":"cmd"}"#.to_owned(),
        r#"{"node":"/control/gate","group":null}"#.to_owned(),
    ];
    want.sort();
    assert_eq!(
        got, want,
        "every subscription row carries its placement, whatever its name's kind: {json}"
    );
}
