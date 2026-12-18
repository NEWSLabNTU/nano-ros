//! phase-483 W3 — the declarative component surface, recorded.
//!
//! These lived in `nros/src/node.rs` as unit tests that ran `register()`
//! against a bare `MetadataRecorder`. A component now registers into a REAL
//! executor (its `register` gets the same `nros::Node` a program does), so
//! the tests need one, and this crate has the backend that opens one without
//! a transport: `metadata`. What they assert is unchanged — what each
//! declarative constructor records.

use nros::{
    CallbackId, CdrReader, CdrWriter, Component, DeclarativeNode, DeserError, EntityId,
    NodeContext, NodeDeclError, NodeId, NodeOptions, NodeResult, NodeRuntime, ParameterDefault,
    ParameterType, RosAction, RosMessage, RosService, SerError, SourceNameKind, TimerClockSource,
    TimerDuration,
    node_metadata::{
        CallbackEffectKind, EntityKind, EntityMetadata, MetadataRecorder, MetadataString,
        NodeMetadataError,
    },
};

// The posix C port DEFINES the `nros_platform_*` symbols the executor calls;
// naming the crate is what links it.
extern crate nros_platform_cffi as _;

/// The census recorder behind every metadata executor is process-global (a
/// census is one program per process), and the test harness runs these tests
/// on parallel threads in one process. A test that records holds this guard
/// for its whole body, so its nodes, entities and reads land in the recorder
/// with no other test's in between. Opening a metadata executor takes the
/// guard by reference, so a test cannot record without holding it.
struct Census(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

fn census() -> Census {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // A test that failed while holding it poisons the lock; the next test
    // still owns the recorder alone, which is all the lock is for.
    Census(
        LOCK.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

fn metadata_executor(_census: &Census) -> nros::Executor<'static> {
    let _ = nros_rmw_metadata::nros_rmw_metadata_register();
    let config = nros::ExecutorConfig::new("").rmw("metadata");
    nros::Executor::open(&config).expect("the metadata backend must open")
}

fn metadata_str(value: &str) -> MetadataString {
    let mut s = MetadataString::new();
    s.push_str(value).expect("fits the metadata string");
    s
}

fn record<C: Component>(recorder: &mut dyn NodeRuntime, census: &Census) -> NodeResult<()> {
    let mut executor = metadata_executor(census);
    nros::__macro::record_node_metadata::<C>(recorder, &mut executor)
}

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

// Phase 380 W4 — `MessageForRmw` now also requires a field schema, because
// that is where a subscription's size bound comes from. `TestMsg` is an
// empty struct, so its schema is the empty slice and its bound is just the
// encapsulation header — which is exactly what the build assertion should
// see for it.
impl nros_serdes::schema::Message for TestMsg {
    const TYPE_NAME: &'static str = "test_msgs/msg/Test";
    const FIELDS: &'static [nros_serdes::schema::Field] = &[];
}

struct TestService;

impl RosService for TestService {
    type Request = TestMsg;
    type Reply = TestMsg;

    const SERVICE_NAME: &'static str = "test_msgs::srv::dds_::Test_";
    const SERVICE_HASH: &'static str = "test_service_hash";
}

struct TestAction;

impl RosAction for TestAction {
    type Goal = TestMsg;
    type Result = TestMsg;
    type Feedback = TestMsg;
    type SendGoalRequest = TestMsg;
    type SendGoalResponse = TestMsg;
    type GetResultRequest = TestMsg;
    type GetResultResponse = TestMsg;
    type FeedbackMessage = TestMsg;

    const ACTION_NAME: &'static str = "test_msgs::action::dds_::Test_";
    const ACTION_HASH: &'static str = "test_action_hash";
}

struct TalkerComponent;

impl Component for TalkerComponent {
    const NAME: &'static str = "talker_component";

    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node =
            context.create_node_with_id(NodeId::new("node"), NodeOptions::new("talker"))?;
        let _publisher =
            node.declare_publisher::<TestMsg>(EntityId::new("pub_chatter"), "chatter")?;
        let _subscription = node.declare_subscription::<TestMsg>(
            EntityId::new("sub_cmd"),
            CallbackId::new("on_cmd"),
            "~/cmd",
        )?;
        let _timer = node.declare_timer(
            EntityId::new("timer_tick"),
            CallbackId::new("on_tick"),
            TimerDuration::from_millis(10),
        )?;
        let _parameter = node.declare_parameter_with_id(
            EntityId::new("param_gain"),
            "gain",
            ParameterType::Double,
        )?;
        node.callback(CallbackId::new("on_tick"))
            .publishes(EntityId::new("pub_chatter"))?
            .writes(EntityId::new("param_gain"))?;
        Ok(())
    }
}

#[test]
fn component_records_metadata_without_transport() {
    let census = census();
    let mut recorder = MetadataRecorder::<2, 8, 4>::new();
    record::<TalkerComponent>(&mut recorder, &census).unwrap();

    assert_eq!(recorder.nodes().len(), 1);
    assert_eq!(recorder.nodes()[0].name.as_str(), "talker");
    assert_eq!(recorder.entities().len(), 4);
    assert_eq!(recorder.entities()[0].kind, EntityKind::Publisher);
    assert_eq!(recorder.entities()[1].source_name.as_str(), "~/cmd");
    assert_eq!(
        recorder.entities()[1]
            .callback_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("on_cmd")
    );
    assert_eq!(recorder.callback_effects().len(), 2);
}

// Issue 2968 -- each declaration builds its metadata in an out-of-line
// helper. The helper is `#[track_caller]`, so the row still names the
// component's own line, not the helper's.
static SOURCE_LINES: std::sync::Mutex<[u32; 2]> = std::sync::Mutex::new([0; 2]);

struct SourceComponent;

impl Component for SourceComponent {
    const NAME: &'static str = "source_component";

    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node =
            context.create_node_with_id(NodeId::new("node"), NodeOptions::new("source"))?;
        let pub_line = line!() + 1;
        let _publisher = node.declare_publisher::<TestMsg>(EntityId::new("pub"), "chatter")?;
        let sub_line = line!() + 1;
        let _subscription = node.declare_subscription::<TestMsg>(
            EntityId::new("sub"),
            CallbackId::new("on_cmd"),
            "cmd",
        )?;
        *SOURCE_LINES.lock().unwrap() = [pub_line, sub_line];
        Ok(())
    }
}

#[test]
fn a_declaration_records_the_components_own_line() {
    let census = census();
    let mut recorder = MetadataRecorder::<2, 8, 4>::new();
    record::<SourceComponent>(&mut recorder, &census).unwrap();
    let [pub_line, sub_line] = *SOURCE_LINES.lock().unwrap();

    let entities = recorder.entities();
    assert_eq!(entities.len(), 2);
    for (entity, line) in entities.iter().zip([pub_line, sub_line]) {
        assert!(
            entity
                .source
                .artifact
                .as_str()
                .ends_with("component_registration.rs"),
            "{:?} names {}",
            entity.kind,
            entity.source.artifact.as_str()
        );
        assert_eq!(entity.source.line, Some(line), "{:?}", entity.kind);
    }
    // The subscription's callback source is the same call site.
    assert_eq!(entities[1].callback_source, entities[1].source);
    assert!(entities[0].callback_id.is_none());
}

