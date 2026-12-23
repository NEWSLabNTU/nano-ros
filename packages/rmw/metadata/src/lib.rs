//! The metadata-mode RMW backend.
//!
//! An RMW backend that records what a component DECLARES instead of
//! transporting it. It is how the C/C++ producer works, and it is deliberately
//! a backend rather than a special mode inside `nros-cpp`: backend selection is
//! an existing, supported extension point (the RMW vtable, chosen by name
//! through `$NROS_RMW`), so `nros_cpp_init` needs no metadata-mode branch and
//! the shipping runtime keeps exactly one code path.
//!
//! # What it does and does not see
//!
//! Publishers, subscriptions, services and service clients all reach the
//! session, so this backend sees every one of them with its name and type.
//!
//! **Timers and guard conditions do not.** They are registered directly on the
//! executor (`register_timer_on`, `register_guard_condition`) and never touch
//! the RMW, so no backend can observe them — which matters more here than
//! anywhere else, because a timer is precisely the entity the SystemModel
//! cannot see either. `nros-cpp`'s hooks record those two, and the split is
//! exactly two functions wide.
//!
//! Note the symmetry: launch wiring has no timer entity, and the RMW has no
//! timer call. Same blind spot, two layers.
//!
//! # Layer discipline
//!
//! This crate is an ADAPTER. It contains no JSON, no schema struct and no slot
//! arithmetic — all three live once, in `nros_metadata::node_metadata`, reached through
//! `nros_metadata::metadata_mode`. If any of them appears here, the layer boundary has
//! been crossed and the count this whole mechanism exists to produce has two
//! definitions again.
//!
//! # What it records of the QoS
//!
//! The profile handed to each `create_*` -- which, for the C++ path, is the
//! one `apply_qos_overrides` produced from the code's spelling and the launch
//! overrides. That is the profile the executor sizes for, so it is the one a
//! census compares with the contract. This backend used to take `_qos` and
//! drop it, so a sidecar said `depth: 10` for a subscription the code created
//! at `QoS(1)`: a default, not an observation. The code's own spelling is not
//! visible at this seam; the hooks in `nros-cpp` are where it would be
//! recorded if a census ever needs both.
//!
//! # Reads and receives
//!
//! Every receive path returns "nothing available" and every send succeeds
//! without doing anything. A probe runs a component's declaration path and
//! exits; it never spins, so nothing observes these. They are honest no-ops
//! rather than `unimplemented!()` so a component whose `configure` happens to
//! publish once during setup does not abort the probe.
//!
//! # No `std`
//!
//! A hosted C/C++ image carries this backend (`metadata-mode`), and that
//! image's root is `#![no_std]` now: a dependency that linked libstd would put
//! libstd's `#[panic_handler]` beside `nros-c`'s (rustc E0152). Nothing here
//! ever needed it; the tests do, and link it.

#![cfg_attr(not(test), no_std)]

use nros_metadata::node_metadata::EntityKind;
use nros_rmw::{
    ClientTrait, Publisher, Rmw, RmwConfig, ServiceInfo, ServiceRequest, ServiceTrait, Session,
    Subscription, TopicInfo, TransportError,
};

/// The backend factory. Registered under the name `metadata`.
#[derive(Debug, Default)]
pub struct MetadataRmw;

/// A session that transports nothing.
#[derive(Debug, Default)]
pub struct MetadataSession;

/// Entity handles carry one thing: the recorder row their creation wrote.
/// Nothing is ever sent or received through them. The row is what the C
/// vtable's `*_mark_runtime_created` slots, called with the handle right after
/// the create, mark as the runtime's own -- by row, never by name.
#[derive(Debug, Default)]
pub struct MetadataPublisher {
    row: Option<RowSlot>,
}
#[derive(Debug, Default)]
pub struct MetadataSubscription {
    row: Option<RowSlot>,
}
#[derive(Debug, Default)]
pub struct MetadataService {
    row: Option<RowSlot>,
}
#[derive(Debug, Default)]
pub struct MetadataClient {
    row: Option<RowSlot>,
}

type RowSlot = nros_metadata::metadata_mode::RecordedRow;

