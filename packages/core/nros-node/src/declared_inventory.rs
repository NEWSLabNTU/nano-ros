//! The endpoint INVENTORY this image's contract declares, per node instance.
//!
//! Each row is one endpoint a node declares: its node, kind, type and
//! RESOLVED topic, when it is created (`init`, before the executor's first
//! spin, or `deferred`, later), how many of it exist (`count`), the choice
//! group it belongs to (at most `select` members of a group are created),
//! and the QoS the contract declares for it -- depth, reliability and
//! durability, and also deadline, liveliness and lifespan.
//!
//! `nros-node/build.rs` renders the table from the sizing descriptor's
//! `[[inventory]]` rows. It is `&'static` data, so it costs nothing in an
//! image that never reads it, and an image without a contract carries an
//! empty table and `complete() == false`.
//!
//! [`complete()`](fn@crate::declared_inventory::complete) is `true` ONLY when the descriptor
//! states an inventory. A table that is not complete says nothing about which endpoints may exist,
//! so a reader must not treat a registration missing from it as undeclared.
//!
//! Nothing at run time reads this yet: the registrations are still checked
//! by [`crate::declared_qos`] alone.

use nros_rmw::{QoSDurabilityPolicy, QoSHistoryPolicy, QoSLivelinessPolicy, QoSReliabilityPolicy};

/// The kind of endpoint an inventory row declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventoryKind {
    Publisher,
    Subscription,
    ServiceServer,
    ServiceClient,
    ActionServer,
    ActionClient,
}

/// When a declared endpoint is created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Created {
    /// Before the executor's first spin: exactly `count` of them exist once
    /// the first spin starts.
    Init,
    /// Later, for example inside a callback: at most `count` of them.
    Deferred,
}

/// Who declared an inventory row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntrySource {
    /// The image's contract.
    Contract,
}

/// The choice group a row is a member of: at most `select` of the node's
/// members of `group` are created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OneOf {
    pub group: &'static str,
    pub select: u32,
}

/// One endpoint a node instance's contract declares.
///
/// Every QoS column is `None` where the contract stated nothing for it.
/// Durations are microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InventoryEntry {
    /// The node instance's fully qualified name, `/ns/name`.
    pub node: &'static str,
    pub kind: InventoryKind,
    /// The ROS type spelling, `pkg/msg/Name`.
    pub type_name: &'static str,
    /// The same type in the DDS spelling, `pkg::msg::dds_::Name_`, which is
    /// what a generated message class may carry instead.
    pub type_name_dds: &'static str,
    /// The resolved topic, service or action name.
    pub topic: &'static str,
    pub created: Created,
    /// The most instances the node creates; exactly this many for
    /// [`Created::Init`].
    pub count: u32,
    pub source: EntrySource,
    pub one_of: Option<OneOf>,
    pub history: Option<QoSHistoryPolicy>,
    pub depth: Option<u32>,
    pub reliability: Option<QoSReliabilityPolicy>,
    pub durability: Option<QoSDurabilityPolicy>,
    pub deadline_us: Option<u64>,
    pub liveliness: Option<QoSLivelinessPolicy>,
    pub liveliness_lease_us: Option<u64>,
    pub lifespan_us: Option<u64>,
}

include!(concat!(env!("OUT_DIR"), "/nros_declared_inventory.rs"));

/// Does this image state a complete endpoint inventory?
///
/// `true` only when its sizing descriptor carries an `[[inventory]]` table.
/// A subscription-depth table delivered by any other road never sets it.
pub const fn complete() -> bool {
    DECLARED_INVENTORY_COMPLETE
}

/// The declared inventory, when the image states one; `None` otherwise, and
/// then nothing may be concluded from a registration's absence from it.
pub fn declared_inventory() -> Option<&'static [InventoryEntry]> {
    if complete() {
        Some(DECLARED_INVENTORY)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The marker and the table agree on every build: an inventory is
    /// complete exactly when rows were rendered, and the cfg the
    /// declared-image tests hang on says the same thing.
    #[test]
    fn complete_is_exactly_whether_a_table_was_rendered() {
        assert_eq!(complete(), !DECLARED_INVENTORY.is_empty());
        assert_eq!(complete(), cfg!(nros_declared_inventory));
        assert_eq!(declared_inventory().is_some(), complete());
    }

    /// Built against the descriptor fixture
    /// `tests/fixtures/declared-qos-descriptor.toml`, which carries an
    /// `[[inventory]]` table. `just check declared-qos-registration` builds
    /// the crate with it and with the depth-only variable and with neither,
    /// and asserts these tests exist only in the first.
    #[cfg(nros_declared_inventory)]
    mod declared_image {
        use super::*;

        fn row(node: &str, topic: &str) -> &'static InventoryEntry {
            declared_inventory()
                .expect("the cfg says this build rendered a table")
                .iter()
                .find(|r| r.node == node && r.topic == topic)
                .unwrap_or_else(|| panic!("no inventory row for {node} {topic}"))
        }

        #[test]
        fn two_instances_of_one_component_are_two_nodes_with_resolved_topics() {
            let left = row("/left/listener", "/left/chatter");
            let right = row("/right/listener", "/right/chatter");
            for r in [left, right] {
                assert_eq!(r.kind, InventoryKind::Subscription);
                assert_eq!(r.type_name, "std_msgs/msg/Int32");
                assert_eq!(r.type_name_dds, "std_msgs::msg::dds_::Int32_");
                assert_eq!(r.created, Created::Init);
                assert_eq!(r.count, 1);
                assert_eq!(r.source, EntrySource::Contract);
                assert_eq!(r.one_of, None);
            }
        }

        #[test]
        fn every_declared_policy_reaches_the_table() {
            let r = row("/left/listener", "/left/chatter");
            assert_eq!(r.history, Some(QoSHistoryPolicy::KeepLast));
            assert_eq!(r.depth, Some(1));
            assert_eq!(r.reliability, Some(QoSReliabilityPolicy::Reliable));
            assert_eq!(r.durability, Some(QoSDurabilityPolicy::Volatile));
            assert_eq!(r.deadline_us, Some(100_000));
            assert_eq!(r.liveliness, Some(QoSLivelinessPolicy::Automatic));
            assert_eq!(r.liveliness_lease_us, Some(1_000_000));
            assert_eq!(r.lifespan_us, Some(250_500));
            // A policy the descriptor refused, and one it never stated, are
            // both `None`: no value is invented for either.
            let other = row("/right/listener", "/right/chatter");
            assert_eq!(other.deadline_us, None);
            assert_eq!(other.liveliness, None);
        }

        #[test]
        fn a_deferred_choice_group_keeps_its_shape() {
            let raw = row("/left/listener", "/left/image");
            let compressed = row("/left/listener", "/left/image/compressed");
            for r in [raw, compressed] {
                assert_eq!(r.created, Created::Deferred);
                assert_eq!(
                    r.one_of,
                    Some(OneOf {
                        group: "transport",
                        select: 1
                    })
                );
            }
            let client = row("/left/listener", "/left/reset");
            assert_eq!(client.kind, InventoryKind::ServiceClient);
            assert_eq!(client.created, Created::Deferred);
            assert_eq!(client.count, 2);
        }
    }
}