// GitHub #6713 -- the harness states what a component's own code set on the
// executor, and nothing about the executor the harness opened itself.
struct PlainExecutorComponent;
impl Component for PlainExecutorComponent {
    const NAME: &'static str = "plain_executor_component";
    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        let _node = context.create_node_with_id(NodeId::new("node"), NodeOptions::new("plain"))?;
        Ok(())
    }
}

struct LetComponent;
impl Component for LetComponent {
    const NAME: &'static str = "let_component";
    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node =
            context.create_node_with_id(NodeId::new("node"), NodeOptions::new("snapshot"))?;
        node.__executor_mut()
            .set_semantics(nros::ExecutorSemantics::LogicalExecutionTime);
        node.__executor_mut().set_trigger(nros::Trigger::All);
        Ok(())
    }
}

// GitHub #7140 -- a registration that registers a wake source on the executor
// its node runs on: the sidecar says so, because the source's next-deadline
// function runs on every pass under the executor's lock.
struct WakeSourceComponent;
impl Component for WakeSourceComponent {
    const NAME: &'static str = "wake_source_component";
    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        extern "C" fn never(_: *mut core::ffi::c_void) -> u64 {
            u64::MAX
        }
        let mut node =
            context.create_node_with_id(NodeId::new("node"), NodeOptions::new("waker"))?;
        node.__executor_mut()
            .register_wake_source(never, core::ptr::null_mut())
            .expect("a wake source slot");
        Ok(())
    }
}

// A registration that opens an executor of its own: the sidecar says so, and
// the build attributes none of its settings.
struct SecondExecutorComponent;
impl Component for SecondExecutorComponent {
    const NAME: &'static str = "second_executor_component";
    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        let _node = context.create_node_with_id(NodeId::new("node"), NodeOptions::new("two"))?;
        let config = nros::ExecutorConfig::new("").rmw("metadata");
        let mut other = nros::Executor::open(&config).expect("a second executor");
        other.set_semantics(nros::ExecutorSemantics::LogicalExecutionTime);
        Ok(())
    }
}

#[test]
fn a_registration_that_opens_an_executor_says_so() {
    let census = census();
    nros::metadata_mode::reset();
    let mut executor = metadata_executor(&census);
    let mut recorder: MetadataRecorder = MetadataRecorder::default();
    nros::__macro::record_node_metadata_seeded_watching_prose::<SecondExecutorComponent>(
        &mut recorder,
        &mut executor,
        &[],
    )
    .unwrap();
    let json = recorder
        .to_source_metadata_json(&nros::SourceMetadataExport::new("p", "c"))
        .unwrap();
    assert!(
        json.contains("\"executor\":{\"whole_program\":false,\"opened\":true,"),
        "{json}"
    );
}

fn executor_key<C: Component>() -> String {
    let census = census();
    nros::metadata_mode::reset();
    let mut executor = metadata_executor(&census);
    let mut recorder: MetadataRecorder = MetadataRecorder::default();
    nros::__macro::record_node_metadata_seeded_watching_prose::<C>(
        &mut recorder,
        &mut executor,
        &[],
    )
    .unwrap();
    let json = recorder
        .to_source_metadata_json(&nros::SourceMetadataExport::new("p", "c"))
        .unwrap();
    let at = json
        .find("\"executor\":")
        .expect("the harness watched the executor");
    // GitHub #6832 -- the code's settings, then the runtime's own statement
    // of its wake sources (schema v11), which is the same for every component.
    let wake = at
        + json[at..]
            .find(",\"wake\":{\"complete\":true,\"sources\":[{")
            .expect("the executor states its wake sources");
    format!("{}}}", &json[at..wake])
}

#[test]
fn the_harness_states_what_the_components_code_set_on_the_executor() {
    assert_eq!(
        executor_key::<PlainExecutorComponent>(),
        "\"executor\":{\"whole_program\":false,\"opened\":false,\"semantics\":\"standard\",\
         \"trigger\":\"any\",\"registers_wake_source\":false}"
    );
    assert_eq!(
        executor_key::<LetComponent>(),
        "\"executor\":{\"whole_program\":false,\"opened\":false,\
         \"semantics\":\"logical_execution_time\",\"trigger\":\"narrow\",\
         \"registers_wake_source\":false}"
    );
    assert_eq!(
        executor_key::<WakeSourceComponent>(),
        "\"executor\":{\"whole_program\":false,\"opened\":false,\"semantics\":\"standard\",\
         \"trigger\":\"any\",\"registers_wake_source\":true}"
    );
}

// Issue 2650 -- the Rust harness's recording entry hears the parameter prose
// the component's code sets, into the harness's OWN recorder.
struct ProseComponent;
impl Component for ProseComponent {
    const NAME: &'static str = "prose_component";
    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        let _node = context.create_node_with_id(NodeId::new("node"), NodeOptions::new("prose"))?;
        let mut d =
            nros::ParameterDescriptor::new("gain", ParameterType::Double).expect("a descriptor");
        d.set_description(&"d".repeat(42));
        d.set_description("short");
        d.set_additional_constraints("0 < gain");
        Ok(())
    }
}

#[test]
fn the_harness_entry_states_the_prose_its_component_set() {
    let census = census();
    nros::metadata_mode::reset();
    let mut executor = metadata_executor(&census);

    let mut watched: MetadataRecorder = MetadataRecorder::default();
    nros::__macro::record_node_metadata_watching_prose::<ProseComponent>(
        &mut watched,
        &mut executor,
    )
    .unwrap();
    assert_eq!(watched.description_max_len(), Some(42));
    let json = watched
        .to_source_metadata_json(&nros::SourceMetadataExport::new("p", "c"))
        .unwrap();
    assert!(
        json.contains("\"parameter_description_max_len\":42,"),
        "{json}"
    );
    assert!(
        json.contains("\"parameter_constraints_max_len\":8,"),
        "{json}"
    );

    // The control: the plain entry states nothing about prose, which is what
    // every Rust sidecar said before this entry existed.
    let mut plain: MetadataRecorder = MetadataRecorder::default();
    nros::__macro::record_node_metadata::<ProseComponent>(&mut plain, &mut executor).unwrap();
    assert_eq!(plain.description_max_len(), None);
}

