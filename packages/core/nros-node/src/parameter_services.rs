//! ROS 2 Parameter Services
//!
//! This module implements the ROS 2 parameter service interface, enabling
//! `ros2 param` CLI tools to interact with nros nodes.
//!
//! # Services
//!
//! The following services are registered under the node's namespace:
//! - `~/get_parameters` - Get parameter values by name
//! - `~/set_parameters` - Set parameter values
//! - `~/list_parameters` - List all parameters
//! - `~/describe_parameters` - Get parameter descriptors
//! - `~/get_parameter_types` - Get parameter types
//! - `~/set_parameters_atomically` - Set multiple parameters atomically
//!
//! # Example
//!
//! ```ignore
//! use nros::prelude::*;
//!
//! let config = ExecutorConfig::from_env().node_name("my_node");
//! let mut executor: Executor = Executor::open(&config)?;
//! let mut node = executor.create_node("my_node")?;
//!
//! // Parameter services can be integrated via the executor
//! // and respond to `ros2 param list /my_node` etc.
//! ```

// Note: Module is already gated by #[cfg(feature = "param-services")] in lib.rs

#[cfg(any(test, feature = "alloc"))]
extern crate alloc;
#[cfg(test)]
use alloc::boxed::Box;
use nros_params::ParameterServerOps as _; // phase-515 R10 stage 2

use nros_params::{
    NodeKey, ParameterDescriptor as InternalDescriptor, ParameterError, ParameterServer,
    ParameterType as InternalType, ParameterValue as InternalValue,
};

pub(crate) use nros_rcl_interfaces::{
    msg::{
        FloatingPointRange, IntegerRange, ParameterDescriptor, ParameterValue, SetParametersResult,
    },
    srv::{
        DescribeParameters, GetParameterTypes, GetParameters, ListParameters, SetParameters,
        SetParametersAtomically,
    },
};

// phase-382 W1' — the request/reply VALUE types are no longer on any live
// path: the six handlers stream, so nothing constructs one at run time. They
// remain here for the round-trip oracle, which builds a request value,
// serializes it, and deserializes the streamed reply back into the generated
// type to prove the hand-written writes have not drifted.
#[cfg(test)]
pub(crate) use nros_rcl_interfaces::srv::{
    DescribeParametersRequest, DescribeParametersResponse, GetParameterTypesRequest,
    GetParameterTypesResponse, GetParametersRequest, GetParametersResponse, ListParametersRequest,
    ListParametersResponse, SetParametersAtomicallyRequest, SetParametersAtomicallyResponse,
    SetParametersRequest, SetParametersResponse,
};

/// Maximum number of parameters in a request/response
pub const MAX_PARAMS_PER_REQUEST: usize = 64;

// ═══════════════════════════════════════════════════════════════════════════
// TYPE CONVERSIONS: Internal ↔ nros-rcl-interfaces
// ═══════════════════════════════════════════════════════════════════════════

/// Convert internal ParameterValue to rcl_interfaces ParameterValue
/// The old name of [`RmwParameterConversionError`].
// phase-515 R8 took rclrs's name.
#[deprecated(
    since = "0.6.0",
    note = "renamed to `RmwParameterConversionError`, rclrs's name; use `RmwParameterConversionError`"
)]
pub type ValueConversionError = RmwParameterConversionError;

/// Why a parameter value could not be converted between the wire form and the
/// node's internal form.
///
/// Both directions used to discard every `push`/`push_str` result, so an
/// over-capacity value was silently TRUNCATED and then reported as success: a
/// ROS 2 client believed it had set a long string or a 40-element array while
/// the node held a prefix. An unrecognised `type_` became `NotSet`. Same class
/// as other swallowed-error bugs — a swallowed capacity error turning malformed input
/// into a plausible business value.
///
/// rclrs's `RmwParameterConversionError`: why a wire value was
/// rejected. It was `RmwParameterConversionError`, which survives one release as a
/// deprecated alias. Re-exported as `nros::RmwParameterConversionError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RmwParameterConversionError {
    /// The value exceeds this node's compile-time capacity
    /// (`NROS_PARAMS_MAX_STRING_VALUE_BYTES`, `NROS_PARAMS_MAX_ARRAY_LEN`, …).
    CapacityExceeded,
    /// `type_` is not a known rcl_interfaces `ParameterType` code.
    UnknownType(u8),
}

impl RmwParameterConversionError {
    /// Human-readable reason for a `SetParametersResult`.
    ///
    /// `const` so the service-buffer bound can price the longest one
    /// (`LONGEST_SET_REASON`).
    pub const fn reason(&self) -> &'static str {
        match self {
            Self::CapacityExceeded => crate::param_sizing::CAPACITY_EXCEEDED_REASON,
            Self::UnknownType(_) => crate::param_sizing::UNKNOWN_TYPE_REASON,
        }
    }
}

pub fn to_rcl_value(value: &InternalValue) -> Result<ParameterValue, RmwParameterConversionError> {
    let mut result = ParameterValue::default();

    match value {
        InternalValue::NotSet => {
            result.type_ = 0; // PARAMETER_NOT_SET
        }
        InternalValue::Bool(v) => {
            result.type_ = 1; // PARAMETER_BOOL
            result.bool_value = *v;
        }
        InternalValue::Integer(v) => {
            result.type_ = 2; // PARAMETER_INTEGER
            result.integer_value = *v;
        }
        InternalValue::Double(v) => {
            result.type_ = 3; // PARAMETER_DOUBLE
            result.double_value = *v;
        }
        InternalValue::String(v) => {
            result.type_ = 4; // PARAMETER_STRING
            result
                .string_value
                .push_str(v.as_str())
                .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
        }
        InternalValue::ByteArray(v) => {
            result.type_ = 5; // PARAMETER_BYTE_ARRAY
            for &b in v.iter() {
                result
                    .byte_array_value
                    .push(b)
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
            }
        }
        InternalValue::BoolArray(v) => {
            result.type_ = 6; // PARAMETER_BOOL_ARRAY
            for &b in v.iter() {
                result
                    .bool_array_value
                    .push(b)
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
            }
        }
        InternalValue::IntegerArray(v) => {
            result.type_ = 7; // PARAMETER_INTEGER_ARRAY
            for &i in v.iter() {
                result
                    .integer_array_value
                    .push(i)
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
            }
        }
        InternalValue::DoubleArray(v) => {
            result.type_ = 8; // PARAMETER_DOUBLE_ARRAY
            for &d in v.iter() {
                result
                    .double_array_value
                    .push(d)
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
            }
        }
        InternalValue::StringArray(v) => {
            result.type_ = 9; // PARAMETER_STRING_ARRAY
            for s in v.iter() {
                let mut hs = heapless::String::new();
                hs.push_str(s.as_str())
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
                result
                    .string_array_value
                    .push(hs)
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
            }
        }
    }

    Ok(result)
}

/// Convert rcl_interfaces ParameterValue to internal ParameterValue
pub fn from_rcl_value(
    value: &ParameterValue,
) -> Result<InternalValue, RmwParameterConversionError> {
    match value.type_ {
        0 => Ok(InternalValue::NotSet),
        1 => Ok(InternalValue::Bool(value.bool_value)),
        2 => Ok(InternalValue::Integer(value.integer_value)),
        3 => Ok(InternalValue::Double(value.double_value)),
        4 => {
            let mut s = heapless::String::new();
            s.push_str(value.string_value.as_str())
                .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
            Ok(InternalValue::String(s))
        }
        5 => {
            let mut v = heapless::Vec::new();
            for &b in value.byte_array_value.iter() {
                v.push(b)
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
            }
            Ok(InternalValue::ByteArray(v))
        }
        6 => {
            let mut v = heapless::Vec::new();
            for &b in value.bool_array_value.iter() {
                v.push(b)
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
            }
            Ok(InternalValue::BoolArray(v))
        }
        7 => {
            let mut v = heapless::Vec::new();
            for &i in value.integer_array_value.iter() {
                v.push(i)
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
            }
            Ok(InternalValue::IntegerArray(v))
        }
        8 => {
            let mut v = heapless::Vec::new();
            for &d in value.double_array_value.iter() {
                v.push(d)
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
            }
            Ok(InternalValue::DoubleArray(v))
        }
        9 => {
            let mut v = heapless::Vec::new();
            for s in value.string_array_value.iter() {
                let mut hs = heapless::String::new();
                hs.push_str(s.as_str())
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
                v.push(hs)
                    .map_err(|_| RmwParameterConversionError::CapacityExceeded)?;
            }
            Ok(InternalValue::StringArray(v))
        }
        other => Err(RmwParameterConversionError::UnknownType(other)),
    }
}

/// Convert internal ParameterType to u8 type code
pub fn type_to_u8(param_type: InternalType) -> u8 {
    match param_type {
        InternalType::NotSet => 0,
        InternalType::Bool => 1,
        InternalType::Integer => 2,
        InternalType::Double => 3,
        InternalType::String => 4,
        InternalType::ByteArray => 5,
        InternalType::BoolArray => 6,
        InternalType::IntegerArray => 7,
        InternalType::DoubleArray => 8,
        InternalType::StringArray => 9,
    }
}

/// Convert an internal ParameterDescriptor to the rcl_interfaces one. The name
/// comes from the caller: the store keeps it once, in the entry's `Parameter`,
/// not again in the descriptor.
pub fn to_rcl_descriptor(name: &str, desc: &InternalDescriptor) -> ParameterDescriptor {
    let mut result = ParameterDescriptor::default();

    let _ = result.name.push_str(name);
    result.type_ = type_to_u8(desc.param_type);
    let _ = result.description.push_str(desc.description.as_str());
    // phase-417 W4.a — `additional_constraints` used to be sent EMPTY for every
    // parameter, because the store had nowhere to keep it. `ros2 param
    // describe` prints this field, so a constraint a C or Rust caller attached
    // was invisible to the tool it is written for.
    let _ = result
        .additional_constraints
        .push_str(desc.additional_constraints.as_str());
    result.read_only = desc.read_only;
    result.dynamic_typing = desc.dynamic_typing;

    // Convert range constraints
    match &desc.range {
        nros_params::ParameterRange::None => {}
        nros_params::ParameterRange::Integer(range) => {
            let ir = IntegerRange {
                from_value: range.min,
                to_value: range.max,
                step: range.step as u64,
            };
            let _ = result.integer_range.push(ir);
        }
        nros_params::ParameterRange::FloatingPoint(range) => {
            let fr = FloatingPointRange {
                from_value: range.min,
                to_value: range.max,
                step: range.step,
            };
            let _ = result.floating_point_range.push(fr);
        }
    }

    result
}

/// Convert a parameter-store verdict to rcl_interfaces SetParametersResult
/// Build the `SetParametersResult` for a value that could not be converted
/// — `successful = false` with a reason naming the cause.
pub fn conversion_failure_result(err: RmwParameterConversionError) -> SetParametersResult {
    let mut reason_str = heapless::String::new();
    let _ = reason_str.push_str(err.reason());
    SetParametersResult {
        successful: false,
        reason: reason_str,
    }
}

pub fn to_rcl_set_result(result: Result<(), ParameterError>) -> SetParametersResult {
    let mut reason_str = heapless::String::new();
    let _ = reason_str.push_str(set_result_reason(result));
    SetParametersResult {
        successful: result.is_ok(),
        reason: reason_str,
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// STREAMING SERVICE HANDLERS (phase-382 W1')
// ═══════════════════════════════════════════════════════════════════════════
//
// Each handler reads the request's fields off the wire and writes the reply's
// fields straight back, so NEITHER side is ever materialised as a value. The
// by-value handlers below (now `#[cfg(test)]`) are kept as the oracle the
// round-trip tests compare against.
//
// Why this is byte-identical rather than merely similar: no `rcl_interfaces`
// message uses a DHEADER, so every generated `Serialize` is plain sequential
// CDR and a hand-written field write lands in the same place. The one real
// risk is DRIFT — a regenerated message gaining, losing or reordering a field
// while these writes stay put — which is exactly what
// `*_streams_like_the_oracle` in the test module is for. Read the generated
// impls in `packages/interfaces/generated/` beside any edit
// here.

#[cfg(test)]
use core::mem::MaybeUninit;
use nros_core::{CdrReader, CdrWriter, DeserError, EncodingVersion, SerError};
use nros_params::ParameterRange;
use nros_rmw::TransportError;

// phase-466 / issue 1468 -- the parameter family's message GEOMETRY moved to
// `crate::param_sizing`, a module BOTH service features can reach. It is the
// same arithmetic over the same declared shapes; what it is not any more is
// gated on `param-services`, which is what stopped a lifecycle-only image from
// compiling. Re-exported whole so every path into this module still resolves.
pub use crate::param_sizing::*;
// Issue 1897 -- the store's state moved to `param_store`; the buffer pair
// below is placed the same way.
use crate::param_store::Placed;

#[inline]
fn ser_failed(_e: SerError) -> TransportError {
    TransportError::SerializationError
}

#[inline]
fn deser_failed(_e: DeserError) -> TransportError {
    TransportError::DeserializationError
}

/// Read a sequence length, refusing one the generated message could not hold.
#[inline]
fn read_wire_seq_len(reader: &mut CdrReader<'_>) -> Result<usize, DeserError> {
    let len = reader.read_sequence_len()?;
    if len > WIRE_SEQ_CAP {
        return Err(DeserError::CapacityExceeded);
    }
    Ok(len)
}

/// Read the length of a NAME list a streaming handler answers one name at a
/// time (get, describe, types) -- issue 2639. Bounded by the store
/// ([`NAME_LIST_CAP`]), not the generated message: `ros2 param dump` asks for
/// every name `list_parameters` gave it in ONE `get_parameters`, and a store
/// of 149 used to have that request refused at 64.
#[inline]
fn read_name_list_len(reader: &mut CdrReader<'_>) -> Result<usize, DeserError> {
    let len = reader.read_sequence_len()?;
    if len > NAME_LIST_CAP {
        return Err(DeserError::CapacityExceeded);
    }
    Ok(len)
}

/// Read a string, refusing one the generated message could not hold. Borrows
/// out of the receive buffer — no copy, which is why `GetParameters` needs no
/// scratch at all.
#[inline]
fn read_wire_string<'r>(reader: &mut CdrReader<'r>) -> Result<&'r str, DeserError> {
    let s = reader.read_string()?;
    if s.len() > WIRE_STRING_CAP {
        return Err(DeserError::CapacityExceeded);
    }
    Ok(s)
}

/// Issue 1271 -- a sequence length inside one parameter VALUE. Past
/// [`WIRE_SEQ_CAP`] the value is refused (`err` gets `CapacityExceeded`) but
/// the elements are still read, so the request stays in step and every other
/// parameter is answered. A length the request cannot hold fails at the
/// element reads (`UnexpectedEof`), which bounds the loop by the request size.
#[inline]
fn lenient_seq_len(
    reader: &mut CdrReader<'_>,
    err: &mut Option<RmwParameterConversionError>,
) -> Result<usize, DeserError> {
    let len = reader.read_sequence_len()?;
    if len > WIRE_SEQ_CAP {
        *err = err.or(Some(RmwParameterConversionError::CapacityExceeded));
    }
    Ok(len)
}

/// The oracle builds its reply strings with `let _ = push_str(...)` into a
/// `heapless::String<256>`, and `push_str` is all-or-nothing — so a value too
/// long for the wire message reaches the wire as the EMPTY string, not as a
/// prefix. Mirror that rather than truncating.
#[inline]
fn fit_or_empty(s: &str) -> &str {
    if s.len() <= WIRE_STRING_CAP { s } else { "" }
}

/// Re-read the request body from the start.
///
/// Two handlers need two passes over the same request (`ListParameters` needs
/// the prefixes for both the count and the write pass;
/// `SetParametersAtomically` must validate everything before applying
/// anything) and `CdrReader` cannot seek. Taking the remaining bytes as a
/// borrowed slice and building a fresh reader over them is exact rather than
/// approximate: CDR alignment is computed as `pos - origin`, and this slice
/// begins precisely at the original reader's `origin`, so every subsequent
/// alignment decision is the same one. The encoding version is carried over
/// for the same reason — under XCDR2 alignment caps at 4.
#[inline]
fn rewind<'r>(body: &'r [u8], version: EncodingVersion) -> Result<CdrReader<'r>, DeserError> {
    match version {
        EncodingVersion::Xcdr1 => Ok(CdrReader::new(body)),
        EncodingVersion::Xcdr2 => CdrReader::new_at_xcdr2(body, 0),
    }
}

/// The whole request body, for a handler that reads it twice ([`rewind`]).
///
/// [`rewind`] is only exact while the slice begins at the reader's alignment
/// origin, i.e. while nothing has been read yet. Breaking that shifts CDR
/// padding with no other symptom, so it is refused rather than documented.
#[inline]
fn request_body<'r>(reader: &mut CdrReader<'r>) -> Result<&'r [u8], DeserError> {
    if !reader.is_at_origin() {
        return Err(DeserError::UnexpectedEof);
    }
    reader.read_bytes(reader.remaining())
}

/// Does a name-list request (get, describe, types) name a parameter this
/// node never declared, on a node that does not allow undeclared parameters?
///
/// Issue 2484 -- stock ROS 2 answers such a request with an EMPTY reply, not
/// with one entry per name: rclcpp's `NodeParameters::get_parameters`,
/// `describe_parameters` and `get_parameter_types` throw
/// `ParameterNotDeclaredException`, which its parameter service catches and
/// replies with nothing, and rclpy's `ParameterService` replies with the
/// empty list on the same exception. So `ros2 param get` of an undeclared
/// name prints "Parameter not set" and exits 1 instead of reading a filler
/// value as present. A node that allows undeclared parameters answers each
/// unknown name with a NOT_SET entry, as both do.
///
/// Every name is read, not only up to the first undeclared one, so a
/// malformed tail still fails the request as a whole.
fn names_an_undeclared_parameter(
    server: &ParameterServer,
    node: NodeKey,
    body: &[u8],
    version: EncodingVersion,
) -> Result<bool, DeserError> {
    let mut pass = rewind(body, version)?;
    let count = read_name_list_len(&mut pass)?;
    let mut undeclared = false;
    for _ in 0..count {
        let name = read_wire_string(&mut pass)?;
        undeclared |= !server.has(node, name);
    }
    Ok(undeclared && !server.allows_undeclared(node))
}

/// The by-value spelling of [`names_an_undeclared_parameter`], for the test
/// oracles.
#[cfg(test)]
fn request_names_an_undeclared_parameter<'n>(
    server: &ParameterServer,
    node: NodeKey,
    mut names: impl Iterator<Item = &'n str>,
) -> bool {
    !server.allows_undeclared(node) && names.any(|name| !server.has(node, name))
}

/// Whether a stored value fits the wire message that would carry it.
///
/// Mirrors exactly the cases where `to_rcl_value` returns
/// `CapacityExceeded` — the node's own capacities are build-time knobs
/// (`NROS_PARAMS_MAX_BYTE_ARRAY_BYTES` defaults to 256 against a wire cap of 64), so
/// this is not hypothetical.
fn value_fits_wire(value: &InternalValue) -> bool {
    match value {
        InternalValue::String(s) => s.len() <= WIRE_STRING_CAP,
        InternalValue::ByteArray(v) => v.len() <= WIRE_SEQ_CAP,
        InternalValue::BoolArray(v) => v.len() <= WIRE_SEQ_CAP,
        InternalValue::IntegerArray(v) => v.len() <= WIRE_SEQ_CAP,
        InternalValue::DoubleArray(v) => v.len() <= WIRE_SEQ_CAP,
        InternalValue::StringArray(v) => {
            v.len() <= WIRE_SEQ_CAP && v.iter().all(|s| s.len() <= WIRE_STRING_CAP)
        }
        InternalValue::NotSet
        | InternalValue::Bool(_)
        | InternalValue::Integer(_)
        | InternalValue::Double(_) => true,
    }
}

/// Write an internal value in the wire form of `rcl_interfaces/msg/ParameterValue`.
///
/// Field-for-field mirror of the generated `Serialize`: all ten members are
/// written unconditionally in declaration order, and only the one selected by
/// `type_` carries data. The caller must have checked [`value_fits_wire`]
/// first — that is `to_rcl_value`'s error channel, which has no equivalent
/// once the bytes are going out.
pub(crate) fn write_parameter_value(
    writer: &mut CdrWriter<'_>,
    value: &InternalValue,
) -> Result<(), SerError> {
    writer.write_u8(type_to_u8(value.param_type()))?;
    writer.write_bool(match value {
        InternalValue::Bool(v) => *v,
        _ => false,
    })?;
    writer.write_i64(match value {
        InternalValue::Integer(v) => *v,
        _ => 0,
    })?;
    writer.write_f64(match value {
        InternalValue::Double(v) => *v,
        _ => 0.0,
    })?;
    writer.write_string(match value {
        InternalValue::String(s) => s.as_str(),
        _ => "",
    })?;

    match value {
        InternalValue::ByteArray(v) => {
            writer.write_sequence_len(v.len())?;
            for b in v.iter() {
                writer.write_u8(*b)?;
            }
        }
        _ => writer.write_sequence_len(0)?,
    }
    match value {
        InternalValue::BoolArray(v) => {
            writer.write_sequence_len(v.len())?;
            for b in v.iter() {
                writer.write_bool(*b)?;
            }
        }
        _ => writer.write_sequence_len(0)?,
    }
    match value {
        InternalValue::IntegerArray(v) => {
            writer.write_sequence_len(v.len())?;
            for i in v.iter() {
                writer.write_i64(*i)?;
            }
        }
        _ => writer.write_sequence_len(0)?,
    }
    match value {
        InternalValue::DoubleArray(v) => {
            writer.write_sequence_len(v.len())?;
            for d in v.iter() {
                writer.write_f64(*d)?;
            }
        }
        _ => writer.write_sequence_len(0)?,
    }
    match value {
        InternalValue::StringArray(v) => {
            writer.write_sequence_len(v.len())?;
            for s in v.iter() {
                writer.write_string(s.as_str())?;
            }
        }
        _ => writer.write_sequence_len(0)?,
    }
    Ok(())
}