/// Mark the row a handle's creation wrote, or say why not.
fn mark(row: Option<RowSlot>) -> Result<(), TransportError> {
    match row {
        Some(slot) if nros_metadata::metadata_mode::mark_runtime_created(slot) => Ok(()),
        _ => Err(TransportError::InvalidArgument),
    }
}

impl Rmw for MetadataRmw {
    type Session = MetadataSession;
    type Error = TransportError;

    fn open(self, _config: &RmwConfig<'_>) -> Result<Self::Session, Self::Error> {
        // No node is opened here. The session's config names ONE node, but a
        // component may declare several, and the ABI's `nros_cpp_node_create*`
        // hook is what opens each — see `nros_metadata::metadata_mode::begin_node`.
        //
        // #5778 -- but the observers are armed here, not only when the first
        // node opens: a timer or guard condition is reported by the executor
        // primitive that writes its slot, and C may create a timer before any
        // node (`rclc_timer_init_default` takes no node). Every executor over
        // this backend opens this session before it has a slot, so nothing
        // it registers is missed.
        nros_metadata::metadata_mode::listen_for_registrations();
        Ok(MetadataSession)
    }
}

/// Record or fail loudly.
///
/// `name` is the spelling the code WROTE when the caller stated one
/// (`TopicInfo::source_name`), and the resolved name otherwise. The sidecar
/// classifies a name as relative, private or absolute from its spelling, so the
/// resolved `/ns/chatter` of a relative `chatter` would be filed as absolute,
/// and a consumer that re-resolves it against a remap or namespace would get it
/// wrong.
///
/// A refused record means the recorder is full or no node is open, and either
/// way the sidecar would under-count. Under-counting is the failure this
/// mechanism exists to prevent (issue 0257: an executor sized too small dies at
/// boot), so it must never be swallowed — the probe reports it as an entity
/// creation failure, which the driver surfaces.
fn record(
    kind: EntityKind,
    name: &str,
    type_name: &str,
    qos: nros_rmw::QoSProfile,
    owner: Option<&str>,
    runtime_created: bool,
) -> Result<RowSlot, TransportError> {
    // Issue 2518 -- the seam names the node the entity is created on (it is
    // what the other backends key liveliness on), so the census files it
    // there rather than on the node opened last.
    let rec = nros_metadata::metadata_mode::EntityRecord {
        qos: Some(qos),
        owner,
        // Who created it: the runtime for its own use, or the application.
        // A census checks only the application's against a contract.
        runtime_created,
        ..nros_metadata::metadata_mode::EntityRecord::new(kind, name, type_name)
    };
    nros_metadata::metadata_mode::record_row(rec).ok_or(TransportError::PublisherCreationFailed)
}

/// The name an endpoint is recorded under: the spelling the code wrote when
/// the caller stated one, else the topic the code declared. A subscription the
/// runtime moved onto its E2E companion topic is handed the companion topic as
/// [`TopicInfo::name`]; it is recorded under the original one
/// ([`TopicInfo::companion_of`]), which is what its contract names.
fn declared_name<'a>(topic: &TopicInfo<'a>) -> &'a str {
    topic
        .source_name
        .or(topic.companion_of.map(|(name, _)| name))
        .unwrap_or(topic.name)
}

/// The type an endpoint is recorded with: the one the code declared, not the
/// companion message a companion subscription is carried as.
fn declared_type<'a>(topic: &TopicInfo<'a>) -> &'a str {
    topic
        .companion_of
        .map_or(topic.type_name, |(_, type_name)| type_name)
}

impl Session for MetadataSession {
    type Error = TransportError;
    type PublisherHandle = MetadataPublisher;
    type SubscriptionHandle = MetadataSubscription;
    type ServiceHandle = MetadataService;
    type ClientHandle = MetadataClient;

    /// nros-qos-exempt: this session carries no traffic, so no policy can be
    /// honoured OR violated — it exists to RECORD which entities an image
    /// declares (`nros_metadata::metadata_mode`) and never opens a transport.
    ///
    /// phase-428 W9 — it inherited the trait's old `CORE` default, which was
    /// the wrong answer in both directions: it claimed four policies it does
    /// not implement, and the new empty default would refuse every entity the
    /// recorder exists to see, turning a build-time inventory into a build-time
    /// failure. Accepting everything is right HERE and nowhere else, because
    /// admitting a profile costs a peer nothing when there is no peer.
    fn supported_qos_policies(&self) -> nros_rmw::QoSPolicyMask {
        nros_rmw::QoSPolicyMask(u32::MAX)
    }