// Phase 250 Wave 2b — the declarative `.safety()` opt-in records the
// `EntityMetadata.safety` flag so the runtime registers the integrity-aware
// subscription. A plain subscription stays `safety == false`.
struct SafetyComponent;
impl Component for SafetyComponent {
    const NAME: &'static str = "safety_component";
    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node =
            context.create_node_with_id(NodeId::new("node"), NodeOptions::new("listener"))?;
        let _plain = node.create_subscription_for_callback_name::<TestMsg>("on_plain", "/a")?;
        let _safe =
            node.create_subscription_for_callback_name_with_safety::<TestMsg>("on_safe", "/b")?;
        Ok(())
    }
}

#[test]
fn safety_opt_in_records_metadata_flag() {
    let census = census();
    let mut recorder = MetadataRecorder::<2, 8, 4>::new();
    record::<SafetyComponent>(&mut recorder, &census).unwrap();
    let ents = recorder.entities();
    assert_eq!(ents.len(), 2);
    // Plain subscription on /a — no safety.
    assert_eq!(ents[0].source_name.as_str(), "/a");
    assert!(!ents[0].safety, "plain sub must not be flagged");
    // `.safety()` subscription on /b — flagged.
    assert_eq!(ents[1].source_name.as_str(), "/b");
    assert!(ents[1].safety, "safety sub must be flagged");
}

// Issue 2349 -- a declaration that asks for the message's metadata is recorded
// as such, and the probe states that its registration cannot dispatch in
// place: the metadata comes with a copying take, so the build must budget its
// receive region. A plain subscription beside it keeps the in-place answer.
struct InfoComponent;
impl Component for InfoComponent {
    const NAME: &'static str = "info_component";
    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node =
            context.create_node_with_id(NodeId::new("node"), NodeOptions::new("listener"))?;
        let _plain = node.create_subscription_for_callback_name::<BoundedMsg>("on_plain", "/a")?;
        let _info = node.create_subscription_for_callback_name_with_message_info::<BoundedMsg>(
            "on_info", "/b",
        )?;
        Ok(())
    }
}

#[test]
fn a_message_info_declaration_is_priced_as_a_buffered_subscription() {
    let census = census();
    use nros_node::executor::declared_shape::DeclaredSubscriptionShape;

    let mut recorder = MetadataRecorder::<2, 8, 4>::new();
    record::<InfoComponent>(&mut recorder, &census).unwrap();
    let ents = recorder.entities();
    assert_eq!(ents.len(), 2);

    assert!(
        !ents[0].message_info,
        "a plain subscription asks for nothing"
    );
    assert_eq!(
        ents[0].declared_subscription_shape(),
        DeclaredSubscriptionShape::BufferedRaw
    );

    assert!(
        ents[1].message_info,
        "the declaration's request is recorded"
    );
    assert!(!ents[1].safety);
    assert_eq!(
        ents[1].declared_subscription_shape(),
        DeclaredSubscriptionShape::BufferedRawInfo
    );
    assert_eq!(
        ents[1].in_place_capable,
        Some(false),
        "the probe must not claim in-place for a metadata subscription, or \
         the build prices it at no receive region and it fails at boot"
    );
    assert_eq!(
        ents[1].rx_bound,
        Some(16),
        "the type's bound is recorded too"
    );
}

// Issue 2208 — a declared subscription records its message type's bound, so
// the runtime's type-erased registration can still give the backend the
// `rx_buffer_hint` the typed executor path gives it. Without it a declarative
// subscription on XRCE could not be paced by a declared ingress, and on zenoh
// took the default receive class whatever its type.
#[derive(Debug, Clone, Copy, Default)]
struct BoundedMsg;

impl nros::Serialize for BoundedMsg {
    fn serialize(&self, _writer: &mut CdrWriter) -> Result<(), SerError> {
        Ok(())
    }
}

impl nros::Deserialize for BoundedMsg {
    fn deserialize(_reader: &mut CdrReader) -> Result<Self, DeserError> {
        Ok(Self)
    }
}

impl RosMessage for BoundedMsg {
    const TYPE_NAME: &'static str = "test_msgs::msg::dds_::Bounded_";
    const TYPE_HASH: &'static str = "bounded_hash";
    const MAX_SERIALIZED_BOUND: Option<usize> = Some(16);
}

struct BoundComponent;
impl Component for BoundComponent {
    const NAME: &'static str = "bound_component";
    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node =
            context.create_node_with_id(NodeId::new("node"), NodeOptions::new("listener"))?;
        let _bounded =
            node.create_subscription_for_callback_name::<BoundedMsg>("on_bounded", "/bounded")?;
        let _unbounded =
            node.create_subscription_for_callback_name::<TestMsg>("on_unbounded", "/unbounded")?;
        let _safe = node
            .create_subscription_for_callback_name_with_safety::<BoundedMsg>("on_safe", "/safe")?;
        let _tag = node.create_subscription_static::<BoundedMsg>("/static")?;
        let _publisher = node.declare_publisher::<BoundedMsg>(EntityId::new("pub_out"), "/out")?;
        Ok(())
    }
}

#[test]
fn a_declared_subscription_records_its_message_bound() {
    let census = census();
    let mut recorder = MetadataRecorder::<2, 8, 4>::new();
    record::<BoundComponent>(&mut recorder, &census).unwrap();
    let by_topic = |t: &str| {
        recorder
            .entities()
            .iter()
            .find(|e| e.source_name.as_str() == t)
            .unwrap_or_else(|| panic!("no entity on {t}"))
            .rx_bound
    };
    assert_eq!(
        by_topic("/bounded"),
        Some(16),
        "the type's bound is recorded"
    );
    assert_eq!(
        by_topic("/safe"),
        Some(16),
        "the `.safety()` path records it too"
    );
    assert_eq!(
        by_topic("/static"),
        Some(16),
        "the static-tag path records it too"
    );
    // Negative controls: an unbounded type states nothing, and so does a
    // publisher, which has no receive buffer.
    assert_eq!(by_topic("/unbounded"), None);
    assert_eq!(by_topic("/out"), None);
}

