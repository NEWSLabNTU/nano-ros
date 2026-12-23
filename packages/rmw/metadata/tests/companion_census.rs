//! A topic carried as E2E companion frames is recorded as the topic and type
//! the code declared.
//!
//! A subscription on a topic the companion table names is opened on the
//! companion topic (`/si/e2e<topic>`), typed as the companion message. A
//! census that recorded that pair reported the declared subscription as a
//! phantom and the companion one as missing from the contract. These register
//! through the imperative `Node` methods on an executor opened over the
//! transport-free `metadata` backend, the road a census takes, and read the
//! sidecar it writes.

use nros::{CdrReader, CdrWriter, DeserError, RosMessage, SerError};

// The posix C port DEFINES the `nros_platform_*` symbols the executor calls.
extern crate nros_platform_cffi as _;

/// The recorder and the companion table are process-global, so the tests here
/// take turns.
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

fn install_companion_table() {
    use nros::companion::{CompanionTable, CompanionTopic, PlainSubscription, set_companion_table};
    static TABLE: CompanionTable = CompanionTable {
        topics: &[
            CompanionTopic::new("/companion_test/trajectory", 0x0101)
                .with_plain(PlainSubscription::Allow),
            CompanionTopic::new("/companion_pub/state", 0x0202),
        ],
    };
    set_companion_table(&TABLE);
}

/// The sidecar a census of `register` writes.
fn census(
    node: &str,
    register: impl FnOnce(&mut nros::Executor, nros_node::executor::NodeId),
) -> String {
    let _ = nros_rmw_metadata::nros_rmw_metadata_register();
    nros::metadata_mode::reset();
    nros::metadata_mode::listen_for_registrations();
    install_companion_table();

    let config = nros::ExecutorConfig::new("").rmw("metadata");
    let mut exec = nros::Executor::open(&config).expect("the metadata backend must open");
    let id = exec
        .node_builder(node)
        .namespace("/companion_test")
        .build()
        .expect("node registers");
    register(&mut exec, id);

    let export = nros::node_metadata::SourceMetadataExport::new("fixture_pkg", node)
        .executable(node)
        .language("rust");
    nros::metadata_mode::to_json(&export).expect("serialize")
}

/// The JSON array under `key`, up to its closing bracket.
fn array<'j>(json: &'j str, key: &str) -> &'j str {
    let at = json
        .find(&format!("\"{key}\":["))
        .unwrap_or_else(|| panic!("no {key} array: {json}"));
    let rows = &json[at..];
    &rows[..rows.find(']').expect("closed")]
}

#[test]
fn a_companion_subscription_is_recorded_as_its_declared_topic_and_type() {
    let _turn = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    let json = census("planner", |exec, id| {
        exec.node_mut(id)
            .create_subscription::<TestMsg, _>("/companion_test/trajectory", |_| {})
            .expect("subscription on a companion topic");
    });

    let subs = array(&json, "subscribers");
    assert!(
        subs.contains("\"/companion_test/trajectory\""),
        "recorded under the topic the code declared: {subs}"
    );
    assert!(
        subs.contains(r#""interface":{"package":"test_msgs","name":"msg/Test","kind":"message"}"#),
        "recorded with the type the code declared: {subs}"
    );
    assert!(
        !json.contains("/si/e2e"),
        "the companion topic is how the frames travel, not what was declared: {json}"
    );
    assert!(
        !json.contains("UInt8MultiArray"),
        "the companion message is not the declared type: {json}"
    );
    assert!(
        subs.contains("\"registered_group\":{\"node\":\"/companion_test/planner\",\"group\":null}"),
        "the registration observer joins the declared row: {subs}"
    );
}

#[test]
fn a_companion_publisher_is_recorded_as_its_declared_topic_and_type() {
    let _turn = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    let json = census("state_pub", |exec, id| {
        exec.node_mut(id)
            .create_publisher::<TestMsg>("/companion_pub/state")
            .expect("publisher on a companion topic");
    });

    let pubs = array(&json, "publishers");
    assert!(
        pubs.contains("\"/companion_pub/state\""),
        "recorded under the topic the code declared: {pubs}"
    );
    assert!(
        pubs.contains(r#""interface":{"package":"test_msgs","name":"msg/Test","kind":"message"}"#),
        "recorded with the type the code declared: {pubs}"
    );
    assert!(
        !json.contains("/si/e2e") && !json.contains("UInt8MultiArray"),
        "no companion pair is recorded: {json}"
    );
}