/// Read one wire `ParameterValue` straight into the internal form, IN PLACE.
///
/// The wire message always carries all ten members, so all ten are CONSUMED
/// whatever `type_` says — a conversion failure must not desynchronise the
/// reader mid-sequence. Only the selected member is kept, which is what holds
/// the peak at one `InternalValue` instead of the 1.19 MB request.
///
/// RFC-0105 D10.2 / issue 1812 — and that one value is the caller's
/// `staged` slot, carved from the executor backing, not a return value. This
/// used to RETURN the `InternalValue` (~8.5 KiB at the default bounds, sized by
/// its `StringArray` variant), so the decode and the apply each held one on
/// the stack of whatever task spins the executor. Every write below is an
/// assignment of a variant to the slot or a push into it: no value-sized
/// temporary. Every empty array variant is written with `heapless::Vec::new()`,
/// which leaves the buffer uninitialised, so the assignment is a tag and a
/// length. Issue 2968: the `StringArray` arm used to take its empty value from
/// a `const` instead, and on the NuttX Arm build that constant was materialised
/// as a zeroed 8,327 B local and copied into the slot (8,400 B frame).
///
/// The outer `Result` is a wire/framing failure (the whole request dies, as it
/// would have during `Deserialize`); the inner one is issue 0323's per-value
/// rejection, which becomes an unsuccessful `SetParametersResult`. On an inner
/// `Err` the slot's content is unspecified scratch.
fn read_parameter_value_into(
    reader: &mut CdrReader<'_>,
    staged: &mut InternalValue,
) -> Result<Result<(), RmwParameterConversionError>, DeserError> {
    let type_ = reader.read_u8()?;
    let bool_value = reader.read_bool()?;
    let integer_value = reader.read_i64()?;
    let double_value = reader.read_f64()?;
    // Issue 1271 -- a field past a wire cap is this VALUE's failure, not the
    // request's: it is read whole (so the next parameter starts where it
    // should) and answered as `CapacityExceeded`. It used to be a decode
    // error, which dropped the whole request with no reply.
    let mut err: Option<RmwParameterConversionError> = None;
    let string_value = reader.read_string()?;
    if string_value.len() > WIRE_STRING_CAP {
        err = Some(RmwParameterConversionError::CapacityExceeded);
    }
    match type_ {
        0 => *staged = InternalValue::NotSet,
        1 => *staged = InternalValue::Bool(bool_value),
        2 => *staged = InternalValue::Integer(integer_value),
        3 => *staged = InternalValue::Double(double_value),
        4 => {
            *staged = InternalValue::String(heapless::String::new());
            if let InternalValue::String(s) = staged
                && s.push_str(string_value).is_err()
            {
                err = Some(RmwParameterConversionError::CapacityExceeded);
            }
        }
        5 => *staged = InternalValue::ByteArray(heapless::Vec::new()),
        6 => *staged = InternalValue::BoolArray(heapless::Vec::new()),
        7 => *staged = InternalValue::IntegerArray(heapless::Vec::new()),
        8 => *staged = InternalValue::DoubleArray(heapless::Vec::new()),
        9 => *staged = InternalValue::StringArray(heapless::Vec::new()),
        other => {
            err = Some(RmwParameterConversionError::UnknownType(other));
            *staged = InternalValue::NotSet;
        }
    }

    for _ in 0..lenient_seq_len(reader, &mut err)? {
        let b = reader.read_u8()?;
        if let InternalValue::ByteArray(v) = &mut *staged
            && v.push(b).is_err()
        {
            err = err.or(Some(RmwParameterConversionError::CapacityExceeded));
        }
    }
    for _ in 0..lenient_seq_len(reader, &mut err)? {
        let b = reader.read_bool()?;
        if let InternalValue::BoolArray(v) = &mut *staged
            && v.push(b).is_err()
        {
            err = err.or(Some(RmwParameterConversionError::CapacityExceeded));
        }
    }
    for _ in 0..lenient_seq_len(reader, &mut err)? {
        let i = reader.read_i64()?;
        if let InternalValue::IntegerArray(v) = &mut *staged
            && v.push(i).is_err()
        {
            err = err.or(Some(RmwParameterConversionError::CapacityExceeded));
        }
    }
    for _ in 0..lenient_seq_len(reader, &mut err)? {
        let d = reader.read_f64()?;
        if let InternalValue::DoubleArray(v) = &mut *staged
            && v.push(d).is_err()
        {
            err = err.or(Some(RmwParameterConversionError::CapacityExceeded));
        }
    }
    for _ in 0..lenient_seq_len(reader, &mut err)? {
        let s = reader.read_string()?;
        if s.len() > WIRE_STRING_CAP {
            err = err.or(Some(RmwParameterConversionError::CapacityExceeded));
        }
        if let InternalValue::StringArray(v) = &mut *staged {
            // Push an empty string, then fill it where it lives: a
            // `String<MAX_STRING_VALUE_LEN>` built first and pushed after is
            // a second copy of every element.
            if v.push(heapless::String::new()).is_err() {
                err = err.or(Some(RmwParameterConversionError::CapacityExceeded));
            } else if let Some(hs) = v.last_mut()
                && hs.push_str(s).is_err()
            {
                err = err.or(Some(RmwParameterConversionError::CapacityExceeded));
            }
        }
    }

    match err {
        Some(e) => Ok(Err(e)),
        None => Ok(Ok(())),
    }
}

/// Write one `rcl_interfaces/msg/SetParametersResult`.
#[inline]
fn write_set_result(
    writer: &mut CdrWriter<'_>,
    successful: bool,
    reason: &str,
) -> Result<(), SerError> {
    writer.write_bool(successful)?;
    writer.write_string(fit_or_empty(reason))
}

/// Write the result of one applied parameter, with the reason stock ROS 2
/// gives where it says more than the store's verdict ([`refusal_reason`]).
///
/// The reply buffer is sized for every result carrying at most
/// [`LONGEST_SET_REASON`] bytes ([`SET_RESULT_BYTES`]). A longer reason (a
/// range refusal names the parameter, its range and its step) is written only
/// while the reply still has room for it AND for the `results_after` results
/// still to come at that size; otherwise this result carries the store's own
/// reason. So no reply that fits the buffer at the store's reasons is made
/// too large by the longer ones.
///
/// Out of line, so the reason's buffer lives only in this frame and never in
/// the frame every remote set runs in.
#[inline(never)]
fn write_applied_result(
    writer: &mut CdrWriter<'_>,
    server: &ParameterServer,
    node: NodeKey,
    name: &str,
    value: &InternalValue,
    result: Result<(), ParameterError>,
    results_after: usize,
) -> Result<(), SerError> {
    let mut buf = heapless::String::new();
    let mut reason = refusal_reason(server, node, name, value, result, &mut buf);
    if reason.len() > LONGEST_SET_REASON {
        // The flag, then the reason as a CDR string (padding, length, bytes,
        // NUL), then every later result at its bounded size.
        let needed = 1 + 3 + 4 + reason.len() + 1 + results_after * SET_RESULT_BYTES;
        if writer.remaining() < needed {
            reason = set_result_reason(result);
        }
    }
    write_set_result(writer, result.is_ok(), reason)
}

/// The reason a remote set of `name` to `value` carries for `result`.
///
/// The store's verdict names the rule a value broke; stock ROS 2 says more,
/// and a user reading `ros2 param set` or `ros2 param delete` is told what a
/// stock node would tell them. The wording is rclcpp's, by user ruling
/// (2026-11-19, phase-556 W2): every string below was measured against a
/// running Humble rclcpp node, not copied from its sources.
///
/// * a name the node never declared: `parameter '<name>' cannot be set
///   because it was not declared` (issue 2731; also what rclcpp answers a
///   delete of such a name);
/// * a read-only parameter, set or deleted: `parameter '<name>' cannot be set
///   because it is read-only`;
/// * a delete (a `NOT_SET` value) of a statically typed parameter:
///   [`STATIC_UNDECLARE_REASON`];
/// * a value of another type than a statically typed parameter's: `Wrong
///   parameter type, parameter {<name>} is of type {<declared>}, setting it
///   to {<given>} is not allowed.` ([`rclcpp_type_name`]);
/// * a value outside an integer or floating-point range, or inside it and off
///   its step (rclcpp does not tell the two apart): `Parameter {<name>}
///   doesn't comply with integer range.` (`floating point range.` for a
///   float).
///
/// rclpy words every one of these differently; the compatibility tests
/// compare against rclcpp.
///
/// Every other verdict keeps the store's reason ([`set_result_reason`]), and
/// so does a reason that would not fit the reply's string. On the wire a
/// reason longer than [`LONGEST_SET_REASON`] (a long parameter name) also
/// gives way to the store's when the reply buffer has no room for it
/// (`write_applied_result`).
pub(crate) fn refusal_reason<'b>(
    server: &ParameterServer,
    node: NodeKey,
    name: &str,
    value: &InternalValue,
    result: Result<(), ParameterError>,
    buf: &'b mut heapless::String<WIRE_STRING_CAP>,
) -> &'b str {
    use core::fmt::Write as _;
    use nros_params::ParameterRange;
    buf.clear();
    let written = match result {
        Err(ParameterError::TypeMismatch)
            if matches!(value, InternalValue::NotSet) && server.has(node, name) =>
        {
            return STATIC_UNDECLARE_REASON;
        }
        Err(ParameterError::Undeclared) => write!(
            buf,
            "parameter '{name}' cannot be set because it was not declared"
        ),
        Err(ParameterError::ReadOnly) => write!(
            buf,
            "parameter '{name}' cannot be set because it is read-only"
        ),
        Err(ParameterError::TypeMismatch) => {
            let declared = server
                .get_descriptor(node, name)
                .map(|d| d.param_type)
                .filter(|t| *t != InternalType::NotSet)
                .or_else(|| server.get_type(node, name));
            match declared {
                Some(declared) => write!(
                    buf,
                    "Wrong parameter type, parameter {{{name}}} is of type {{{}}}, setting it \
                     to {{{}}} is not allowed.",
                    rclcpp_type_name(declared),
                    rclcpp_type_name(value.param_type())
                ),
                None => Err(core::fmt::Error),
            }
        }
        Err(ParameterError::OutOfRange) => {
            match server.get_descriptor(node, name).map(|d| d.range) {
                Some(ParameterRange::Integer(_)) => {
                    write!(
                        buf,
                        "Parameter {{{name}}} doesn't comply with integer range."
                    )
                }
                Some(ParameterRange::FloatingPoint(_)) => write!(
                    buf,
                    "Parameter {{{name}}} doesn't comply with floating point range."
                ),
                _ => Err(core::fmt::Error),
            }
        }
        _ => Err(core::fmt::Error),
    };
    match written {
        Ok(()) => buf.as_str(),
        Err(_) => set_result_reason(result),
    }
}

/// rclcpp's name for a parameter type, as its type refusal prints it
/// (`rclcpp::to_string(ParameterType)`: `integer`, `string_array`).
const fn rclcpp_type_name(t: InternalType) -> &'static str {
    match t {
        InternalType::NotSet => "not set",
        InternalType::Bool => "bool",
        InternalType::Integer => "integer",
        InternalType::Double => "double",
        InternalType::String => "string",
        InternalType::ByteArray => "byte_array",
        InternalType::BoolArray => "bool_array",
        InternalType::IntegerArray => "integer_array",
        InternalType::DoubleArray => "double_array",
        InternalType::StringArray => "string_array",
    }
}

/// Apply one already-converted parameter, exactly as `handle_set_parameters` does.
///
/// Issue 1151 — the "declare it if missing" branch that used to live here is
/// gone; `ParameterServer::apply` is the single place that decides, and it
/// refuses an undeclared name unless the server was told to allow it.
///
/// Issue 1812 — the by-value oracle's spelling only. The streaming handlers
/// apply from the staging slot (`ParameterServer::apply_staged`).
#[cfg(test)]
#[inline]
fn apply_one(
    server: &mut ParameterServer,
    node: NodeKey,
    name: &str,
    value: &InternalValue,
) -> Result<(), ParameterError> {
    server.apply_ref(node, name, value)
}

/// `GetParameters` — no scratch at all.
///
/// Read a name (borrowed out of the receive buffer), look the value up in the
/// store, write its fields. No wire value is ever constructed, in either
/// direction. A request naming an undeclared parameter gets the empty reply
/// ([`names_an_undeclared_parameter`]).
pub(crate) fn stream_get_parameters(
    server: &ParameterServer,
    node: NodeKey,
    reader: &mut CdrReader<'_>,
    writer: &mut CdrWriter<'_>,
) -> Result<(), TransportError> {
    let version = reader.version();
    let body = request_body(reader).map_err(deser_failed)?;
    if names_an_undeclared_parameter(server, node, body, version).map_err(deser_failed)? {
        return writer.write_sequence_len(0).map_err(ser_failed);
    }
    let reader = &mut rewind(body, version).map_err(deser_failed)?;
    let count = read_name_list_len(reader).map_err(deser_failed)?;
    writer.write_sequence_len(count).map_err(ser_failed)?;

    for _ in 0..count {
        let name = read_wire_string(reader).map_err(deser_failed)?;
        // issue 0323 — an unknown parameter, and a stored value too large for
        // the RESPONSE message, both reply NOT_SET. GetParameters has no
        // per-parameter error channel, so that is the only in-protocol way to
        // avoid handing back a plausible-looking truncation.
        match server.get(node, name).filter(|v| value_fits_wire(v)) {
            Some(value) => write_parameter_value(writer, value),
            None => write_parameter_value(writer, &InternalValue::NotSet),
        }
        .map_err(ser_failed)?;
    }
    Ok(())
}

/// `SetParameters` — one parameter at a time.
///
/// The reply has exactly one result per requested parameter, so the sequence
/// length is known from the request before any element is written.
pub(crate) fn stream_set_parameters(
    server: &mut ParameterServer,
    staged: &mut InternalValue,
    node: NodeKey,
    reader: &mut CdrReader<'_>,
    writer: &mut CdrWriter<'_>,
) -> Result<(), TransportError> {
    // Issue 1271 -- no wire cap on the COUNT or the NAME here: this handler
    // borrows each name and stages one value at a time, so neither needs the
    // generated message's storage. Every parameter gets its own result; one
    // that does not fit is refused with a reason instead of the whole request
    // being dropped with none (the reply's own size is still bounded by the
    // reply buffer, and an overflow there is reported).
    let count = reader.read_sequence_len().map_err(deser_failed)?;
    writer.write_sequence_len(count).map_err(ser_failed)?;

    for at in 0..count {
        let name = reader.read_string().map_err(deser_failed)?;
        // issue 0323 — an over-capacity or unknown-type value is REJECTED, not
        // truncated and then reported as success.
        // RFC-0105 D10.2 — decoded into, and applied from, the staging slot.
        let value = read_parameter_value_into(reader, staged).map_err(deser_failed)?;
        let value = if name.len() > WIRE_STRING_CAP {
            Err(RmwParameterConversionError::CapacityExceeded)
        } else {
            value
        };
        match value {
            Err(e) => write_set_result(writer, false, e.reason()),
            Ok(()) => {
                let result = server.apply_staged(node, name, staged);
                // A refused set leaves the request's value in `staged`.
                let results_after = count - at - 1;
                write_applied_result(writer, server, node, name, staged, result, results_after)
            }
        }
        .map_err(ser_failed)?;
    }
    Ok(())
}

/// `SetParametersAtomically` — validate every parameter, then apply every one.
///
/// The only handler that genuinely needs the request twice: nothing may be
/// applied until everything has been checked, and the check needs each value.
/// [`rewind`] gives the second pass without copying anything and without a
/// scratch — peak stays at the one `InternalValue` the pass in flight holds.
pub(crate) fn stream_set_parameters_atomically(
    server: &mut ParameterServer,
    staged: &mut InternalValue,
    node: NodeKey,
    reader: &mut CdrReader<'_>,
    writer: &mut CdrWriter<'_>,
) -> Result<(), TransportError> {
    let version = reader.version();
    // A future field read added above this line fails loudly here
    // (`request_body` refuses a reader that is past its origin).
    let body = request_body(reader).map_err(deser_failed)?;

    // Pass 1 — validate. Deliberately does NOT stop at the first failure the
    // way the by-value handler's `break` does: reading to the end keeps a
    // malformed TAIL failing the request (no reply at all), which is what
    // deserializing the whole message used to guarantee.
    let mut pass = rewind(body, version).map_err(deser_failed)?;
    // Issue 1271 -- read leniently, as `stream_set_parameters` does: a count,
    // name or value past a wire cap fails the BATCH with its reason rather
    // than dropping the request with no reply.
    let count = pass.read_sequence_len().map_err(deser_failed)?;
    let mut can_set_all = true;
    for _ in 0..count {
        let name = pass.read_string().map_err(deser_failed)?;
        let fits = name.len() <= WIRE_STRING_CAP;
        let Ok(()) = read_parameter_value_into(&mut pass, staged).map_err(deser_failed)? else {
            // issue 0323 — the truncation used to happen inside this
            // pre-check, so an over-capacity value passed validation and
            // applied as a shortened value with `successful = true`.
            can_set_all = false;
            continue;
        };
        // The same verdict `apply_one` would reach — read-only, type,
        // min/max/step, and issue 1151's undeclared refusal — without
        // applying it. One predicate, so the pre-check cannot pass a value the
        // apply would then refuse.
        if !fits || server.check_apply(node, name, staged).is_err() {
            can_set_all = false;
        }
    }

    if can_set_all {
        // Pass 2 — apply. Every value converted in pass 1; skip rather than
        // unwrap so a future divergence cannot panic mid-batch.
        let mut pass = rewind(body, version).map_err(deser_failed)?;
        let count = pass.read_sequence_len().map_err(deser_failed)?;
        for _ in 0..count {
            let name = pass.read_string().map_err(deser_failed)?;
            let Ok(()) = read_parameter_value_into(&mut pass, staged).map_err(deser_failed)? else {
                continue;
            };
            let _ = server.apply_staged(node, name, staged);
        }
        write_set_result(writer, true, "").map_err(ser_failed)
    } else {
        write_set_result(writer, false, ATOMIC_FAILURE_REASON).map_err(ser_failed)
    }
}

/// A name's prefix: everything before its last `.`.
fn prefix_of(name: &str) -> Option<&str> {
    name.rfind('.').map(|dot| &name[..dot])
}

/// Does `ListParameters` select `name`? rclcpp's rule, verbatim
/// (`node_parameters.cpp`, `NodeParameters::list_parameters`) -- issue 2639.
///
/// With no prefixes, every name with fewer than `depth` separators (`0` is
/// `DEPTH_RECURSIVE`, every name). With prefixes, a name that IS one of them,
/// or that continues one with a `.`, and has fewer than `depth` separators
/// AFTER that prefix. The rule used to count every separator with `<=` and
/// match a bare `starts_with`, so `robot` selected `robotics` and depth 1
/// returned `a.b`.
fn list_selects<'p>(
    name: &str,
    mut prefixes: impl Iterator<Item = &'p str>,
    depth: u64,
    none: bool,
) -> bool {
    let shallow = |rest: &str| depth == 0 || (rest.matches('.').count() as u64) < depth;
    if none {
        return shallow(name);
    }
    prefixes.any(|prefix| {
        if name == prefix {
            return true;
        }
        match name.strip_prefix(prefix) {
            Some(rest) if rest.starts_with('.') => shallow(rest),
            _ => false,
        }
    })
}

/// `ListParameters` — the one reply whose sequence length is not the request's.
///
/// Both output sequences are derived from the STORE, so their lengths are not
/// known until it has been walked. The store is cheap to walk, so there is no
/// scratch for the reply at all: the names are written straight out of it, and
/// a prefix is written by the first selected name that has it (found by
/// looking back over the names before it). The only scratch is the request's
/// own filters, borrowed out of the receive buffer.
///
/// Issue 2639 -- EVERY selected name is answered. The reply used to stop at
/// the generated message's 64 (`WIRE_SEQ_CAP`), so `ros2 param list` showed 64
/// of a controller's 149 parameters and said nothing: `ListParametersResult`
/// has no field for a cut, and a log line on the device is not the reply. The
/// reply is bounded by the reply buffer, which is sized for the whole store
/// (`param_service_buffer_bytes`); a reply that still does not fit is dropped
/// whole and reported (`ReplyTooLarge`), never shortened.
pub(crate) fn stream_list_parameters<'r>(
    server: &ParameterServer,
    node: NodeKey,
    reader: &mut CdrReader<'r>,
    writer: &mut CdrWriter<'_>,
) -> Result<(), TransportError> {
    let prefix_count = read_wire_seq_len(reader).map_err(deser_failed)?;
    let mut filters: heapless::Vec<&'r str, WIRE_SEQ_CAP> = heapless::Vec::new();
    for _ in 0..prefix_count {
        let p = read_wire_string(reader).map_err(deser_failed)?;
        filters
            .push(p)
            .map_err(|_| TransportError::DeserializationError)?;
    }
    let depth = reader.read_u64().map_err(deser_failed)?;

    let selected = |name: &str| -> bool {
        list_selects(name, filters.iter().copied(), depth, filters.is_empty())
    };
    // The first selected name carrying `prefix`, at store position `at`?
    let first_with_prefix = |at: usize, prefix: &str| -> bool {
        !server
            .iter(node)
            .take(at)
            .any(|p| selected(p.name.as_str()) && prefix_of(p.name.as_str()) == Some(prefix))
    };

    let name_count = server
        .iter(node)
        .filter(|p| selected(p.name.as_str()))
        .count();
    let prefix_count = server
        .iter(node)
        .enumerate()
        .filter(|(at, p)| {
            let name = p.name.as_str();
            selected(name) && prefix_of(name).is_some_and(|pre| first_with_prefix(*at, pre))
        })
        .count();

    // ListParametersResponse is a bare ListParametersResult: names, then prefixes.
    writer.write_sequence_len(name_count).map_err(ser_failed)?;
    for param in server.iter(node).filter(|p| selected(p.name.as_str())) {
        writer
            .write_string(fit_or_empty(param.name.as_str()))
            .map_err(ser_failed)?;
    }
    writer
        .write_sequence_len(prefix_count)
        .map_err(ser_failed)?;
    for (at, param) in server.iter(node).enumerate() {
        let name = param.name.as_str();
        if !selected(name) {
            continue;
        }
        if let Some(prefix) = prefix_of(name)
            && first_with_prefix(at, prefix)
        {
            writer
                .write_string(fit_or_empty(prefix))
                .map_err(ser_failed)?;
        }
    }
    Ok(())
}

/// Write one `rcl_interfaces/msg/ParameterDescriptor` from the internal form.
fn write_descriptor(
    writer: &mut CdrWriter<'_>,
    name: &str,
    desc: &InternalDescriptor,
) -> Result<(), SerError> {
    writer.write_string(fit_or_empty(name))?;
    writer.write_u8(type_to_u8(desc.param_type))?;
    writer.write_string(fit_or_empty(desc.description.as_str()))?;
    // phase-417 W4.a — `additional_constraints` is a REAL field now. This is
    // the LIVE path (`to_rcl_descriptor` is the by-value oracle), so a
    // constraint a C, C++ or Rust caller attached reaches `ros2 param
    // describe` only if it is written here.
    writer.write_string(fit_or_empty(desc.additional_constraints.as_str()))?;
    writer.write_bool(desc.read_only)?;
    writer.write_bool(desc.dynamic_typing)?;
    match &desc.range {
        ParameterRange::FloatingPoint(range) => {
            writer.write_sequence_len(1)?;
            writer.write_f64(range.min)?;
            writer.write_f64(range.max)?;
            writer.write_f64(range.step)?;
        }
        _ => writer.write_sequence_len(0)?,
    }
    match &desc.range {
        ParameterRange::Integer(range) => {
            writer.write_sequence_len(1)?;
            writer.write_i64(range.min)?;
            writer.write_i64(range.max)?;
            writer.write_u64(range.step as u64)?;
        }
        _ => writer.write_sequence_len(0)?,
    }
    Ok(())
}

/// The descriptor for a parameter that has none: name + type, everything else
/// default. `type_ = 0` (NOT_SET) when the name is unknown entirely, which a
/// reply carries only for a node that allows undeclared parameters (rclcpp's
/// default `ParameterDescriptor` with the name set).
fn write_minimal_descriptor(
    writer: &mut CdrWriter<'_>,
    name: &str,
    type_: u8,
) -> Result<(), SerError> {
    writer.write_string(fit_or_empty(name))?;
    writer.write_u8(type_)?;
    writer.write_string("")?;
    writer.write_string("")?;
    writer.write_bool(false)?;
    writer.write_bool(false)?;
    writer.write_sequence_len(0)?;
    writer.write_sequence_len(0)?;
    Ok(())
}

/// `DescribeParameters` — one descriptor per requested name, or none at all
/// when one of them was never declared ([`names_an_undeclared_parameter`]).
pub(crate) fn stream_describe_parameters(
    server: &ParameterServer,
    node: NodeKey,
    reader: &mut CdrReader<'_>,
    writer: &mut CdrWriter<'_>,
) -> Result<(), TransportError> {
    let version = reader.version();
    let body = request_body(reader).map_err(deser_failed)?;
    if names_an_undeclared_parameter(server, node, body, version).map_err(deser_failed)? {
        return writer.write_sequence_len(0).map_err(ser_failed);
    }
    let reader = &mut rewind(body, version).map_err(deser_failed)?;
    let count = read_name_list_len(reader).map_err(deser_failed)?;
    writer.write_sequence_len(count).map_err(ser_failed)?;

    for _ in 0..count {
        let name = read_wire_string(reader).map_err(deser_failed)?;
        if let Some(desc) = server.get_descriptor(node, name) {
            write_descriptor(writer, name, desc)
        } else if let Some(param) = server.get_parameter(node, name) {
            write_minimal_descriptor(writer, name, type_to_u8(param.param_type()))
        } else {
            write_minimal_descriptor(writer, name, 0)
        }
        .map_err(ser_failed)?;
    }
    Ok(())
}

/// `GetParameterTypes` — one type code per requested name, or none at all
/// when one of them was never declared ([`names_an_undeclared_parameter`]).
pub(crate) fn stream_get_parameter_types(
    server: &ParameterServer,
    node: NodeKey,
    reader: &mut CdrReader<'_>,
    writer: &mut CdrWriter<'_>,
) -> Result<(), TransportError> {
    let version = reader.version();
    let body = request_body(reader).map_err(deser_failed)?;
    if names_an_undeclared_parameter(server, node, body, version).map_err(deser_failed)? {
        return writer.write_sequence_len(0).map_err(ser_failed);
    }
    let reader = &mut rewind(body, version).map_err(deser_failed)?;
    let count = read_name_list_len(reader).map_err(deser_failed)?;
    writer.write_sequence_len(count).map_err(ser_failed)?;

    for _ in 0..count {
        let name = read_wire_string(reader).map_err(deser_failed)?;
        // NOT_SET for an unknown parameter of a node that allows them.
        let code = server.get_type(node, name).map(type_to_u8).unwrap_or(0);
        writer.write_u8(code).map_err(ser_failed)?;
    }
    Ok(())
}