/// phase-457 W5 (issue 1522) — the Rust producer STATES a subscription's
/// registration path instead of refusing it.
///
/// Nothing observes this road: `record_node_metadata` opens no executor,
/// so `Executor::open_subscription` never runs and
/// `registration_observer` never fires. Before this wave the row stayed
/// `None`, `registration_path` refused, and every consumer fell back to
/// budgeting the whole receive region.
///
/// Asserted against the CLASSIFIER rather than a literal `false` on
/// purpose: the fact under test is that the recorder reports what the
/// registrar will do, not what it answers today. Issue 1340 flips the
/// `BufferedRaw` arm to `true`, and this test must follow it without an
/// edit — an assertion on `Some(false)` would have to be found and
/// changed, which is the drift the shared classifier exists to remove.
/// The literal is asserted once, in
/// `nros_node::executor::declared_shape`'s own tests, where flipping it
/// is the whole event.
#[test]
fn a_declared_subscription_states_the_path_its_registration_will_take() {
    let census = census();
    use nros_node::executor::declared_shape::DeclaredSubscriptionShape;

    let mut recorder = MetadataRecorder::<2, 8, 4>::new();
    record::<SafetyComponent>(&mut recorder, &census).unwrap();
    let ents = recorder.entities();

    assert_eq!(
        ents[0].in_place_capable,
        Some(DeclaredSubscriptionShape::BufferedRaw.in_place_capable()),
        "a plain declared subscription lowers to \
         `register_subscription_buffered_raw_on`, so the probe states that \
         entry point's own answer"
    );
    assert_eq!(
        ents[1].in_place_capable,
        Some(ents[1].declared_subscription_shape().in_place_capable()),
        "a `.safety()` declaration must state whatever the shape it \
         classifies to answers — which is the masked shape on a build \
         without the capability"
    );
    // The row is the SUBSCRIPTION's. A kind that reaches no subscription
    // entry point must keep refusing, because nothing decided anything
    // for it (issue 1522's other three populations).
    let mut publishers = MetadataRecorder::<2, 8, 4>::new();
    record::<TalkerComponent>(&mut publishers, &census).unwrap();
    let pubs = publishers.entities();
    assert_eq!(pubs[0].kind, EntityKind::Publisher);
    assert_eq!(
        pubs[0].in_place_capable, None,
        "only a subscription has a registration path to state"
    );
}

struct GroupedComponent;

impl Component for GroupedComponent {
    const NAME: &'static str = "grouped_component";

    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node =
            context.create_node_with_id(NodeId::new("node"), NodeOptions::new("grouped"))?;
        // Unlabeled entity declared before any group is set.
        let _pub = node.declare_publisher::<TestMsg>(EntityId::new("pub_plain"), "plain")?;
        // Sticky "control" group covers the next two entities.
        node.callback_group("control")?;
        let _sub = node.declare_subscription::<TestMsg>(
            EntityId::new("sub_cmd"),
            CallbackId::new("on_cmd"),
            "~/cmd",
        )?;
        let _timer = node.declare_timer(
            EntityId::new("timer_tick"),
            CallbackId::new("on_tick"),
            TimerDuration::from_millis(10),
        )?;
        // Switch to "telemetry" for the last entity.
        node.callback_group("telemetry")?;
        let _sub2 = node.declare_subscription::<TestMsg>(
            EntityId::new("sub_diag"),
            CallbackId::new("on_diag"),
            "~/diag",
        )?;
        Ok(())
    }
}

#[test]
fn sticky_callback_group_stamps_subsequent_entities() {
    let census = census();
    let mut recorder = MetadataRecorder::<2, 8, 4>::new();
    record::<GroupedComponent>(&mut recorder, &census).unwrap();

    let group_of = |idx: usize| {
        recorder.entities()[idx]
            .callback_group
            .as_ref()
            .map(|g| g.as_str())
    };
    // pub_plain — declared before any group → unlabeled.
    assert_eq!(group_of(0), None);
    // sub_cmd + timer_tick — under "control".
    assert_eq!(group_of(1), Some("control"));
    assert_eq!(group_of(2), Some("control"));
    // sub_diag — under "telemetry".
    assert_eq!(group_of(3), Some("telemetry"));
}

#[test]
fn context_can_synthesize_stable_node_id_from_options_name() {
    let census = census();
    let mut recorder = MetadataRecorder::<1, 0, 0>::new();
    let mut __exec = metadata_executor(&census);
    nros::__macro::__record_with_context("test", &mut recorder, &mut __exec, |context| {
        let node = context
            .create_node(NodeOptions::new("talker").namespace("/demo").domain_id(42))
            .unwrap();

        assert_eq!(node.name(), "talker");
    });

    assert_eq!(recorder.nodes().len(), 1);
    assert_eq!(recorder.nodes()[0].id.as_str(), "talker");
    assert_eq!(recorder.nodes()[0].name.as_str(), "talker");
    assert_eq!(recorder.nodes()[0].namespace.as_str(), "/demo");
    assert_eq!(recorder.nodes()[0].domain_id, 42);
}

/// phase-430 W4 — the declarative surface carries the clock through to the
/// runtime, and the clock-less spelling still means WALL.
///
/// The runtime half is one line (`node_runtime.rs` hands
/// `metadata.timer_clock` to `Executor::register_timer_on_clock`), so this
/// asserts the thing that line reads. What the clock then DOES is
/// `nros-node`'s `a_node_level_ros_time_timer_follows_the_simulated_clock`,
/// which needs an executor and a `/clock` override.
#[test]
fn a_declared_timer_records_the_clock_it_asked_for() {
    let census = census();
    let mut recorder = MetadataRecorder::<1, 2, 0>::new();
    let mut __exec = metadata_executor(&census);
    nros::__macro::__record_with_context("test", &mut recorder, &mut __exec, |context| {
        let mut node = context.create_node(NodeOptions::new("talker")).unwrap();

        let _wall = node
            .create_timer_for_callback_name("on_tick", TimerDuration::from_millis(10))
            .unwrap();
        let _sim = node
            .create_timer_for_callback_name_on_clock(
                "on_sim_tick",
                TimerDuration::from_millis(10),
                TimerClockSource::Ros,
            )
            .unwrap();
    });

    assert_eq!(recorder.entities().len(), 2);
    assert_eq!(
        recorder.entities()[0].timer_clock,
        TimerClockSource::Steady,
        "a timer declared with no clock is the WALL case, unchanged by W4 -- \
         every timer in the tree predates the axis and must keep its behaviour"
    );
    assert_eq!(
        recorder.entities()[1].timer_clock,
        TimerClockSource::Ros,
        "the clock a component asks for must survive into the metadata the \
         runtime registers from; this is the field `node_runtime` reads"
    );
    // The rest of the declaration is identical between the two spellings --
    // the clock is an added axis, not a different kind of entity.
    assert_eq!(recorder.entities()[1].kind, EntityKind::Timer);
    assert_eq!(recorder.entities()[1].period_us, Some(10_000));
    assert_eq!(
        recorder.entities()[1]
            .callback_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("on_sim_tick")
    );
}

