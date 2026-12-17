// nros message type - pure Rust, no_std compatible
// Package: std_msgs
// Message: Header

use nros_core::{Deserialize, RosMessage, Serialize};
use nros_serdes::{CdrReader, CdrWriter, DeserError, SerError};

/// Header message type
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Header {
    pub stamp: nros_builtin_interfaces::msg::Time,
    pub frame_id: heapless::String<256>,
}

impl Serialize for Header {
    fn serialize(&self, writer: &mut CdrWriter) -> Result<(), SerError> {
        // phase-303 W4 (#0267) — DHEADER wrap for XCDR2 appendable structs.
        // No-op under XCDR1 (byte-identical); under XCDR2 delimits this struct.
        let __dh = writer.begin_dheader()?;
        self.stamp.serialize(writer)?;
        writer.write_string(self.frame_id.as_str())?;
        writer.end_dheader(__dh)?;
        Ok(())
    }
}

impl Deserialize for Header {
    fn deserialize(reader: &mut CdrReader) -> Result<Self, DeserError> {
        // phase-303 W4 (#0267) — read the XCDR2 DHEADER (no-op under XCDR1);
        // end_dheader skips any unknown trailing members (forward compat).
        let __dh = reader.begin_dheader()?;
        let __value = Self {
            stamp: Deserialize::deserialize(reader)?,
            frame_id: {
                let s = reader.read_string()?;
                heapless::String::try_from(s).map_err(|_| DeserError::CapacityExceeded)?
            },
        };
        reader.end_dheader(__dh)?;
        Ok(__value)
    }
}

impl RosMessage for Header {
    const TYPE_NAME: &'static str = "std_msgs::msg::dds_::Header_";
    const TYPE_HASH: &'static str = "TypeHashNotSupported";
    // RFC-0052 W3a — Header/Time-leading type: `stamp.sec` at CDR byte
    // 4 (raw-buffer peek for on-target max_latency monitors).
    const STAMP_OFFSET: Option<usize> = Some(4);
    // Issue 1179 -- the type's bound on `RosMessage`, the one trait every
    // backend's registration can read. Computed from the schema below, not
    // copied, so it cannot drift from it.
    const MAX_SERIALIZED_BOUND: Option<usize> = ::nros_serdes::size::max_serialized_bound::<Self>();
}

// ── nros_serdes::Message — runtime field schema ─────────────────────────────
// Consumed by RMW backends that build wire-type descriptors at runtime
// (Cyclone DDS dynamic types, …) without per-RMW codegen at compile time.

#[allow(non_upper_case_globals)]
pub const NESTED_STAMP: ::nros_serdes::NestedType = ::nros_serdes::NestedType {
    type_name: <nros_builtin_interfaces::msg::Time as ::nros_serdes::Message>::TYPE_NAME,
    fields: <nros_builtin_interfaces::msg::Time as ::nros_serdes::Message>::FIELDS,
};
impl ::nros_serdes::Message for Header {
    const TYPE_NAME: &'static str = "std_msgs/msg/Header";
    const FIELDS: &'static [::nros_serdes::Field] = &[
        ::nros_serdes::Field {
            name: "stamp",
            ty: ::nros_serdes::FieldType::Nested(&NESTED_STAMP),
            offset: ::core::mem::offset_of!(Header, stamp),
        },
        ::nros_serdes::Field {
            name: "frame_id",
            ty: ::nros_serdes::FieldType::String,
            offset: ::core::mem::offset_of!(Header, frame_id),
        },
    ];
}
