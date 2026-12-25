An endpoint can say its far ends are all in this image, and the QoS event
surface has the incompatible-QoS pair.

- `TopicInfo` and `ServiceInfo` carry `locality: Locality { Unknown, Local }`,
  set with `with_locality`. It crosses the C ABI as a `locality` byte:
  - in `rmw_publisher_options_t`, in a byte that was reserved;
  - in `rmw_subscription_options_t`, appended;
  - in the new `rmw_service_options_t` and `rmw_client_options_t`.
- A backend may ignore the mark, and must never read `Unknown`, or a value it
  does not know, as `Local`. Every in-tree backend ignores it for now.
- `EventKind` gains `OfferedIncompatibleQos` and `RequestedIncompatibleQos`
  (`NROS_RMW_EVENT_*_INCOMPATIBLE_QOS`, values 9 and 10). Their payload,
  `QosIncompatibleStatus`, names every policy the last incompatible pair
  disagreed on as `NROS_RMW_QOS_POLICY_*` bits.
- Rust registers for them with `on_incompatible_qos` on a publisher or a
  subscription. No backend generates them yet, so registering is refused as
  for any event the backend does not generate.