#[test]
fn synthesized_entity_helpers_record_topic_and_callback_ids() {
    let census = census();
    let mut recorder = MetadataRecorder::<1, 3, 2>::new();
    let mut __exec = metadata_executor(&census);
    nros::__macro::__record_with_context("test", &mut recorder, &mut __exec, |context| {
        let mut node = context.create_node(NodeOptions::new("talker")).unwrap();

        let publisher = node
            .create_publisher_for_topic::<TestMsg>("/chatter")
            .unwrap();
        let subscription = node
            .create_subscription_for_callback::<TestMsg>(CallbackId::new("on_message"), "/cmd")
            .unwrap();
        let _timer = node
            .create_timer_for_callback(CallbackId::new("on_tick"), TimerDuration::from_millis(10))
            .unwrap();

        node.callback(CallbackId::new("on_tick"))
            .publishes_entity(&publisher)
            .unwrap();
        node.callback(CallbackId::new("on_message"))
            .reads_entity(&subscription)
            .unwrap();

        assert_eq!(publisher.id(), EntityId::new("/chatter"));
        assert_eq!(subscription.id(), EntityId::new("on_message"));
    });

    assert_eq!(recorder.entities().len(), 3);

    let publisher = &recorder.entities()[0];
    assert_eq!(publisher.id.as_str(), "/chatter");
    assert_eq!(publisher.kind, EntityKind::Publisher);
    assert_eq!(publisher.source_name.as_str(), "/chatter");

    let subscription = &recorder.entities()[1];
    assert_eq!(subscription.id.as_str(), "on_message");
    assert_eq!(subscription.kind, EntityKind::Subscription);
    assert_eq!(subscription.source_name.as_str(), "/cmd");
    assert_eq!(
        subscription.callback_id.as_ref().map(|id| id.as_str()),
        Some("on_message")
    );

    let timer = &recorder.entities()[2];
    assert_eq!(timer.id.as_str(), "on_tick");
    assert_eq!(timer.kind, EntityKind::Timer);
    assert_eq!(
        timer.callback_id.as_ref().map(|id| id.as_str()),
        Some("on_tick")
    );

    assert_eq!(recorder.callback_effects().len(), 2);
    assert_eq!(
        recorder.callback_effects()[0].entity_id.as_str(),
        "/chatter"
    );
    assert_eq!(
        recorder.callback_effects()[1].entity_id.as_str(),
        "on_message"
    );
}

#[test]
fn named_callback_helpers_avoid_manual_callback_ids() {
    let census = census();
    let mut recorder = MetadataRecorder::<1, 3, 2>::new();
    let mut __exec = metadata_executor(&census);
    nros::__macro::__record_with_context("test", &mut recorder, &mut __exec, |context| {
        let mut node = context.create_node(NodeOptions::new("listener")).unwrap();

        let publisher = node
            .create_publisher_for_topic::<TestMsg>("/chatter")
            .unwrap();
        let subscription = node
            .create_subscription_for_callback_name::<TestMsg>("on_message", "/chatter")
            .unwrap();
        let timer = node
            .create_timer_for_callback_name("on_tick", TimerDuration::from_millis(10))
            .unwrap();

        node.callback_for_name("on_message")
            .reads_entity(&subscription)
            .unwrap();
        node.callback_for_name("on_tick")
            .publishes_entity(&publisher)
            .unwrap();

        assert_eq!(subscription.id().as_str(), "on_message");
        assert_eq!(timer.id().as_str(), "on_tick");
    });

    assert_eq!(
        recorder.entities()[1]
            .callback_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("on_message")
    );
    assert_eq!(
        recorder.entities()[2]
            .callback_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("on_tick")
    );
    assert_eq!(
        recorder.callback_effects()[0].callback_id.as_str(),
        "on_message"
    );
    assert_eq!(
        recorder.callback_effects()[0].entity_id.as_str(),
        "on_message"
    );
    assert_eq!(
        recorder.callback_effects()[1].callback_id.as_str(),
        "on_tick"
    );
    assert_eq!(
        recorder.callback_effects()[1].entity_id.as_str(),
        "/chatter"
    );
}

#[test]
fn synthesized_entity_ids_reject_collisions() {
    let census = census();
    let mut recorder = MetadataRecorder::<1, 2, 0>::new();
    let mut __exec = metadata_executor(&census);
    nros::__macro::__record_with_context("test", &mut recorder, &mut __exec, |context| {
        let mut node = context.create_node(NodeOptions::new("talker")).unwrap();

        node.create_publisher_for_topic::<TestMsg>("/chatter")
            .unwrap();
        let result = node.create_publisher_for_topic::<TestMsg>("/chatter");

        assert!(matches!(
            result,
            Err(NodeDeclError::Metadata(NodeMetadataError::DuplicateId))
        ));
    });
}

#[test]
fn component_rejects_effect_for_unknown_entity() {
    let census = census();
    let mut recorder = MetadataRecorder::<1, 1, 1>::new();
    let mut __exec = metadata_executor(&census);
    nros::__macro::__record_with_context("test", &mut recorder, &mut __exec, |context| {
        let result = context
            .callback(CallbackId::new("cb"))
            .reads(EntityId::new("missing"));
        assert!(matches!(
            result,
            Err(NodeDeclError::Metadata(NodeMetadataError::UnknownEntity))
        ));
    });
}

struct RobotComponent;

impl Component for RobotComponent {
    const NAME: &'static str = "robot_component";

    fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
        {
            let mut sensors = context
                .create_node_with_id(NodeId::new("node_sensors"), NodeOptions::new("sensors"))?;
            let _status =
                sensors.declare_publisher::<TestMsg>(EntityId::new("pub_status"), "~/status")?;
        }

        let mut control = context
            .create_node_with_id(NodeId::new("node_control"), NodeOptions::new("control"))?;
        let _cmd = control.declare_subscription::<TestMsg>(
            EntityId::new("sub_cmd"),
            CallbackId::new("cb_cmd"),
            "~/cmd",
        )?;
        let _reset = control.create_service_server::<TestService>(
            EntityId::new("srv_reset"),
            CallbackId::new("cb_reset"),
            "reset",
        )?;
        let _navigate = control.create_action_server_with_callbacks::<TestAction>(
            EntityId::new("act_navigate"),
            CallbackId::new("cb_nav_goal"),
            CallbackId::new("cb_nav_cancel"),
            CallbackId::new("cb_nav_accepted"),
            "~/navigate",
        )?;
        let _gain = control.declare_parameter_with_default(
            EntityId::new("param_gain"),
            "gain",
            ParameterDefault::Double(metadata_str("1.5")),
        )?;

        control
            .callback(CallbackId::new("cb_cmd"))
            .publishes(EntityId::new("pub_status"))?
            .reads(EntityId::new("param_gain"))?;
        control
            .callback(CallbackId::new("cb_nav_accepted"))
            .writes(EntityId::new("param_gain"))?;

        Ok(())
    }
}

