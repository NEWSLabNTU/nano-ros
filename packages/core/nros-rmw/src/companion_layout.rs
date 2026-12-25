//! The byte layout and type identity of an E2E companion message, without the
//! code that reads or writes one.
//!
//! The runtime ([`crate::companion`], behind `safety-e2e`) and the build's
//! sizing both need these numbers: the build to reserve the receive block a
//! companion subscription asks for at run time. A host tool builds this crate
//! without `safety-e2e`, so the layout lives here, ungated, and `companion`
//! re-exports it: one definition for both.
// GitHub #7556.

/// Bytes of the header before the payload.
pub const HEADER_LEN: usize = 19;

/// Bytes of `std_msgs/msg/UInt8MultiArray` CDR before its `data` bytes, for
/// the empty layout a companion publisher sends: the encapsulation header,
/// `layout.dim` (a sequence of length 0), `layout.data_offset` and the length
/// of `data`.
pub const UINT8_MULTI_ARRAY_PREFIX: usize = 16;

/// What a companion frame adds to the message it carries: the
/// `UInt8MultiArray` wrapper and the frame header. A companion subscription
/// receives `bound + RECEIVE_OVERHEAD_BYTES` bytes for a message of at most
/// `bound`, and the build sizes its receive storage with the same number.
pub const RECEIVE_OVERHEAD_BYTES: usize = UINT8_MULTI_ARRAY_PREFIX + HEADER_LEN;

/// The message type every companion topic carries, as a stock ROS 2 peer
/// names it: `std_msgs/msg/UInt8MultiArray`.
pub const TYPE_NAME: &str = "std_msgs::msg::dds_::UInt8MultiArray_";

/// [`TYPE_NAME`]'s REP-2011 type hash, as an Iron or later peer states it in
/// its key expressions and graph tokens. A Humble peer states no hash.
///
/// The runtime carries no generated `std_msgs`, so a backend that keys on the
/// hash takes it from here for the edition it is built for.
// GitHub #7350. Pinned to the committed Jazzy edition snapshot by
// `tests/companion_type_hash.rs`, and the same snapshot row to the hash
// computed from the `.msg` definitions by rosidl-resolve's
// `uint8_multi_array_matches_jazzy_snapshot`.
pub const TYPE_HASH_RIHS01: &str =
    "RIHS01_5687e861b8d307a5e48b7515467ae7a5fc2daf805bd0ce6d8e9e604bade9f385";
