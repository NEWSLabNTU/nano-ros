//! A Rust component installed through its C-ABI install symbol folds the
//! QoS-override table the foreign entry hands it into every entity it creates.
//!
//! A C++ entry installs a Rust component by calling
//! `__nros_component_<pkg>_install`, the symbol `nros::node!` emits. That seam
//! carried the launch params, identity and remaps but no QoS-override table,
//! so codegen refused a Rust component with `qos_overrides.*` in a C++ entry
//! (a param-sourced deadline could not reach it). This test calls the
//! macro-emitted symbol exactly as the generated C++ entry does, with a
//! `static` table of C-ABI rows, on an executor opened over the
//! transport-free `metadata` backend, which records the profile each entity
//! was created with: the profile after the overrides folded in.
//!
//! `nros::node!` emits one install symbol per crate, so this file carries the
//! one component.

// GitHub #7789.

use nros::{
    Callback, CallbackCtx, CdrReader, CdrWriter, Component, DeclarativeNode, DeserError,
    ExecutableNode, NodeContext, NodeOptions, NodeResult, RosMessage, SerError, TickCtx,
};
use nros_rmw::{QoSOverrideRow, qos_override_policy as policy, qos_override_role as role};

// The posix C port DEFINES the `nros_platform_*` symbols the executor calls.
extern crate nros_platform_cffi as _;

#[derive(Debug, Clone, Copy, Default)]
struct Ping;

impl nros::Serialize for Ping {
    fn serialize(&self, _w: &mut CdrWriter) -> Result<(), SerError> {
        Ok(())
    }
}

impl nros::Deserialize for Ping {
    fn deserialize(_r: &mut CdrReader) -> Result<Self, DeserError> {
        Ok(Self)
    }
}

impl RosMessage for Ping {
    const TYPE_NAME: &'static str = "test_msgs::msg::dds_::Ping_";
    const TYPE_HASH: &'static str = "ping_hash";
}

// `MessageForRmw` also requires a field schema; an empty message has none.
impl nros_serdes::schema::Message for Ping {
    const TYPE_NAME: &'static str = "test_msgs/msg/Ping";
    const FIELDS: &'static [nros_serdes::schema::Field] = &[];
}

struct Supervisor;

impl Component for Supervisor {
    const NAME: &'static str = "supervisor";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(1, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("supervisor"))?;
        // The code's QoS for both: the default profile, no deadline.
        let _ = node.create_subscription_for_callback_name::<Ping>("on_heartbeat", "/hb")?;
        let _ = node.create_publisher_for_topic::<Ping>("/status")?;
        Ok(())
    }
}

impl ExecutableNode for Supervisor {
    type State = ();
    fn init() -> Self::State {}
    fn on_callback(_state: &mut (), _cb: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {}
    fn tick(_state: &mut Self::State, _ctx: &mut TickCtx<'_>) {}
    const HAS_TICK: bool = false;
}

nros::node!(Supervisor);

/// The table a generated C++ entry bakes for a param-sourced deadline: a
/// `static const` array of literals that lives as long as the image.
static QOS: [QoSOverrideRow; 3] = [
    QoSOverrideRow {
        topic: c"/hb".as_ptr(),
        role: role::SUBSCRIPTION,
        policy: policy::DEADLINE,
        value: 250,
    },
    QoSOverrideRow {
        topic: c"/hb".as_ptr(),
        role: role::SUBSCRIPTION,
        policy: policy::DEPTH,
        value: 1,
    },
    QoSOverrideRow {
        topic: c"/status".as_ptr(),
        role: role::PUBLISHER,
        policy: policy::DEPTH,
        value: 3,
    },
];

fn sidecar() -> String {
    nros::metadata_mode::to_json(&nros::node_metadata::SourceMetadataExport {
        package: "nros_rmw_metadata",
        component: "supervisor",
        executable: None,
        exported_symbol: None,
        package_manifest: "",
        source_artifacts: &[],
        language: "rust",
    })
    .expect("the sidecar serialises")
}

/// The `"qos":{...}` object recorded for the endpoint named `name`.
fn qos_of<'j>(json: &'j str, name: &str) -> &'j str {
    let at = json
        .find(&format!("\"{name}\""))
        .unwrap_or_else(|| panic!("no endpoint `{name}` in the sidecar:\n{json}"));
    let start = at
        + json[at..]
            .find("\"qos\":{")
            .expect("the endpoint records its QoS");
    let end = start + json[start..].find('}').expect("a closed QoS object");
    &json[start..=end]
}

fn install(rows: *const QoSOverrideRow, n: usize, handle: *mut core::ffi::c_void) -> i32 {
    __nros_component_nros_rmw_metadata_install(
        core::ptr::null(),
        handle,
        core::ptr::null_mut(),
        core::ptr::null(),
        0,
        core::ptr::null(),
        core::ptr::null(),
        core::ptr::null(),
        0,
        rows,
        n,
    )
}

#[test]
fn c_abi_install_folds_the_entry_qos_override_table() {
    let _ = nros_rmw_metadata::nros_rmw_metadata_register();
    nros::metadata_mode::reset();
    let config = nros::ExecutorConfig::new("").rmw("metadata");
    let mut executor = nros::Executor::open(&config).expect("the metadata backend must open");
    let handle = core::ptr::from_mut(&mut executor).cast::<core::ffi::c_void>();

    // Malformed tables are refused before the class's storage is taken, so
    // the good install below still finds its slot.
    assert_eq!(
        install(core::ptr::null(), 1, handle),
        -5,
        "a null table with a count must be refused"
    );
    static NULL_TOPIC: [QoSOverrideRow; 1] = [QoSOverrideRow {
        topic: core::ptr::null(),
        role: role::SUBSCRIPTION,
        policy: policy::DEPTH,
        value: 1,
    }];
    assert_eq!(
        install(NULL_TOPIC.as_ptr(), 1, handle),
        -5,
        "a row with a null topic must be refused"
    );

    assert_eq!(
        install(QOS.as_ptr(), QOS.len(), handle),
        0,
        "the install must succeed"
    );

    let json = sidecar();
    let hb = qos_of(&json, "/hb");
    assert!(
        hb.contains("\"deadline_ms\":250"),
        "the table's deadline must reach the subscription, not the code's: {hb}"
    );
    assert!(
        hb.contains("\"depth\":1,"),
        "the table's depth must reach the subscription: {hb}"
    );
    let status = qos_of(&json, "/status");
    assert!(
        status.contains("\"depth\":3,"),
        "the table's publisher row must reach the publisher: {status}"
    );
    assert!(
        !status.contains("\"deadline_ms\":250"),
        "a subscription row must not leak onto the publisher: {status}"
    );
}