    fn create_publisher(
        &mut self,
        topic: &TopicInfo<'_>,
        qos: nros_rmw::QoSProfile,
    ) -> Result<Self::PublisherHandle, Self::Error> {
        let row = record(
            EntityKind::Publisher,
            declared_name(topic),
            declared_type(topic),
            qos,
            topic.node_name,
            topic.runtime_created,
        )?;
        Ok(MetadataPublisher { row: Some(row) })
    }

    fn create_subscription(
        &mut self,
        topic: &TopicInfo<'_>,
        qos: nros_rmw::QoSProfile,
    ) -> Result<Self::SubscriptionHandle, Self::Error> {
        let row = record(
            EntityKind::Subscription,
            declared_name(topic),
            declared_type(topic),
            qos,
            topic.node_name,
            topic.runtime_created,
        )?;
        Ok(MetadataSubscription { row: Some(row) })
    }

    fn create_service(
        &mut self,
        service: &ServiceInfo<'_>,
        qos: nros_rmw::QoSProfile,
    ) -> Result<Self::ServiceHandle, Self::Error> {
        let row = record(
            EntityKind::ServiceServer,
            service.source_name.unwrap_or(service.name),
            service.type_name,
            qos,
            service.node_name,
            service.runtime_created,
        )?;
        Ok(MetadataService { row: Some(row) })
    }

    fn create_client(
        &mut self,
        service: &ServiceInfo<'_>,
        qos: nros_rmw::QoSProfile,
    ) -> Result<Self::ClientHandle, Self::Error> {
        let row = record(
            EntityKind::ServiceClient,
            service.source_name.unwrap_or(service.name),
            service.type_name,
            qos,
            service.node_name,
            service.runtime_created,
        )?;
        Ok(MetadataClient { row: Some(row) })
    }

    fn close(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }

    // Reached through the C vtable: the cffi session calls the slot with the
    // handle right after the create that produced it, for the runtime's own
    // entities only. A session reached directly reads `runtime_created` off
    // the info at creation instead.
    fn mark_publisher_runtime_created(
        &self,
        publisher: &MetadataPublisher,
    ) -> Result<(), Self::Error> {
        mark(publisher.row)
    }

    fn mark_subscription_runtime_created(
        &self,
        subscription: &MetadataSubscription,
    ) -> Result<(), Self::Error> {
        mark(subscription.row)
    }

    fn mark_service_runtime_created(&self, service: &MetadataService) -> Result<(), Self::Error> {
        mark(service.row)
    }

    fn mark_client_runtime_created(&self, client: &MetadataClient) -> Result<(), Self::Error> {
        mark(client.row)
    }

    fn drive_io(&mut self, _timeout_ms: i32) -> Result<(), Self::Error> {
        Ok(())
    }

    /// phase-521 W6 (RFC-0113 D5) — the recorder has no transport, so nothing
    /// ever arrives and there is nothing to call a wake callback for: every
    /// arrival it will ever have has been notified. `Notify` is the honest
    /// form, and it lets the probe's runtime open; a session stating none is
    /// refused at open.
    fn readiness_source(&self) -> nros_rmw::ReadinessSource {
        nros_rmw::ReadinessSource::Notify
    }
}

impl Publisher for MetadataPublisher {
    type Error = TransportError;

    fn publish_raw(&self, _data: &[u8]) -> Result<(), Self::Error> {
        Ok(())
    }

    fn buffer_error(&self) -> Self::Error {
        TransportError::BufferTooSmall
    }

    fn serialization_error(&self) -> Self::Error {
        TransportError::SerializationError
    }
}

impl Subscription for MetadataSubscription {
    type Error = TransportError;

    fn take_serialized(&mut self, _buf: &mut [u8]) -> Result<Option<usize>, Self::Error> {
        Ok(None)
    }

    fn deserialization_error(&self) -> Self::Error {
        TransportError::DeserializationError
    }
}

impl ServiceTrait for MetadataService {
    type Error = TransportError;