// ═══════════════════════════════════════════════════════════════════════════
// BY-VALUE SERVICE HANDLERS — TEST ORACLE ONLY (phase-382 W1')
// ═══════════════════════════════════════════════════════════════════════════
//
// These are the handlers that shipped until phase-382 W1'. They are kept, not
// deleted, because they are the ONLY independent statement of what these six
// replies should contain: `*_streams_like_the_oracle` builds a request, runs
// the streaming handler over its bytes, and compares the result against what
// these produce. Hand-written CDR writes drift silently otherwise.
//
// They are not on any live path. Each deserializes its request BY VALUE into a
// stack local — `SetParametersRequest` measures 1,192,968 bytes — and boxes
// its reply, which is the pair of problems W1' removed.

/// Handle GetParameters service request
///
/// Returns `Box<Response>` because the response type contains large heapless arrays
/// (~1MB+ for Vec<ParameterValue, 64>) that would overflow the stack.
/// Test oracle only; the live path is the streaming handler above.
#[cfg(test)]
pub fn handle_get_parameters(
    server: &ParameterServer,
    node: NodeKey,
    request: &GetParametersRequest,
) -> Box<GetParametersResponse> {
    let mut response = Box::new(GetParametersResponse::default());
    if request_names_an_undeclared_parameter(server, node, request.names.iter().map(|n| n.as_str()))
    {
        return response;
    }

    for name in request.names.iter() {
        // issue 0323 — a stored value that does not fit the RESPONSE message's
        // capacity replies NOT_SET rather than a silently shortened value.
        // GetParameters has no per-parameter error channel, so "not set" is
        // the only in-protocol way to avoid handing back a plausible-looking
        // truncation; a client can tell that apart from a real value, which it
        // could not do before.
        let value = server
            .get(node, name.as_str())
            .and_then(|v| to_rcl_value(v).ok())
            .unwrap_or_else(|| {
                // Return NOT_SET for unknown parameters
                ParameterValue {
                    type_: 0,
                    ..Default::default()
                }
            });
        let _ = response.values.push(value);
    }

    response
}

/// Handle SetParameters service request
///
/// Returns `Box<Response>` because request/response types contain large heapless arrays.
/// Test oracle only; the live path is the streaming handler above.
#[cfg(test)]
pub fn handle_set_parameters(
    server: &mut ParameterServer,
    node: NodeKey,
    request: &SetParametersRequest,
) -> Box<SetParametersResponse> {
    let mut response = Box::new(SetParametersResponse::default());

    for param in request.parameters.iter() {
        // issue 0323 — an over-capacity or unknown-type value is REJECTED
        // here. It used to be truncated and then reported as success, so a
        // client believed it had set a long string or a 40-element array while
        // the node held a prefix.
        let value = match from_rcl_value(&param.value) {
            Ok(v) => v,
            Err(e) => {
                let _ = response.results.push(conversion_failure_result(e));
                continue;
            }
        };
        let name = param.name.as_str();
        let result = apply_one(server, node, name, &value);
        let mut buf = heapless::String::new();
        let mut set_result = to_rcl_set_result(result);
        set_result.reason.clear();
        let _ = set_result
            .reason
            .push_str(refusal_reason(server, node, name, &value, result, &mut buf));
        let _ = response.results.push(set_result);
    }

    response
}

/// Handle SetParametersAtomically service request
///
/// Returns `Box<Response>` because request/response types contain large heapless arrays.
/// Test oracle only; the live path is the streaming handler above.
#[cfg(test)]
pub fn handle_set_parameters_atomically(
    server: &mut ParameterServer,
    node: NodeKey,
    request: &SetParametersAtomicallyRequest,
) -> Box<SetParametersAtomicallyResponse> {
    let mut response = Box::new(SetParametersAtomicallyResponse::default());

    // phase-417 W4.a — check-all-then-apply-all lives in the STORE now
    // (`ParameterServer::apply_atomically`), because W4.a gave every language
    // a local atomic set and a second copy of the two passes here is how the
    // wire and the local call come to disagree about what "atomic" means.
    //
    // issue 0323 — a value that does not convert (over the store's capacity)
    // fails the batch rather than applying truncated with `successful = true`.
    // That is what the `None` element means to `apply_atomically`.
    let verdict = server.apply_atomically(
        node,
        request.parameters.iter().map(|param| {
            from_rcl_value(&param.value)
                .ok()
                .map(|v| (param.name.as_str(), v))
        }),
    );

    if verdict.is_ok() {
        response.result.successful = true;
    } else {
        response.result.successful = false;
        let _ = response
            .result
            .reason
            .push_str("One or more parameters could not be set");
    }

    response
}

/// Handle ListParameters service request
///
/// Returns `Box<Response>` because response type contains large heapless arrays (~32KB).
/// Test oracle only; the live path is the streaming handler above.
#[cfg(test)]
pub fn handle_list_parameters(
    server: &ParameterServer,
    node: NodeKey,
    request: &ListParametersRequest,
) -> Box<ListParametersResponse> {
    let mut response = Box::new(ListParametersResponse::default());

    // Collect parameter names
    let mut names: heapless::Vec<heapless::String<256>, MAX_PARAMS_PER_REQUEST> =
        heapless::Vec::new();
    let mut prefixes: heapless::Vec<heapless::String<256>, MAX_PARAMS_PER_REQUEST> =
        heapless::Vec::new();

    let filters: heapless::Vec<&str, MAX_PARAMS_PER_REQUEST> =
        request.prefixes.iter().map(|p| p.as_str()).collect();
    for param in server.iter(node) {
        let name = param.name.as_str();
        // Issue 2639 -- rclcpp's selection (`list_selects`).
        if list_selects(
            name,
            filters.iter().copied(),
            request.depth,
            filters.is_empty(),
        ) {
            let mut n = heapless::String::new();
            let _ = n.push_str(name);
            let _ = names.push(n);

            // Extract prefix (everything up to the last dot)
            if let Some(dot_pos) = name.rfind('.') {
                let prefix = &name[..dot_pos];
                let mut p = heapless::String::new();
                let _ = p.push_str(prefix);
                // Only add if not already present
                if !prefixes.iter().any(|existing| existing.as_str() == prefix) {
                    let _ = prefixes.push(p);
                }
            }
        }
    }

    response.result.names = names;
    response.result.prefixes = prefixes;

    response
}

/// Handle DescribeParameters service request
///
/// Returns `Box<Response>` because response type contains large heapless arrays (~50KB).
/// Test oracle only; the live path is the streaming handler above.
#[cfg(test)]
pub fn handle_describe_parameters(
    server: &ParameterServer,
    node: NodeKey,
    request: &DescribeParametersRequest,
) -> Box<DescribeParametersResponse> {
    let mut response = Box::new(DescribeParametersResponse::default());
    if request_names_an_undeclared_parameter(server, node, request.names.iter().map(|n| n.as_str()))
    {
        return response;
    }

    for name in request.names.iter() {
        let descriptor = if let Some(desc) = server.get_descriptor(node, name.as_str()) {
            to_rcl_descriptor(name.as_str(), desc)
        } else if let Some(param) = server.get_parameter(node, name.as_str()) {
            // Create a minimal descriptor from the parameter
            let mut d = ParameterDescriptor::default();
            let _ = d.name.push_str(name.as_str());
            d.type_ = type_to_u8(param.param_type());
            d
        } else {
            // Unknown parameter - return empty descriptor
            let mut d = ParameterDescriptor::default();
            let _ = d.name.push_str(name.as_str());
            d.type_ = 0; // NOT_SET
            d
        };
        let _ = response.descriptors.push(descriptor);
    }

    response
}

/// Handle GetParameterTypes service request
///
/// Returns `Box<Response>` for API consistency with other handlers.
/// Test oracle only; the live path is the streaming handler above.
#[cfg(test)]
pub fn handle_get_parameter_types(
    server: &ParameterServer,
    node: NodeKey,
    request: &GetParameterTypesRequest,
) -> Box<GetParameterTypesResponse> {
    let mut response = Box::new(GetParameterTypesResponse::default());
    if request_names_an_undeclared_parameter(server, node, request.names.iter().map(|n| n.as_str()))
    {
        return response;
    }

    for name in request.names.iter() {
        let type_code = server
            .get_type(node, name.as_str())
            .map(type_to_u8)
            .unwrap_or(0); // NOT_SET for unknown
        let _ = response.types.push(type_code);
    }

    response
}

// ═══════════════════════════════════════════════════════════════════════════
// PARAMETER SERVICE SERVERS
// ═══════════════════════════════════════════════════════════════════════════

use nros_rmw::ServiceTrait;

// PARAM_SERVICE_BUFFER_SIZE is generated by build.rs from the
// NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES env var (default 4096).
pub use crate::config::PARAM_SERVICE_BUFFER_SIZE;

/// How many zenoh queryables the ROS parameter services claim on a node.
///
/// A service server IS a queryable, so this number is a term in
/// every service-buffer pool the RMW sizes. It had SIX spellings and no
/// definition: the count of `create_param_srv::<_>` statements in
/// `executor/spin.rs`, two doc comments, `nros-zpico-build`'s default-picking
/// comment, the RMW's own exhaustion message, and CLAUDE.md. Two of them had
/// already drifted to the wrong value for the lifecycle sibling.
///
/// Kept BESIDE the code that creates them, not in the RMW: only the runtime
/// knows it creates these on the node's behalf. Deriving the number from the
/// user's entity set is a known defect — codegen sees the application's
/// services and never these.
///
/// Gated with the same `param-services` feature that compiles the servers, so
/// an image without it contributes zero rather than eleven.
/// `check-infra-queryable-counts` holds it to the number of creation sites.
pub const PARAM_SERVICE_QUERYABLES: usize = 6;

// issue 2493 -- per node since then; one per executor before.
/// Publishers the parameter family claims PER NODE: one `/parameter_events`
/// writer for each node that serves parameters (as stock: the
/// graph lists every node as a publisher of the topic). It was one per
/// executor until then, announced under the first node only. VOLATILE
/// (`parameter_events_default`), so each costs a publisher handle and a
/// liveliness token and NO queryable; a backend may back the writers of one
/// session with a single transport publisher (the zenoh shim does).
///
/// Same feature as the services, so an image without `param-services` pays
/// nothing. `check-infra-queryable-counts` holds it to the
/// `create_param_event_pub` creation sites, and the entity inventory and the
/// zenoh liveliness default multiply it by the parameter nodes.
pub const PARAM_EVENT_PUBLISHERS: usize = 1;

/// phase-446 F3 -- whether [`param_service_buffer_bytes`] was derived from the
/// contract rather than configured.
pub(crate) const fn param_service_buffer_derived() -> bool {
    crate::config::DECLARED_PARAM_SERVICE_SHAPES.is_some()
        && !crate::config::PARAM_SERVICE_BUFFER_STATED
}

/// The overflow log's account of where the buffer's size came from.
const fn param_service_buffer_origin() -> &'static str {
    // phase-446 F3.
    if param_service_buffer_derived() {
        " The size was DERIVED from the contract's declared parameters, so \
         this message carries more, or longer, parameters than the contract declares."
    } else {
        ""
    }
}

/// How many rings the parameter family needs: one per queryable, over every
/// node one executor can serve.
///
/// ZERO while no backend the runtime can reach accepts a caller-owned ring
/// ([`nros_rmw::Session::SUPPORTS_CALLER_INBOX`]), because a static nothing can
/// register is RAM every image pays for nothing -- the exact cost this wave
/// exists to remove. The geometry above is computed and asserted either way,
/// so the size an image WILL pay is a compile-time fact before the ring is
/// reachable rather than after.
///
/// **What "reachable" is waiting on.** `nros-node` speaks to its backend
/// through `nros-rmw-cffi`'s C vtable, and `rmw_vtable.create_service` has no
/// argument that carries a ring. The zenoh shim's side has been caller-visible
/// since W1 (`InboxSpec::Caller`); the ABI slot between them is not this
/// wave's to add (`packages/core/nros-rmw-abi/include/nros/`), and neither is
/// the registration call site (`executor/spin.rs`).
pub const PARAM_INBOX_COUNT: usize =
    if <crate::session::ConcreteSession as nros_rmw::Session>::SUPPORTS_CALLER_INBOX {
        PARAM_SERVICE_QUERYABLES * MAX_SERVICE_SETS
    } else {
        0
    };

/// The parameter family's rings: `PARAM_INBOX_DEPTH` slots of
/// [`PARAM_INBOX_SLOT_BYTES`] bytes per queryable.
///
/// `static`, not heap, for the reason every payload buffer is kept
/// static: the Zephyr heap gate prices `arena + 24576 <= NROS_MEMORY_HEAP_BYTES`
/// and a new term in it is a new way for an image to stop linking.
pub static PARAM_INBOX: [nros_rmw::CallerInboxStorage<PARAM_INBOX_SLOT_BYTES, PARAM_INBOX_DEPTH>;
    PARAM_INBOX_COUNT] = [const { nros_rmw::CallerInboxStorage::new() }; PARAM_INBOX_COUNT];

/// What one parameter-service queryable's ring costs at this image's geometry.
/// The number `just mem-report` prices from the ELF; stated here so a reader
/// can check the map against the knobs.
pub const PARAM_INBOX_BYTES_PER_QUERYABLE: usize =
    nros_rmw::CallerInboxStorage::<PARAM_INBOX_SLOT_BYTES, PARAM_INBOX_DEPTH>::BYTES;

/// Issue 1270 -- ONE request buffer and ONE reply buffer, shared by every
/// parameter service of an executor.
///
/// Every set of six is polled from the one spin, serially, and each request is
/// taken, answered and sent before the next is read
/// (`ServiceTrait::handle_request_raw`), so no two services ever hold a buffer
/// at the same time. Until this each service OWNED a pair: 6 x (4,096 + 4,096)
/// = 49,152 bytes per node, 196,608 on the four-node image the issue measured
/// -- more than that board's whole heap. It is 8,192 bytes per executor now,
/// however many nodes it serves.
///
/// Slices rather than arrays, so no frame ever holds them by value (issue
/// 0756), and sized by an argument so a test can reach the overflow path with
/// a small one.
///
/// Issue 1812 — CARVED from the executor backing (a [`ParamHome`]) whenever
/// the backing carves a parameter store; the heap pair below is the `alloc`
/// fallback for an executor opened with a sizing that carves none.
pub(crate) struct ParamServiceBuffers<'s> {
    request: Placed<'s, [u8]>,
    reply: Placed<'s, [u8]>,
}

impl<'s> ParamServiceBuffers<'s> {
    /// Where the request buffer lives — for the tests that prove a carved
    /// pair is the backing's. Those tests are mock-session only.
    #[cfg(all(test, not(feature = "rmw-cffi")))]
    pub(crate) fn request_addr(&self) -> usize {
        self.request.as_ptr() as usize
    }

    /// The reply buffer, which `/parameter_events` encodes into between
    /// service requests (phase-491 W3): the services are answered serially and
    /// the flush runs outside them, so the two never overlap.
    pub(crate) fn reply_mut(&mut self) -> &mut [u8] {
        &mut self.reply
    }

    /// A pair over memory the caller already owns (issue 1812).
    pub(crate) fn carved(request: &'s mut [u8], reply: &'s mut [u8]) -> Self {
        Self {
            request: Placed::Carved(request),
            reply: Placed::Carved(reply),
        }
    }

    /// A pair of `bytes` each, or `None` if the heap cannot hold them.
    ///
    /// Issue 1551 — fallible. This runs from `reconcile_parameter_services`,
    /// which has an error return, and at 2 x 4,096 bytes it is the largest
    /// Rust allocation on the entity-creation path; `vec![0; n]` would instead
    /// abort through libstd's OOM hook (issue 0589's recursion on Zephyr
    /// `native_sim`).
    #[cfg(feature = "alloc")]
    pub(crate) fn try_with_capacity(bytes: usize) -> Option<Self> {
        Some(Self {
            request: Placed::Heap(nros_rmw::fallible::try_zeroed_bytes(bytes)?),
            reply: Placed::Heap(nros_rmw::fallible::try_zeroed_bytes(bytes)?),
        })
    }
}

/// One parameter service server that owns NO buffer (issue 1270).
///
/// `Svc` records which of the six this is, so the set's constructor cannot be
/// handed them in the wrong order. The handler that answers it is chosen by
/// field in [`ParameterServiceServers::process`].
pub(crate) struct ParamServiceHandle<Svc> {
    handle: crate::session::RmwServiceServer,
    _svc: core::marker::PhantomData<Svc>,
}

impl<Svc> ParamServiceHandle<Svc> {
    pub(crate) fn new(handle: crate::session::RmwServiceServer) -> Self {
        Self {
            handle,
            _svc: core::marker::PhantomData,
        }
    }

    fn has_request(&self) -> bool {
        use nros_rmw::ServiceTrait as _;
        self.handle.has_request()
    }
}

type ParamServer<Svc> = ParamServiceHandle<Svc>;

/// The six, in the order [`ParameterServiceServers::process`] polls them. The
/// discriminant is the service's slot in the once-only report mask.
#[derive(Clone, Copy)]
pub(crate) enum ParamService {
    Get,
    Set,
    SetAtomically,
    List,
    Describe,
    GetTypes,
}

impl ParamService {
    /// Every service, in polling order.
    pub(crate) const ALL: [Self; 6] = [
        Self::Get,
        Self::Set,
        Self::SetAtomically,
        Self::List,
        Self::Describe,
        Self::GetTypes,
    ];

    /// The service name under the node, as a ROS 2 tool addresses it.
    fn suffix(self) -> &'static str {
        match self {
            ParamService::Get => "get_parameters",
            ParamService::Set => "set_parameters",
            ParamService::SetAtomically => "set_parameters_atomically",
            ParamService::List => "list_parameters",
            ParamService::Describe => "describe_parameters",
            ParamService::GetTypes => "get_parameter_types",
        }
    }
}

/// Issue 1271 -- why a taken request got no reply.
///
/// Split by what the READER of the log line can do about it: a wire cap is
/// fixed, the buffer is a knob, and a transport failure is neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParamServiceFailure {
    /// The request did not deserialize: malformed, or a NAME-list request past
    /// a fixed wire cap ([`WIRE_SEQ_CAP`] elements, [`WIRE_STRING_CAP`]-byte
    /// strings). A set request past a cap is answered instead (issue 1271).
    Malformed,
    /// The request is larger than the EXECUTOR's request buffer: the backend
    /// held it and said how much room it needed (`BufferTooSmall`).
    RequestTooLarge,
    /// Issue 1352 -- the request never reached the executor: the TRANSPORT's
    /// inbox slot was too small and the backend dropped it on arrival
    /// (`MessageTooLarge`). The executor's buffer was not the limit, so the
    /// knob that line used to name (`NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES`) could
    /// not help. Measured on zenoh: a 2,411-byte `set_parameters` dropped by a
    /// 1,024 B inbox slot was reported as "larger than the 4096-byte request
    /// buffer".
    InboxOverflow,
    /// The reply did not fit the reply buffer. The handlers stream the reply
    /// into it, so a write past its end is a serialization error.
    ReplyTooLarge,
    /// Anything else: the backend refused the take or the send.
    Transport,
}

impl ParamServiceFailure {
    fn of(e: &TransportError) -> Self {
        match e {
            TransportError::DeserializationError => Self::Malformed,
            TransportError::BufferTooSmall | TransportError::TooLarge => Self::RequestTooLarge,
            TransportError::MessageTooLarge => Self::InboxOverflow,
            TransportError::SerializationError => Self::ReplyTooLarge,
            _ => Self::Transport,
        }
    }
}

/// Bits per service in [`ParameterServiceServers::reported`]: one per
/// [`ParamServiceFailure`] kind.
const FAILURE_KINDS: u32 = 5;

/// Holds the 6 ROS 2 parameter service servers for a node.
///
/// These servers handle `ros2 param` CLI interactions:
/// - `get_parameters` / `set_parameters` / `set_parameters_atomically`
/// - `list_parameters` / `describe_parameters` / `get_parameter_types`
///
/// The set holds six backend handles and NO buffer. The
/// executor answers every set through one [`ParamServiceBuffers`] pair, where
/// each server used to carry its own (6 x 8 KiB per node at the default).
pub struct ParameterServiceServers {
    /// phase-426 W1 — the node this SET of six serves. It is fixed at
    /// registration and travels with the servers, so a handler can never read
    /// the store without saying whose parameters it means. W3 registers one
    /// set per node; today there is one set, on the executor's primary node.
    node: NodeKey,
    get_parameters: ParamServer<GetParameters>,
    set_parameters: ParamServer<SetParameters>,
    set_parameters_atomically: ParamServer<SetParametersAtomically>,
    list_parameters: ParamServer<ListParameters>,
    describe_parameters: ParamServer<DescribeParameters>,
    get_parameter_types: ParamServer<GetParameterTypes>,
    /// Issue 1271 -- the node's fully qualified name, so a dropped request is
    /// reported against the service a ROS 2 tool actually called.
    fqn: crate::names::ResolvedName,
    /// Issue 1271 -- which (service, failure kind) pairs have been logged.
    /// Bit `service * FAILURE_KINDS + kind`, 36 bits, hence `u64`. Never
    /// cleared: the cause is a cap
    /// or a knob, neither of which changes while the image runs, so a second
    /// line would only repeat the first.
    reported: u64,
}

impl ParameterServiceServers {
    /// The service name of each of the six.
    fn names(&self) -> [&str; 6] {
        [
            self.get_parameters.handle.service_name(),
            self.set_parameters.handle.service_name(),
            self.set_parameters_atomically.handle.service_name(),
            self.list_parameters.handle.service_name(),
            self.describe_parameters.handle.service_name(),
            self.get_parameter_types.handle.service_name(),
        ]
    }

    /// Whether one of the six is `service`, a resolved name.
    pub(crate) fn serves(&self, service: &str) -> bool {
        self.names().contains(&service)
    }

    /// The node the six belong to.
    pub(crate) fn node(&self) -> NodeKey {
        self.node
    }

    /// Process all six, answering at most one pending request each, through
    /// the executor's shared `buffers` (issue 1270).
    ///
    /// Uses split borrows: the `server` parameter provides mutable access to the
    /// `ParameterServer` while `self` provides access to the service servers.
    ///
    /// Returns the number of requests ANSWERED. A request that could not be
    /// answered is not counted and does not stop the pass: it is logged once
    /// per service and failure kind ([`Self::note_failure`], issue 1271) and
    /// the next service is polled. It used to end the pass with `?`, and both
    /// spin sites then discarded the error, so the client timed out and
    /// nothing on the image said why.
    #[cfg(all(test, not(feature = "rmw-cffi")))]
    pub(crate) fn process(
        &mut self,
        server: &mut ParameterServer,
        staged: &mut InternalValue,
        buffers: &mut ParamServiceBuffers<'_>,
    ) -> usize {
        ParamService::ALL
            .into_iter()
            .filter(|&which| matches!(self.process_one(which, server, staged, buffers), Ok(true)))
            .count()
    }

    // GitHub #6820.
    /// Take at most one request of service `which`: `Ok(true)` when it was
    /// answered, `Ok(false)` when there was none. On an error, logged here,
    /// its callbacks may have run. One service at a time, so a pass that
    /// shares its executor can give up the lock between two requests.
    pub(crate) fn process_one(
        &mut self,
        which: ParamService,
        server: &mut ParameterServer,
        staged: &mut InternalValue,
        buffers: &mut ParamServiceBuffers<'_>,
    ) -> Result<bool, TransportError> {
        // phase-426 W1 — every handler below is scoped to THIS set's node, so
        // a sibling node's identically-named parameter is invisible to it.
        let node = self.node;
        let request: &mut [u8] = &mut buffers.request;
        let reply: &mut [u8] = &mut buffers.reply;
        let cap = reply.len();

        // phase-382 W1' — every one of these STREAMS. `handle_request_boxed`
        // boxed only the reply and left the request as a by-value stack local,
        // so `ros2 param set` put 1.19 MB on the calling task's stack.
        let r = match which {
            ParamService::Get => self.get_parameters.handle.handle_request_raw(
                &mut request[..],
                &mut reply[..],
                |reader, writer| stream_get_parameters(server, node, reader, writer),
            ),
            ParamService::Set => self.set_parameters.handle.handle_request_raw(
                &mut request[..],
                &mut reply[..],
                |reader, writer| stream_set_parameters(server, staged, node, reader, writer),
            ),
            ParamService::SetAtomically => self
                .set_parameters_atomically
                .handle
                .handle_request_raw(&mut request[..], &mut reply[..], |reader, writer| {
                    stream_set_parameters_atomically(server, staged, node, reader, writer)
                }),
            ParamService::List => self.list_parameters.handle.handle_request_raw(
                &mut request[..],
                &mut reply[..],
                |reader, writer| stream_list_parameters(server, node, reader, writer),
            ),
            ParamService::Describe => self.describe_parameters.handle.handle_request_raw(
                &mut request[..],
                &mut reply[..],
                |reader, writer| stream_describe_parameters(server, node, reader, writer),
            ),
            ParamService::GetTypes => self.get_parameter_types.handle.handle_request_raw(
                &mut request[..],
                &mut reply[..],
                |reader, writer| stream_get_parameter_types(server, node, reader, writer),
            ),
        };
        if let Err(e) = &r {
            // phase-461 W4 -- an inbox overflow keeps the request's length in
            // the backend, so the line can say how big it was.
            let request_len = matches!(e, TransportError::MessageTooLarge)
                .then(|| self.refused_request_len(which))
                .flatten();
            self.note_failure(which, e, cap, request_len);
        }
        r
    }