/// Verifies the component API records multi-node services, actions, and defaults.
#[test]
fn component_api_records_multi_node_services() {
    let census = census();
    let mut recorder = MetadataRecorder::<4, 12, 4>::new();
    record::<RobotComponent>(&mut recorder, &census).unwrap();

    assert_eq!(recorder.nodes().len(), 2);
    assert_eq!(recorder.nodes()[0].id.as_str(), "node_sensors");
    assert_eq!(recorder.nodes()[1].id.as_str(), "node_control");

    let status = recorder
        .entities()
        .iter()
        .find(|entity| entity.id.as_str() == "pub_status")
        .unwrap();
    assert_eq!(status.kind, EntityKind::Publisher);
    assert_eq!(status.source_name.as_str(), "~/status");
    assert_eq!(status.source_name_kind, SourceNameKind::Private);

    let reset = recorder
        .entities()
        .iter()
        .find(|entity| entity.id.as_str() == "srv_reset")
        .unwrap();
    assert_eq!(reset.kind, EntityKind::ServiceServer);
    assert_eq!(
        reset.callback_id.as_ref().map(|id| id.as_str()),
        Some("cb_reset")
    );

    let navigate = recorder
        .entities()
        .iter()
        .find(|entity| entity.id.as_str() == "act_navigate")
        .unwrap();
    assert_eq!(navigate.kind, EntityKind::ActionServer);
    assert_eq!(
        navigate.callback_id.as_ref().map(|id| id.as_str()),
        Some("cb_nav_goal")
    );
    assert_eq!(
        navigate
            .action_cancel_callback_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("cb_nav_cancel")
    );
    assert_eq!(
        navigate
            .action_accepted_callback_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("cb_nav_accepted")
    );

    let gain = recorder
        .entities()
        .iter()
        .find(|entity| entity.id.as_str() == "param_gain")
        .unwrap();
    assert_eq!(gain.kind, EntityKind::Parameter);
    assert!(matches!(
        gain.parameter_default.as_ref(),
        Some(ParameterDefault::Double(value)) if value.as_str() == "1.5"
    ));

    assert_eq!(recorder.callback_effects().len(), 3);
    assert!(recorder.callback_effects().iter().any(|effect| {
        effect.callback_id.as_str() == "cb_cmd"
            && effect.kind == CallbackEffectKind::Publishes
            && effect.entity_id.as_str() == "pub_status"
    }));
    assert!(recorder.callback_effects().iter().any(|effect| {
        effect.callback_id.as_str() == "cb_nav_accepted"
            && effect.kind == CallbackEffectKind::Writes
            && effect.entity_id.as_str() == "param_gain"
    }));
}

#[test]
fn component_api_json_contains_planner_callback_links() {
    let census = census();
    let mut recorder = MetadataRecorder::<4, 12, 4>::new();
    record::<RobotComponent>(&mut recorder, &census).unwrap();

    let json = recorder
        .to_source_metadata_json(&nros::SourceMetadataExport::new(
            "demo_robot",
            RobotComponent::NAME,
        ))
        .unwrap();

    assert!(json.contains("\"callbacks\":["));
    assert!(json.contains("\"id\":\"cb_cmd\",\"declaration_slot\":0"));
    assert!(json.contains("\"kind\":\"subscription\""));
    assert!(json.contains("\"id\":\"cb_reset\",\"declaration_slot\":1"));
    assert!(json.contains("\"kind\":\"service\""));
    assert!(json.contains("\"id\":\"cb_nav_goal\",\"declaration_slot\":2"));
    assert!(json.contains("\"kind\":\"action_goal\""));
    assert!(json.contains("\"id\":\"cb_nav_cancel\",\"declaration_slot\":3"));
    assert!(json.contains("\"kind\":\"action_cancel\""));
    assert!(json.contains("\"id\":\"cb_nav_accepted\",\"declaration_slot\":4"));
    assert!(json.contains("\"kind\":\"action_accepted\""));
    assert!(json.contains("\"kind\":\"publishes\",\"entity\":\"pub_status\""));
    assert!(json.contains("\"kind\":\"reads_parameter\",\"entity\":\"param_gain\""));
    assert!(json.contains("\"kind\":\"writes_parameter\",\"entity\":\"param_gain\""));
    assert!(json.contains("\"goal_callback\":\"cb_nav_goal\""));
    assert!(json.contains("\"cancel_callback\":\"cb_nav_cancel\""));
    assert!(json.contains("\"accepted_callback\":\"cb_nav_accepted\""));
}

#[test]
fn create_subscription_static_returns_tag_matching_topic() {
    let census = census();
    let mut recorder = MetadataRecorder::<1, 1, 1>::new();
    let mut __exec = metadata_executor(&census);
    nros::__macro::__record_with_context("test", &mut recorder, &mut __exec, |context| {
        let mut node = context.create_node(NodeOptions::new("listener")).unwrap();
        let tag = node
            .create_subscription_static::<TestMsg>("/chatter")
            .unwrap();

        assert_eq!(tag.as_str(), "/chatter");
        assert!(tag == CallbackId::new("/chatter"));
    });

    assert_eq!(recorder.entities().len(), 1);
    let entity = &recorder.entities()[0];
    assert_eq!(entity.kind, EntityKind::Subscription);
    assert_eq!(entity.source_name.as_str(), "/chatter");
    assert_eq!(
        entity.callback_id.as_ref().map(|id| id.as_str()),
        Some("/chatter")
    );
}

#[test]
fn create_service_static_returns_tag() {
    let census = census();
    let mut recorder = MetadataRecorder::<1, 1, 1>::new();
    let mut __exec = metadata_executor(&census);
    nros::__macro::__record_with_context("test", &mut recorder, &mut __exec, |context| {
        let mut node = context.create_node(NodeOptions::new("server")).unwrap();
        let tag = node
            .create_service_static::<TestService>("/add_two_ints")
            .unwrap();

        assert_eq!(tag.as_str(), "/add_two_ints");
        assert!(tag == CallbackId::new("/add_two_ints"));
    });

    assert_eq!(recorder.entities().len(), 1);
    let entity = &recorder.entities()[0];
    assert_eq!(entity.kind, EntityKind::ServiceServer);
    assert_eq!(entity.source_name.as_str(), "/add_two_ints");
    assert_eq!(
        entity.callback_id.as_ref().map(|id| id.as_str()),
        Some("/add_two_ints")
    );
}

#[test]
fn create_service_helpers_use_name_as_entity_and_callback_id() {
    let census = census();
    let mut recorder = MetadataRecorder::<1, 2, 1>::new();
    let mut __exec = metadata_executor(&census);
    nros::__macro::__record_with_context("test", &mut recorder, &mut __exec, |context| {
        let mut node = context.create_node(NodeOptions::new("services")).unwrap();
        let server = node
            .create_service_server_for_name::<TestService>("/add_two_ints")
            .unwrap();
        let client = node
            .create_service_client_for_name::<TestService>("/reset")
            .unwrap();

        assert_eq!(server.id(), EntityId::new("/add_two_ints"));
        assert_eq!(client.id(), EntityId::new("/reset"));
    });

    assert_eq!(recorder.entities().len(), 2);

    let server = &recorder.entities()[0];
    assert_eq!(server.kind, EntityKind::ServiceServer);
    assert_eq!(server.id.as_str(), "/add_two_ints");
    assert_eq!(server.source_name.as_str(), "/add_two_ints");
    assert_eq!(
        server.callback_id.as_ref().map(|id| id.as_str()),
        Some("/add_two_ints")
    );

    let client = &recorder.entities()[1];
    assert_eq!(client.kind, EntityKind::ServiceClient);
    assert_eq!(client.id.as_str(), "/reset");
    assert_eq!(client.source_name.as_str(), "/reset");
    assert!(client.callback_id.is_none());
}