    fn take_request<'a>(
        &mut self,
        _buf: &'a mut [u8],
    ) -> Result<Option<ServiceRequest<'a>>, Self::Error> {
        Ok(None)
    }

    fn send_response(&mut self, _sequence_number: i64, _data: &[u8]) -> Result<(), Self::Error> {
        Ok(())
    }
}

impl ClientTrait for MetadataClient {
    type Error = TransportError;

    /// issue 0778 — the trait now hands the caller the request id it just
    /// issued, so a client can match a reply to its own call. This backend
    /// never delivers anything (it exists so a metadata probe can OPEN a
    /// session without a transport), so the id is a constant: there is no
    /// second outstanding request for it to be confused with.
    fn send_request_raw(&mut self, _request: &[u8]) -> Result<i64, Self::Error> {
        Ok(0)
    }

    fn take_response_raw(
        &mut self,
        _reply_buf: &mut [u8],
    ) -> Result<Option<(usize, i64)>, Self::Error> {
        Ok(None)
    }
}

/// Install this backend into the cffi registry under the name `metadata`.
///
/// Registered by NAME, not as the default: a probe binary may well link a real
/// backend too (the component's own dependencies pull one in), and selecting
/// between them is what `$NROS_RMW` is for. Registering as default would make
/// the choice ambiguous and the executor would refuse to open at all.
#[unsafe(no_mangle)]
pub extern "C" fn nros_rmw_metadata_register() -> nros_rmw_cffi::NrosRmwRet {
    unsafe {
        nros_rmw_cffi::RustBackendAdapter::<MetadataRmw>::register_named(c"metadata".as_ptr())
    }
}

/// The slots of the registry [`nros_rmw_metadata_register`] registers into,
/// and how many of them the image DECLARED for its own backends. Linking
/// this crate reserves one slot beyond the declaration (`nros-rmw-cffi`'s
/// `recorder-slot`), so the two differ by exactly one; a caller that cannot
/// depend on `nros-rmw-cffi` reads them here.
pub const REGISTRY_SLOTS: usize = nros_rmw_cffi::MAX_BACKENDS;

/// See [`REGISTRY_SLOTS`].
pub const DECLARED_BACKENDS: usize = nros_rmw_cffi::DECLARED_BACKENDS;

/// See [`REGISTRY_SLOTS`].
pub const RECORDER_SLOT: bool = nros_rmw_cffi::RECORDER_SLOT;