    /// The length of the request `service`'s last take refused, when its
    /// backend knows it (`ServiceTrait::refused_request_len`).
    fn refused_request_len(&self, service: ParamService) -> Option<usize> {
        match service {
            ParamService::Get => self.get_parameters.handle.refused_request_len(),
            ParamService::Set => self.set_parameters.handle.refused_request_len(),
            ParamService::SetAtomically => {
                self.set_parameters_atomically.handle.refused_request_len()
            }
            ParamService::List => self.list_parameters.handle.refused_request_len(),
            ParamService::Describe => self.describe_parameters.handle.refused_request_len(),
            ParamService::GetTypes => self.get_parameter_types.handle.refused_request_len(),
        }
    }

    /// Issue 1271 -- report a request that got no reply, ONCE per service and
    /// failure kind, naming the cap it hit and the knob that moves it.
    ///
    /// The client sees only a timeout, so this line is the one place the
    /// cause is stated. Once, because a request that overflowed will overflow
    /// again every time a tool retries it.
    #[cold]
    #[inline(never)]
    fn note_failure(
        &mut self,
        service: ParamService,
        e: &TransportError,
        cap: usize,
        request_len: Option<usize>,
    ) {
        let kind = ParamServiceFailure::of(e);
        let bit = 1u64 << (service as u32 * FAILURE_KINDS + kind as u32);
        if self.reported & bit != 0 {
            return;
        }
        self.reported |= bit;
        let fqn = self.fqn.as_str();
        let svc = service.suffix();
        match kind {
            // issue 1271
            ParamServiceFailure::Malformed => nros_log::log_error!(
                nros_log::get_logger("nros"),
                "parameter service {}/{}: a request was dropped with no reply -- it did not \
                 deserialize. A name-list request may carry at most {} names and {}-byte \
                 strings (fixed wire caps). The client times out. Logged once for this service.",
                fqn,
                svc,
                WIRE_SEQ_CAP,
                WIRE_STRING_CAP
            ),
            // issue 1271
            ParamServiceFailure::RequestTooLarge => nros_log::log_error!(
                nros_log::get_logger("nros"),
                "parameter service {}/{}: a request was dropped with no reply -- it is larger \
                 than the {}-byte request buffer. Raise NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES.{} The \
                 client times out. Logged once for this service.",
                fqn,
                svc,
                cap,
                param_service_buffer_origin()
            ),
            // nros-log truncates a line at its buffer, so the knobs come FIRST:
            // the first version of this line was cut before naming them.
            // phase-461 W4 -- with the request's length when the backend kept
            // it (zenoh does), so the line carries both numbers a reader needs:
            // what arrived, and the knob that sizes the inbox it did not fit.
            // issues 1352, 1722
            ParamServiceFailure::InboxOverflow => match request_len {
                Some(len) => nros_log::log_error!(
                    nros_log::get_logger("nros"),
                    "param service {}/{}: a {} B request dropped by the TRANSPORT inbox (not \
                     the {} B executor buffer). NROS_PARAMS_SERVICE_INBOX_BYTES; zenoh also \
                     NROS_SERVICE_INBOX_BYTES, xrce NROS_XRCE_SERVICE_REQUEST_BUFFER_BYTES; \
                     or declare `params:`",
                    fqn,
                    svc,
                    len,
                    cap
                ),
                None => nros_log::log_error!(
                    nros_log::get_logger("nros"),
                    "param service {}/{}: request dropped by the TRANSPORT inbox (not the {} \
                     B executor buffer). NROS_PARAMS_SERVICE_INBOX_BYTES; zenoh also \
                     NROS_SERVICE_INBOX_BYTES, xrce NROS_XRCE_SERVICE_REQUEST_BUFFER_BYTES; or \
                     declare `params:`",
                    fqn,
                    svc,
                    cap
                ),
            },
            // issue 1271
            ParamServiceFailure::ReplyTooLarge => nros_log::log_error!(
                nros_log::get_logger("nros"),
                "parameter service {}/{}: a request was dropped with no reply -- the reply does \
                 not fit the {}-byte reply buffer. Raise NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES, or ask \
                 for fewer parameters per call.{} The client times out. Logged once for this \
                 service.",
                fqn,
                svc,
                cap,
                param_service_buffer_origin()
            ),
            // issue 1271
            ParamServiceFailure::Transport => nros_log::log_error!(
                nros_log::get_logger("nros"),
                "parameter service {}/{}: a request was dropped with no reply -- the transport \
                 failed ({:?}). Logged once for this service.",
                fqn,
                svc,
                e
            ),
        }
    }
}

impl ParameterServiceServers {
    // GitHub #6860.
    /// Whether one of the six has a request waiting.
    pub(crate) fn has_request(&self) -> bool {
        self.get_parameters.has_request()
            || self.set_parameters.has_request()
            || self.set_parameters_atomically.has_request()
            || self.list_parameters.has_request()
            || self.describe_parameters.has_request()
            || self.get_parameter_types.has_request()
    }

    /// phase-426 W3 — which node this set of six serves.
    ///
    /// The executor holds one set PER NODE, so "have I already registered
    /// for this node?" is a question the reconcile pass asks every spin. The
    /// key lives on the set that owns it rather than in a parallel list beside
    /// it: two containers agreeing about the same identity is the shape that
    /// drifts.
    pub(crate) fn param_node(&self) -> NodeKey {
        self.node
    }

    /// Issue 2387 -- build a set of six IN PLACE, at `slot`.
    ///
    /// `create` makes the backend handle of one service; the six are created
    /// in [`ParameterServiceServers::process`]'s order and each is written
    /// straight into its field. Building the set by value and moving it into
    /// the executor's inline table (what the removed `new` did) put the whole
    /// set -- six backend handles and the node's name -- on the registering
    /// thread's stack more than once, and that overflowed the S32K344
    /// island's 16 KiB main during entity registration (a `memcpy` into the
    /// stack guard on the QEMU island).
    ///
    /// On `Err` nothing is left at `slot`: the handles already created are
    /// dropped (which undeclares them) before the error is returned.
    ///
    /// # Safety
    ///
    /// `slot` must be valid for writes of one `ParameterServiceServers` and
    /// must not hold a live value (it is overwritten, not dropped). On `Ok`
    /// the slot holds an initialised set the caller now owns.
    pub(crate) unsafe fn init_at<E>(
        slot: *mut Self,
        node: NodeKey,
        fqn: &str,
        mut create: impl FnMut(ParamService) -> Result<crate::session::RmwServiceServer, E>,
    ) -> Result<(), E> {
        use core::ptr::{addr_of_mut, drop_in_place};
        const ORDER: [ParamService; 6] = [
            ParamService::Get,
            ParamService::Set,
            ParamService::SetAtomically,
            ParamService::List,
            ParamService::Describe,
            ParamService::GetTypes,
        ];
        for (written, svc) in ORDER.iter().copied().enumerate() {
            let handle = match create(svc) {
                Ok(handle) => handle,
                Err(e) => {
                    // SAFETY: exactly the first `written` handle fields were
                    // written by the passes before this one.
                    unsafe {
                        for done in ORDER.iter().take(written) {
                            match done {
                                ParamService::Get => {
                                    drop_in_place(addr_of_mut!((*slot).get_parameters))
                                }
                                ParamService::Set => {
                                    drop_in_place(addr_of_mut!((*slot).set_parameters))
                                }
                                ParamService::SetAtomically => {
                                    drop_in_place(addr_of_mut!((*slot).set_parameters_atomically))
                                }
                                ParamService::List => {
                                    drop_in_place(addr_of_mut!((*slot).list_parameters))
                                }
                                ParamService::Describe => {
                                    drop_in_place(addr_of_mut!((*slot).describe_parameters))
                                }
                                ParamService::GetTypes => {
                                    drop_in_place(addr_of_mut!((*slot).get_parameter_types))
                                }
                            }
                        }
                    }
                    return Err(e);
                }
            };
            // SAFETY: `slot` is valid for writes (the caller's contract); each
            // field is written once, and none of them held a live value.
            unsafe {
                match svc {
                    ParamService::Get => {
                        addr_of_mut!((*slot).get_parameters).write(ParamServiceHandle::new(handle))
                    }
                    ParamService::Set => {
                        addr_of_mut!((*slot).set_parameters).write(ParamServiceHandle::new(handle))
                    }
                    ParamService::SetAtomically => addr_of_mut!((*slot).set_parameters_atomically)
                        .write(ParamServiceHandle::new(handle)),
                    ParamService::List => {
                        addr_of_mut!((*slot).list_parameters).write(ParamServiceHandle::new(handle))
                    }
                    ParamService::Describe => addr_of_mut!((*slot).describe_parameters)
                        .write(ParamServiceHandle::new(handle)),
                    ParamService::GetTypes => addr_of_mut!((*slot).get_parameter_types)
                        .write(ParamServiceHandle::new(handle)),
                }
            }
        }
        // SAFETY: as above. The plain fields go last, so a failure above
        // leaves nothing to drop but the handles. The name is copied into the
        // slot's own string rather than built on the stack and moved in.
        unsafe {
            addr_of_mut!((*slot).node).write(node);
            let name = addr_of_mut!((*slot).fqn);
            name.write(crate::names::ResolvedName::new());
            // `fqn` is a `ResolvedName`'s text at the caller, so it fits.
            let _ = (*name).push_str(fqn);
            addr_of_mut!((*slot).reported).write(0);
        }
        Ok(())
    }
}

/// Issue 1268 -- why a node has no parameter services.
///
/// Recorded where the failure happens, because that is the only place that
/// knows both the node and which of the six was being created. `permanent`
/// asks one question: can a retry change this? A transport that refuses the
/// TYPE, or whose service table is full, answers no — both are properties of the
/// build, not of when you ask — so the spin stops retrying rather than running
/// six `create_service` calls per spin for the life of the image.
/// `NodeError::is_permanent_refusal` is the rule.
pub(crate) struct ParamServiceReconcileFailure {
    /// The node the six would have been published under.
    pub(crate) node_fqn: heapless::String<256>,
    /// Which of the six, as its service-name suffix (`"list_parameters"`).
    pub(crate) service: &'static str,
    /// Whether a later spin could succeed where this one failed.
    pub(crate) permanent: bool,
}

/// phase-491 W3 (RFC-0105 D8) — encode ONE `rcl_interfaces/msg/ParameterEvent`
/// carrying one parameter, straight from the store into `buf`. The message
/// struct is never built: its three sequences of `Parameter` would be the
/// largest value in the image. Returns the encoded length, or `None` when the
/// event does not fit `buf`.
///
/// `value` is the parameter's CURRENT value (`None` for a deletion, which
/// carries the name with a `NOT_SET` value, as rclcpp's handler reads it).
///
/// Issue 2023 — `ParameterEventKind::Announce` (a node's start-up event while
/// it holds no parameter) fills no slot: three empty lists.
///
/// A value that does not fit is REFUSED (`None`), never truncated: a
/// half-written `Parameter` would be a malformed sample. The caller counts it
/// and logs it, naming `NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES`.
pub(crate) fn encode_parameter_event(
    buf: &mut [u8],
    stamp_ns: u64,
    node_fqn: &str,
    kind: nros_params::ParameterEventKind,
    name: &str,
    value: Option<&InternalValue>,
) -> Option<usize> {
    use nros_params::ParameterEventKind as K;
    let mut w = CdrWriter::new_with_header(buf).ok()?;
    // builtin_interfaces/Time
    w.write_i32((stamp_ns / 1_000_000_000) as i32).ok()?;
    w.write_u32((stamp_ns % 1_000_000_000) as u32).ok()?;
    w.write_string(node_fqn).ok()?;
    for slot in [K::New, K::Changed, K::Deleted] {
        if slot != kind {
            w.write_sequence_len(0).ok()?;
            continue;
        }
        w.write_sequence_len(1).ok()?;
        w.write_string(name).ok()?;
        let value = value.unwrap_or(&InternalValue::NotSet);
        if !value_fits_wire(value) {
            return None;
        }
        write_parameter_value(&mut w, value).ok()?;
    }
    Some(w.position())
}

/// #5771 -- queue one `set_parameters` request (`name` = the integer `value`)
/// on `set`'s mock server, for an executor-level test that drives the
/// request through a pass. The server handle is this module's alone.
#[cfg(all(test, not(feature = "rmw-cffi")))]
pub(crate) fn queue_set_integer(set: &ParameterServiceServers, name: &str, value: i64) {
    use nros_core::Serialize;
    let mut request = Box::new(SetParametersRequest::default());
    let mut p = nros_rcl_interfaces::msg::Parameter::default();
    p.name.push_str(name).expect("name fits the wire message");
    p.value.type_ = 2; // PARAMETER_INTEGER
    p.value.integer_value = value;
    request.parameters.push(p).expect("one parameter fits");
    let mut buf = [0u8; 256];
    let mut w = CdrWriter::new_with_header(&mut buf).unwrap();
    request.serialize(&mut w).unwrap();
    let len = w.position();
    set.set_parameters.handle.load(buf, len);
}

#[cfg(test)]
mod tests {
    use super::*;
    use nros_rcl_interfaces::msg::Parameter;

    /// phase-426 W1 — the node these single-node oracles are about.
    const NODE: NodeKey = NodeKey::PRIMARY;