#[test]
fn create_action_static_returns_tag() {
    let census = census();
    let mut recorder = MetadataRecorder::<1, 1, 1>::new();
    let mut __exec = metadata_executor(&census);
    nros::__macro::__record_with_context("test", &mut recorder, &mut __exec, |context| {
        let mut node = context.create_node(NodeOptions::new("server")).unwrap();
        let tag = node
            .create_action_static::<TestAction>("/fibonacci")
            .unwrap();

        assert_eq!(tag.as_str(), "/fibonacci");
        assert!(tag == CallbackId::new("/fibonacci"));
    });

    assert_eq!(recorder.entities().len(), 1);
    let entity = &recorder.entities()[0];
    assert_eq!(entity.kind, EntityKind::ActionServer);
    assert_eq!(entity.source_name.as_str(), "/fibonacci");
    assert_eq!(
        entity.callback_id.as_ref().map(|id| id.as_str()),
        Some("/fibonacci")
    );
    assert_eq!(
        entity
            .action_cancel_callback_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("/fibonacci")
    );
    assert_eq!(
        entity
            .action_accepted_callback_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("/fibonacci")
    );
}

#[test]
fn create_action_helpers_use_name_as_entity_and_default_callback_id() {
    let census = census();
    let mut recorder = MetadataRecorder::<1, 2, 3>::new();
    let mut __exec = metadata_executor(&census);
    nros::__macro::__record_with_context("test", &mut recorder, &mut __exec, |context| {
        let mut node = context.create_node(NodeOptions::new("actions")).unwrap();
        let server = node
            .create_action_server_for_name::<TestAction>("/fibonacci")
            .unwrap();
        let client = node
            .create_action_client_for_name::<TestAction>("/navigate")
            .unwrap();

        assert_eq!(server.id(), EntityId::new("/fibonacci"));
        assert_eq!(client.id(), EntityId::new("/navigate"));
    });

    assert_eq!(recorder.entities().len(), 2);

    let server = &recorder.entities()[0];
    assert_eq!(server.kind, EntityKind::ActionServer);
    assert_eq!(server.id.as_str(), "/fibonacci");
    assert_eq!(server.source_name.as_str(), "/fibonacci");
    assert_eq!(
        server.callback_id.as_ref().map(|id| id.as_str()),
        Some("/fibonacci")
    );
    assert_eq!(
        server
            .action_cancel_callback_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("/fibonacci")
    );
    assert_eq!(
        server
            .action_accepted_callback_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("/fibonacci")
    );

    let client = &recorder.entities()[1];
    assert_eq!(client.kind, EntityKind::ActionClient);
    assert_eq!(client.id.as_str(), "/navigate");
    assert_eq!(client.source_name.as_str(), "/navigate");
    assert!(client.callback_id.is_none());
}

// Phase 268 W1 — unit test: launch node_identity injection overrides NodeOptions
// default (RFC-0046). Uses a `CapturingRuntime` that applies the same
// `match self.node_identity` logic as `ExecutorSink::create_node` and records the
// resolved (name, namespace). No executor needed — tests the design contract.
// Uses `MetadataString` (heapless::String re-export) to stay no_std-compatible.
#[test]
fn node_identity_injected_wins_over_node_options() {
    let census = census();
    /// Minimal NodeRuntime that applies the Phase 268 W1 identity override
    /// (same logic as `ExecutorSink::create_node`) and records the resolved values.
    struct CapturingRuntime {
        node_identity: Option<(&'static str, &'static str)>,
        resolved_name: MetadataString,
        resolved_ns: MetadataString,
    }
    impl NodeRuntime for CapturingRuntime {
        fn create_node(&mut self, _id: NodeId<'_>, options: NodeOptions<'_>) -> NodeResult<()> {
            // Mirror ExecutorSink::create_node override logic (RFC-0046).
            let (name, ns) = match self.node_identity {
                Some((n, s)) => (n, s),
                None => (options.name, options.namespace),
            };
            self.resolved_name.clear();
            let _ = self.resolved_name.push_str(name);
            self.resolved_ns.clear();
            let _ = self.resolved_ns.push_str(ns);
            Ok(())
        }
        fn create_entity(&mut self, _m: EntityMetadata) -> NodeResult<()> {
            Ok(())
        }
        fn record_callback_effect(
            &mut self,
            _id: CallbackId<'_>,
            _kind: nros::node_metadata::CallbackEffectKind,
            _entity: EntityId<'_>,
        ) -> NodeResult<()> {
            Ok(())
        }
    }

    // (a) Injected identity wins over NodeOptions default.
    let mut rt_a = CapturingRuntime {
        node_identity: Some(("launched", "/ns")),
        resolved_name: MetadataString::new(),
        resolved_ns: MetadataString::new(),
    };
    {
        let mut __exec = metadata_executor(&census);
        nros::__macro::__record_with_context("test_node", &mut rt_a, &mut __exec, |ctx| {
            ctx.create_node(NodeOptions::new("default").namespace("/d"))
                .unwrap();
        });
    }
    assert_eq!(rt_a.resolved_name.as_str(), "launched");
    assert_eq!(rt_a.resolved_ns.as_str(), "/ns");

    // (b) None → NodeOptions default stands (backward-compatible).
    let mut rt_b = CapturingRuntime {
        node_identity: None,
        resolved_name: MetadataString::new(),
        resolved_ns: MetadataString::new(),
    };
    {
        let mut __exec = metadata_executor(&census);
        nros::__macro::__record_with_context("test_node", &mut rt_b, &mut __exec, |ctx| {
            ctx.create_node(NodeOptions::new("default").namespace("/d"))
                .unwrap();
        });
    }
    assert_eq!(rt_b.resolved_name.as_str(), "default");
    assert_eq!(rt_b.resolved_ns.as_str(), "/d");
}

