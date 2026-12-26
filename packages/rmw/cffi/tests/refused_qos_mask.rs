//! A Rust backend's refused QoS policies reach the caller through the C
//! vtable, whose one code (`NROS_RMW_RET_INCOMPATIBLE_QOS`) has no room for
//! them.
// GitHub #7833.
//!
//! Its own binary: the backend registry is a fixed table per process, and the
//! adapter smoke test already fills it.

#![cfg(feature = "alloc")]

mod common;

use nros_rmw::{
    ClientTrait, Publisher, QoSPolicyMask, QoSProfile, Rmw, RmwConfig, ServiceInfo, ServiceRequest,
    ServiceTrait, Session, Subscription, TopicInfo, TransportError,
};
use nros_rmw_cffi::{CffiRmw, NROS_RMW_RET_OK, RustBackendAdapter};

/// Handles no test reaches: every create is refused.
struct NoopPublisher;
struct NoopSubscriber;
struct NoopServer;
struct NoopClient;

impl Publisher for NoopPublisher {
    type Error = TransportError;
    fn publish_raw(&self, _data: &[u8]) -> Result<(), Self::Error> {
        unreachable!("every create is refused")
    }
    fn buffer_error(&self) -> Self::Error {
        TransportError::BufferTooSmall
    }
    fn serialization_error(&self) -> Self::Error {
        TransportError::SerializationError
    }
}
impl Subscription for NoopSubscriber {
    type Error = TransportError;
    fn take_serialized(&mut self, _buf: &mut [u8]) -> Result<Option<usize>, Self::Error> {
        unreachable!("every create is refused")
    }
    fn deserialization_error(&self) -> Self::Error {
        TransportError::DeserializationError
    }
}
impl ServiceTrait for NoopServer {
    type Error = TransportError;
    fn has_request(&self) -> bool {
        false
    }
    fn take_request<'a>(
        &mut self,
        _buf: &'a mut [u8],
    ) -> Result<Option<ServiceRequest<'a>>, Self::Error> {
        unreachable!("every create is refused")
    }
    fn send_response(&mut self, _sequence_number: i64, _data: &[u8]) -> Result<(), Self::Error> {
        unreachable!("every create is refused")
    }
}
impl ClientTrait for NoopClient {
    type Error = TransportError;
    fn send_request_raw(&mut self, _data: &[u8]) -> Result<i64, Self::Error> {
        unreachable!("every create is refused")
    }
    fn take_response_raw(&mut self, _buf: &mut [u8]) -> Result<Option<(usize, i64)>, Self::Error> {
        unreachable!("every create is refused")
    }
}

/// A backend that refuses every entity, each kind for a different policy, so
/// a mask routed to the wrong caller reads as the wrong policy.
#[derive(Default)]
struct RefusingRmw;
struct RefusingSession;

impl Rmw for RefusingRmw {
    type Session = RefusingSession;
    type Error = TransportError;
    fn open(self, _config: &RmwConfig) -> Result<Self::Session, Self::Error> {
        Ok(RefusingSession)
    }
}

impl Session for RefusingSession {
    type Error = TransportError;
    type PublisherHandle = NoopPublisher;
    type SubscriptionHandle = NoopSubscriber;
    type ServiceHandle = NoopServer;
    type ClientHandle = NoopClient;

    fn create_publisher(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::PublisherHandle, Self::Error> {
        Err(TransportError::IncompatibleQos(QoSPolicyMask::DEPTH))
    }
    fn create_subscription(
        &mut self,
        _topic: &TopicInfo,
        _qos: QoSProfile,
    ) -> Result<Self::SubscriptionHandle, Self::Error> {
        Err(TransportError::IncompatibleQos(QoSPolicyMask::RELIABILITY))
    }
    fn create_service(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ServiceHandle, Self::Error> {
        Err(TransportError::IncompatibleQos(
            QoSPolicyMask::DURABILITY_TRANSIENT_LOCAL,
        ))
    }
    fn create_client(
        &mut self,
        _service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<Self::ClientHandle, Self::Error> {
        Err(TransportError::IncompatibleQos(
            QoSPolicyMask::DURABILITY_VOLATILE,
        ))
    }
    fn close(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn drive_io(&mut self, _timeout_ms: i32) -> Result<(), Self::Error> {
        Ok(())
    }
    fn readiness_source(&self) -> nros_rmw::ReadinessSource {
        nros_rmw::ReadinessSource::Notify
    }
    fn supported_qos_policies(&self) -> QoSPolicyMask {
        QoSPolicyMask::CORE
    }
}

#[test]
fn a_rust_backends_refused_policies_reach_the_caller_through_the_vtable() {
    let _serial = common::serial();
    // SAFETY: NUL-terminated literal; registration is idempotent.
    let rc = unsafe { RustBackendAdapter::<RefusingRmw>::register_named(c"refusing".as_ptr()) };
    assert_eq!(rc, NROS_RMW_RET_OK, "register_named");
    let config = RmwConfig {
        locator: "",
        mode: nros_rmw::SessionMode::Client,
        domain_id: 0,
        node_name: "probe",
        namespace: "",
        properties: &[],
    };
    let mut session = CffiRmw::open_with_rmw("refusing", &config).expect("open_with_rmw");
    let topic = TopicInfo::new("/t", "std_msgs::msg::dds_::Int32_", "");
    let service = ServiceInfo::new("/s", "example_interfaces::srv::dds_::AddTwoInts_", "");
    let qos = QoSProfile::default();
    let want = |what: &str, got: Option<TransportError>, mask: QoSPolicyMask| match got {
        Some(TransportError::IncompatibleQos(m)) => {
            assert_eq!(m, mask, "{what}: the refused policy must cross the vtable")
        }
        other => panic!("{what}: expected IncompatibleQos({mask:?}), got {other:?}"),
    };
    want(
        "publisher",
        session.create_publisher(&topic, qos).err(),
        QoSPolicyMask::DEPTH,
    );
    want(
        "subscription",
        session.create_subscription(&topic, qos).err(),
        QoSPolicyMask::RELIABILITY,
    );
    want(
        "service",
        session.create_service(&service, qos).err(),
        QoSPolicyMask::DURABILITY_TRANSIENT_LOCAL,
    );
    want(
        "client",
        session.create_client(&service, qos).err(),
        QoSPolicyMask::DURABILITY_VOLATILE,
    );
    let _ = Session::close(&mut session);
}