    /// A parameter server over freshly leaked heap storage.
    ///
    /// phase-382 W2' — the store is CALLER-OWNED now, so a test that wants a
    /// server has to place its slots somewhere. The factories below return
    /// the server by value, so the slots must outlive the frame that built
    /// them: leak one allocation, exactly as `Executor::leak_parameter_storage`
    /// does until W3' carves the table out of the executor backing.
    /// Initialising through the pointer keeps the 285 KB off the test
    /// thread's stack (issue 0756) rather than merely getting away with it.
    #[inline(never)]
    fn leaked_server() -> ParameterServer<'static> {
        let mut uninit = Box::<nros_params::ParameterStorage>::new_uninit();
        // Safety: `new_uninit` is correctly sized and aligned for this type,
        // and `init_in_place` writes every slot before `assume_init` observes
        // it.
        let table = unsafe {
            nros_params::ParameterStorage::init_in_place(uninit.as_mut_ptr());
            Box::leak(uninit.assume_init()).as_table()
        };
        ParameterServer::new_in(table)
    }

    /// Issue 1270 -- one node's set of six, over mock handles.
    #[cfg(not(feature = "rmw-cffi"))]
    fn one_set_of_six() -> ParameterServiceServers {
        let mut slot = MaybeUninit::<ParameterServiceServers>::uninit();
        // SAFETY: a fresh slot; `init_at` returned `Ok`, so it is initialised.
        unsafe {
            ParameterServiceServers::init_at(slot.as_mut_ptr(), NODE, "/probe", |_| {
                Ok::<_, ()>(crate::mock::MockServiceServer::new())
            })
            .unwrap();
            slot.assume_init()
        }
    }

    /// Issue 2387 -- a set built in place carries what it was given, and a
    /// failure part-way stops at the failing service and reports its error.
    #[cfg(not(feature = "rmw-cffi"))]
    #[test]
    fn a_set_is_built_in_place_and_a_failure_stops_it() {
        let set = one_set_of_six();
        assert_eq!(set.param_node(), NODE);
        assert_eq!(set.fqn.as_str(), "/probe");
        assert_eq!(set.reported, 0);

        let mut slot = MaybeUninit::<ParameterServiceServers>::uninit();
        let mut asked = 0;
        // SAFETY: a fresh slot; on `Err` nothing is left in it to drop.
        let r = unsafe {
            ParameterServiceServers::init_at(slot.as_mut_ptr(), NODE, "/probe", |svc| {
                asked += 1;
                match svc {
                    ParamService::List => Err("list"),
                    _ => Ok(crate::mock::MockServiceServer::new()),
                }
            })
        };
        assert_eq!(r.err(), Some("list"));
        assert_eq!(asked, 4, "get, set, set_atomically, then list fails");
    }

    /// Queue one `get_parameters` request for `name` on the set's mock server.
    #[cfg(not(feature = "rmw-cffi"))]
    fn queue_get(set: &ParameterServiceServers, name: &str) {
        use nros_core::Serialize;
        let mut request = alloc::boxed::Box::new(GetParametersRequest::default());
        let mut n = heapless::String::new();
        n.push_str(name).unwrap();
        request.names.push(n).unwrap();
        let mut buf = [0u8; 256];
        let mut w = nros_core::CdrWriter::new_with_header(&mut buf).unwrap();
        request.serialize(&mut w).unwrap();
        let len = w.position();
        set.get_parameters.handle.load(buf, len);
    }

    /// Issue 1270 -- a node's six carry handles and a name, and NO buffer.
    ///
    /// Each server owned a request and a reply buffer of
    /// `PARAM_SERVICE_BUFFER_SIZE` before: 63,992 bytes per node measured on
    /// the host mock build, 49,152 of them buffers. A set that grew a buffer
    /// back would cross this bound at the default size.
    #[test]
    fn a_node_s_six_services_carry_no_buffer_of_their_own() {
        let per_node = core::mem::size_of::<ParameterServiceServers>();
        let handles = 6 * core::mem::size_of::<crate::session::RmwServiceServer>();
        assert!(
            per_node < handles + PARAM_SERVICE_BUFFER_SIZE,
            "one node's parameter services are {per_node} bytes against {handles} of \
             backend handles: something in the set is buffer-sized again"
        );
    }

    /// Issue 1271 -- a reply past the shared buffer is refused, reported ONCE
    /// for that service as a reply overflow, and does not wedge the set: the
    /// same request is answered once the buffer fits it.
    /// Issue 1352 -- a request the TRANSPORT dropped (`MessageTooLarge`: its
    /// inbox slot could not hold it) is a different failure from one the
    /// executor's buffer could not hold (`BufferTooSmall`), and the log line
    /// for each names a different knob. They were one kind, so a 2,411-byte
    /// `set_parameters` dropped by zenoh's 1,024 B slot was reported as
    /// "larger than the 4096-byte request buffer. Raise
    /// NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES" -- a knob that could not help.
    #[cfg(not(feature = "rmw-cffi"))]
    #[test]
    fn an_inbox_drop_and_a_buffer_overflow_are_reported_as_different_kinds() {
        let mut server = leaked_server();
        let mut set = one_set_of_six();
        let mut buffers = ParamServiceBuffers::try_with_capacity(param_service_buffer_bytes())
            .expect("host heap");

        set.set_parameters
            .handle
            .load_error(TransportError::MessageTooLarge);
        set.get_parameters
            .handle
            .load_error(TransportError::BufferTooSmall);
        assert_eq!(set.process(&mut server, &mut staged(), &mut buffers), 0);

        let inbox = 1u64
            << (ParamService::Set as u32 * FAILURE_KINDS
                + ParamServiceFailure::InboxOverflow as u32);
        let buffer = 1u64
            << (ParamService::Get as u32 * FAILURE_KINDS
                + ParamServiceFailure::RequestTooLarge as u32);
        assert_eq!(
            set.reported,
            inbox | buffer,
            "MessageTooLarge is the transport's inbox (the line naming \
             NROS_PARAMS_SERVICE_INBOX_BYTES), BufferTooSmall is the executor's \
             buffer (the line naming NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES)"
        );
    }

    #[cfg(not(feature = "rmw-cffi"))]
    #[test]
    fn a_reply_past_the_shared_buffer_is_reported_once_and_answered_once_it_fits() {
        let mut server = leaked_server();
        let long = [b'x'; 200];
        let long = core::str::from_utf8(&long).unwrap();
        assert!(server.declare(NODE, "label", InternalValue::from_string(long).unwrap()));
        let mut set = one_set_of_six();

        // 64 bytes holds the request and cannot hold a 200-byte string value.
        let mut small = ParamServiceBuffers::try_with_capacity(64).expect("host heap");
        for _ in 0..2 {
            queue_get(&set, "label");
            assert_eq!(
                set.process(&mut server, &mut staged(), &mut small),
                0,
                "a reply that does not fit is not an answered request"
            );
        }
        assert!(
            set.get_parameters.handle.sent.borrow().is_empty(),
            "nothing may be sent for a reply that was cut off"
        );
        let reply_overflow = 1u64
            << (ParamService::Get as u32 * FAILURE_KINDS
                + ParamServiceFailure::ReplyTooLarge as u32);
        assert_eq!(
            set.reported, reply_overflow,
            "two overflows of one service are ONE report, classified as a reply \
             overflow (the kind whose log line names NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES)"
        );

        let mut fits = ParamServiceBuffers::try_with_capacity(param_service_buffer_bytes())
            .expect("host heap");
        queue_get(&set, "label");
        assert_eq!(set.process(&mut server, &mut staged(), &mut fits), 1);
        assert_eq!(set.get_parameters.handle.sent.borrow().len(), 1);
    }

    /// Issue 1270 -- two nodes' sets answer through ONE buffer pair: each is
    /// served in turn, and neither reply is lost to the other.
    #[cfg(not(feature = "rmw-cffi"))]
    #[test]
    fn two_nodes_share_one_buffer_pair() {
        let mut server = leaked_server();
        let second = NodeKey::new(1);
        assert!(server.declare(NODE, "speed", InternalValue::Double(1.0)));
        assert!(server.declare(second, "speed", InternalValue::Double(2.0)));
        let mut a = one_set_of_six();
        let mut b = one_set_of_six();
        b.node = second;

        let mut shared = ParamServiceBuffers::try_with_capacity(param_service_buffer_bytes())
            .expect("host heap");
        queue_get(&a, "speed");
        queue_get(&b, "speed");
        assert_eq!(a.process(&mut server, &mut staged(), &mut shared), 1);
        assert_eq!(b.process(&mut server, &mut staged(), &mut shared), 1);
        let (ra, rb) = (
            a.get_parameters.handle.sent.borrow()[0],
            b.get_parameters.handle.sent.borrow()[0],
        );
        assert_ne!(
            &ra.1[..ra.2],
            &rb.1[..rb.2],
            "each node's reply carries its own value, though both were written \
             through the same buffer"
        );
        assert_eq!(a.reported | b.reported, 0, "nothing failed");
    }

    #[test]
    fn test_value_conversion_bool() {
        let internal = InternalValue::Bool(true);
        let rcl = to_rcl_value(&internal).expect("value fits the wire message");
        assert_eq!(rcl.type_, 1);
        assert!(rcl.bool_value);

        let back = from_rcl_value(&rcl).expect("valid wire value");
        assert_eq!(back.as_bool(), Some(true));
    }

    #[test]
    fn test_value_conversion_integer() {
        let internal = InternalValue::Integer(42);
        let rcl = to_rcl_value(&internal).expect("value fits the wire message");
        assert_eq!(rcl.type_, 2);
        assert_eq!(rcl.integer_value, 42);

        let back = from_rcl_value(&rcl).expect("valid wire value");
        assert_eq!(back.as_integer(), Some(42));
    }

    #[test]
    fn test_value_conversion_double() {
        let internal = InternalValue::Double(1.25);
        let rcl = to_rcl_value(&internal).expect("value fits the wire message");
        assert_eq!(rcl.type_, 3);
        assert!((rcl.double_value - 1.25).abs() < 0.001);

        let back = from_rcl_value(&rcl).expect("valid wire value");
        assert!((back.as_double().unwrap() - 1.25).abs() < 0.001);
    }

    #[test]
    fn test_value_conversion_string() {
        let internal = InternalValue::from_string("hello").unwrap();
        let rcl = to_rcl_value(&internal).expect("value fits the wire message");
        assert_eq!(rcl.type_, 4);
        assert_eq!(rcl.string_value.as_str(), "hello");

        let back = from_rcl_value(&rcl).expect("valid wire value");
        assert_eq!(back.as_string(), Some("hello"));
    }

    #[test]
    fn test_get_parameters_handler() {
        use alloc::boxed::Box;

        let mut server = leaked_server();
        assert!(server.declare(NODE, "speed", InternalValue::Double(1.0)));
        assert!(server.declare(NODE, "enabled", InternalValue::Bool(true)));

        // Use Box for request due to large heapless::Vec size (~1MB+)
        // Handler returns Box<Response> internally
        let mut request = Box::new(GetParametersRequest::default());
        let mut n1 = heapless::String::new();
        n1.push_str("speed").unwrap();
        let mut n2 = heapless::String::new();
        n2.push_str("enabled").unwrap();
        request.names.push(n1).unwrap();
        request.names.push(n2).unwrap();

        let response = handle_get_parameters(&server, NODE, &request);
        assert_eq!(response.values.len(), 2);
        assert_eq!(response.values[0].type_, 3); // DOUBLE
        assert_eq!(response.values[1].type_, 1); // BOOL
    }

    #[test]
    fn test_set_parameters_handler() {
        use alloc::boxed::Box;

        let mut server = leaked_server();
        assert!(server.declare(NODE, "speed", InternalValue::Double(1.0)));

        // Use Box for request due to large heapless::Vec size (~1MB+)
        // Handler returns Box<Response> internally
        let mut request = Box::new(SetParametersRequest::default());
        let mut param = Box::new(Parameter::default());
        param.name.push_str("speed").unwrap();
        param.value.type_ = 3; // DOUBLE
        param.value.double_value = 2.5;
        request.parameters.push(*param).unwrap();

        let response = handle_set_parameters(&mut server, NODE, &request);
        assert_eq!(response.results.len(), 1);
        assert!(response.results[0].successful);

        assert_eq!(server.get_double(NODE, "speed"), Some(2.5));
    }

    #[test]
    fn test_list_parameters_handler() {
        use alloc::boxed::Box;

        let mut server = leaked_server();
        assert!(server.declare(NODE, "robot.speed", InternalValue::Double(1.0)));
        assert!(server.declare(
            NODE,
            "robot.name",
            InternalValue::from_string("bot1").unwrap(),
        ));
        assert!(server.declare(NODE, "sensor.range", InternalValue::Double(10.0)));

        // Use Box for request due to large heapless::Vec size
        let request = Box::new(ListParametersRequest::default());
        let response = handle_list_parameters(&server, NODE, &request);

        assert_eq!(response.result.names.len(), 3);
    }

    #[test]
    fn test_get_parameter_types_handler() {
        use alloc::boxed::Box;

        let mut server = leaked_server();
        assert!(server.declare(NODE, "speed", InternalValue::Double(1.0)));
        assert!(server.declare(NODE, "count", InternalValue::Integer(5)));

        // Use Box for request due to large heapless::Vec size
        let mut request = Box::new(GetParameterTypesRequest::default());
        let mut n1 = heapless::String::new();
        n1.push_str("speed").unwrap();
        let mut n2 = heapless::String::new();
        n2.push_str("count").unwrap();
        request.names.push(n1).unwrap();
        request.names.push(n2).unwrap();

        let response = handle_get_parameter_types(&server, NODE, &request);
        assert_eq!(response.types.len(), 2);
        assert_eq!(response.types[0], 3); // DOUBLE
        assert_eq!(response.types[1], 2); // INTEGER
    }

    /// issue 0323 — a wire array larger than the node's `MAX_ARRAY_LEN` is
    /// REJECTED, not silently shortened. The rcl_interfaces message holds 64
    /// integers while the internal value holds `MAX_ARRAY_LEN` (32 by
    /// default), so a 40-element array — the issue's own example — used to
    /// arrive as a 32-element prefix reported as success.
    #[test]
    fn oversize_integer_array_is_rejected_not_truncated() {
        let mut wire = ParameterValue {
            type_: 7,
            ..Default::default()
        };
        for i in 0..40i64 {
            wire.integer_array_value
                .push(i)
                .expect("wire message holds 64");
        }
        assert!(
            matches!(
                from_rcl_value(&wire),
                Err(RmwParameterConversionError::CapacityExceeded)
            ),
            "a 40-element array must not be accepted as a truncated 32-element one"
        );
    }

    /// An unrecognised `type_` used to become `NotSet` — indistinguishable
    /// from a client deliberately clearing the parameter.
    #[test]
    fn unknown_parameter_type_is_an_error_not_notset() {
        let wire = ParameterValue {
            type_: 99,
            ..Default::default()
        };
        assert!(matches!(
            from_rcl_value(&wire),
            Err(RmwParameterConversionError::UnknownType(99))
        ));
    }

    /// The rejection reaches the wire as `successful = false` with a reason,
    /// which is the half a client actually observes.
    #[test]
    fn conversion_failure_replies_unsuccessful_with_a_reason() {
        let r = conversion_failure_result(RmwParameterConversionError::CapacityExceeded);
        assert!(!r.successful);
        assert!(
            r.reason.as_str().contains("capacity"),
            "reason should name the cause, got {:?}",
            r.reason
        );
    }

    // ═══════════════════════════════════════════════════════════════════════
    // ROUND-TRIP ORACLE (phase-382 W1')
    // ═══════════════════════════════════════════════════════════════════════
    //
    // The streaming handlers write CDR by hand. Nothing in the compiler ties
    // those writes to the generated `Serialize` impls, so the only thing
    // standing between them and silent drift is this: build a request value,
    // serialize it, run the STREAMING handler over those bytes, and compare
    // the result against what the by-value handler produces for the same
    // request — as raw bytes AND as the generated reply type deserialized back
    // out of the stream.
    //
    // Every frame here that materialises a wire value does so in its own
    // `#[inline(never)]` helper: `SetParametersRequest` is 1.19 MB and
    // `GetParametersResponse` is 1.17 MB, so two of them live in one frame is
    // a stack overflow rather than a test failure.

    use alloc::{boxed::Box, vec, vec::Vec as AllocVec};
    use nros_core::{CdrReader, CdrWriter, Deserialize, Serialize};
    use nros_params::{MAX_PARAM_NAME_LEN, MAX_STRING_VALUE_LEN};
    use nros_rmw::TransportError;

    /// Issue 1812 — the staging slot the streaming set handlers decode into.
    /// The executor's is carved from its backing; a test's is on the heap.
    fn staged() -> Box<InternalValue> {
        Box::new(InternalValue::NotSet)
    }

    /// Heap scratch for one encoded message. Sized for the largest wire form
    /// these tests build (a 64-slot sequence of fully populated values).
    const WIRE_BUF: usize = 1 << 20;

    #[inline(never)]
    fn encode<M: Serialize>(msg: &M) -> AllocVec<u8> {
        let mut buf = vec![0u8; WIRE_BUF];
        let len = {
            let mut writer = CdrWriter::new_with_header(&mut buf).expect("encapsulation header");
            msg.serialize(&mut writer).expect("message fits WIRE_BUF");
            writer.position()
        };
        buf.truncate(len);
        buf
    }

    /// Deserialize the streamed bytes back into the generated reply type,
    /// landing the value on the HEAP.
    ///
    /// `Box::new(M::deserialize(..))` would not do: it materialises the reply
    /// as a stack temporary — twice, counting the `Result` — and a libtest
    /// thread has 2 MiB. Write it through `new_uninit` instead, and keep this
    /// the only frame that ever holds one. `GetParametersResponse` (1.17 MB)
    /// exceeds even that, because the generated `deserialize` builds the
    /// sequence and then the struct inside its OWN frame; that one reply is
    /// compared element-wise instead — see `assert_get_reply_matches`.
    #[inline(never)]
    fn decode_boxed<M: Deserialize>(bytes: &[u8]) -> Box<M> {
        let mut reader = CdrReader::new_with_header(bytes).expect("encapsulation header");
        let mut slot = Box::<M>::new_uninit();
        match M::deserialize(&mut reader) {
            Ok(value) => {
                slot.write(value);
            }
            Err(e) => panic!("streamed reply is not the generated type: {e:?}"),
        }
        // SAFETY: the `Ok` arm above wrote the value into the slot.
        unsafe { slot.assume_init() }
    }

    /// Run a streaming handler over an encoded request, exactly as
    /// `ServiceTrait::handle_request_raw` does: reader past the request's
    /// header, writer past the reply's.
    #[inline(never)]
    fn run_streaming(
        request: &[u8],
        handler: impl FnOnce(&mut CdrReader<'_>, &mut CdrWriter<'_>) -> Result<(), TransportError>,
    ) -> AllocVec<u8> {
        run_streaming_in(request, WIRE_BUF, handler)
    }

    /// [`run_streaming`] into a reply buffer of exactly `capacity` bytes, as
    /// the live executor's buffer is (`param_service_buffer_bytes`): a reason
    /// longer than the bound prices is written only when it still fits.
    fn run_streaming_in(
        request: &[u8],
        capacity: usize,
        handler: impl FnOnce(&mut CdrReader<'_>, &mut CdrWriter<'_>) -> Result<(), TransportError>,
    ) -> AllocVec<u8> {
        let mut reply = vec![0u8; capacity];
        let len = {
            let mut reader = CdrReader::new_with_header(request).expect("request header");
            let mut writer = CdrWriter::new_with_header(&mut reply).expect("reply header");
            handler(&mut reader, &mut writer).expect("streaming handler");
            writer.position()
        };
        reply.truncate(len);
        reply
    }

    /// Every stored parameter, in slot order, as the wire values a client
    /// would see. Used to prove the two paths leave the STORE in the same
    /// state, not just the wire.
    #[inline(never)]
    fn store_digest(server: &ParameterServer) -> AllocVec<(alloc::string::String, ParameterValue)> {
        server
            .iter(NODE)
            .map(|p| {
                (
                    alloc::string::String::from(p.name.as_str()),
                    to_rcl_value(&p.value).expect("test values fit the wire"),
                )
            })
            .collect()
    }

    fn wire_string(s: &str) -> heapless::String<256> {
        heapless::String::try_from(s).expect("test string fits the wire message")
    }

    /// A string at the capacity bound of BOTH the store and the wire message.
    /// With the default knobs these are the same 256; a build that raises
    /// `NROS_PARAMS_MAX_STRING_VALUE_BYTES` above the wire's 256 keeps this at the
    /// smaller bound, which is the one a round trip can survive.
    fn bound_string() -> alloc::string::String {
        let n = core::cmp::min(MAX_STRING_VALUE_LEN, 256);
        core::iter::repeat_n('x', n).collect()
    }

    fn wire_value_of(type_: u8) -> ParameterValue {
        ParameterValue {
            type_,
            ..Default::default()
        }
    }

    /// One wire value per `ParameterType`, all ten, plus the two rejection
    /// shapes issue 0323 is about.
    #[inline(never)]
    fn every_wire_value() -> AllocVec<(&'static str, ParameterValue)> {
        let mut out = AllocVec::new();

        out.push(("v_notset", wire_value_of(0)));

        let mut v = wire_value_of(1);
        v.bool_value = true;
        out.push(("v_bool", v));

        let mut v = wire_value_of(2);
        v.integer_value = -42;
        out.push(("v_int", v));

        let mut v = wire_value_of(3);
        v.double_value = 2.5;
        out.push(("v_double", v));

        let mut v = wire_value_of(4);
        v.string_value = wire_string(&bound_string());
        out.push(("v_string_bound", v));

        let mut v = wire_value_of(5);
        for b in 0..8u8 {
            v.byte_array_value.push(b).expect("fits");
        }
        out.push(("v_bytes", v));

        let mut v = wire_value_of(6);
        for b in 0..8 {
            v.bool_array_value.push(b % 2 == 0).expect("fits");
        }
        out.push(("v_bools", v));

        let mut v = wire_value_of(7);
        for i in 0..8i64 {
            v.integer_array_value.push(i * -3).expect("fits");
        }
        out.push(("v_ints", v));

        let mut v = wire_value_of(8);
        for i in 0..8 {
            v.double_array_value.push(f64::from(i) / 4.0).expect("fits");
        }
        out.push(("v_doubles", v));

        let mut v = wire_value_of(9);
        for i in 0..4 {
            let mut s = heapless::String::<256>::new();
            let _ = s.push_str("word");
            let _ = s.push((b'0' + i) as char);
            v.string_array_value.push(s).expect("fits");
        }
        out.push(("v_strings", v));

        // issue 0323 — 40 integers fit the wire message (64) but not the
        // store (MAX_ARRAY_LEN, 32 by default): rejected, never truncated.
        let mut v = wire_value_of(7);
        for i in 0..40i64 {
            v.integer_array_value.push(i).expect("fits the wire");
        }
        out.push(("v_oversize", v));

        // An unrecognised type code is an error, not a silent NOT_SET.
        out.push(("v_unknown_type", wire_value_of(99)));

        out
    }

    /// The store the read-only services are exercised against: one parameter
    /// of every type, a dotted name, and a string at the capacity bound.
    #[inline(never)]
    fn populated_server() -> ParameterServer<'static> {
        let mut server = leaked_server();
        for (name, value) in every_wire_value() {
            // The two rejection shapes have no stored form; skip them here.
            if let Ok(internal) = from_rcl_value(&value) {
                assert!(
                    server.declare(NODE, name, internal),
                    "test store must hold {name}"
                );
            }
        }
        assert!(
            server.declare(NODE, "robot.speed", InternalValue::Double(1.5)),
            "dotted name declares"
        );
        assert!(
            server.declare(
                NODE,
                "robot.mode",
                InternalValue::from_string("fast").unwrap()
            ),
            "dotted name declares"
        );
        server
    }

    /// A store whose parameters carry descriptors — both range kinds, the
    /// read-only flag, dynamic typing — plus one with no descriptor at all.
    #[inline(never)]
    fn described_server() -> ParameterServer<'static> {
        let mut server = leaked_server();
        // Every declare is asserted: since issue 1150 a default off its own
        // step lattice is REFUSED at declare, and a fixture that silently
        // lost an entry would make every oracle comparison below vacuous.
        assert!(
            server.declare_with_descriptor(
                NODE,
                "speed",
                InternalValue::Double(1.0),
                Some(
                    InternalDescriptor::new("speed", InternalType::Double)
                        .expect("name fits")
                        .with_description("wheel speed")
                        .with_float_range(0.0, 10.0, 0.5),
                ),
            )
        );
        assert!(
            server.declare_with_descriptor(
                NODE,
                "count",
                InternalValue::Integer(4),
                Some(
                    InternalDescriptor::new("count", InternalType::Integer)
                        .expect("name fits")
                        .with_integer_range(0, 100, 2)
                        .with_read_only(true),
                ),
            )
        );
        assert!(
            server.declare_with_descriptor(
                NODE,
                "mode",
                InternalValue::from_string("idle").unwrap(),
                Some(
                    InternalDescriptor::new("mode", InternalType::String)
                        .expect("name fits")
                        .with_dynamic_typing(true),
                ),
            )
        );
        // No descriptor: DescribeParameters must synthesise a minimal one.
        assert!(server.declare(NODE, "bare", InternalValue::Bool(true)));
        server
    }

    /// An empty store that ALLOWS undeclared parameters — the shape the
    /// "everything declares" oracle comparisons need since issue 1151 made
    /// the default refuse them.
    #[inline(never)]
    fn permissive_server() -> ParameterServer<'static> {
        let mut server = leaked_server();
        server.set_allow_undeclared(NODE, true);
        server
    }

    /// Every name in the populated store, an unknown one, and the dotted ones.
    const PROBE_NAMES: &[&str] = &[
        "v_notset",
        "v_bool",
        "v_int",
        "v_double",
        "v_string_bound",
        "v_bytes",
        "v_bools",
        "v_ints",
        "v_doubles",
        "v_strings",
        "robot.speed",
        "robot.mode",
        "no_such_parameter",
    ];

    /// [`PROBE_NAMES`] without the unknown one: a request naming an unknown
    /// parameter gets the empty reply (issue 2484), so the oracle comparisons
    /// run this list too, to compare replies that carry every stored type.
    const DECLARED_PROBE_NAMES: &[&str] = &[
        "v_notset",
        "v_bool",
        "v_int",
        "v_double",
        "v_string_bound",
        "v_bytes",
        "v_bools",
        "v_ints",
        "v_doubles",
        "v_strings",
        "robot.speed",
        "robot.mode",
    ];

    macro_rules! names_request {
        ($ty:ty, $names:expr) => {{
            #[inline(never)]
            fn build(names: &[&str]) -> Box<$ty> {
                let mut req = Box::new(<$ty>::default());
                for name in names {
                    req.names.push(wire_string(name)).expect("64 names fit");
                }
                req
            }
            build($names)
        }};
    }

    macro_rules! push_param {
        ($req:expr, $name:expr, $value:expr) => {{
            let mut p = Parameter::default();
            p.name.push_str($name).expect("name fits the wire message");
            p.value = $value;
            $req.parameters.push(p).expect("64 parameters fit");
        }};
    }

    /// Read the streamed `GetParameters` reply back with the GENERATED
    /// `ParameterValue::deserialize`, one element at a time, and compare each
    /// against the oracle's.
    ///
    /// This is the round trip the other five do with `decode_boxed`, taken
    /// element-wise because `GetParametersResponse` is 1,176,072 bytes and the
    /// generated `deserialize` needs two of them live inside its own frame —
    /// more than a libtest thread's 2 MiB. Element-wise costs nothing in
    /// coverage: the sequence length is checked, every element is decoded by
    /// the generated impl, and the reply must end exactly where the last one
    /// does.
    #[inline(never)]
    fn assert_get_reply_matches(streamed: &[u8], oracle: &GetParametersResponse, names: &[&str]) {
        let mut reader = CdrReader::new_with_header(streamed).expect("reply header");
        let count = reader.read_sequence_len().expect("reply sequence length");
        assert_eq!(
            count,
            oracle.values.len(),
            "value count (names = {names:?})"
        );
        for (i, expected) in oracle.values.iter().enumerate() {
            let got = ParameterValue::deserialize(&mut reader)
                .expect("streamed element is a generated ParameterValue");
            assert_eq!(&got, expected, "value {i} (names = {names:?})");
        }
        assert_eq!(
            reader.remaining(),
            0,
            "streamed reply has trailing bytes (names = {names:?})"
        );
    }

    #[inline(never)]
    fn oracle_get_parameters(
        server: &ParameterServer,
        request: &GetParametersRequest,
    ) -> Box<GetParametersResponse> {
        handle_get_parameters(server, NODE, request)
    }

    #[test]
    fn get_parameters_streams_like_the_oracle() {
        let server = populated_server();
        // Empty name list, then every stored type plus a name that does not exist.
        for names in [&[][..], DECLARED_PROBE_NAMES, PROBE_NAMES] {
            let request = names_request!(GetParametersRequest, names);
            let streamed = run_streaming(&encode(&*request), |reader, writer| {
                stream_get_parameters(&server, NODE, reader, writer)
            });
            // `GetParametersResponse` is 1.17 MB, so the oracle's reply and
            // the round-tripped one are never alive in the same FRAME: each
            // lives behind an `#[inline(never)]` helper that pops before the
            // next runs, and only the boxes meet.
            let oracle = oracle_get_parameters(&server, &request);
            assert_eq!(
                streamed,
                encode(&*oracle),
                "streamed GetParameters bytes drifted from the generated Serialize \
                 (names = {names:?})"
            );
            assert_get_reply_matches(&streamed, &oracle, names);
        }
    }

    #[test]
    fn get_parameter_types_streams_like_the_oracle() {
        let server = populated_server();
        for names in [&[][..], DECLARED_PROBE_NAMES, PROBE_NAMES] {
            let request = names_request!(GetParameterTypesRequest, names);
            let streamed = run_streaming(&encode(&*request), |reader, writer| {
                stream_get_parameter_types(&server, NODE, reader, writer)
            });
            let oracle = handle_get_parameter_types(&server, NODE, &request);
            assert_eq!(
                streamed,
                encode(&*oracle),
                "streamed GetParameterTypes bytes drifted"
            );
            let round: Box<GetParameterTypesResponse> = decode_boxed(&streamed);
            assert_eq!(*round, *oracle);
        }
    }

    #[test]
    fn describe_parameters_streams_like_the_oracle() {
        let server = described_server();
        for names in [
            &[][..],
            &["speed", "count", "mode", "bare"][..],
            &["speed", "count", "mode", "bare", "no_such_parameter"][..],
        ] {
            let request = names_request!(DescribeParametersRequest, names);
            let streamed = run_streaming(&encode(&*request), |reader, writer| {
                stream_describe_parameters(&server, NODE, reader, writer)
            });
            let oracle = handle_describe_parameters(&server, NODE, &request);
            assert_eq!(
                streamed,
                encode(&*oracle),
                "streamed DescribeParameters bytes drifted (names = {names:?})"
            );
            let round: Box<DescribeParametersResponse> = decode_boxed(&streamed);
            assert_eq!(*round, *oracle);
        }
    }

    /// Issue 2650 -- the descriptor no longer holds a copy of the name, so the
    /// describe reply takes it from the store entry. Every descriptor in the
    /// reply, on the streamed path that the service answers with, carries the
    /// name it was asked for: with a descriptor and without one. (An unknown
    /// name empties the reply, issue 2484.)
    #[test]
    fn describe_reply_names_each_parameter_without_a_descriptor_copy() {
        let server = described_server();
        let names = ["speed", "count", "mode", "bare"];
        let request = names_request!(DescribeParametersRequest, &names[..]);
        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_describe_parameters(&server, NODE, reader, writer)
        });
        let reply: Box<DescribeParametersResponse> = decode_boxed(&streamed);
        let got: std::vec::Vec<&str> = reply.descriptors.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(got, names, "a describe reply lost a parameter's name");
        assert_eq!(reply.descriptors[0].description.as_str(), "wheel speed");
    }

    #[test]
    fn list_parameters_streams_like_the_oracle() {
        let server = populated_server();
        #[inline(never)]
        fn list_request(prefixes: &[&str], depth: u64) -> Box<ListParametersRequest> {
            let mut req = Box::new(ListParametersRequest::default());
            for p in prefixes {
                req.prefixes.push(wire_string(p)).expect("64 prefixes fit");
            }
            req.depth = depth;
            req
        }

        // No filter; a prefix that matches the dotted names; a prefix that
        // matches nothing; depth 0 (unlimited) against a depth that excludes
        // the dotted names.
        for (prefixes, depth) in [
            (&[][..], 0u64),
            (&["robot"][..], 0),
            (&["nothing_matches"][..], 0),
            (&[][..], 1),
            (&["robot"][..], 1),
        ] {
            let request = list_request(prefixes, depth);
            let streamed = run_streaming(&encode(&*request), |reader, writer| {
                stream_list_parameters(&server, NODE, reader, writer)
            });
            let oracle = handle_list_parameters(&server, NODE, &request);
            assert_eq!(
                streamed,
                encode(&*oracle),
                "streamed ListParameters bytes drifted (prefixes = {prefixes:?}, depth = {depth})"
            );
            let round: Box<ListParametersResponse> = decode_boxed(&streamed);
            assert_eq!(*round, *oracle);
        }
    }

    #[test]
    fn set_parameters_streams_like_the_oracle() {
        #[inline(never)]
        fn request_of(
            values: AllocVec<(&'static str, ParameterValue)>,
        ) -> Box<SetParametersRequest> {
            let mut req = Box::new(SetParametersRequest::default());
            for (name, value) in values {
                push_param!(req, name, value);
            }
            req
        }

        // Empty batch, then one parameter of every type — including the two
        // issue-0323 rejections and a name too long for the STORE (which the
        // wire message accepts), so both success and every failure reason
        // reach the comparison.
        // Every store verdict (`Result<(), ParameterError>`) the reply can carry must reach the
        // comparison, or a wrong reason string is invisible: `count` is
        // read-only, `speed` carries a 0..10 float range and a Double type, a
        // name longer than the STORE's `MAX_PARAM_NAME_LEN` cannot be
        // declared, and the two issue-0323 shapes are rejected before the
        // store is reached.
        #[inline(never)]
        fn hard_cases() -> AllocVec<(&'static str, ParameterValue)> {
            let mut out = AllocVec::new();
            out.push(("count", wire_value_of(1))); // read-only
            let mut wrong_type = wire_value_of(1);
            wrong_type.bool_value = true;
            out.push(("speed", wrong_type)); // type mismatch
            let mut out_of_range = wire_value_of(3);
            out_of_range.double_value = 99.0;
            out.push(("speed", out_of_range)); // out of range
            let mut in_range = wire_value_of(3);
            in_range.double_value = 4.0;
            out.push(("speed", in_range)); // success on an EXISTING parameter
            let mut off_step = wire_value_of(3);
            off_step.double_value = 4.2;
            out.push(("speed", off_step)); // issue 1150: inside 0..10, off the 0.5 step
            out.push(("max_speeed", wire_value_of(3))); // issue 1151: undeclared
            let oversize = every_wire_value()
                .into_iter()
                .find(|(name, _)| *name == "v_oversize")
                .expect("every_wire_value carries the oversize shape")
                .1;
            out.push(("v_oversize", oversize));
            out.push(("v_unknown_type", wire_value_of(99)));
            out
        }

        for values in [AllocVec::new(), every_wire_value(), hard_cases()] {
            let mut request = request_of(values);
            let too_long: alloc::string::String =
                core::iter::repeat_n('n', MAX_PARAM_NAME_LEN + 1).collect();
            if !request.parameters.is_empty() {
                push_param!(request, &too_long, wire_value_of(1));
            }

            // Once against an empty PERMISSIVE store (everything declares),
            // once against an empty default one (issue 1151: everything is
            // refused as undeclared), and once against one with descriptors
            // (read-only, ranges, fixed types).
            for build in [
                (permissive_server as fn() -> ParameterServer<'static>),
                leaked_server,
                described_server,
            ] {
                let mut streaming_server = build();
                let mut oracle_server = build();

                let streamed = run_streaming(&encode(&*request), |reader, writer| {
                    stream_set_parameters(
                        &mut streaming_server,
                        &mut staged(),
                        NODE,
                        reader,
                        writer,
                    )
                });
                let oracle = handle_set_parameters(&mut oracle_server, NODE, &request);

                assert_eq!(
                    streamed,
                    encode(&*oracle),
                    "streamed SetParameters bytes drifted"
                );
                let round: Box<SetParametersResponse> = decode_boxed(&streamed);
                assert_eq!(*round, *oracle);
                assert_eq!(
                    store_digest(&streaming_server),
                    store_digest(&oracle_server),
                    "the two paths left the store in different states"
                );
            }
        }
    }

    #[test]
    fn set_parameters_atomically_streams_like_the_oracle() {
        #[inline(never)]
        fn request_of(
            values: AllocVec<(&'static str, ParameterValue)>,
        ) -> Box<SetParametersAtomicallyRequest> {
            let mut req = Box::new(SetParametersAtomicallyRequest::default());
            for (name, value) in values {
                push_param!(req, name, value);
            }
            req
        }

        // A batch that must apply whole, a batch containing an issue-0323
        // rejection that must apply NOTHING, a batch blocked by a read-only
        // descriptor, one blocked by a type mismatch, and the empty batch.
        let mut all_good = AllocVec::new();
        for (name, value) in every_wire_value() {
            if name != "v_oversize" && name != "v_unknown_type" {
                all_good.push((name, value));
            }
        }
        let mut read_only_batch = AllocVec::new();
        let mut int_value = wire_value_of(2);
        int_value.integer_value = 9;
        read_only_batch.push(("count", int_value));
        let mut mismatch_batch = AllocVec::new();
        mismatch_batch.push(("speed", wire_value_of(1)));

        for values in [
            AllocVec::new(),
            all_good,
            every_wire_value(),
            read_only_batch,
            mismatch_batch,
        ] {
            let request = request_of(values);
            let mut streaming_server = described_server();
            let mut oracle_server = described_server();

            let streamed = run_streaming(&encode(&*request), |reader, writer| {
                stream_set_parameters_atomically(
                    &mut streaming_server,
                    &mut staged(),
                    NODE,
                    reader,
                    writer,
                )
            });
            let oracle = handle_set_parameters_atomically(&mut oracle_server, NODE, &request);

            assert_eq!(
                streamed,
                encode(&*oracle),
                "streamed SetParametersAtomically bytes drifted"
            );
            let round: Box<SetParametersAtomicallyResponse> = decode_boxed(&streamed);
            assert_eq!(*round, *oracle);
            assert_eq!(
                store_digest(&streaming_server),
                store_digest(&oracle_server),
                "atomic apply left the two stores in different states"
            );
        }
    }

    /// Issue 1151 — `ros2 param set /node max_speeed 5.0` on a node that
    /// declared `max_speed` used to answer "successful" and create
    /// `max_speeed`. Now it is refused with rclcpp's reason, and the store is
    /// untouched. Asserted on the LIVE streaming path, decoded with the
    /// generated message type so the reason string is checked on the wire.
    #[test]
    fn set_parameters_refuses_an_undeclared_name_with_a_reason() {
        let mut server = leaked_server();
        assert!(server.declare(NODE, "max_speed", InternalValue::Double(1.0)));

        let mut request = Box::new(SetParametersRequest::default());
        let mut typo = wire_value_of(3);
        typo.double_value = 5.0;
        push_param!(request, "max_speeed", typo);

        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_set_parameters(&mut server, &mut staged(), NODE, reader, writer)
        });
        let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
        assert_eq!(reply.results.len(), 1);
        assert!(!reply.results[0].successful);
        assert_eq!(
            reply.results[0].reason.as_str(),
            "parameter 'max_speeed' cannot be set because it was not declared"
        );

        assert!(
            !server.has(NODE, "max_speeed"),
            "the typo must not be created"
        );
        assert_eq!(server.len(NODE), 1);
        assert_eq!(server.get_double(NODE, "max_speed"), Some(1.0));
    }

    /// The first fields of a name-list reply, read without its generated
    /// type (a `GetParametersResponse` alone is over a megabyte): the entry
    /// count, and the first entry's type code (and, for a descriptor, its
    /// name).
    #[inline(never)]
    fn name_list_reply_head(
        reply: &[u8],
        kind: &str,
    ) -> (usize, Option<(u8, alloc::string::String)>) {
        let mut r = CdrReader::new_with_header(reply).expect("reply header");
        let count = r.read_sequence_len().expect("reply sequence length");
        if count == 0 {
            return (0, None);
        }
        let first = match kind {
            // ParameterValue: `type_` leads.
            "get" | "types" => (r.read_u8().expect("type"), alloc::string::String::new()),
            // ParameterDescriptor: `name`, then `type_`.
            _ => {
                let name = alloc::string::String::from(r.read_string().expect("name"));
                (r.read_u8().expect("type"), name)
            }
        };
        (count, Some(first))
    }

    #[inline(never)]
    fn ask_names(server: &ParameterServer, kind: &str, names: &[&str]) -> AllocVec<u8> {
        match kind {
            "get" => {
                let request = names_request!(GetParametersRequest, names);
                run_streaming(&encode(&*request), |r, w| {
                    stream_get_parameters(server, NODE, r, w)
                })
            }
            "describe" => {
                let request = names_request!(DescribeParametersRequest, names);
                run_streaming(&encode(&*request), |r, w| {
                    stream_describe_parameters(server, NODE, r, w)
                })
            }
            _ => {
                let request = names_request!(GetParameterTypesRequest, names);
                run_streaming(&encode(&*request), |r, w| {
                    stream_get_parameter_types(server, NODE, r, w)
                })
            }
        }
    }

    /// Issue 2484 -- a get, describe or types request naming an undeclared
    /// parameter is answered with an EMPTY reply, as rclcpp and rclpy answer
    /// it, wherever the unknown name sits in the request; and a node that
    /// allows undeclared parameters answers it with a NOT_SET entry, as both
    /// do. Asserted on the live streaming path.
    #[test]
    fn an_undeclared_name_empties_the_get_describe_and_types_replies() {
        let server = described_server();
        let permissive = permissive_server();
        for kind in ["get", "describe", "types"] {
            for names in [
                &["nope"][..],
                &["speed", "nope"][..],
                &["nope", "speed"][..],
            ] {
                let reply = ask_names(&server, kind, names);
                assert_eq!(
                    name_list_reply_head(&reply, kind).0,
                    0,
                    "{kind} {names:?} must be answered with no entries"
                );
            }
            let reply = ask_names(&server, kind, &["speed", "bare"]);
            assert_eq!(
                name_list_reply_head(&reply, kind).0,
                2,
                "{kind} of two declared names"
            );

            let reply = ask_names(&permissive, kind, &["nope"]);
            let (count, first) = name_list_reply_head(&reply, kind);
            assert_eq!(count, 1, "{kind} on a node allowing undeclared parameters");
            let (type_, name) = first.expect("one entry");
            assert_eq!(type_, 0, "{kind}: NOT_SET");
            if kind == "describe" {
                assert_eq!(name, "nope");
            }
        }
    }

    /// Issue 2484 -- a delete (a NOT_SET value) of a statically typed
    /// parameter is refused with rclcpp's reason, and the parameter stays.
    #[test]
    fn deleting_a_statically_typed_parameter_is_refused_with_stock_s_reason() {
        let mut server = described_server();
        let mut request = Box::new(SetParametersRequest::default());
        push_param!(request, "speed", wire_value_of(0));
        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_set_parameters(&mut server, &mut staged(), NODE, reader, writer)
        });
        let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
        assert!(!reply.results[0].successful);
        assert_eq!(reply.results[0].reason.as_str(), STATIC_UNDECLARE_REASON);
        assert_eq!(server.get_double(NODE, "speed"), Some(1.0));
    }

    /// Issue 2484 -- the four range refusals in rclcpp's words (by user
    /// ruling 2026-11-19, phase-556 W2): out of range and off the step,
    /// integer and float. rclcpp gives one reason for both.
    #[test]
    fn range_refusals_carry_stock_s_reasons() {
        let mut server = leaked_server();
        assert!(
            server.declare_with_descriptor(
                NODE,
                "stepped",
                InternalValue::Integer(10),
                Some(
                    InternalDescriptor::new("stepped", InternalType::Integer)
                        .expect("name fits")
                        .with_integer_range(0, 100, 5),
                ),
            )
        );
        assert!(
            server.declare_with_descriptor(
                NODE,
                "speed",
                InternalValue::Double(1.0),
                Some(
                    InternalDescriptor::new("speed", InternalType::Double)
                        .expect("name fits")
                        .with_float_range(0.0, 10.0, 0.5),
                ),
            )
        );
        // (name, wire type, integer, double, reason): the values are built one
        // at a time, a `ParameterValue` being too large for an array of four.
        let cases: [(&str, u8, i64, f64, &str); 4] = [
            (
                "stepped",
                2,
                7,
                0.0,
                "Parameter {stepped} doesn't comply with integer range.",
            ),
            (
                "stepped",
                2,
                105,
                0.0,
                "Parameter {stepped} doesn't comply with integer range.",
            ),
            (
                "speed",
                3,
                0,
                4.2,
                "Parameter {speed} doesn't comply with floating point range.",
            ),
            (
                "speed",
                3,
                0,
                12.5,
                "Parameter {speed} doesn't comply with floating point range.",
            ),
        ];
        for (name, type_, int, double, reason) in cases {
            let mut request = Box::new(SetParametersRequest::default());
            let mut value = wire_value_of(type_);
            value.integer_value = int;
            value.double_value = double;
            push_param!(request, name, value);
            let streamed = run_streaming(&encode(&*request), |reader, writer| {
                stream_set_parameters(&mut server, &mut staged(), NODE, reader, writer)
            });
            let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
            assert!(!reply.results[0].successful, "{name}");
            assert_eq!(reply.results[0].reason.as_str(), reason);
        }
    }

    /// phase-556 W2 -- a value of another type than a statically typed
    /// parameter's is refused in rclcpp's words, naming the parameter and
    /// both types, and the parameter keeps its value; so are a read-only
    /// parameter and an undeclared name.
    #[test]
    fn type_refusals_carry_stock_s_reason() {
        let mut server = described_server();
        let mut request = Box::new(SetParametersRequest::default());
        let mut value = wire_value_of(2);
        value.integer_value = 3;
        push_param!(request, "speed", value);
        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_set_parameters(&mut server, &mut staged(), NODE, reader, writer)
        });
        let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
        assert!(!reply.results[0].successful);
        assert_eq!(
            reply.results[0].reason.as_str(),
            "Wrong parameter type, parameter {speed} is of type {double}, setting it to \
             {integer} is not allowed."
        );
        assert_eq!(server.get_double(NODE, "speed"), Some(1.0));

        assert!(
            server.declare_with_descriptor(
                NODE,
                "frozen",
                InternalValue::Integer(1),
                Some(
                    InternalDescriptor::new("frozen", InternalType::Integer)
                        .expect("name fits")
                        .with_read_only(true),
                ),
            )
        );
        for (name, reason) in [
            (
                "frozen",
                "parameter 'frozen' cannot be set because it is read-only",
            ),
            (
                "nope",
                "parameter 'nope' cannot be set because it was not declared",
            ),
        ] {
            let mut request = Box::new(SetParametersRequest::default());
            let mut value = wire_value_of(2);
            value.integer_value = 3;
            push_param!(request, name, value);
            let streamed = run_streaming(&encode(&*request), |reader, writer| {
                stream_set_parameters(&mut server, &mut staged(), NODE, reader, writer)
            });
            let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
            assert!(!reply.results[0].successful, "{name}");
            assert_eq!(reply.results[0].reason.as_str(), reason);
        }
    }

    /// A range reason is written only while the reply has room for it and
    /// for the results after it; with no room it gives way to the store's
    /// reason, so the longer reasons never make a reply outgrow the buffer
    /// sized for the store's.
    #[test]
    fn a_range_reason_gives_way_when_the_reply_has_no_room() {
        let mut server = leaked_server();
        assert!(
            server.declare_with_descriptor(
                NODE,
                "left_wheel_speed_limit_xx",
                InternalValue::Integer(10),
                Some(
                    InternalDescriptor::new("left_wheel_speed_limit_xx", InternalType::Integer)
                        .expect("name fits")
                        .with_integer_range(0, 100, 5),
                ),
            )
        );
        let value = InternalValue::Integer(7);
        let result = server.check_apply(NODE, "left_wheel_speed_limit_xx", &value);
        assert_eq!(result, Err(ParameterError::OutOfRange));
        let mut buf = heapless::String::new();
        let long = refusal_reason(
            &server,
            NODE,
            "left_wheel_speed_limit_xx",
            &value,
            result,
            &mut buf,
        );
        assert!(long.len() > LONGEST_SET_REASON, "{long}");

        let fixed = set_result_reason(result);
        for (room, results_after, expected) in [
            // Room for this reason and nothing after it.
            (1 + 3 + 4 + long.len() + 1, 0, long),
            // One byte short.
            (1 + 3 + 4 + long.len(), 0, fixed),
            // Room for this one, but not for one more result after it.
            (1 + 3 + 4 + long.len() + 1, 1, fixed),
            (1 + 3 + 4 + long.len() + 1 + SET_RESULT_BYTES, 1, long),
        ] {
            let mut bytes = vec![0u8; room];
            let mut writer = CdrWriter::new(&mut bytes);
            write_applied_result(
                &mut writer,
                &server,
                NODE,
                "left_wheel_speed_limit_xx",
                &value,
                result,
                results_after,
            )
            .expect("the result fits");
            let written = writer.position();
            let mut reader = CdrReader::new(&bytes[..written]);
            assert!(!reader.read_bool().expect("flag"));
            assert_eq!(
                reader.read_string().expect("reason"),
                expected,
                "room {room}, {results_after} result(s) after"
            );
        }
    }

    /// Issue 1151 — the opt-in. With `allow_undeclared` on, the same request
    /// declares the name, which is upstream's `allow_undeclared_parameters`.
    #[test]
    fn set_parameters_declares_an_unknown_name_under_allow_undeclared() {
        let mut server = permissive_server();

        let mut request = Box::new(SetParametersRequest::default());
        let mut v = wire_value_of(3);
        v.double_value = 5.0;
        push_param!(request, "fresh", v);

        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_set_parameters(&mut server, &mut staged(), NODE, reader, writer)
        });
        let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
        assert!(reply.results[0].successful, "{}", reply.results[0].reason);
        assert_eq!(reply.results[0].reason.as_str(), "");
        assert_eq!(server.get_double(NODE, "fresh"), Some(5.0));
    }

    /// Issue 1150 on the wire — a value inside min..max but off the step is
    /// refused as out of range by the streaming `SetParameters`.
    #[test]
    fn set_parameters_refuses_a_value_off_the_step() {
        let mut server = described_server();
        let mut request = Box::new(SetParametersRequest::default());
        let mut off_step = wire_value_of(3);
        off_step.double_value = 4.2; // 0..10 step 0.5
        push_param!(request, "speed", off_step);

        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_set_parameters(&mut server, &mut staged(), NODE, reader, writer)
        });
        let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
        assert!(!reply.results[0].successful);
        // rclcpp's wording, not the store's "Value out of range".
        assert_eq!(
            reply.results[0].reason.as_str(),
            "Parameter {speed} doesn't comply with floating point range."
        );
        assert_eq!(server.get_double(NODE, "speed"), Some(1.0));
    }

    /// Issue 1151, atomic variant — one undeclared name in the batch rejects
    /// the WHOLE batch: the declared sibling keeps its old value.
    #[test]
    fn set_parameters_atomically_rejects_the_batch_on_an_undeclared_name() {
        let mut server = leaked_server();
        assert!(server.declare(NODE, "max_speed", InternalValue::Double(1.0)));

        let mut request = Box::new(SetParametersAtomicallyRequest::default());
        let mut good = wire_value_of(3);
        good.double_value = 2.0;
        push_param!(request, "max_speed", good);
        let mut typo = wire_value_of(3);
        typo.double_value = 5.0;
        push_param!(request, "max_speeed", typo);

        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_set_parameters_atomically(&mut server, &mut staged(), NODE, reader, writer)
        });
        let reply: Box<SetParametersAtomicallyResponse> = decode_boxed(&streamed);
        assert!(!reply.result.successful);
        assert!(!reply.result.reason.is_empty());

        assert_eq!(
            server.get_double(NODE, "max_speed"),
            Some(1.0),
            "atomic: the good half must not have applied"
        );
        assert!(!server.has(NODE, "max_speeed"));
        assert_eq!(server.len(NODE), 1);

        // Same batch, permissive store: applies whole.
        let mut server = permissive_server();
        assert!(server.declare(NODE, "max_speed", InternalValue::Double(1.0)));
        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_set_parameters_atomically(&mut server, &mut staged(), NODE, reader, writer)
        });
        let reply: Box<SetParametersAtomicallyResponse> = decode_boxed(&streamed);
        assert!(reply.result.successful, "{}", reply.result.reason);
        assert_eq!(server.get_double(NODE, "max_speed"), Some(2.0));
        assert_eq!(server.get_double(NODE, "max_speeed"), Some(5.0));
    }

    // ── phase-426 W1/W2: the six services are keyed by NODE ──

    /// The nodes a two-node image composes onto one executor. W3 registers a
    /// SET of six services per node; the handlers already take the key, so
    /// these tests drive them the way W3 will.
    const TALKER: NodeKey = NodeKey::new(0);
    const LISTENER: NodeKey = NodeKey::new(1);

    /// `GetParameters` against two nodes holding the same name reads each
    /// node's own value. Before W1 the store was flat, so `/talker/rate` and
    /// `/listener/rate` were one parameter and one of the two declares
    /// silently lost.
    #[test]
    fn get_parameters_reads_the_asking_nodes_own_value() {
        let mut server = leaked_server();
        assert!(server.declare(TALKER, "rate", InternalValue::Integer(10)));
        assert!(
            server.declare(LISTENER, "rate", InternalValue::Integer(20)),
            "a sibling's identical name is a different parameter"
        );

        let request = names_request!(GetParametersRequest, &["rate"][..]);
        for (node, expected) in [(TALKER, 10i64), (LISTENER, 20)] {
            let streamed = run_streaming(&encode(&*request), |reader, writer| {
                stream_get_parameters(&server, node, reader, writer)
            });
            let mut reader = CdrReader::new_with_header(&streamed).expect("reply header");
            assert_eq!(reader.read_sequence_len().expect("len"), 1);
            let value = ParameterValue::deserialize(&mut reader).expect("value");
            assert_eq!(value.integer_value, expected, "node {}", node.raw());
        }
    }

    /// `SetParameters` writes only the asking node's slot.
    #[test]
    fn set_parameters_writes_only_the_asking_nodes_slot() {
        let mut server = leaked_server();
        assert!(server.declare(TALKER, "rate", InternalValue::Integer(10)));
        assert!(server.declare(LISTENER, "rate", InternalValue::Integer(20)));

        let mut request = Box::new(SetParametersRequest::default());
        let mut v = wire_value_of(2);
        v.integer_value = 99;
        push_param!(request, "rate", v);

        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_set_parameters(&mut server, &mut staged(), TALKER, reader, writer)
        });
        let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
        assert!(reply.results[0].successful, "{}", reply.results[0].reason);

        assert_eq!(server.get_integer(TALKER, "rate"), Some(99));
        assert_eq!(
            server.get_integer(LISTENER, "rate"),
            Some(20),
            "the sibling's parameter must not move"
        );
    }

    /// `ListParameters` enumerates the asking node, not the image.
    #[test]
    fn list_parameters_enumerates_only_the_asking_node() {
        let mut server = leaked_server();
        assert!(server.declare(TALKER, "rate", InternalValue::Integer(10)));
        assert!(server.declare(TALKER, "topic", InternalValue::from_string("a").unwrap()));
        assert!(server.declare(LISTENER, "only_mine", InternalValue::Bool(true)));

        let request = Box::new(ListParametersRequest::default());
        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_list_parameters(&server, TALKER, reader, writer)
        });
        let reply: Box<ListParametersResponse> = decode_boxed(&streamed);
        let names: AllocVec<&str> = reply.result.names.iter().map(|n| n.as_str()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.contains(&"rate"), "{names:?}");
        assert!(names.contains(&"topic"), "{names:?}");
        assert!(
            !names.contains(&"only_mine"),
            "a sibling's parameter leaked into the listing: {names:?}"
        );
    }

    /// Issue 1151 per node — `allow_undeclared` is upstream's NODE option, so
    /// one node opting in must not open its sibling to declare-on-set.
    #[test]
    fn allow_undeclared_on_one_node_does_not_open_its_sibling() {
        let mut server = leaked_server();
        server.set_allow_undeclared(TALKER, true);

        let mut request = Box::new(SetParametersRequest::default());
        let mut v = wire_value_of(2);
        v.integer_value = 7;
        push_param!(request, "fresh", v);

        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_set_parameters(&mut server, &mut staged(), TALKER, reader, writer)
        });
        let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
        assert!(reply.results[0].successful, "{}", reply.results[0].reason);

        let streamed = run_streaming(&encode(&*request), |reader, writer| {
            stream_set_parameters(&mut server, &mut staged(), LISTENER, reader, writer)
        });
        let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
        assert!(!reply.results[0].successful);
        assert_eq!(
            reply.results[0].reason.as_str(),
            "parameter 'fresh' cannot be set because it was not declared"
        );

        assert_eq!(server.get_integer(TALKER, "fresh"), Some(7));
        assert!(!server.has(LISTENER, "fresh"));
    }

    /// phase-426 W2 — every WIRE path refuses an undeclared name and an
    /// off-step value, on each node independently. The two set services are
    /// the whole write surface on the wire; this is the sweep, not a sample.
    #[test]
    fn every_wire_set_path_refuses_undeclared_and_off_step_per_node() {
        for node in [TALKER, LISTENER] {
            let mut server = leaked_server();
            assert!(
                server.declare_with_descriptor(
                    node,
                    "speed",
                    InternalValue::Double(1.0),
                    Some(
                        InternalDescriptor::new("speed", InternalType::Double)
                            .expect("name fits")
                            .with_float_range(0.0, 10.0, 0.5),
                    ),
                )
            );

            let mut undeclared = Box::new(SetParametersRequest::default());
            let mut v = wire_value_of(3);
            v.double_value = 5.0;
            push_param!(undeclared, "speeed", v);

            let mut off_step = Box::new(SetParametersRequest::default());
            let mut v = wire_value_of(3);
            v.double_value = 4.2; // inside 0..10, off the 0.5 lattice
            push_param!(off_step, "speed", v);

            // SetParameters
            let streamed = run_streaming(&encode(&*undeclared), |reader, writer| {
                stream_set_parameters(&mut server, &mut staged(), node, reader, writer)
            });
            let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
            assert!(!reply.results[0].successful);
            assert_eq!(
                reply.results[0].reason.as_str(),
                "parameter 'speeed' cannot be set because it was not declared"
            );

            let streamed = run_streaming(&encode(&*off_step), |reader, writer| {
                stream_set_parameters(&mut server, &mut staged(), node, reader, writer)
            });
            let reply: Box<SetParametersResponse> = decode_boxed(&streamed);
            assert!(!reply.results[0].successful);
            assert_eq!(
                reply.results[0].reason.as_str(),
                "Parameter {speed} doesn't comply with floating point range."
            );

            // SetParametersAtomically — the same two requests, re-encoded
            // under the atomic request type.
            let mut undeclared_atomic = Box::new(SetParametersAtomicallyRequest::default());
            let mut v = wire_value_of(3);
            v.double_value = 5.0;
            push_param!(undeclared_atomic, "speeed", v);
            let streamed = run_streaming(&encode(&*undeclared_atomic), |reader, writer| {
                stream_set_parameters_atomically(&mut server, &mut staged(), node, reader, writer)
            });
            let reply: Box<SetParametersAtomicallyResponse> = decode_boxed(&streamed);
            assert!(!reply.result.successful);

            let mut off_step_atomic = Box::new(SetParametersAtomicallyRequest::default());
            let mut v = wire_value_of(3);
            v.double_value = 4.2;
            push_param!(off_step_atomic, "speed", v);
            let streamed = run_streaming(&encode(&*off_step_atomic), |reader, writer| {
                stream_set_parameters_atomically(&mut server, &mut staged(), node, reader, writer)
            });
            let reply: Box<SetParametersAtomicallyResponse> = decode_boxed(&streamed);
            assert!(!reply.result.successful);

            // Nothing moved, and nothing was created.
            assert_eq!(server.get_double(node, "speed"), Some(1.0));
            assert!(!server.has(node, "speeed"));
            assert_eq!(server.len(node), 1);
        }
    }

    /// The streaming readers refuse a sequence or string the generated
    /// `Deserialize` could not have held, so the two paths agree on what is a
    /// malformed request as well as on what is a valid one. If a regenerated
    /// message changes a capacity, this fails rather than the wire silently
    /// diverging.
    #[test]
    fn wire_capacities_match_the_generated_messages() {
        let request = Box::new(GetParametersRequest::default());
        assert_eq!(request.names.capacity(), WIRE_SEQ_CAP);
        assert_eq!(wire_string("").capacity(), WIRE_STRING_CAP);

        let value = Box::new(ParameterValue::default());
        assert_eq!(value.string_value.capacity(), WIRE_STRING_CAP);
        assert_eq!(value.byte_array_value.capacity(), WIRE_SEQ_CAP);
        assert_eq!(value.bool_array_value.capacity(), WIRE_SEQ_CAP);
        assert_eq!(value.integer_array_value.capacity(), WIRE_SEQ_CAP);
        assert_eq!(value.double_array_value.capacity(), WIRE_SEQ_CAP);
        assert_eq!(value.string_array_value.capacity(), WIRE_SEQ_CAP);

        let descriptor = Box::new(ParameterDescriptor::default());
        assert_eq!(descriptor.name.capacity(), WIRE_STRING_CAP);
        assert_eq!(descriptor.description.capacity(), WIRE_STRING_CAP);
        assert_eq!(
            descriptor.additional_constraints.capacity(),
            WIRE_STRING_CAP
        );
        assert_eq!(descriptor.floating_point_range.capacity(), 1);
        assert_eq!(descriptor.integer_range.capacity(), 1);

        let listed = Box::new(ListParametersResponse::default());
        assert_eq!(listed.result.names.capacity(), WIRE_SEQ_CAP);
        assert_eq!(listed.result.prefixes.capacity(), WIRE_SEQ_CAP);
        assert_eq!(MAX_PARAMS_PER_REQUEST, WIRE_SEQ_CAP);
    }

    /// phase-382 W1' measured, in one line.
    ///
    /// The dominant local of every streaming handler is one internal
    /// `ParameterValue` — the value ~~`read_parameter_value`~~ builds for the
    /// parameter in flight. It replaces a by-value `SetParametersRequest` on
    /// the calling task's stack. This is a DOMINANT-LOCAL bound, not a full
    /// stack profile.
    #[test]
    fn the_streaming_peak_is_one_internal_value_not_the_whole_request() {
        let internal = core::mem::size_of::<InternalValue>();
        let request = core::mem::size_of::<SetParametersRequest>();
        let reply = core::mem::size_of::<GetParametersResponse>();
        assert!(
            request / internal >= 100,
            "the phase doc claims two orders of magnitude: request {request} / internal {internal}"
        );
        assert!(
            reply / internal >= 100,
            "reply {reply} / internal {internal}"
        );
    }

    // =======================================================================
    // phase-446 F3 -- THE SERVICE BUFFER, DERIVED FROM THE DECLARATIONS
    // =======================================================================

    /// The island's four nodes, as the entity inventory writes
    /// `NROS_PARAM_SERVICE_SHAPE` for them: 21 declared scalars plus one
    /// `use_sim_time` each, and `mrm_handler`'s single dotted prefix
    /// (`turning_hazard_on`, 17 bytes). nros-cli-core's
    /// `each_node_carries_its_parameter_service_shape` is where that token is
    /// produced; here is where it becomes a size.
    const ISLAND_SHAPES: [[usize; 9]; 4] = [
        [4, 40, 0, 0, 0, 0, 0, 0, 0],
        [6, 69, 0, 0, 0, 0, 0, 0, 0],
        [8, 170, 1, 17, 0, 0, 0, 0, 0],
        [7, 103, 0, 0, 0, 0, 0, 0, 0],
    ];

    /// The island's capacities. phase-446 W4 derives the string, array and
    /// byte-array limits to 0 from the same contract -- every declared
    /// parameter is a scalar -- so the only one still open is the description,
    /// which F2 made a board fact.
    /// phase-417 W4.a -- `constraints` is a SECOND argument rather than this
    /// build's constant, because the two callers ask different questions. The
    /// exact-number test below states the island's own capacities; the
    /// worst-message probe has to match whatever THIS build resolved, or it
    /// compares a bound against a message serialized under another capacity.
    const fn island_caps(description: usize, constraints: usize) -> ParamWireCaps {
        ParamWireCaps {
            string: 0,
            array: 0,
            string_array: 0,
            byte_array: 0,
            description,
            constraints,
        }
    }

    /// phase-446 F3 -- what the island's declarations size its buffer to, at
    /// both ends of the one capacity the contract does not decide.
    #[test]
    fn the_island_s_declarations_size_its_service_buffer() {
        // At F2's default description capacity the DESCRIBE reply dominates:
        // 256 bytes of free text per parameter outweighs everything else.
        //
        // phase-417 W4.a -- and it is STILL 2741, which is the point of giving
        // `additional_constraints` its own knob with a default of 0. Sharing
        // the description's capacity would have made this 4789 for every
        // image, declared or not, and 4789 is past the 4096 fallback: a field
        // nobody had set would have decided the buffer's size. The cost is
        // measured below rather than argued.
        let at_default = param_service_bound(&ISLAND_SHAPES, island_caps(256, 0));
        assert_eq!(at_default.describe_reply, 2741);
        assert_eq!(at_default.total(), 2741);

        // An image that DOES state `NROS_PARAMS_MAX_CONSTRAINTS_BYTES` pays for
        // it, per parameter, exactly as it pays for descriptions.
        let stated = param_service_bound(&ISLAND_SHAPES, island_caps(256, 256));
        assert_eq!(stated.describe_reply, 2741 + 8 * 256);
        assert!(
            stated.total() > PARAM_SERVICE_BUFFER_SIZE,
            "an image stating both text capacities at 256 over 8 parameters needs \
             {} bytes, which is what makes the DERIVED buffer load-bearing",
            stated.total()
        );

        // Stating `NROS_PARAMS_MAX_DESCRIPTION_BYTES=0` -- what an image that
        // declares no descriptions should say -- takes 2048 bytes of free text
        // out of the describe reply. It still decides the size, but only just:
        // the set request, which carries every declared name AND value, is 24
        // bytes behind it.
        let bare = param_service_bound(&ISLAND_SHAPES, island_caps(0, 0));
        assert_eq!(bare.describe_reply, 693);
        assert_eq!(bare.set_request, 669);
        assert_eq!(bare.total(), 693);

        // The whole point of deriving it: both are under the configured 4096,
        // and the pair is sized twice over.
        assert!(
            at_default.total() < PARAM_SERVICE_BUFFER_SIZE,
            "{} derived against {PARAM_SERVICE_BUFFER_SIZE} configured",
            at_default.total()
        );

        // The worst NODE decides each message -- the shapes are not summed.
        // Every request addresses one node's six, so the 8-parameter node is
        // the whole image's bound and the 4-parameter node adds nothing.
        let worst_alone = param_service_bound(&ISLAND_SHAPES[2..3], island_caps(256, 0));
        assert_eq!(worst_alone.total(), at_default.total());
        let smallest_alone = param_service_bound(&ISLAND_SHAPES[..1], island_caps(256, 0));
        assert!(smallest_alone.total() < at_default.total());
    }

    /// With no declaration -- this crate's own test build, which reads no
    /// contract -- nothing is derived, and the configured size is a FLOOR
    /// under what a full store needs (issue 2639): a `list_parameters` reply
    /// of every name the store can hold fits.
    #[test]
    fn no_declaration_keeps_the_configured_buffer() {
        assert!(!param_service_buffer_derived());
        assert!(param_service_buffer_bytes() >= PARAM_SERVICE_BUFFER_SIZE);
        let mut server = leaked_server();
        let mut i = 0;
        while server.declare(
            NODE,
            &name_of(&alloc::format!("a.b{i}"), MAX_PARAM_NAME_LEN),
            InternalValue::Integer(0),
        ) {
            i += 1;
        }
        assert!(
            i > WIRE_SEQ_CAP || i == nros_params::MAX_PARAMETERS,
            "the store filled at {i}"
        );
        let request = encode(&ListParametersRequest::default());
        let reply = run_streaming(&request, |r, w| stream_list_parameters(&server, NODE, r, w));
        assert!(
            reply.len() <= param_service_buffer_bytes(),
            "a full store's listing ({} B) must fit the {} B buffer",
            reply.len(),
            param_service_buffer_bytes()
        );
    }

    /// A distinct parameter name of exactly `len` bytes, from a readable stem.
    fn name_of(stem: &str, len: usize) -> alloc::string::String {
        let mut s = alloc::string::String::from(stem);
        assert!(s.len() <= len && len <= MAX_PARAM_NAME_LEN);
        while s.len() < len {
            s.push('_');
        }
        s
    }

    /// The island's WORST node, name for name: 8 parameters, 170 bytes of
    /// names, one 17-byte dotted prefix, the longest name 35 bytes. Only the
    /// lengths matter to the bound, so the stems are readable stand-ins for
    /// `mrm_handler`'s real ones.
    #[inline(never)]
    fn island_node_names() -> AllocVec<alloc::string::String> {
        let v: AllocVec<alloc::string::String> = alloc::vec![
            name_of("minimum_risk_maneuver_state", 35),
            // The one dotted name: `turning_hazard_on` is the 17-byte prefix.
            alloc::string::String::from("turning_hazard_on.duration"),
            alloc::string::String::from("use_sim_time"),
            name_of("comfortable_stop", 22),
            name_of("emergency_stop", 22),
            name_of("pull_over_ok", 19),
            name_of("timeout_ms", 17),
            name_of("retry_count", 17),
        ];
        assert_eq!(v.len(), ISLAND_SHAPES[2][SHAPE_PARAMS]);
        let bytes: usize = v.iter().map(|n| n.len()).sum();
        assert_eq!(bytes, ISLAND_SHAPES[2][SHAPE_NAME_BYTES]);
        v
    }

    /// That node declared: every parameter a scalar, every descriptor carrying
    /// a description AT CAPACITY and, where its type admits one, a range --
    /// the largest store the island's declaration can produce.
    #[inline(never)]
    fn island_node_server() -> (ParameterServer<'static>, AllocVec<alloc::string::String>) {
        let mut server = leaked_server();
        let names = island_node_names();
        let desc = "d".repeat(nros_params::MAX_PARAM_DESCRIPTION_LEN);
        // phase-417 W4.a -- at THIS BUILD's constraints capacity, whatever the
        // rungs made it (0 by default). Written from the constant rather than
        // from a literal so the serialized message and the derived bound move
        // together under any knob setting; a fixture pinned to 256 would read
        // as coverage on a build that states 0 and overflow one that states
        // more.
        let constraints = "c".repeat(nros_params::MAX_PARAM_CONSTRAINTS_LEN);
        for (i, name) in names.iter().enumerate() {
            let (value, descriptor) = if name.as_str() == "use_sim_time" {
                // A bool takes neither kind of range, so this one descriptor
                // is 31 bytes under the bound's worst case -- see MARGIN below.
                (
                    InternalValue::Bool(true),
                    InternalDescriptor::new(name, InternalType::Bool).expect("name fits"),
                )
            } else if i % 2 == 0 {
                (
                    InternalValue::Integer(0),
                    InternalDescriptor::new(name, InternalType::Integer)
                        .expect("name fits")
                        .with_integer_range(-1000, 1000, 1),
                )
            } else {
                (
                    InternalValue::Double(1.0),
                    InternalDescriptor::new(name, InternalType::Double)
                        .expect("name fits")
                        .with_float_range(0.0, 10.0, 0.0),
                )
            };
            // BOTH texts at capacity — phase-417 W4.a gave the descriptor an
            // `additional_constraints` field and the bound prices it, so the
            // worst message this probe serializes has to carry it. A fixture
            // that left it empty would make the bound read too generous and
            // `MARGIN` would catch it, which is the whole point of asserting
            // the gap in both directions.
            let descriptor = descriptor
                .with_description(&desc)
                .with_additional_constraints(&constraints)
                .with_dynamic_typing(true);
            assert!(
                server.declare_with_descriptor(NODE, name, value, Some(descriptor)),
                "the fixture lost `{name}`, which would make every comparison below vacuous"
            );
        }
        (server, names)
    }

    /// phase-446 F3 -- SERIALIZE the worst message of every service for a
    /// declared set, and prove each one fits the size derived from that set's
    /// shape.
    ///
    /// This is what keeps [`node_bound`] honest: it mirrors the serializers
    /// line for line, and nothing in the compiler ties the two together. The
    /// derivation prices CDR padding at its WORST (every string may cost 3
    /// bytes of alignment, every 8-byte field 7) and gives every descriptor a
    /// range, so a real message always lands somewhat under the bound.
    /// `MARGIN` is how far, and it is asserted in BOTH directions: a bound
    /// that drifted far above what the messages need would have stopped being
    /// a derivation and become a guess.
    #[test]
    fn the_worst_messages_fit_the_derived_bound() {
        /// Every message must land within this many bytes of its bound.
        ///
        /// Measured gaps, largest first: describe reply 85, set request 53,
        /// get reply 43, list reply 23, names request 19, set reply 10, list
        /// request 7, types reply 3. The describe reply's 85 is 3% of its
        /// 2741, and 28 of those bytes are the one `use_sim_time` parameter,
        /// which is a bool and so can carry NEITHER kind of range; the rest is
        /// CDR padding the derivation prices at its worst.
        const MARGIN: usize = 96;

        let (mut server, owned) = island_node_server();
        let names: AllocVec<&str> = owned.iter().map(|n| n.as_str()).collect();
        let bound = param_service_bound(&ISLAND_SHAPES[2..3], ParamWireCaps::THIS_BUILD);
        // The host build's string and array capacities differ from the
        // island's, but this shape declares none of those types, so the two
        // bounds coincide: the numbers below ARE the island's.
        assert_eq!(
            bound,
            param_service_bound(
                &ISLAND_SHAPES[2..3],
                island_caps(
                    nros_params::MAX_PARAM_DESCRIPTION_LEN,
                    nros_params::MAX_PARAM_CONSTRAINTS_LEN
                )
            )
        );

        let check = |what: &str, actual: usize, bound: usize| {
            assert!(
                actual <= bound,
                "{what}: {actual} serialized bytes do NOT fit the derived bound of {bound}"
            );
            assert!(
                bound - actual <= MARGIN,
                "{what}: the bound {bound} is {} bytes above the {actual} a real message \
                 needs, past the stated margin of {MARGIN}",
                bound - actual
            );
        };

        // The request every one of get / describe / get_types takes: one name
        // per declared parameter.
        let names_request = encode(&*names_request!(GetParametersRequest, &names));
        check("names request", names_request.len(), bound.names_request);

        let get_reply = run_streaming(&names_request, |r, w| {
            stream_get_parameters(&server, NODE, r, w)
        });
        check("get_parameters reply", get_reply.len(), bound.get_reply);

        let describe_request = encode(&*names_request!(DescribeParametersRequest, &names));
        let describe_reply = run_streaming(&describe_request, |r, w| {
            stream_describe_parameters(&server, NODE, r, w)
        });
        check(
            "describe_parameters reply",
            describe_reply.len(),
            bound.describe_reply,
        );

        let types_request = encode(&*names_request!(GetParameterTypesRequest, &names));
        let types_reply = run_streaming(&types_request, |r, w| {
            stream_get_parameter_types(&server, NODE, r, w)
        });
        check(
            "get_parameter_types reply",
            types_reply.len(),
            bound.types_reply,
        );

        // list_parameters, filtered on the one prefix the declaration has.
        #[inline(never)]
        fn list_request(prefixes: &[&str]) -> Box<ListParametersRequest> {
            let mut req = Box::new(ListParametersRequest::default());
            for p in prefixes {
                req.prefixes.push(wire_string(p)).expect("64 prefixes fit");
            }
            req
        }
        let list_req = encode(&*list_request(&["turning_hazard_on"]));
        check(
            "list_parameters request",
            list_req.len(),
            bound.list_request,
        );

        // The worst list REPLY is the unfiltered one: every name and every
        // prefix.
        let list_reply = run_streaming(&encode(&*list_request(&[])), |r, w| {
            stream_list_parameters(&server, NODE, r, w)
        });
        check("list_parameters reply", list_reply.len(), bound.list_reply);

        // The set request: every declared name carrying a value of its
        // declared type.
        #[inline(never)]
        fn set_request(names: &[&str]) -> Box<SetParametersRequest> {
            let mut req = Box::new(SetParametersRequest::default());
            for (i, name) in names.iter().enumerate() {
                let mut v = wire_value_of(if i % 2 == 0 { 2 } else { 3 });
                v.integer_value = i64::MIN;
                v.double_value = f64::MIN;
                push_param!(req, *name, v);
            }
            req
        }
        let set_req = encode(&*set_request(&names));
        check("set_parameters request", set_req.len(), bound.set_request);

        // The worst set REPLY carries the longest reason on every result.
        // That reason is the issue-1151 refusal, so run the very same request
        // against a node that has declared NOTHING: same request bytes, eight
        // results each carrying `UNDECLARED_REASON`. The wire reason names the
        // parameter (issue 2731), and for these long names it is longer than
        // the bound prices, so the reply is written into a buffer of exactly
        // the bound, as the live one is, where each result falls back to the
        // priced reason rather than outgrow it.
        assert_eq!(LONGEST_SET_REASON, UNDECLARED_REASON.len());
        let set_reply = run_streaming_in(&set_req, bound.set_reply, |r, w| {
            stream_set_parameters(&mut server, &mut staged(), NodeKey::new(1), r, w)
        });
        check("set_parameters reply", set_reply.len(), bound.set_reply);

        // The atomic reply is a single result, so it never decides the size.
        let atomic_reply = run_streaming(&set_req, |r, w| {
            stream_set_parameters_atomically(&mut server, &mut staged(), NodeKey::new(1), r, w)
        });
        assert!(atomic_reply.len() <= bound.set_reply);

        // Every message fits ONE half of the pair, which is what the executor
        // actually allocates.
        let half = bound.total();
        for (what, len) in [
            ("names request", names_request.len()),
            ("get reply", get_reply.len()),
            ("describe reply", describe_reply.len()),
            ("types reply", types_reply.len()),
            ("list request", list_req.len()),
            ("list reply", list_reply.len()),
            ("set request", set_req.len()),
            ("set reply", set_reply.len()),
        ] {
            assert!(
                len <= half,
                "{what} ({len}) does not fit the {half}-byte half"
            );
        }

        // phase-461 W2 -- the INBOX leg. A request has to land in the
        // transport's ring before any of the above runs, so the same real
        // bytes are checked against the slot this shape derives, at depth 1.
        let slot = bound.request_max().next_multiple_of(4);
        for (what, len) in [
            ("names request", names_request.len()),
            ("list request", list_req.len()),
            ("set request", set_req.len()),
        ] {
            assert!(
                len <= slot,
                "{what} ({len}) does not fit the {slot}-byte inbox slot this shape derives"
            );
        }
        // And the saving: the slot is the REQUESTS' bound, well under the
        // half the buffer pair needs, because the describe reply at capacity
        // decides that one and never travels this way.
        assert!(
            slot < half,
            "the inbox slot {slot} is not smaller than the buffer half {half}; the request \
             / reply asymmetry is the whole of this wave's saving"
        );
    }

    // Issue 3041.
    /// The largest `ParameterEvent` a node can emit fits the derived bound,
    /// including for a node that declares no parameter at all: its start-up
    /// event still names `use_sim_time`, which every node holds. Unpriced,
    /// that event did not fit and every fresh talker logged an ERROR on boot.
    #[test]
    fn the_largest_parameter_event_fits_the_derived_bound() {
        use crate::param_sizing::EVENT_NODE_NAME_CAP;
        // The CDR padding the bound prices at its worst (each string and
        // sequence length at 3 bytes of padding). Measured: 18 bytes for the
        // node declaring nothing.
        const MARGIN: usize = 24;
        let fqn: alloc::string::String = core::iter::once('/')
            .chain(core::iter::repeat_n('n', EVENT_NODE_NAME_CAP - 1))
            .collect();
        assert_eq!(fqn.len(), EVENT_NODE_NAME_CAP);
        #[cfg(feature = "sim-time")]
        assert_eq!(
            crate::param_sizing::IMPLICIT_PARAM_NAME,
            crate::time_source::USE_SIM_TIME_PARAM
        );
        let value = InternalValue::Bool(true);
        for (what, shape, name) in [
            (
                "a node declaring nothing",
                [0usize; 9],
                crate::param_sizing::IMPLICIT_PARAM_NAME,
            ),
            (
                "a node declaring scalars",
                ISLAND_SHAPES[0],
                "a_forty_byte_parameter_name_xxxxxxxxxxxx",
            ),
        ] {
            let bound = param_service_bound(&[shape], ParamWireCaps::THIS_BUILD);
            let mut buf = alloc::vec![0u8; bound.total()];
            for kind in [
                nros_params::ParameterEventKind::New,
                nros_params::ParameterEventKind::Changed,
                nros_params::ParameterEventKind::Deleted,
            ] {
                let deleted = kind == nros_params::ParameterEventKind::Deleted;
                let n = encode_parameter_event(
                    &mut buf,
                    u64::MAX,
                    &fqn,
                    kind,
                    name,
                    (!deleted).then_some(&value),
                )
                .unwrap_or_else(|| {
                    panic!(
                        "{what}: the event does not fit the {}-byte buffer",
                        bound.total()
                    )
                });
                assert!(
                    n <= bound.event,
                    "{what}: {n} bytes over the bound {}",
                    bound.event
                );
                assert!(
                    bound.event - n <= MARGIN,
                    "{what}: the bound {} is {} bytes above the {n} the event needs",
                    bound.event,
                    bound.event - n
                );
            }
        }
    }

    /// phase-461 W2 -- `request_max` is the largest of the three REQUESTS and
    /// never a reply.
    #[test]
    fn the_inbox_bound_is_the_requests_and_only_the_requests() {
        let b = ParamServiceBound {
            names_request: 11,
            get_reply: 9_000,
            describe_reply: 9_001,
            types_reply: 9_002,
            list_request: 22,
            list_reply: 9_003,
            set_request: 33,
            set_reply: 9_004,
            event: 44,
        };
        assert_eq!(b.request_max(), 33);
        assert_eq!(b.total(), 9_004);
    }

    /// phase-461 W2 / issue 1352 -- the island's shapes, priced.
    ///
    /// The issue and `nxp-deployment.md` section 8 carry 2,408 B for
    /// `set_parameters`, read off `NROS_PARAMS_MAX_PARAMETERS` = 25. That is the
    /// STORE's capacity across all four nodes (21 declared plus one
    /// `use_sim_time` each), not any node's shape, and each request addresses
    /// ONE node's six services. The worst island node declares 8; its worst
    /// well-formed request is 669 B. A 2,408 B request is one naming 25
    /// parameters at a node that has 8 -- refused by the issue-1151 path,
    /// never sized for.
    #[test]
    fn the_islands_worst_request_is_one_nodes_not_the_stores() {
        let caps = island_caps(256, 0);
        let per_node: AllocVec<usize> = ISLAND_SHAPES
            .iter()
            .map(|shape| param_service_bound(core::slice::from_ref(shape), caps).request_max())
            .collect();
        assert_eq!(per_node, [295, 446, 669, 541], "per-node worst request");

        // The worst NODE decides, which is what the family's one slot size is.
        let worst = param_service_bound(&ISLAND_SHAPES, caps).request_max();
        assert_eq!(worst, 669);
        assert_eq!(worst.next_multiple_of(4), 672);

        // Depth 1 at the declared shape, against the flat geometry it
        // replaces: 4 slots of 1,024 B for each of the 24 parameter
        // queryables. The entry is 12 B on the board (a 32-bit target); the
        // host's is wider, so the ring bytes are compared at the board's.
        const BOARD_ENTRY: usize = 12;
        let before = 24 * 4 * (1024 + BOARD_ENTRY);
        let after = 24 * (672 + BOARD_ENTRY);
        assert_eq!(before, 99_456);
        assert_eq!(after, 16_416);
        assert!(
            before - after == 83_040,
            "the ring saving the phase doc's table states"
        );

        // A well-formed request at the STORE's capacity is what the issue
        // priced, and it fits no node's slot -- correctly, because no node can
        // receive it.
        let store_wide =
            param_service_bound(&[[25, 25 * 35, 0, 0, 0, 0, 0, 0, 0]], caps).request_max();
        assert!(
            store_wide > 2_400 && store_wide > worst,
            "the 2,408 B figure is the store's capacity, not a node's: {store_wide}"
        );
    }

    /// phase-461 W2 -- the geometry this build resolved, and the const assert
    /// that guards it.
    ///
    /// The assert itself is a compile-time fact and cannot be observed from a
    /// test; what a test CAN hold is the property the assert encodes, at the
    /// values this build has. The negative control is a BUILD, run in the
    /// commit that landed this:
    ///
    /// ```text
    /// NROS_DECLARED_PARAM_SERVICE_SHAPE=8:170:1:17:0:0:0:0:0 \
    ///   NROS_PARAMS_SERVICE_INBOX_BYTES=672 cargo build -p nros-node   # builds
    /// NROS_DECLARED_PARAM_SERVICE_SHAPE=8:170:1:17:0:0:0:0:0 \
    ///   NROS_PARAMS_SERVICE_INBOX_BYTES=668 cargo build -p nros-node   # refuses,
    ///   naming NROS_PARAMS_SERVICE_INBOX_BYTES
    /// ```
    #[test]
    fn the_resolved_inbox_geometry_holds_its_own_bound() {
        const { assert!(PARAM_INBOX_DEPTH >= 1, "a depth-0 ring holds nothing") };
        if let Some(shapes) = crate::config::DECLARED_PARAM_SERVICE_SHAPES {
            let worst = param_service_bound(shapes, ParamWireCaps::THIS_BUILD).request_max();
            assert!(
                PARAM_INBOX_SLOT_BYTES >= worst,
                "the resolved slot {PARAM_INBOX_SLOT_BYTES} is under the declared worst \
                 request {worst}; the const assert should have refused this build"
            );
        } else {
            // No declaration: the executor-side fallback stands as a floor
            // under a request naming every parameter of a full store (issue
            // 2639).
            assert_eq!(
                PARAM_INBOX_SLOT_BYTES,
                PARAM_SERVICE_BUFFER_SIZE
                    .max(FULL_STORE_REQUEST_BYTES)
                    .next_multiple_of(4)
            );
        }
        assert_eq!(
            PARAM_INBOX_BYTES_PER_QUERYABLE,
            PARAM_INBOX_DEPTH
                * (PARAM_INBOX_SLOT_BYTES + core::mem::size_of::<nros_rmw::InboxEntry>())
        );
    }

    // ── RFC-0105 D10.2 / issue 1812: the staging slot ──────────────────────

    /// Bytes painted below the measuring frame. Far more than any handler
    /// frame, far less than the measuring thread's stack.
    const PAINT: usize = 256 * 1024;
    const PATTERN: u8 = 0xA5;

    /// What one call of [`stack_window`] does with its buffer.
    #[derive(Clone, Copy, PartialEq)]
    enum Window {
        /// Fill it with [`PATTERN`].
        Paint,
        /// Record the bytes this frame's OWN prologue clobbered, then repaint.
        FindProbes,
        /// Count the untouched bytes at the deep end.
        Read,
    }

    /// ONE function paints the region, finds its own stack probes, and reads
    /// the region back, so all three calls — made from one caller frame —
    /// see the buffer at the SAME address with the SAME prologue. Two
    /// functions cannot promise that: their frame layouts are the compiler's
    /// choice, and on aarch64 a separate reader saved 16 B more registers
    /// than the painter, so its buffer began 16 never-painted (zero) bytes
    /// below the paint and every measurement read as the whole `PAINT`. The
    /// address is returned and compared rather than assumed.
    ///
    /// A frame this size is stack-probed in its prologue. On x86_64 LLVM's
    /// inline probe STORES a zero word once per page (on aarch64 it is a
    /// load and stores nothing), so the reader's own prologue clobbers its
    /// buffer before it can look. Those words are MEASURED, not guessed:
    /// [`Window::FindProbes`] runs the same prologue over a freshly painted
    /// buffer and records every byte that is no longer the pattern; a read
    /// skips exactly those. (A guess — "a short run of zeros is a probe" —
    /// also skipped a zero enum tag, which is precisely the single write a
    /// value-sized temporary can leave behind.)
    #[inline(never)]
    #[allow(clippy::large_stack_arrays)] // the stack IS what is measured
    fn stack_window(mode: Window, probes: &mut AllocVec<usize>) -> (usize, usize) {
        let mut buf = [MaybeUninit::<u8>::uninit(); PAINT];
        let p = buf.as_mut_ptr().cast::<u8>();
        // SAFETY (both closures): every caller passes `i < PAINT`, inside
        // `buf`; a read returns whatever an earlier frame left there, as a
        // plain `u8`.
        let at = |i: usize| unsafe { p.add(i).read_volatile() };
        let paint = || {
            for i in 0..PAINT {
                // SAFETY: as above.
                unsafe { p.add(i).write_volatile(PATTERN) };
            }
        };
        let mut untouched = 0;
        match mode {
            Window::Paint => paint(),
            Window::FindProbes => {
                probes.clear();
                probes.extend((0..PAINT).filter(|&i| at(i) != PATTERN));
                assert!(
                    probes.len() <= 8 * (PAINT / 4096 + 1),
                    "{} bytes clobbered by the window's own prologue: more than one \
                     probe word a page, so they are not probes",
                    probes.len()
                );
                paint();
            }
            Window::Read => {
                // The stack grows DOWN, so the deepest bytes are the lowest
                // addresses. `probes` is ascending.
                let mut skip = probes.iter().peekable();
                while untouched < PAINT {
                    if skip.next_if_eq(&&untouched).is_none() && at(untouched) != PATTERN {
                        break;
                    }
                    untouched += 1;
                }
            }
        }
        core::hint::black_box(&mut buf);
        (p as usize, untouched)
    }

    /// The stack pointer of the function this is inlined into: where the
    /// frames of everything it calls begin.
    #[inline(always)]
    fn stack_pointer() -> Option<usize> {
        let sp: usize;
        // SAFETY (each arm): reads one register into a local; touches no
        // memory and no flags.
        #[cfg(target_arch = "x86_64")]
        unsafe {
            core::arch::asm!("mov {}, rsp", out(reg) sp, options(nomem, nostack, preserves_flags))
        };
        #[cfg(target_arch = "x86")]
        unsafe {
            core::arch::asm!("mov {}, esp", out(reg) sp, options(nomem, nostack, preserves_flags))
        };
        #[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
        unsafe {
            core::arch::asm!("mov {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags))
        };
        #[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
        unsafe {
            core::arch::asm!("mv {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags))
        };
        #[cfg(not(any(
            target_arch = "x86_64",
            target_arch = "x86",
            target_arch = "aarch64",
            target_arch = "arm",
            target_arch = "riscv32",
            target_arch = "riscv64"
        )))]
        return None;
        #[allow(unreachable_code)]
        Some(sp)
    }

    /// The stack `f` uses, by painting: every call below shares one caller
    /// frame, so `f`'s frames overwrite the region the painter filled, and
    /// the pattern that survives at the deep end is what it never reached.
    ///
    /// The depth is counted from the caller's stack pointer — where `f`'s
    /// frames begin — not from the top of the painted buffer, which sits
    /// below it by the window's own register saves (104 B measured on
    /// aarch64, dev and release; the compiler's to change). Counting from the
    /// buffer's top under-read by exactly that, enough to drop the control
    /// below one value on aarch64. `f`'s writes into that gap are
    /// not seen, so a call reaching no painted byte reports the gap itself:
    /// an upper bound, never an under-read. Run on a fresh thread so no
    /// earlier frame of this test is in the way.
    fn stack_used_by<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> (usize, R) {
        std::thread::Builder::new()
            .stack_size(4 * PAINT)
            .spawn(move || {
                // Reserved up front, so no call below grows it.
                let mut probes = AllocVec::with_capacity(8 * (PAINT / 4096 + 1));
                let (painted, _) = stack_window(Window::Paint, &mut probes);
                let (found, _) = stack_window(Window::FindProbes, &mut probes);
                let r = f();
                let (read, untouched) = stack_window(Window::Read, &mut probes);
                assert!(
                    painted == found && found == read,
                    "the window moved between calls ({painted:#x}, {found:#x}, \
                     {read:#x}): the measurement compares different memory"
                );
                // No register read on this architecture: fall back to the
                // buffer's top, which under-reads by the window's saves.
                let top = stack_pointer().unwrap_or(painted + PAINT);
                assert!(
                    top >= painted + PAINT && top - (painted + PAINT) < 4096,
                    "the caller's stack pointer {top:#x} is not just above the window \
                     [{painted:#x}, +{PAINT})"
                );
                (top - (painted + untouched), r)
            })
            .expect("measuring thread")
            .join()
            .expect("measured call")
    }

    /// One encoded `set_parameters` (or `_atomically`) request: an integer
    /// and a full string array, the variant that SIZES `ParameterValue`.
    #[inline(never)]
    fn staged_set_request(atomic: bool) -> AllocVec<u8> {
        let mut int = wire_value_of(2);
        int.integer_value = 7;
        let mut strings = wire_value_of(9);
        for _ in 0..nros_params::MAX_STRING_ARRAY_LEN.min(64) {
            strings
                .string_array_value
                .push(wire_string("abc"))
                .expect("fits the wire");
        }
        if atomic {
            let mut request = Box::new(SetParametersAtomicallyRequest::default());
            push_param!(request, "rate", int);
            push_param!(request, "names", strings);
            encode(&*request)
        } else {
            let mut request = Box::new(SetParametersRequest::default());
            push_param!(request, "rate", int);
            push_param!(request, "names", strings);
            encode(&*request)
        }
    }

    fn staged_server() -> ParameterServer<'static> {
        let mut server = leaked_server();
        assert!(server.declare(NODE, "rate", InternalValue::Integer(1)));
        assert!(server.declare(
            NODE,
            "names",
            InternalValue::StringArray(heapless::Vec::new())
        ));
        server
    }

    /// The stack one streamed set uses, the staging slot on the heap (the
    /// executor's is carved from its backing; either way, not the stack).
    /// Everything the handler is given is built OUTSIDE the measurement, so
    /// the number is the handler's alone.
    fn measure_staged_set(atomic: bool) -> usize {
        let request = staged_set_request(atomic);
        let server = staged_server();
        let slot = staged();
        let reply = vec![0u8; WIRE_BUF];
        let (used, server) = stack_used_by(move || {
            let (mut server, mut slot, mut reply) = (server, slot, reply);
            let mut reader = CdrReader::new_with_header(&request).expect("request header");
            let mut writer = CdrWriter::new_with_header(&mut reply).expect("reply header");
            let r = if atomic {
                stream_set_parameters_atomically(
                    &mut server,
                    &mut slot,
                    NODE,
                    &mut reader,
                    &mut writer,
                )
            } else {
                stream_set_parameters(&mut server, &mut slot, NODE, &mut reader, &mut writer)
            };
            r.expect("streaming handler");
            server
        });
        assert_eq!(server.get_integer(NODE, "rate"), Some(7), "the set landed");
        assert_eq!(
            server.get(NODE, "names").and_then(|v| match v {
                InternalValue::StringArray(a) => Some(a.len()),
                _ => None,
            }),
            Some(nros_params::MAX_STRING_ARRAY_LEN.min(64)),
            "the string array landed"
        );
        used
    }

    /// RFC-0105 D10.2 / issue 1812 — a remote set holds NO `ParameterValue`
    /// on the stack.
    ///
    /// The value is ~8.5 KiB at the default bounds. Before the staging slot
    /// the decode RETURNED one and the apply took one by value, so a single
    /// `ros2 param set` put at least that much, twice over, on whatever task
    /// spins the executor. Measured with this harness on x86_64, one integer
    /// plus one 32-element string array per request:
    ///
    /// | profile | handler | before | after |
    /// | --- | --- | --- | --- |
    /// | dev (opt-level 1) | `set_parameters` | 43,160 B | 872 B |
    /// | dev (opt-level 1) | `set_parameters_atomically` | 51,688 B | 984 B |
    /// | release | `set_parameters` | 26,472 B | 352 B |
    /// | release | `set_parameters_atomically` | 35,016 B | 464 B |
    ///
    /// Now the value is decoded into, and
    /// swapped out of, a slot the executor carves, so the whole handler —
    /// decode, checks, hooks, write — fits under ONE value's size. A single
    /// value-sized temporary anywhere on the path fails this, which is the
    /// regression it exists for.
    #[test]
    fn a_remote_set_holds_no_parameter_value_on_the_stack() {
        let value = core::mem::size_of::<InternalValue>();
        assert!(value > 8 * 1024, "the premise: a value is big ({value} B)");
        for atomic in [false, true] {
            let used = measure_staged_set(atomic);
            assert!(
                used < value,
                "set_parameters{} used {used} B of stack, at least one {value}-byte \
                 ParameterValue: a temporary is back on the remote-set path",
                if atomic { "_atomically" } else { "" }
            );
        }
    }

    /// The control for the harness itself: a call that DOES hold a value on
    /// the stack must measure at least that much, or the test above could
    /// pass by measuring nothing.
    #[test]
    fn the_stack_painter_sees_a_value_on_the_stack() {
        #[inline(never)]
        fn hold_one() {
            let v = core::hint::black_box(InternalValue::NotSet);
            core::hint::black_box(&v);
        }
        let (used, ()) = stack_used_by(hold_one);
        assert!(
            used >= core::mem::size_of::<InternalValue>(),
            "a frame holding one ParameterValue measured only {used} B"
        );
    }

    // ═══════════════════════════════════════════════════════════════════════
    // Issue 1271 -- a request past a wire cap is ANSWERED where it can be
    // ═══════════════════════════════════════════════════════════════════════
    //
    // The generated request types cannot hold these requests (64 parameters,
    // 256-byte strings), so they are written field by field here, in the
    // order `rcl_interfaces/msg/Parameter` serializes.

    /// One `Parameter` whose value is an integer.
    fn write_int_param(w: &mut CdrWriter<'_>, name: &str, v: i64) {
        write_param(w, name, 2, v, &[]);
    }

    /// One `Parameter`: `type_`, an integer, and `bytes` as its byte array.
    fn write_param(w: &mut CdrWriter<'_>, name: &str, type_: u8, int: i64, bytes: &[u8]) {
        w.write_string(name).unwrap();
        w.write_u8(type_).unwrap();
        w.write_bool(false).unwrap();
        w.write_i64(int).unwrap();
        w.write_f64(0.0).unwrap();
        w.write_string("").unwrap();
        w.write_sequence_len(bytes.len()).unwrap();
        for b in bytes {
            w.write_u8(*b).unwrap();
        }
        for _ in 0..4 {
            // bool, integer, double and string arrays: empty
            w.write_sequence_len(0).unwrap();
        }
    }

    /// Encode a set request: a sequence of `params.len()` parameters.
    fn raw_set_request(params: impl Fn(&mut CdrWriter<'_>), count: usize) -> AllocVec<u8> {
        let mut buf = vec![0u8; WIRE_BUF];
        let len = {
            let mut w = CdrWriter::new_with_header(&mut buf).unwrap();
            w.write_sequence_len(count).unwrap();
            params(&mut w);
            w.position()
        };
        buf.truncate(len);
        buf
    }

    /// Read a streamed `SetParametersResponse` (or `_atomically`'s single
    /// result when `atomic`) as `(successful, reason)` pairs, by hand: past 64
    /// results the generated type cannot hold it either.
    fn read_set_results(reply: &[u8], atomic: bool) -> AllocVec<(bool, alloc::string::String)> {
        let mut r = CdrReader::new_with_header(reply).unwrap();
        let n = if atomic {
            1
        } else {
            r.read_sequence_len().unwrap()
        };
        let out = (0..n)
            .map(|_| {
                let ok = r.read_bool().unwrap();
                (ok, alloc::string::String::from(r.read_string().unwrap()))
            })
            .collect();
        assert_eq!(
            r.remaining(),
            0,
            "the reply ends where its last result does"
        );
        out
    }

    /// A parameter past a wire cap fails ALONE, with a reason: the others in
    /// the same request are applied and answered. Both over-cap shapes are
    /// here -- a 65-element byte array and a 300-byte name -- between two
    /// good parameters, so a reader that lost its place would fail the second.
    #[test]
    fn set_parameters_answers_an_over_cap_parameter_and_applies_the_rest() {
        let mut server = leaked_server();
        assert!(server.declare(NODE, "rate", InternalValue::Integer(1)));
        assert!(server.declare(NODE, "gain", InternalValue::Integer(1)));
        let long_name = "n".repeat(300);
        let request = raw_set_request(
            |w| {
                write_int_param(w, "rate", 7);
                write_param(w, "blob", 5, 0, &[0u8; WIRE_SEQ_CAP + 1]);
                write_int_param(w, &long_name, 3);
                write_int_param(w, "gain", 9);
            },
            4,
        );
        let reply = run_streaming(&request, |r, w| {
            stream_set_parameters(&mut server, &mut staged(), NODE, r, w)
        });
        let results = read_set_results(&reply, false);
        assert_eq!(results.len(), 4, "one result per parameter, none dropped");
        assert!(results[0].0 && results[3].0, "the good parameters succeed");
        for (i, (ok, reason)) in results.iter().enumerate().skip(1).take(2) {
            assert!(!ok, "parameter {i} is past a wire cap");
            assert_eq!(reason, CAPACITY_EXCEEDED_REASON, "parameter {i}'s reason");
        }
        assert_eq!(server.get_integer(NODE, "rate"), Some(7));
        assert_eq!(server.get_integer(NODE, "gain"), Some(9));
    }

    /// More than 64 parameters in one request: every one is answered and
    /// applied. The generated message stops at 64, which used to drop the
    /// whole request with no reply.
    #[test]
    fn set_parameters_past_64_is_answered_whole() {
        let mut server = leaked_server();
        assert!(server.declare(NODE, "rate", InternalValue::Integer(1)));
        let count = WIRE_SEQ_CAP + 6;
        let request = raw_set_request(
            |w| {
                for i in 0..count {
                    write_int_param(w, "rate", i as i64);
                }
            },
            count,
        );
        let reply = run_streaming(&request, |r, w| {
            stream_set_parameters(&mut server, &mut staged(), NODE, r, w)
        });
        let results = read_set_results(&reply, false);
        assert_eq!(results.len(), count);
        assert!(results.iter().all(|(ok, _)| *ok));
        assert_eq!(server.get_integer(NODE, "rate"), Some(count as i64 - 1));
    }

    /// The atomic variant refuses the BATCH with a reason, and applies none of
    /// it -- including the good parameter ahead of the over-cap one.
    #[test]
    fn set_parameters_atomically_refuses_an_over_cap_batch_with_a_reason() {
        let mut server = leaked_server();
        assert!(server.declare(NODE, "rate", InternalValue::Integer(1)));
        let request = raw_set_request(
            |w| {
                write_int_param(w, "rate", 7);
                write_param(w, "blob", 5, 0, &[0u8; WIRE_SEQ_CAP + 1]);
            },
            2,
        );
        let reply = run_streaming(&request, |r, w| {
            stream_set_parameters_atomically(&mut server, &mut staged(), NODE, r, w)
        });
        let results = read_set_results(&reply, true);
        assert_eq!(results, [(false, ATOMIC_FAILURE_REASON.into())]);
        assert_eq!(server.get_integer(NODE, "rate"), Some(1), "nothing applied");
    }

    /// Issue 2639 -- a store with more than the generated message's 64 names
    /// answers EVERY one: `ros2 param list` used to show 64 of a controller's
    /// 149 parameters and say nothing.
    #[test]
    fn a_list_past_64_names_answers_every_name() {
        use core::mem::MaybeUninit;
        const N: usize = 149;
        let slots: &'static mut [MaybeUninit<nros_params::ParameterSlot>] = Box::leak(
            (0..N)
                .map(|_| MaybeUninit::uninit())
                .collect::<AllocVec<_>>()
                .into_boxed_slice(),
        );
        let mut server = ParameterServer::new_in(nros_params::ParameterTable::init_in(slots));
        for i in 0..N {
            // Two prefixes, so the deduplicated prefix list is checked too.
            let name = alloc::format!("{}.p{i}", if i % 2 == 0 { "mpc" } else { "pid" });
            assert!(server.declare(NODE, &name, InternalValue::Integer(0)));
        }
        let request = encode(&ListParametersRequest::default());
        let reply = run_streaming(&request, |r, w| stream_list_parameters(&server, NODE, r, w));
        let mut r = CdrReader::new_with_header(&reply).unwrap();
        assert_eq!(r.read_sequence_len().unwrap(), N, "every name is answered");
        let names: AllocVec<alloc::string::String> =
            (0..N).map(|_| r.read_string().unwrap().into()).collect();
        assert!(
            names.iter().any(|n| n == "mpc.p148"),
            "the last name is there"
        );
        assert_eq!(r.read_sequence_len().unwrap(), 2);
        assert_eq!(r.read_string().unwrap(), "mpc");
        assert_eq!(r.read_string().unwrap(), "pid");
    }

    /// Issue 2639 -- the selection is rclcpp's: a prefix matches a whole
    /// segment, and `depth` counts the separators AFTER it, exclusively.
    #[test]
    fn list_selection_is_rclcpps() {
        let none = core::iter::empty::<&str>;
        assert!(
            list_selects("a.b.c", none(), 0, true),
            "0 is DEPTH_RECURSIVE"
        );
        assert!(list_selects("rate", none(), 1, true));
        assert!(
            !list_selects("a.b", none(), 1, true),
            "one separator is depth 2"
        );
        assert!(list_selects("a.b", none(), 2, true));
        let robot = || ["robot"].into_iter();
        assert!(
            list_selects("robot", robot(), 0, false),
            "the prefix itself"
        );
        assert!(list_selects("robot.arm", robot(), 0, false));
        assert!(
            !list_selects("robotics", robot(), 0, false),
            "a segment, not a string"
        );
        // `.arm` after the prefix is one separator, so depth 1 excludes it.
        assert!(!list_selects("robot.arm", robot(), 1, false));
        assert!(list_selects("robot.arm", robot(), 2, false));
        assert!(!list_selects("robot.arm.x", robot(), 2, false));
    }

    /// Issue 2968 -- the string-array arm writes its empty value as a tag and
    /// a length, not by copying an 8 KiB constant. A decoded array still holds
    /// every element, in order, whatever the slot held before.
    #[test]
    fn a_decoded_string_array_replaces_whatever_the_slot_held() {
        let mut items: heapless::Vec<
            heapless::String<{ nros_params::MAX_STRING_VALUE_LEN }>,
            { nros_params::MAX_STRING_ARRAY_LEN },
        > = heapless::Vec::new();
        for s in ["a", "bc", ""] {
            let mut h = heapless::String::new();
            h.push_str(s).unwrap();
            items.push(h).unwrap();
        }
        let sent = Box::new(InternalValue::StringArray(items));
        let mut buf = vec![0u8; 1 << 16];
        let len = {
            let mut w = CdrWriter::new_with_header(&mut buf).expect("encapsulation header");
            write_parameter_value(&mut w, &sent).expect("fits");
            w.position()
        };

        let mut staged = Box::new(InternalValue::Integer(7));
        let mut reader = CdrReader::new_with_header(&buf[..len]).expect("encapsulation header");
        assert_eq!(
            read_parameter_value_into(&mut reader, &mut staged),
            Ok(Ok(()))
        );
        let InternalValue::StringArray(got) = &*staged else {
            panic!("decoded {:?}, not a string array", staged.param_type());
        };
        let got: AllocVec<&str> = got.iter().map(|s| s.as_str()).collect();
        assert_eq!(got, ["a", "bc", ""]);
    }
}