// Phase 305 W3 (issue 0255) — unit test: entity source names are resolved
// through the launch remap seam against the node identity `create_node`
// stored. Applies the same `resolve_name` call shape as
// `ExecutorSink::create_entity` (Timer/Parameter exempt) and records the
// resolved wire name. No executor needed — tests the design contract.
#[test]
fn entity_names_resolved_through_launch_remaps() {
    let census = census();
    struct CapturingRuntime {
        node_identity: (&'static str, &'static str),
        remaps: &'static [(&'static str, &'static str)],
        resolved: MetadataString,
    }
    impl NodeRuntime for CapturingRuntime {
        fn create_node(&mut self, _id: NodeId<'_>, _o: NodeOptions<'_>) -> NodeResult<()> {
            Ok(())
        }
        fn create_entity(&mut self, m: EntityMetadata) -> NodeResult<()> {
            // Mirror ExecutorSink::create_entity kind gating + resolution.
            let name = match m.kind {
                EntityKind::Timer | EntityKind::Parameter => m.source_name.clone(),
                _ => nros::node_metadata::resolve_name(
                    m.source_name.as_str(),
                    self.node_identity.0,
                    self.node_identity.1,
                    self.remaps.iter().copied(),
                )
                .map_err(|_| NodeDeclError::Runtime)?,
            };
            self.resolved.clear();
            let _ = self.resolved.push_str(name.as_str());
            Ok(())
        }
        fn record_callback_effect(
            &mut self,
            _id: CallbackId<'_>,
            _kind: nros::node_metadata::CallbackEffectKind,
            _entity: EntityId<'_>,
        ) -> NodeResult<()> {
            Ok(())
        }
    }

    let mut rt = CapturingRuntime {
        node_identity: ("filter", "/sensing"),
        remaps: &[("~/input/points", "/points_raw")],
        resolved: MetadataString::new(),
    };
    {
        let mut __exec = metadata_executor(&census);
        nros::__macro::__record_with_context("test_node", &mut rt, &mut __exec, |ctx| {
            let mut node = ctx
                .create_node(NodeOptions::new("filter").namespace("/sensing"))
                .unwrap();
            // Remapped private name → the rule's target.
            node.create_subscription_for_callback_name::<TestMsg>("cb", "~/input/points")
                .unwrap();
        });
    }
    assert_eq!(rt.resolved.as_str(), "/points_raw");

    // Un-remapped relative name → plain expansion.
    {
        let mut __exec = metadata_executor(&census);
        nros::__macro::__record_with_context("test_node", &mut rt, &mut __exec, |ctx| {
            let mut node = ctx
                .create_node(NodeOptions::new("filter").namespace("/sensing"))
                .unwrap();
            node.create_publisher_for_topic::<TestMsg>("status")
                .unwrap();
        });
    }
    assert_eq!(rt.resolved.as_str(), "/sensing/status");

    // Parameter names bypass the remap seam.
    {
        let mut __exec = metadata_executor(&census);
        nros::__macro::__record_with_context("test_node", &mut rt, &mut __exec, |ctx| {
            let mut node = ctx
                .create_node(NodeOptions::new("filter").namespace("/sensing"))
                .unwrap();
            node.declare_parameter_for_name("~/input/points", nros::ParameterType::Bool)
                .unwrap();
        });
    }
    assert_eq!(rt.resolved.as_str(), "~/input/points");
}

/// A component's node names are its stable node ids, so creating the same
/// name twice in one registration is refused, not silently merged.
#[test]
fn synthesized_node_ids_reject_duplicate_names() {
    let census = census();
    let mut recorder = MetadataRecorder::<2, 0, 0>::new();
    let mut exec = metadata_executor(&census);
    let second =
        nros::__macro::__record_with_context("test", &mut recorder, &mut exec, |context| {
            context.create_node(NodeOptions::new("talker")).unwrap();
            context.create_node(NodeOptions::new("talker")).map(|_| ())
        });
    assert!(matches!(
        second,
        Err(NodeDeclError::Metadata(NodeMetadataError::DuplicateId))
    ));
}

/// phase-483 W3 — ONE node type. A component's `register` and a standalone
/// program hand the same `nros::Node` to the same function, so node code is
/// written once and shared between the two.
#[test]
fn a_component_and_a_program_share_one_node_type() {
    let census = census();
    fn configure(node: &mut nros::Node<'_, 'static>) -> &'static str {
        let _clock = node.get_clock();
        assert!(node.fully_qualified_name().unwrap().ends_with(node.name()));
        if node.name() == "standalone" {
            "program"
        } else {
            "component"
        }
    }

    // The standalone road: the executor creates the node.
    let mut exec = metadata_executor(&census);
    let mut node = exec.create_node("standalone").unwrap();
    assert_eq!(configure(&mut node), "program");

    // The component road: `register`'s context creates it.
    let mut recorder = MetadataRecorder::<1, 0, 0>::new();
    let mut exec = metadata_executor(&census);
    let seen =
        nros::__macro::__record_with_context("shared", &mut recorder, &mut exec, |context| {
            let mut node = context
                .create_node(NodeOptions::new("in_component"))
                .unwrap();
            configure(&mut node)
        });
    assert_eq!(seen, "component");
}

/// Issue 2589 -- `ctx.param()` is recorded as a read, and a read made in
/// `register()` BEFORE the node exists lands on the node the context creates
/// next, not on whichever node the census had open.
///
/// The runtime here opens the node in the census the way `ExecutorSink`
/// does (`census_hooks::on_node_create`), which is the only step the
/// deferral depends on.
#[test]
fn a_launch_parameter_read_before_create_node_lands_on_that_node() {
    let census = census();
    struct CensusRuntime;
    impl NodeRuntime for CensusRuntime {
        fn create_node(&mut self, _id: NodeId<'_>, options: NodeOptions<'_>) -> NodeResult<()> {
            nros::census_hooks::on_node_create(options.name, "/", 0);
            Ok(())
        }
        fn create_entity(&mut self, _m: EntityMetadata) -> NodeResult<()> {
            Ok(())
        }
        fn record_callback_effect(
            &mut self,
            _id: CallbackId<'_>,
            _kind: nros::node_metadata::CallbackEffectKind,
            _entity: EntityId<'_>,
        ) -> NodeResult<()> {
            Ok(())
        }
    }

    // A node the census already has open, as an earlier component leaves it.
    nros::census_hooks::on_node_create("earlier_node_2589", "/", 0);
    let mut runtime = CensusRuntime;
    let mut exec = metadata_executor(&census);
    nros::__macro::__record_with_context("reader", &mut runtime, &mut exec, |ctx| {
        assert_eq!(
            ctx.param("early_2589"),
            None,
            "no launch values in a census"
        );
        ctx.create_node(NodeOptions::new("reader_node_2589"))
            .unwrap();
        let _ = ctx.param("late_2589");
    });

    let json =
        nros::metadata_mode::to_json(&nros::node_metadata::SourceMetadataExport::new("p", "c"))
            .expect("serialize");
    for name in ["early_2589", "late_2589"] {
        let at = json
            .find(&format!("\"name\":\"{name}\""))
            .unwrap_or_else(|| panic!("`{name}` is recorded: {json}"));
        let row_start = json[..at].rfind('{').unwrap();
        let row_end = at + json[at..].find('}').unwrap();
        let row = &json[row_start..row_end];
        assert!(
            row.contains("reader_node_2589"),
            "`{name}` is on the reader's node: {row}"
        );
        assert!(row.contains("\"read\":true"), "`{name}` is a read: {row}");
    }
}