// issue 1530 — there is deliberately NO `nros_rmw_register_backend!` here.
//
// This crate carried one, on the argument that "the probe is a host binary, so
// the `.init_array` ctor fires before `main` and the backend is present without
// the probe naming it". Both halves of that were wrong in the same direction.
//
// It was never SUFFICIENT: being an optional dep is not enough to reach the
// image, so rustc's staticlib DCE dropped the `#[no_mangle]` export and the
// ctor could not fire for code that was not there. `rmw_backend.rs` says so at
// its own explicit call ("the `.init_array` ctor cannot fire for code that is
// not in the image", phase-313), and every consumer registers by hand for that
// reason: `nros-cpp`'s `rmw_backend.rs`, `metadata_hooks.rs`, the census funnel
// in `lib.rs`, and the generated entry TU (`entry.cpp.jinja`).
//
// And it was HARMFUL wherever it did reach an image. `metadata-mode` is on for
// the NATIVE C++ umbrella by design (phase-463 W2 — the census binary IS the
// boot binary), so the ctor put a SECOND name in the registry of every native
// C and C++ image. Since issue 1050 a nameless open with more than one
// registered backend is `Ambiguous`, i.e. a hard refusal — which is exactly
// what the doc comment on `nros_rmw_metadata_register` above predicts, and it
// is what took every native C example's `rclc_support_init` to
// `RCL_RET_INVALID_ARGUMENT` for eighteen days.
//
// The one consumer that wants this backend SELECTED registers it and then names
// it (`census_select_backend` sets `$NROS_RMW=metadata`), which is the whole
// ladder rather than a ctor racing it.

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// The recorder is process-global by design (see `nros_metadata::metadata_mode`), so
    /// tests touching it cannot run concurrently under cargo's thread-per-test
    /// harness.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    /// The backend records through the shared recorder and nothing else — the
    /// entities land in `nros_metadata::metadata_mode`, not in any local state here.
    #[test]
    fn session_creates_record_entities() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        nros_metadata::metadata_mode::reset();
        assert!(nros_metadata::metadata_mode::begin_node(
            "cpp_talker",
            "/",
            0
        ));

        let mut session = MetadataRmw.open(&RmwConfig::default()).expect("open");
        let topic = TopicInfo::new("/chatter", "std_msgs/msg/Int32", "");
        session
            .create_publisher(&topic, Default::default())
            .expect("pub");
        session
            .create_subscription(&topic, Default::default())
            .expect("sub");
        let service = ServiceInfo::new("/add", "example_interfaces/srv/AddTwoInts", "");
        session
            .create_service(&service, Default::default())
            .expect("srv");
        session
            .create_client(&service, Default::default())
            .expect("cli");

        assert_eq!(nros_metadata::metadata_mode::entity_count(), 4);
        nros_metadata::metadata_mode::reset();
    }

    /// phase-463 W1 -- the QoS the session is handed is the QoS the sidecar
    /// carries, on every endpoint kind. This backend used to drop it, which is
    /// how the island's sidecars said `depth: 10` for a `QoS(1)` subscription.
    #[test]
    fn the_qos_received_is_the_qos_recorded() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        nros_metadata::metadata_mode::reset();
        assert!(nros_metadata::metadata_mode::begin_node(
            "cpp_talker",
            "/",
            0
        ));

        let mut session = MetadataRmw.open(&RmwConfig::default()).expect("open");
        let depth_one = nros_rmw::QoSProfile {
            depth: 1,
            reliability: nros_rmw::QoSReliabilityPolicy::BestEffort,
            ..nros_rmw::QoSProfile::default()
        };
        let topic = TopicInfo::new(
            "/control/command/control_cmd",
            "autoware_control_msgs/msg/Control",
            "",
        );
        session.create_subscription(&topic, depth_one).expect("sub");
        let service = ServiceInfo::new("/operate", "tier4_system_msgs/srv/OperateMrm", "");
        session.create_service(&service, depth_one).expect("srv");

        let export = nros_metadata::node_metadata::SourceMetadataExport::new("pkg", "cpp_talker")
            .language("cpp");
        let json = nros_metadata::metadata_mode::to_json(&export).expect("serialize");
        for array in ["\"subscribers\":", "\"services\":"] {
            let rows = &json[json.find(array).expect("array present")..];
            let rows = &rows[..rows.find(']').unwrap()];
            assert!(
                rows.contains("\"depth\":1") && rows.contains("\"reliability\":\"best_effort\""),
                "{array} must carry the profile the session was handed, got {rows}"
            );
            assert!(
                !rows.contains("\"depth\":10"),
                "a default is not an observation: {rows}"
            );
        }
        nros_metadata::metadata_mode::reset();
    }

    /// The staging slot this backend's spelling crosses the vtable through.
    /// Lives here because this crate is what turns the slot on
    /// (`nros-rmw-cffi/recorder-slot`); without it staging is a no-op.
    #[test]
    fn a_staged_name_answers_for_its_resolved_name_and_its_action_endpoints() {
        use nros_rmw_cffi::written_name::{LOOKUP_LEN, WrittenNameScope, lookup};
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut buf = [0u8; LOOKUP_LEN];
        assert_eq!(lookup("/ns/chatter", &mut buf), None, "nothing staged");
        {
            let _scope = WrittenNameScope::enter("chatter", "/ns/chatter");
            assert_eq!(lookup("/ns/chatter", &mut buf), Some("chatter"));
            assert_eq!(lookup("/ns/other", &mut buf), None);
            assert_eq!(
                lookup("/ns/chatter/_action/send_goal", &mut buf),
                Some("chatter/_action/send_goal")
            );
            // A second scope while the slot is held stages nothing, and its
            // drop must not clear the first.
            drop(WrittenNameScope::enter("x", "/ns/x"));
            assert_eq!(lookup("/ns/chatter", &mut buf), Some("chatter"));
        }
        assert_eq!(lookup("/ns/chatter", &mut buf), None, "cleared on drop");
    }

    /// The companion pair crosses the vtable through its own slot, keyed by
    /// the companion topic, and a held written-name stage does not block it.
    #[test]
    fn a_staged_companion_pair_answers_for_its_companion_topic_only() {
        use nros_rmw_cffi::written_name::{
            CompanionOfScope, LOOKUP_LEN, WrittenNameScope, companion_of,
        };
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (mut name, mut ty) = ([0u8; LOOKUP_LEN], [0u8; LOOKUP_LEN]);
        let wire = "/si/e2e/ns/scan";
        assert_eq!(
            companion_of(wire, &mut name, &mut ty),
            None,
            "nothing staged"
        );
        {
            let _binding = WrittenNameScope::enter("scan", "/ns/scan");
            let _pair = CompanionOfScope::enter(wire, Some(("/ns/scan", "sensor_msgs/msg/Scan")));
            assert_eq!(
                companion_of(wire, &mut name, &mut ty),
                Some(("/ns/scan", "sensor_msgs/msg/Scan"))
            );
            assert_eq!(companion_of("/si/e2e/ns/other", &mut name, &mut ty), None);
            drop(CompanionOfScope::enter("/si/e2e/x", Some(("/x", "t"))));
            assert_eq!(
                companion_of(wire, &mut name, &mut ty),
                Some(("/ns/scan", "sensor_msgs/msg/Scan")),
                "a second stage while held stages nothing and clears nothing"
            );
        }
        assert_eq!(
            companion_of(wire, &mut name, &mut ty),
            None,
            "cleared on drop"
        );
        drop(CompanionOfScope::enter(wire, None));
        assert_eq!(
            companion_of(wire, &mut name, &mut ty),
            None,
            "None stages nothing"
        );
    }

    /// A subscription handed the companion pair records the pair the code
    /// declared: the written spelling when one is stated, else the declared
    /// topic, and always the declared type.
    #[test]
    fn a_companion_subscription_records_its_declared_topic_and_type() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        nros_metadata::metadata_mode::reset();
        assert!(nros_metadata::metadata_mode::begin_node(
            "listener", "/ns", 0
        ));

        let mut session = MetadataRmw.open(&RmwConfig::default()).expect("open");
        let companion = |wire| {
            TopicInfo::new(wire, "std_msgs::msg::dds_::UInt8MultiArray_", "")
                .with_companion_data_id(0x0101)
        };
        let declared = companion("/si/e2e/ns/scan")
            .with_companion_of("/ns/scan", "sensor_msgs::msg::dds_::LaserScan_");
        session
            .create_subscription(&declared, Default::default())
            .expect("sub");
        let written = companion("/si/e2e/ns/odom")
            .with_companion_of("/ns/odom", "nav_msgs::msg::dds_::Odometry_")
            .with_source_name("odom");
        session
            .create_subscription(&written, Default::default())
            .expect("sub");

        let export = nros_metadata::node_metadata::SourceMetadataExport::new("pkg", "listener")
            .language("rust");
        let json = nros_metadata::metadata_mode::to_json(&export).expect("serialize");
        nros_metadata::metadata_mode::reset();
        for needle in [
            "\"unresolved_topic\":{\"value\":\"/ns/scan\",\"kind\":\"absolute\"}",
            "\"interface\":{\"package\":\"sensor_msgs\",\"name\":\"msg/LaserScan\"",
            "\"unresolved_topic\":{\"value\":\"odom\",\"kind\":\"relative\"}",
            "\"interface\":{\"package\":\"nav_msgs\",\"name\":\"msg/Odometry\"",
        ] {
            assert!(json.contains(needle), "{needle} missing: {json}");
        }
        assert!(
            !json.contains("/si/e2e") && !json.contains("UInt8MultiArray"),
            "no companion pair is recorded: {json}"
        );
    }

    /// The C and C++ road: the binding stages the written spelling under the
    /// ORIGINAL resolved topic, and the info the session hands the vtable
    /// states no `source_name`. Through the adapter, the row still carries the
    /// written spelling, found under the declared topic, with the declared type.
    #[test]
    fn a_companion_subscription_through_the_adapter_keeps_the_binding_spelling() {
        use nros_rmw_cffi::written_name::{CompanionOfScope, WrittenNameScope};
        const DECLARED: &str = "sensor_msgs::msg::dds_::LaserScan_";
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = nros_rmw_metadata_register();
        nros_metadata::metadata_mode::reset();
        assert!(nros_metadata::metadata_mode::begin_node(
            "listener", "/ns", 0
        ));

        let mut session =
            nros_rmw_cffi::CffiSession::open_named("metadata", "", 0, 0, "listener", "/ns")
                .expect("the metadata backend opens through the vtable");
        let topic = TopicInfo::new(
            "/si/e2e/ns/scan",
            "std_msgs::msg::dds_::UInt8MultiArray_",
            "",
        )
        .with_node_name("listener")
        .with_namespace("/ns")
        .with_companion_data_id(0x0101)
        .with_companion_of("/ns/scan", DECLARED);
        assert_eq!(topic.source_name, None, "the C road states no spelling");
        {
            let _binding = WrittenNameScope::enter("scan", "/ns/scan");
            let _pair = CompanionOfScope::enter("/si/e2e/ns/scan", Some(("/ns/scan", DECLARED)));
            let _sub = session
                .create_subscription(&topic, Default::default())
                .expect("sub");
        }

        let export = nros_metadata::node_metadata::SourceMetadataExport::new("pkg", "listener")
            .language("c");
        let json = nros_metadata::metadata_mode::to_json(&export).expect("serialize");
        nros_metadata::metadata_mode::reset();
        for needle in [
            "\"unresolved_topic\":{\"value\":\"scan\",\"kind\":\"relative\"}",
            "\"interface\":{\"package\":\"sensor_msgs\",\"name\":\"msg/LaserScan\"",
        ] {
            assert!(json.contains(needle), "{needle} missing: {json}");
        }
        assert!(
            !json.contains("/si/e2e") && !json.contains("UInt8MultiArray"),
            "no companion pair is recorded: {json}"
        );
    }

    /// The name the caller says the code WROTE is the one recorded, so the
    /// sidecar classifies it by that spelling; with none stated, the name the
    /// session was handed is recorded, as it always was.
    #[test]
    fn the_written_name_is_recorded_when_one_is_stated() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        nros_metadata::metadata_mode::reset();
        assert!(nros_metadata::metadata_mode::begin_node("talker", "/ns", 0));

        let mut session = MetadataRmw.open(&RmwConfig::default()).expect("open");
        let written =
            TopicInfo::new("/ns/chatter", "std_msgs/msg/Int32", "").with_source_name("chatter");
        session
            .create_publisher(&written, Default::default())
            .expect("pub");
        let private = ServiceInfo::new("/ns/talker/reset", "std_srvs/srv/Empty", "")
            .with_source_name("~/reset");
        session
            .create_service(&private, Default::default())
            .expect("srv");
        let unstated = TopicInfo::new("/ns/heard", "std_msgs/msg/Int32", "");
        session
            .create_subscription(&unstated, Default::default())
            .expect("sub");

        let export =
            nros_metadata::node_metadata::SourceMetadataExport::new("pkg", "talker").language("c");
        let json = nros_metadata::metadata_mode::to_json(&export).expect("serialize");
        nros_metadata::metadata_mode::reset();
        for needle in [
            "\"unresolved_topic\":{\"value\":\"chatter\",\"kind\":\"relative\"}",
            "\"unresolved_name\":{\"value\":\"~/reset\",\"kind\":\"private\"}",
            "\"unresolved_topic\":{\"value\":\"/ns/heard\",\"kind\":\"absolute\"}",
        ] {
            assert!(json.contains(needle), "{needle} missing: {json}");
        }
    }

    /// Recording into no open node must FAIL the create, not silently drop the
    /// entity — a dropped entity is an under-sized executor at boot.
    #[test]
    fn creating_without_an_open_node_fails_loudly() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        nros_metadata::metadata_mode::reset();
        let mut session = MetadataRmw.open(&RmwConfig::default()).expect("open");
        let topic = TopicInfo::new("/chatter", "std_msgs/msg/Int32", "");
        assert!(
            session
                .create_publisher(&topic, Default::default())
                .is_err()
        );
        nros_metadata::metadata_mode::reset();
    }
}
