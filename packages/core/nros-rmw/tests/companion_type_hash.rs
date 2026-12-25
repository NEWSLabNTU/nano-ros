//! The companion type hash the runtime states is the one a Jazzy peer computes.
//!
//! The runtime has no generated `std_msgs`, so the hash is a constant. This
//! pins it to the committed Jazzy edition snapshot, which is regenerated from
//! pinned upstream sources and checked for staleness; rosidl-resolve pins the
//! same snapshot row to the hash computed from the `.msg` definitions.
// GitHub #7350.

use nros_rmw::companion_layout::{TYPE_HASH_RIHS01, TYPE_NAME};

const JAZZY_STD_MSGS: &str =
    include_str!("../../../../docs/reference/editions/jazzy/interfaces/std_msgs/expected.toml");

#[test]
fn companion_type_hash_is_jazzys() {
    let row = format!("[type.\"msg/UInt8MultiArray\"]\nrihs01 = \"{TYPE_HASH_RIHS01}\"\n");
    assert!(
        JAZZY_STD_MSGS.contains(&row),
        "the Jazzy snapshot does not state {TYPE_HASH_RIHS01} for UInt8MultiArray"
    );
}

#[test]
fn companion_type_name_is_uint8_multi_array() {
    assert_eq!(TYPE_NAME, "std_msgs::msg::dds_::UInt8MultiArray_");
}
