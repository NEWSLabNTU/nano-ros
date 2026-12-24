//! Parameter types for ROS 2 compatible parameter handling
//!
//! This module provides types for representing ROS 2 parameters including
//! scalar values, arrays, and parameter descriptors.

use heapless::{String, Vec};

// phase-359 W8 — `alloc`, not `std`: `ToString`, `String` and `Vec` all live in
// `alloc`, so gating them on `std` withheld the `ParameterVariant` impls below
// from `no_std + alloc` targets that can use them.
#[cfg(feature = "alloc")]
use alloc::string::ToString;

pub use crate::config::*;

/// Which node a parameter belongs to.
///
/// Upstream's parameters belong to a NODE, not to a process:
/// `ros2 param list` enumerates per node and `/<node>/get_parameters` is a
/// per-node service. An image composes several nodes onto one executor,
/// so a store with no node key makes `/talker`'s `rate` and
/// `/listener`'s `rate` the same parameter.
///
/// The key is the executor's node INDEX, not a name: `nros_node::NodeId` is
/// already a `u8` index into the executor's node table, it is already the
/// identity the FFI persists (`rcl_node_t.node_id`, `nros_cpp_node_t.node_id`),
/// and one byte per slot keeps the store's arena the size it was. A name would
/// cost `MAX_PARAM_NAME_LEN` bytes per slot and would need a second answer to
/// "which node is this" that could disagree with the table.
///
/// `nros-params` sits below `nros-node`, so this is the local spelling and
/// `nros-node` converts (`impl From<NodeId> for NodeKey`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct NodeKey(u8);

impl NodeKey {
    /// The executor's implicit primary node — `nros_node::NodeId::PRIMARY`.
    pub const PRIMARY: NodeKey = NodeKey(0);

    /// Build a key from a node table index.
    pub const fn new(index: u8) -> Self {
        NodeKey(index)
    }

    /// The node table index this key names.
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// The raw index, for FFI persistence.
    pub const fn raw(self) -> u8 {
        self.0
    }
}

/// A per-node bool, bounded by the key's own range.
///
/// `allow_undeclared` is a NODE option upstream
/// (`rclcpp::NodeOptions::allow_undeclared_parameters`, rclrs's
/// `allow_undeclared`), so one node switching it on must not decide what a
/// remote set may do to its sibling. [`NodeKey`] is a `u8`, so 256 bits covers
/// the whole key space exactly: no ceiling to discover at runtime, 32 bytes,
/// `const`-constructible, no allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NodeFlags {
    bits: [u64; 4],
}

impl NodeFlags {
    /// All nodes off.
    pub const fn new() -> Self {
        Self { bits: [0; 4] }
    }

    /// Is the flag set for `node`?
    pub const fn get(&self, node: NodeKey) -> bool {
        let raw = node.raw() as usize;
        self.bits[raw >> 6] & (1u64 << (raw & 63)) != 0
    }

    /// The lowest-numbered node whose flag is set, if any.
    pub fn first(&self) -> Option<NodeKey> {
        for (word, bits) in self.bits.iter().enumerate() {
            if *bits != 0 {
                return Some(NodeKey::new(
                    (word * 64 + bits.trailing_zeros() as usize) as u8,
                ));
            }
        }
        None
    }

    /// Set or clear the flag for `node`.
    pub fn set(&mut self, node: NodeKey, on: bool) {
        let raw = node.raw() as usize;
        let mask = 1u64 << (raw & 63);
        if on {
            self.bits[raw >> 6] |= mask;
        } else {
            self.bits[raw >> 6] &= !mask;
        }
    }
}

/// ROS 2 parameter types
///
/// These match the parameter types defined in rcl_interfaces/msg/ParameterType
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ParameterType {
    /// Parameter value not set
    #[default]
    NotSet = 0,
    /// Boolean parameter
    Bool = 1,
    /// 64-bit signed integer parameter
    Integer = 2,
    /// 64-bit floating point parameter
    Double = 3,
    /// String parameter
    String = 4,
    /// Byte array parameter
    ByteArray = 5,
    /// Boolean array parameter
    BoolArray = 6,
    /// Integer array parameter
    IntegerArray = 7,
    /// Double array parameter
    DoubleArray = 8,
    /// String array parameter
    StringArray = 9,
}

impl ParameterType {
    /// The type's name as ROS 2 spells it (`rcl_interfaces/ParameterType`),
    /// for messages.
    pub const fn name(self) -> &'static str {
        match self {
            ParameterType::NotSet => "not set",
            ParameterType::Bool => "bool",
            ParameterType::Integer => "integer",
            ParameterType::Double => "double",
            ParameterType::String => "string",
            ParameterType::ByteArray => "byte array",
            ParameterType::BoolArray => "bool array",
            ParameterType::IntegerArray => "integer array",
            ParameterType::DoubleArray => "double array",
            ParameterType::StringArray => "string array",
        }
    }
}

// Issue 3020.
/// The line for a launch value whose type is not the one the code declares
/// (`DeclarationError::LaunchValueTypeMismatch`): the parameter, both types,
/// and what to write. An integer for a `double` names the exact fix (`1` ->
/// `1.0`), the case YAML makes easy to get wrong. The C++ header prints the
/// same sentence (`report_param_value_type_mismatch`).
pub struct LaunchTypeMismatch<'a> {
    /// The parameter's name.
    pub name: &'a str,
    /// The type the code declares it with.
    pub declared: ParameterType,
    /// The launch value the store holds for it.
    pub launch: &'a ParameterValue,
}

impl core::fmt::Display for LaunchTypeMismatch<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let (name, want) = (self.name, self.declared.name());
        write!(
            f,
            "parameter \"{name}\" is declared {want} but the launch value is "
        )?;
        match self.launch {
            ParameterValue::Integer(i) if self.declared == ParameterType::Double => {
                write!(f, "the integer {i}; write {i}.0 in the YAML")
            }
            ParameterValue::Integer(i) => {
                write!(f, "the integer {i}; write a {want} value in the YAML")
            }
            ParameterValue::Double(d) => {
                write!(f, "the double {d}; write a {want} value in the YAML")
            }
            ParameterValue::Bool(b) => write!(f, "the bool {b}; write a {want} value in the YAML"),
            other => write!(
                f,
                "of type {}; write a {want} value in the YAML",
                other.param_type().name()
            ),
        }
    }
}

/// Parameter value container
///
/// Holds a parameter value of any supported type.
/// Note: This enum is intentionally large to support all parameter types
/// without heap allocation in embedded systems.
#[derive(Debug, Clone, Default)]
#[allow(clippy::large_enum_variant)]
pub enum ParameterValue {
    /// Value not set
    #[default]
    NotSet,
    /// Boolean value
    Bool(bool),
    /// 64-bit signed integer value
    Integer(i64),
    /// 64-bit floating point value
    Double(f64),
    /// String value
    String(String<MAX_STRING_VALUE_LEN>),
    /// Byte array value
    ByteArray(Vec<u8, MAX_BYTE_ARRAY_LEN>),
    /// Boolean array value
    BoolArray(Vec<bool, MAX_ARRAY_LEN>),
    /// Integer array value
    IntegerArray(Vec<i64, MAX_ARRAY_LEN>),
    /// Double array value
    DoubleArray(Vec<f64, MAX_ARRAY_LEN>),
    /// String array value (array of fixed-size strings)
    ///
    /// Its element count is its OWN bound, [`MAX_STRING_ARRAY_LEN`], not
    /// [`MAX_ARRAY_LEN`] (issue 2647): this variant is the product of two
    /// bounds and sizes every slot, so it is paid only by an image that
    /// declares a string array.
    StringArray(Vec<String<MAX_STRING_VALUE_LEN>, MAX_STRING_ARRAY_LEN>),
}

impl ParameterValue {
    /// Copy `src` into `self` in place.
    ///
    /// `*self = src.clone()` builds the clone on the stack first, and a
    /// `ParameterValue` is as large as its largest variant (~8 KiB at the
    /// default capacities). This switches `self` to `src`'s variant with an
    /// empty payload and copies the payload element by element, so no
    /// full-size temporary exists. Both values share the capacities, so every
    /// copy fits.
    pub fn assign_from(&mut self, src: &ParameterValue) {
        macro_rules! fill {
            ($variant:ident, $dst:ident, $body:expr) => {{
                if !matches!(self, Self::$variant(_)) {
                    *self = Self::$variant(Default::default());
                }
                if let Self::$variant($dst) = self {
                    $dst.clear();
                    $body;
                }
            }};
        }
        match src {
            Self::NotSet => *self = Self::NotSet,
            Self::Bool(v) => *self = Self::Bool(*v),
            Self::Integer(v) => *self = Self::Integer(*v),
            Self::Double(v) => *self = Self::Double(*v),
            Self::String(v) => fill!(String, d, {
                let _ = d.push_str(v);
            }),
            Self::ByteArray(v) => fill!(ByteArray, d, {
                let _ = d.extend_from_slice(v);
            }),
            Self::BoolArray(v) => fill!(BoolArray, d, {
                let _ = d.extend_from_slice(v);
            }),
            Self::IntegerArray(v) => fill!(IntegerArray, d, {
                let _ = d.extend_from_slice(v);
            }),
            Self::DoubleArray(v) => fill!(DoubleArray, d, {
                let _ = d.extend_from_slice(v);
            }),
            Self::StringArray(v) => fill!(StringArray, d, {
                for e in v {
                    let mut s = String::new();
                    let _ = s.push_str(e);
                    let _ = d.push(s);
                }
            }),
        }
    }

    /// Get the parameter type for this value
    pub fn param_type(&self) -> ParameterType {
        match self {
            Self::NotSet => ParameterType::NotSet,
            Self::Bool(_) => ParameterType::Bool,
            Self::Integer(_) => ParameterType::Integer,
            Self::Double(_) => ParameterType::Double,
            Self::String(_) => ParameterType::String,
            Self::ByteArray(_) => ParameterType::ByteArray,
            Self::BoolArray(_) => ParameterType::BoolArray,
            Self::IntegerArray(_) => ParameterType::IntegerArray,
            Self::DoubleArray(_) => ParameterType::DoubleArray,
            Self::StringArray(_) => ParameterType::StringArray,
        }
    }

    /// Check if the value is set
    pub fn is_set(&self) -> bool {
        !matches!(self, Self::NotSet)
    }

    /// Try to get the value as a bool
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }

    /// Try to get the value as an integer
    pub fn as_integer(&self) -> Option<i64> {
        match self {
            Self::Integer(v) => Some(*v),
            _ => None,
        }
    }

    /// Try to get the value as a double
    pub fn as_double(&self) -> Option<f64> {
        match self {
            Self::Double(v) => Some(*v),
            _ => None,
        }
    }

    /// Try to get the value as a string slice
    pub fn as_string(&self) -> Option<&str> {
        match self {
            Self::String(v) => Some(v.as_str()),
            _ => None,
        }
    }

    /// Try to get the value as a byte array slice
    pub fn as_byte_array(&self) -> Option<&[u8]> {
        match self {
            Self::ByteArray(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    /// Try to get the value as a bool array slice
    pub fn as_bool_array(&self) -> Option<&[bool]> {
        match self {
            Self::BoolArray(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    /// Try to get the value as an integer array slice
    pub fn as_integer_array(&self) -> Option<&[i64]> {
        match self {
            Self::IntegerArray(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    /// Try to get the value as a double array slice
    pub fn as_double_array(&self) -> Option<&[f64]> {
        match self {
            Self::DoubleArray(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    /// Create a bool value
    pub fn from_bool(value: bool) -> Self {
        Self::Bool(value)
    }

    /// Create an integer value
    pub fn from_integer(value: i64) -> Self {
        Self::Integer(value)
    }

    /// Create a double value
    pub fn from_double(value: f64) -> Self {
        Self::Double(value)
    }

    /// Create a string value from a str slice
    pub fn from_string(value: &str) -> Option<Self> {
        let mut s = String::new();
        s.push_str(value).ok()?;
        Some(Self::String(s))
    }

    /// Create a bool-array value from a slice.
    ///
    /// `None` when the slice is longer than [`MAX_ARRAY_LEN`],
    /// the same fallible shape [`from_string`](Self::from_string) has for the
    /// same reason: the value lives in a `heapless::Vec` inside the server's
    /// fixed slot and there is no allocator to grow it.
    ///
    /// These three exist so a caller outside `nros-params` can build an array
    /// value without naming `heapless` or the capacity constant. The C++ FFI
    /// shim is such a caller: `nros_cpp_node_declare_param_*_array` forwards
    /// `nros::ComponentNode`'s `std::vector<T>` facade into the executor's
    /// store, and the capacity belongs where the storage is.
    pub fn from_bool_array(values: &[bool]) -> Option<Self> {
        Some(Self::BoolArray(Vec::from_slice(values).ok()?))
    }

    /// Create an integer-array value from a slice. See
    /// [`from_bool_array`](Self::from_bool_array).
    pub fn from_integer_array(values: &[i64]) -> Option<Self> {
        Some(Self::IntegerArray(Vec::from_slice(values).ok()?))
    }

    /// Create a double-array value from a slice. See
    /// [`from_bool_array`](Self::from_bool_array).
    pub fn from_double_array(values: &[f64]) -> Option<Self> {
        Some(Self::DoubleArray(Vec::from_slice(values).ok()?))
    }

    /// Create a byte-array value from a slice; `None` past
    /// [`MAX_BYTE_ARRAY_LEN`]. See [`from_bool_array`](Self::from_bool_array).
    pub fn from_byte_array(values: &[u8]) -> Option<Self> {
        Some(Self::ByteArray(Vec::from_slice(values).ok()?))
    }

    /// Create a string-array value from its elements.
    ///
    /// `None` when there are more than [`MAX_STRING_ARRAY_LEN`] elements or
    /// one of them is longer than [`MAX_STRING_VALUE_LEN`]: the value is
    /// refused whole, never shortened, so a caller cannot mistake a dropped
    /// element for a shorter list. See [`from_bool_array`](Self::from_bool_array).
    pub fn from_string_array<'a, I>(values: I) -> Option<Self>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut v = Self::StringArray(Vec::new());
        v.assign_string_array(values).then_some(v)
    }

    /// Set `self` to a string, IN PLACE: the `from_*`
    /// constructors' in-place twins, for a caller filling a slot it already
    /// holds. `from_string(v)` returns an `Option<Self>`, and binding it puts
    /// one or two ~8 KiB values on the caller's stack; this writes into
    /// `self`. `false`, with `self` left as an empty value of the variant, when
    /// `value` exceeds [`MAX_STRING_VALUE_LEN`].
    pub fn assign_string(&mut self, value: &str) -> bool {
        if !matches!(self, Self::String(_)) {
            *self = Self::String(String::new());
        }
        match self {
            Self::String(s) => {
                s.clear();
                s.push_str(value).is_ok()
            }
            _ => false,
        }
    }

    /// Set `self` to a string array in place; `false`, with `self` left as an
    /// EMPTY string array, past [`MAX_STRING_ARRAY_LEN`] elements or when one
    /// element exceeds [`MAX_STRING_VALUE_LEN`] -- never a shortened list.
    /// See [`assign_string`](Self::assign_string).
    // GitHub #5774: `from_string_array` built its list in a local and then
    // moved it into the value, two ~8 KiB values in one frame (16,960 B on
    // Cortex-M); a caller that holds the slot fills it here instead.
    pub fn assign_string_array<'a, I>(&mut self, values: I) -> bool
    where
        I: IntoIterator<Item = &'a str>,
    {
        if !matches!(self, Self::StringArray(_)) {
            *self = Self::StringArray(Vec::new());
        }
        let Self::StringArray(out) = self else {
            return false;
        };
        out.clear();
        for value in values {
            let mut s = String::new();
            if s.push_str(value).is_err() || out.push(s).is_err() {
                out.clear();
                return false;
            }
        }
        true
    }

    /// Set `self` to a bool array in place; `false` past [`MAX_ARRAY_LEN`].
    /// See [`assign_string`](Self::assign_string).
    pub fn assign_bool_array(&mut self, values: &[bool]) -> bool {
        assign_slice!(self, BoolArray, values)
    }

    /// Set `self` to an integer array in place; `false` past
    /// [`MAX_ARRAY_LEN`]. See [`assign_string`](Self::assign_string).
    pub fn assign_integer_array(&mut self, values: &[i64]) -> bool {
        assign_slice!(self, IntegerArray, values)
    }

    /// Set `self` to a double array in place; `false` past
    /// [`MAX_ARRAY_LEN`]. See [`assign_string`](Self::assign_string).
    pub fn assign_double_array(&mut self, values: &[f64]) -> bool {
        assign_slice!(self, DoubleArray, values)
    }

    /// Set `self` to a byte array in place; `false` past
    /// [`MAX_BYTE_ARRAY_LEN`]. See [`assign_string`](Self::assign_string).
    pub fn assign_byte_array(&mut self, values: &[u8]) -> bool {
        assign_slice!(self, ByteArray, values)
    }
}

/// The body of the `assign_*_array` family: switch `$v` to `$variant` with an
/// empty payload when it is another variant, then copy `$values` in.
macro_rules! assign_slice {
    ($v:expr, $variant:ident, $values:expr) => {{
        if !matches!($v, Self::$variant(_)) {
            *$v = Self::$variant(Vec::new());
        }
        match $v {
            Self::$variant(d) => {
                d.clear();
                d.extend_from_slice($values).is_ok()
            }
            _ => false,
        }
    }};
}
use assign_slice;

/// Floating point range constraints for parameters
#[derive(Debug, Clone, Copy, Default)]
pub struct FloatingPointRange {
    /// Minimum allowed value (inclusive)
    pub min: f64,
    /// Maximum allowed value (inclusive)
    pub max: f64,
    /// Step size for value changes (0 = any step allowed)
    pub step: f64,
}

impl FloatingPointRange {
    /// Create a new floating point range
    pub const fn new(min: f64, max: f64, step: f64) -> Self {
        Self { min, max, step }
    }

    /// A range is well-formed when `min <= max` and `step >= 0` (0 = no step).
    ///
    /// Upstream refuses to DECLARE with an ill-formed range
    /// (`DeclarationError::InvalidRange`); a negative step here would also go
    /// on the wire as a huge `u64` in `DescribeParameters`.
    pub fn is_valid(&self) -> bool {
        self.min <= self.max && self.step >= 0.0 && !self.step.is_nan()
    }

    /// Check if a value is within this range.
    ///
    /// `step` is ENFORCED, mirroring rclrs `range.rs`. A value is
    /// in range iff `min <= v <= max` and, when `step != 0`, `v` lies on the
    /// lattice `min + k*step` within floating tolerance. Either endpoint is
    /// always accepted, exactly as upstream (the upper bound need not be on
    /// the lattice). The tolerance is upstream's: 100 ULP, relative to the
    /// magnitude of the two operands.
    pub fn contains(&self, value: f64) -> bool {
        if are_close(value, self.min) || are_close(value, self.max) {
            return true;
        }
        if !(value >= self.min && value <= self.max) {
            return false;
        }
        if self.step == 0.0 {
            return true;
        }
        let nearest = round_to_nearest((value - self.min) / self.step) * self.step + self.min;
        are_close(nearest, value)
    }
}

/// rclrs `ParameterRange<f64>::are_close`: equal within 100 ULP of the
/// operands' magnitude. One spelling, shared by the endpoint and lattice
/// checks so they cannot drift apart.
#[inline]
fn are_close(a: f64, b: f64) -> bool {
    const ULP_TOL: f64 = 100.0;
    (a - b).abs() <= f64::EPSILON * (a + b).abs() * ULP_TOL
}

/// Round half away from zero without `std` (`f64::round` is not in `core`
/// on every toolchain this crate targets). Saturates through the `i64` cast
/// for a quotient beyond `2^63`, where the lattice is not representable
/// anyway.
#[inline]
fn round_to_nearest(q: f64) -> f64 {
    if !q.is_finite() {
        return q;
    }
    let shifted = if q < 0.0 { q - 0.5 } else { q + 0.5 };
    (shifted as i64) as f64
}

/// Integer range constraints for parameters
#[derive(Debug, Clone, Copy, Default)]
pub struct IntegerRange {
    /// Minimum allowed value (inclusive)
    pub min: i64,
    /// Maximum allowed value (inclusive)
    pub max: i64,
    /// Step size for value changes (0 = any step allowed)
    pub step: i64,
}

impl IntegerRange {
    /// Create a new integer range
    pub const fn new(min: i64, max: i64, step: i64) -> Self {
        Self { min, max, step }
    }

    /// A range is well-formed when `min <= max` and `step >= 0` (0 = no step).
    /// See [`FloatingPointRange::is_valid`].
    pub fn is_valid(&self) -> bool {
        self.min <= self.max && self.step >= 0
    }

    /// Check if a value is within this range.
    ///
    /// `step` is ENFORCED, mirroring rclrs `range.rs`: in range
    /// iff `min <= v <= max` and, when `step != 0`, `(v - min)` is a multiple
    /// of `step`. The upper bound is always accepted even when off-lattice,
    /// exactly as upstream. Arithmetic is checked so an extreme `min` cannot
    /// overflow into a panic.
    pub fn contains(&self, value: i64) -> bool {
        if !(value >= self.min && value <= self.max) {
            return false;
        }
        if value == self.max || self.step == 0 {
            return true;
        }
        match value
            .checked_sub(self.min)
            .and_then(|d| d.checked_rem(self.step))
        {
            Some(rem) => rem == 0,
            // `value - min` does not fit an `i64`, so it is not `k * step`
            // for any representable `k` the caller could have meant.
            None => false,
        }
    }
}

/// Range constraints for a parameter
#[derive(Debug, Clone, Copy, Default)]
pub enum ParameterRange {
    /// No range constraints
    #[default]
    None,
    /// Floating point range
    FloatingPoint(FloatingPointRange),
    /// Integer range
    Integer(IntegerRange),
}

impl ParameterRange {
    /// Well-formed: `None`, or an arm whose `min <= max` and `step >= 0`.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::None => true,
            Self::FloatingPoint(r) => r.is_valid(),
            Self::Integer(r) => r.is_valid(),
        }
    }

    /// THE range predicate. Every set — `ParameterServer::set`, the six
    /// service handlers, the typed API — and every declare-time default check
    /// reaches this one function, so an integer and a floating-point value
    /// cannot be judged by two different rules.
    ///
    /// A value whose type does not match the arm (a string against an
    /// integer range, a `NotSet`) is not the range's business and passes; the
    /// type check is a separate, earlier verdict.
    pub fn contains(&self, value: &ParameterValue) -> bool {
        match (self, value) {
            (Self::None, _) => true,
            (Self::Integer(range), ParameterValue::Integer(v)) => range.contains(*v),
            (Self::FloatingPoint(range), ParameterValue::Double(v)) => range.contains(*v),
            _ => true,
        }
    }
}

/// Parameter descriptor containing metadata
///
/// Describes a parameter including its type, constraints, and documentation.
#[derive(Debug, Clone)]
pub struct ParameterDescriptor {
    /// Parameter type
    pub param_type: ParameterType,
    /// Human-readable description.
    ///
    /// Its own capacity, `NROS_PARAMS_MAX_DESCRIPTION_BYTES`. It
    /// used to share `MAX_STRING_VALUE_LEN`, which the contract derives to 0
    /// for an image with no string parameter, so such an image could carry no
    /// description at all. Write it with [`Self::set_description`], which
    /// truncates and records the truncation instead of dropping the text.
    pub description: String<MAX_PARAM_DESCRIPTION_LEN>,
    /// Free-text extra constraints — `rcl_interfaces/msg/ParameterDescriptor`'s
    /// `additional_constraints`, which `ros2 param describe` prints.
    ///
    /// Its own capacity, `NROS_PARAMS_MAX_CONSTRAINTS_BYTES`,
    /// **default 0**. Sharing the description's knob was the first shape and
    /// the derived service buffer measured it wrong: the describe reply's
    /// bound is a worst case over CAPACITY, not over use, so every image would
    /// have paid 256 bytes per parameter for a field it never sets — 2,048
    /// bytes on the eight-parameter island, taking its reply past the 4,096
    /// fallback. An image that wants constraint text states the knob. Write it
    /// with [`Self::set_additional_constraints`], which truncates at a
    /// character boundary and records the truncation under its own flag, so a
    /// value that does not fit is reported, naming this field and
    /// `NROS_PARAMS_MAX_CONSTRAINTS_BYTES`, rather than dropped in silence.
    pub additional_constraints: String<MAX_PARAM_CONSTRAINTS_LEN>,
    /// Whether the parameter is read-only
    pub read_only: bool,
    /// Whether the parameter type can change dynamically
    pub dynamic_typing: bool,
    /// Range constraints
    pub range: ParameterRange,
    /// phase-446 F2 -- the description given was longer than
    /// `NROS_PARAMS_MAX_DESCRIPTION_BYTES` and `description` holds a prefix of it.
    /// Read by [`ParameterServer::take_truncated_descriptions`](crate::ParameterServerOps::take_truncated_descriptions), which reports
    /// each one once and clears it.
    ///
    /// [`ParameterServer::take_truncated_descriptions`]: crate::ParameterServerOps::take_truncated_descriptions
    description_truncated: bool,
    /// Issue 2686 -- the same for `additional_constraints`, which has its own
    /// knob (`NROS_PARAMS_MAX_CONSTRAINTS_BYTES`). A separate flag, so the
    /// report names the field that was cut and the knob that sizes it.
    constraints_truncated: bool,
}

// Issue 2686 -- a truncation report names the field and its knob.
/// One of a descriptor's two prose fields. Each has its own capacity and its
/// own knob, and a truncation report names both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescriptorText {
    /// `description`, sized by `NROS_PARAMS_MAX_DESCRIPTION_BYTES`.
    Description,
    /// `additional_constraints`, sized by `NROS_PARAMS_MAX_CONSTRAINTS_BYTES`.
    Constraints,
}

impl DescriptorText {
    /// The `rcl_interfaces/msg/ParameterDescriptor` field this text is.
    pub const fn field(self) -> &'static str {
        match self {
            Self::Description => "description",
            Self::Constraints => "additional_constraints",
        }
    }

    /// The knob that sizes this field.
    pub const fn knob(self) -> &'static str {
        match self {
            Self::Description => "NROS_PARAMS_MAX_DESCRIPTION_BYTES",
            Self::Constraints => "NROS_PARAMS_MAX_CONSTRAINTS_BYTES",
        }
    }

    /// This image's capacity for the field, in bytes.
    pub const fn capacity(self) -> usize {
        match self {
            Self::Description => MAX_PARAM_DESCRIPTION_LEN,
            Self::Constraints => MAX_PARAM_CONSTRAINTS_LEN,
        }
    }
}

/// Store as much of `text` as `dst` holds, cut at a UTF-8
/// character boundary. Returns whether anything was cut.
///
/// `heapless::String::push_str` is all-or-nothing, so the old
/// `let _ = push_str(..)` stored NOTHING for a description one byte too long.
/// A prefix is what a reader of `ros2 param describe` can still use, and the
/// `true` return is what lets the caller say it happened.
pub fn fit_description<const N: usize>(dst: &mut String<N>, text: &str) -> bool {
    dst.clear();
    let mut cut = text.len().min(N);
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    // Cannot fail: `cut <= N` bytes into an empty `String<N>`.
    let stored = dst.push_str(&text[..cut]).is_ok();
    debug_assert!(stored, "a prefix of at most N bytes fits String<N>");
    cut < text.len()
}

impl ParameterDescriptor {
    /// Create a new parameter descriptor
    pub fn new(name: &str, param_type: ParameterType) -> Option<Self> {
        if name.len() > MAX_PARAM_NAME_LEN {
            return None;
        }
        Some(Self {
            param_type,
            description: String::new(),
            additional_constraints: String::new(),
            read_only: false,
            dynamic_typing: false,
            range: ParameterRange::None,
            description_truncated: false,
            constraints_truncated: false,
        })
    }

    /// Set the description. A description longer than
    /// `NROS_PARAMS_MAX_DESCRIPTION_BYTES` is truncated at a character boundary
    /// and recorded (see [`Self::set_description`]).
    pub fn with_description(mut self, desc: &str) -> Self {
        self.set_description(desc);
        self
    }

    /// Set the description, truncating at a character
    /// boundary when it is longer than `NROS_PARAMS_MAX_DESCRIPTION_BYTES`.
    /// Returns whether it was truncated; the descriptor also remembers it, so
    /// the executor can report it once the parameter is declared.
    pub fn set_description(&mut self, desc: &str) -> bool {
        #[cfg(feature = "descriptor-text-observer")]
        crate::descriptor_text_observer::observe_descriptor_text(
            crate::descriptor_text_observer::DescriptorText::Description,
            desc.len(),
        );
        self.description_truncated = fit_description(&mut self.description, desc);
        self.description_truncated
    }

    /// Whether the last description set was truncated and not yet reported.
    pub fn description_truncated(&self) -> bool {
        self.description_truncated
    }

    // Issue 2686.
    /// Whether the last constraints text set was truncated and not yet
    /// reported.
    pub fn constraints_truncated(&self) -> bool {
        self.constraints_truncated
    }

    /// Whether either prose field was truncated and not yet reported.
    pub fn any_text_truncated(&self) -> bool {
        self.description_truncated || self.constraints_truncated
    }

    /// The prose fields truncated and not yet reported, description first.
    pub fn truncated_texts(&self) -> impl Iterator<Item = DescriptorText> + use<> {
        let d = self
            .description_truncated
            .then_some(DescriptorText::Description);
        let c = self
            .constraints_truncated
            .then_some(DescriptorText::Constraints);
        d.into_iter().chain(c)
    }

    /// rclc's `additional_constraints`, the fourth argument of
    /// `rclc_add_parameter_description`. Truncated and recorded like the
    /// description; returns whether anything was cut.
    pub fn set_additional_constraints(&mut self, text: &str) -> bool {
        #[cfg(feature = "descriptor-text-observer")]
        crate::descriptor_text_observer::observe_descriptor_text(
            crate::descriptor_text_observer::DescriptorText::Constraints,
            text.len(),
        );
        // Its own flag (issue 2686): the constraints text has its own knob,
        // so a cut here is reported as the constraints field's, naming
        // `NROS_PARAMS_MAX_CONSTRAINTS_BYTES`, and leaves an intact description
        // unreported.
        self.constraints_truncated = fit_description(&mut self.additional_constraints, text);
        self.constraints_truncated
    }

    /// Builder form of [`Self::set_additional_constraints`].
    pub fn with_additional_constraints(mut self, text: &str) -> Self {
        self.set_additional_constraints(text);
        self
    }

    /// Mark every truncation as reported (phase-446 F2 -- once per parameter).
    pub(crate) fn clear_truncated_texts(&mut self) {
        self.description_truncated = false;
        self.constraints_truncated = false;
    }

    /// Set read-only flag
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Set dynamic typing flag
    pub fn with_dynamic_typing(mut self, dynamic: bool) -> Self {
        self.dynamic_typing = dynamic;
        self
    }

    /// Set integer range constraints
    pub fn with_integer_range(mut self, min: i64, max: i64, step: i64) -> Self {
        self.range = ParameterRange::Integer(IntegerRange::new(min, max, step));
        self
    }

    /// Set floating point range constraints
    pub fn with_float_range(mut self, min: f64, max: f64, step: f64) -> Self {
        self.range = ParameterRange::FloatingPoint(FloatingPointRange::new(min, max, step));
        self
    }

    /// Check if a value satisfies the range constraints — min, max AND step.
    ///
    /// Forwards to [`ParameterRange::contains`], the single predicate.
    pub fn validate_range(&self, value: &ParameterValue) -> bool {
        self.range.contains(value)
    }
}

/// A named parameter with value and optional descriptor
#[derive(Debug, Clone)]
pub struct Parameter {
    /// Parameter name
    pub name: String<MAX_PARAM_NAME_LEN>,
    /// Parameter value
    pub value: ParameterValue,
}

impl Parameter {
    /// Create a new parameter with a value
    pub fn new(name: &str, value: ParameterValue) -> Option<Self> {
        let mut n = String::new();
        n.push_str(name).ok()?;
        Some(Self { name: n, value })
    }

    /// Create a new boolean parameter
    pub fn bool(name: &str, value: bool) -> Option<Self> {
        Self::new(name, ParameterValue::Bool(value))
    }

    /// Create a new integer parameter
    pub fn integer(name: &str, value: i64) -> Option<Self> {
        Self::new(name, ParameterValue::Integer(value))
    }

    /// Create a new double parameter
    pub fn double(name: &str, value: f64) -> Option<Self> {
        Self::new(name, ParameterValue::Double(value))
    }

    /// Create a new string parameter
    pub fn string(name: &str, value: &str) -> Option<Self> {
        Self::new(name, ParameterValue::from_string(value)?)
    }

    /// Get the parameter type
    pub fn param_type(&self) -> ParameterType {
        self.value.param_type()
    }

    /// Get the parameter name
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Result of setting a parameter
///
/// DEPRECATED: the store answers `Result<(), ParameterError>`,
/// rclrs's one spelling -- `Success` is `Ok(())` and each other verdict is the
/// [`ParameterError`](crate::ParameterError) variant of the same name. Kept one
/// release so out-of-tree code naming it keeps compiling.
#[deprecated(
    since = "0.6.0",
    note = "the parameter store returns `Result<(), ParameterError>`; `Success` is `Ok(())`"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetParameterResult {
    /// Parameter was set successfully
    Success,
    /// Parameter is read-only
    ReadOnly,
    /// Parameter type mismatch (and dynamic typing disabled)
    TypeMismatch,
    /// Value is outside allowed range
    OutOfRange,
    /// Parameter not found
    NotFound,
    /// Storage is full
    StorageFull,
    /// A set on a name that was never declared, and the server does not
    /// allow undeclared parameters (issue 1151; rclrs `parameter.rs`).
    ///
    /// Distinct from [`NotFound`](Self::NotFound): that is what a DIRECT
    /// `ParameterServer::set` says about a missing name; this is what the
    /// wire-facing [`ParameterServer::apply`](crate::ParameterServerOps::apply)
    /// says when the only remaining option — declaring it — is switched off.
    Undeclared,
    /// A declaration whose range is ill-formed (`min > max` or `step < 0`),
    /// or whose default does not satisfy its own range (issue 1150; rclrs
    /// `DeclarationError::InvalidRange` / `InitialValueOutOfRange`).
    InvalidRange,
    /// A registered on-set-parameters callback refused the write — rclcpp's
    /// `SetParametersResult { successful: false }` from
    /// `add_on_set_parameters_callback` (phase-417 W4.a).
    ///
    /// Distinct from every verdict above it: those are the STORE's rules, and
    /// a caller can predict them from the descriptor. This one is the
    /// APPLICATION's rule, and only the application knows why.
    Rejected,
}

#[allow(deprecated)]
impl SetParameterResult {
    /// Check if the result indicates success
    pub fn is_success(&self) -> bool {
        matches!(self, Self::Success)
    }
}

/// A value does not fit the compile-time parameter capacity.
///
/// Returned by [`ParameterVariant::try_to_parameter_value`]. A named type
/// rather than `()` so the failure reads at the call site and clippy's
/// `result_unit_err` stays satisfied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapacityExceeded;

/// Trait for types that can be used as typed parameters
///
/// This trait provides conversions between Rust types and ParameterValue,
/// enabling type-safe parameter access.
pub trait ParameterVariant: Clone {
    /// Convert this type to a ParameterValue
    fn to_parameter_value(&self) -> ParameterValue;

    /// Fallible conversion — `Err(())` when `self` does not fit the
    /// compile-time capacity (issue 0323).
    ///
    /// [`Self::to_parameter_value`] cannot report that: the hosted `std`
    /// impls used `unwrap_or_default()`, so an over-long `String` became
    /// `ParameterValue::NotSet` (a TYPE change) and an oversized `Vec`
    /// became an EMPTY array, both indistinguishable from a caller who
    /// meant it. Callers at the declare/set boundary should prefer this.
    ///
    /// Defaults to infallible for impls whose values cannot overflow (the
    /// scalars); the `std` collection impls override it.
    fn try_to_parameter_value(&self) -> Result<ParameterValue, CapacityExceeded> {
        Ok(self.to_parameter_value())
    }

    /// Try to extract this type from a ParameterValue
    fn from_parameter_value(value: &ParameterValue) -> Option<Self>;

    /// Get the expected parameter type
    fn parameter_type() -> ParameterType;
}

// Implement ParameterVariant for basic types

impl ParameterVariant for bool {
    fn to_parameter_value(&self) -> ParameterValue {
        ParameterValue::Bool(*self)
    }

    fn from_parameter_value(value: &ParameterValue) -> Option<Self> {
        value.as_bool()
    }

    fn parameter_type() -> ParameterType {
        ParameterType::Bool
    }
}

impl ParameterVariant for i64 {
    fn to_parameter_value(&self) -> ParameterValue {
        ParameterValue::Integer(*self)
    }

    fn from_parameter_value(value: &ParameterValue) -> Option<Self> {
        value.as_integer()
    }

    fn parameter_type() -> ParameterType {
        ParameterType::Integer
    }
}

impl ParameterVariant for f64 {
    fn to_parameter_value(&self) -> ParameterValue {
        ParameterValue::Double(*self)
    }

    fn from_parameter_value(value: &ParameterValue) -> Option<Self> {
        value.as_double()
    }

    fn parameter_type() -> ParameterType {
        ParameterType::Double
    }
}

// `ParameterVariant` for `heapless::String` — the fixed-capacity parameter type.
//
// phase-359 W10 — this was `#[cfg(not(feature = "std"))]`, which said a hosted
// build may not use a fixed-capacity string parameter. Nothing enforced that:
// the `alloc` impl below is on a DIFFERENT type, so an `alloc`-without-`std`
// build has always had both, and only the hosted flavour was singled out. A
// consumer that wants bounded parameter storage on a host — the usual reason
// being that the same node also builds for a target — was told no by a gate
// that was expressing a preference, not a constraint.
impl ParameterVariant for String<MAX_STRING_VALUE_LEN> {
    fn to_parameter_value(&self) -> ParameterValue {
        ParameterValue::String(self.clone())
    }

    fn from_parameter_value(value: &ParameterValue) -> Option<Self> {
        if let ParameterValue::String(s) = value {
            Some(s.clone())
        } else {
            None
        }
    }

    fn parameter_type() -> ParameterType {
        ParameterType::String
    }
}

// Implement ParameterVariant for std::string::String (std)
#[cfg(feature = "alloc")]
impl ParameterVariant for alloc::string::String {
    fn to_parameter_value(&self) -> ParameterValue {
        ParameterValue::from_string(self.as_str()).unwrap_or_default()
    }

    fn try_to_parameter_value(&self) -> Result<ParameterValue, CapacityExceeded> {
        ParameterValue::from_string(self.as_str()).ok_or(CapacityExceeded)
    }

    fn from_parameter_value(value: &ParameterValue) -> Option<Self> {
        value.as_string().map(|s| s.to_string())
    }

    fn parameter_type() -> ParameterType {
        ParameterType::String
    }
}

// Implement ParameterVariant for std::vec::Vec<i64> (std)
#[cfg(feature = "alloc")]
impl ParameterVariant for alloc::vec::Vec<i64> {
    fn to_parameter_value(&self) -> ParameterValue {
        ParameterValue::IntegerArray(Vec::from_slice(self.as_slice()).unwrap_or_default())
    }

    fn try_to_parameter_value(&self) -> Result<ParameterValue, CapacityExceeded> {
        Vec::from_slice(self.as_slice())
            .map(ParameterValue::IntegerArray)
            .map_err(|_| CapacityExceeded)
    }

    fn from_parameter_value(value: &ParameterValue) -> Option<Self> {
        value.as_integer_array().map(|v| v.to_vec())
    }

    fn parameter_type() -> ParameterType {
        ParameterType::IntegerArray
    }
}

// Implement ParameterVariant for std::vec::Vec<f64> (std)
#[cfg(feature = "alloc")]
impl ParameterVariant for alloc::vec::Vec<f64> {
    fn to_parameter_value(&self) -> ParameterValue {
        ParameterValue::DoubleArray(Vec::from_slice(self.as_slice()).unwrap_or_default())
    }

    fn try_to_parameter_value(&self) -> Result<ParameterValue, CapacityExceeded> {
        Vec::from_slice(self.as_slice())
            .map(ParameterValue::DoubleArray)
            .map_err(|_| CapacityExceeded)
    }

    fn from_parameter_value(value: &ParameterValue) -> Option<Self> {
        value.as_double_array().map(|v| v.to_vec())
    }

    fn parameter_type() -> ParameterType {
        ParameterType::DoubleArray
    }
}

// Implement ParameterVariant for std::vec::Vec<bool> (std)
#[cfg(feature = "alloc")]
impl ParameterVariant for alloc::vec::Vec<bool> {
    fn to_parameter_value(&self) -> ParameterValue {
        ParameterValue::BoolArray(Vec::from_slice(self.as_slice()).unwrap_or_default())
    }

    fn try_to_parameter_value(&self) -> Result<ParameterValue, CapacityExceeded> {
        Vec::from_slice(self.as_slice())
            .map(ParameterValue::BoolArray)
            .map_err(|_| CapacityExceeded)
    }

    fn from_parameter_value(value: &ParameterValue) -> Option<Self> {
        value.as_bool_array().map(|v| v.to_vec())
    }

    fn parameter_type() -> ParameterType {
        ParameterType::BoolArray
    }
}

// Implement ParameterVariant for std::vec::Vec<std::string::String> (std)
#[cfg(feature = "alloc")]
impl ParameterVariant for alloc::vec::Vec<alloc::string::String> {
    fn to_parameter_value(&self) -> ParameterValue {
        let mut vec = Vec::new();
        for s in self {
            let mut h_string = String::new();
            if h_string.push_str(s.as_str()).is_ok() {
                let _ = vec.push(h_string);
            }
        }
        ParameterValue::StringArray(vec)
    }

    fn try_to_parameter_value(&self) -> Result<ParameterValue, CapacityExceeded> {
        // The infallible form above SKIPS any element that does not fit,
        // so a 3-element vec could arrive as 2 with no signal (issue 0323).
        let mut vec = Vec::new();
        for s in self {
            let mut h_string = String::new();
            h_string
                .push_str(s.as_str())
                .map_err(|_| CapacityExceeded)?;
            vec.push(h_string).map_err(|_| CapacityExceeded)?;
        }
        Ok(ParameterValue::StringArray(vec))
    }

    fn from_parameter_value(value: &ParameterValue) -> Option<Self> {
        if let ParameterValue::StringArray(v) = value {
            Some(v.iter().map(|s| s.as_str().to_string()).collect())
        } else {
            None
        }
    }

    fn parameter_type() -> ParameterType {
        ParameterType::StringArray
    }
}

#[cfg(test)]
#[allow(deprecated)] // the retired SetParameterResult keeps its own tests one release
mod tests {
    use super::*;

    // ── issue 1150: step is ENFORCED, min/max/step as rclrs `range.rs` ──

    #[test]
    fn integer_step_accepts_lattice_points_and_rejects_the_rest() {
        let r = IntegerRange::new(10, 20, 5);
        assert!(r.contains(10));
        assert!(r.contains(15));
        assert!(r.contains(20));
        // Inside min..max but off the lattice: this is the case the old
        // `min <= v <= max` accepted and upstream rejects.
        assert!(!r.contains(11));
        assert!(!r.contains(14));
        assert!(!r.contains(19));
        // Bounds still apply.
        assert!(!r.contains(5));
        assert!(!r.contains(25));
    }

    #[test]
    fn integer_upper_bound_is_accepted_even_off_lattice() {
        // rclrs: `if upper == value { return true }` before the step test.
        let r = IntegerRange::new(0, 7, 3);
        assert!(r.contains(6));
        assert!(!r.contains(5));
        assert!(r.contains(7));
    }

    #[test]
    fn integer_step_zero_means_unconstrained() {
        let r = IntegerRange::new(0, 100, 0);
        for v in [0, 1, 37, 99, 100] {
            assert!(r.contains(v), "{v}");
        }
        assert!(!r.contains(101));
    }

    #[test]
    fn integer_step_does_not_overflow_at_the_extremes() {
        let r = IntegerRange::new(i64::MIN, i64::MAX, 2);
        // `v - min` overflows for every positive v; that must be a verdict,
        // not a panic.
        let _ = r.contains(1);
        let _ = r.contains(i64::MAX - 1);
        assert!(r.contains(i64::MIN));
        assert!(r.contains(i64::MAX));
    }

    #[test]
    fn float_step_accepts_lattice_points_within_tolerance() {
        let r = FloatingPointRange::new(0.0, 1.0, 0.1);
        // 0.3 is not exactly representable and 0.1 * 3 != 0.3 in binary;
        // upstream's 100-ULP tolerance is what makes this pass.
        for v in [0.0, 0.1, 0.3, 0.7, 1.0] {
            assert!(r.contains(v), "{v}");
        }
        assert!(r.contains(0.1 + 0.2));
        // Off the lattice by more than the tolerance.
        assert!(!r.contains(0.05));
        assert!(!r.contains(0.35));
        assert!(!r.contains(0.999));
        // Bounds.
        assert!(!r.contains(-0.1));
        assert!(!r.contains(1.1));
    }

    #[test]
    fn float_endpoints_are_accepted_even_off_lattice() {
        let r = FloatingPointRange::new(0.0, 1.0, 0.3);
        assert!(r.contains(0.9));
        assert!(!r.contains(0.95));
        assert!(r.contains(1.0));
    }

    #[test]
    fn float_step_zero_means_unconstrained() {
        let r = FloatingPointRange::new(0.0, 10.0, 0.0);
        for v in [0.0, 0.001, 3.25, 9.999, 10.0] {
            assert!(r.contains(v), "{v}");
        }
        assert!(!r.contains(10.001));
    }

    #[test]
    fn float_step_with_a_nonzero_min_is_relative_to_min() {
        let r = FloatingPointRange::new(0.5, 2.5, 0.5);
        assert!(r.contains(1.5));
        assert!(!r.contains(1.25));
        assert!(r.contains(0.5));
    }

    /// #7384: rclcpp parity, pinned. `are_close` is rclcpp's ULP formula, and
    /// for `+inf` against a finite endpoint both sides are `+inf`, so the value
    /// counts as on the endpoint and the range check never runs. ROS 2 accepts
    /// it too; a change in either direction should be a decision, not drift.
    #[test]
    fn float_range_accepts_positive_infinity_like_rclcpp() {
        let r = FloatingPointRange::new(0.0, 5.0, 0.0);
        assert!(r.contains(f64::INFINITY));
        assert!(!r.contains(f64::NAN));
    }

    #[test]
    fn range_validity_is_min_le_max_and_step_ge_zero() {
        assert!(IntegerRange::new(0, 10, 0).is_valid());
        assert!(IntegerRange::new(0, 10, 3).is_valid());
        assert!(IntegerRange::new(5, 5, 1).is_valid());
        assert!(!IntegerRange::new(10, 0, 1).is_valid());
        assert!(!IntegerRange::new(0, 10, -1).is_valid());
        assert!(FloatingPointRange::new(0.0, 1.0, 0.0).is_valid());
        assert!(!FloatingPointRange::new(1.0, 0.0, 0.1).is_valid());
        assert!(!FloatingPointRange::new(0.0, 1.0, -0.1).is_valid());
        assert!(!FloatingPointRange::new(0.0, 1.0, f64::NAN).is_valid());
        assert!(ParameterRange::None.is_valid());
    }

    #[test]
    fn descriptor_validate_range_enforces_step_on_both_arms() {
        let int_desc = ParameterDescriptor::new("i", ParameterType::Integer)
            .unwrap()
            .with_integer_range(0, 100, 10);
        assert!(int_desc.validate_range(&ParameterValue::Integer(30)));
        assert!(!int_desc.validate_range(&ParameterValue::Integer(31)));
        // A value of the other type is not the range's business.
        assert!(int_desc.validate_range(&ParameterValue::Double(31.0)));

        let f_desc = ParameterDescriptor::new("f", ParameterType::Double)
            .unwrap()
            .with_float_range(0.0, 10.0, 0.5);
        assert!(f_desc.validate_range(&ParameterValue::Double(2.5)));
        assert!(!f_desc.validate_range(&ParameterValue::Double(2.7)));
        assert!(f_desc.validate_range(&ParameterValue::Integer(3)));
    }

    #[test]
    #[allow(clippy::approx_constant)]
    fn test_parameter_value_types() {
        let bool_val = ParameterValue::Bool(true);
        assert_eq!(bool_val.param_type(), ParameterType::Bool);
        assert_eq!(bool_val.as_bool(), Some(true));

        let int_val = ParameterValue::Integer(42);
        assert_eq!(int_val.param_type(), ParameterType::Integer);
        assert_eq!(int_val.as_integer(), Some(42));

        let double_val = ParameterValue::Double(3.14);
        assert_eq!(double_val.param_type(), ParameterType::Double);
        assert_eq!(double_val.as_double(), Some(3.14));
    }

    #[test]
    fn test_parameter_value_string() {
        let string_val = ParameterValue::from_string("hello").unwrap();
        assert_eq!(string_val.param_type(), ParameterType::String);
        assert_eq!(string_val.as_string(), Some("hello"));
    }

    #[test]
    fn test_parameter_creation() {
        let param = Parameter::bool("my_param", true).unwrap();
        assert_eq!(param.name(), "my_param");
        assert_eq!(param.param_type(), ParameterType::Bool);
        assert_eq!(param.value.as_bool(), Some(true));
    }

    #[test]
    fn test_parameter_descriptor() {
        let desc = ParameterDescriptor::new("speed", ParameterType::Double)
            .unwrap()
            .with_description("Maximum speed in m/s")
            .with_float_range(0.0, 10.0, 0.1);

        assert_eq!(desc.param_type, ParameterType::Double);
        assert!(!desc.read_only);

        // Test range validation
        assert!(desc.validate_range(&ParameterValue::Double(5.0)));
        assert!(!desc.validate_range(&ParameterValue::Double(15.0)));
    }

    #[test]
    fn test_integer_range() {
        let range = IntegerRange::new(0, 100, 1);
        assert!(range.contains(50));
        assert!(range.contains(0));
        assert!(range.contains(100));
        assert!(!range.contains(-1));
        assert!(!range.contains(101));
    }

    #[test]
    fn test_set_result() {
        assert!(SetParameterResult::Success.is_success());
        assert!(!SetParameterResult::ReadOnly.is_success());
    }
}

// =============================================================================
// Ghost model validation
// =============================================================================

#[cfg(test)]
mod ghost_checks {
    use super::*;
    use nros_ghost_types::ParameterValueGhost;

    /// Structural check: exhaustive match maps all 10 variants.
    /// If a variant is added or removed, this fails to compile.
    fn ghost_from_value(v: &ParameterValue) -> ParameterValueGhost {
        match v {
            ParameterValue::NotSet => ParameterValueGhost::NotSet,
            ParameterValue::Bool(b) => ParameterValueGhost::Bool(*b),
            ParameterValue::Integer(i) => ParameterValueGhost::Integer(*i),
            ParameterValue::Double(_) => ParameterValueGhost::Double,
            ParameterValue::String(_) => ParameterValueGhost::String,
            ParameterValue::ByteArray(_) => ParameterValueGhost::ByteArray,
            ParameterValue::BoolArray(_) => ParameterValueGhost::BoolArray,
            ParameterValue::IntegerArray(_) => ParameterValueGhost::IntegerArray,
            ParameterValue::DoubleArray(_) => ParameterValueGhost::DoubleArray,
            ParameterValue::StringArray(_) => ParameterValueGhost::StringArray,
        }
    }

    #[test]
    fn ghost_variant_coverage() {
        // Exhaustive match compiles — all 10 variants exist in both types
        let _ = ghost_from_value(&ParameterValue::NotSet);
        let _ = ghost_from_value(&ParameterValue::Bool(true));
        let _ = ghost_from_value(&ParameterValue::Integer(0));
        let _ = ghost_from_value(&ParameterValue::Double(0.0));
        let _ = ghost_from_value(&ParameterValue::String(String::new()));
        let _ = ghost_from_value(&ParameterValue::ByteArray(Vec::new()));
        let _ = ghost_from_value(&ParameterValue::BoolArray(Vec::new()));
        let _ = ghost_from_value(&ParameterValue::IntegerArray(Vec::new()));
        let _ = ghost_from_value(&ParameterValue::DoubleArray(Vec::new()));
        let _ = ghost_from_value(&ParameterValue::StringArray(Vec::new()));
    }

    #[test]
    fn ghost_bool_preserves() {
        let ghost = ghost_from_value(&ParameterValue::Bool(true));
        assert!(matches!(ghost, ParameterValueGhost::Bool(true)));
    }

    #[test]
    fn ghost_integer_preserves() {
        let ghost = ghost_from_value(&ParameterValue::Integer(42));
        assert!(matches!(ghost, ParameterValueGhost::Integer(42)));
    }
}

// =============================================================================
// Kani bounded model checking proofs
// =============================================================================

#[cfg(kani)]
mod verification {
    use super::*;

    // ---- ParameterValue type conversions ----

    #[kani::proof]
    fn parameter_i64_roundtrip() {
        let val: i64 = kani::any();
        let pv = ParameterValue::from_integer(val);
        assert_eq!(pv.as_integer(), Some(val));
        assert_eq!(pv.param_type(), ParameterType::Integer);
        assert!(pv.is_set());
    }

    #[kani::proof]
    fn parameter_bool_roundtrip() {
        let val: bool = kani::any();
        let pv = ParameterValue::from_bool(val);
        assert_eq!(pv.as_bool(), Some(val));
        assert_eq!(pv.param_type(), ParameterType::Bool);
        assert!(pv.is_set());
    }

    #[kani::proof]
    fn parameter_double_roundtrip() {
        let val: f64 = kani::any();
        let pv = ParameterValue::from_double(val);
        let result = pv.as_double();
        assert!(result.is_some());
        assert_eq!(result.unwrap().to_bits(), val.to_bits());
        assert_eq!(pv.param_type(), ParameterType::Double);
    }

    #[kani::proof]
    fn parameter_not_set_default() {
        let pv = ParameterValue::default();
        assert!(!pv.is_set());
        assert_eq!(pv.param_type(), ParameterType::NotSet);
        assert!(pv.as_bool().is_none());
        assert!(pv.as_integer().is_none());
        assert!(pv.as_double().is_none());
        assert!(pv.as_string().is_none());
    }

    // ---- Type mismatch returns None ----

    #[kani::proof]
    fn parameter_type_mismatch_bool() {
        let val: i64 = kani::any();
        let pv = ParameterValue::from_integer(val);
        assert!(pv.as_bool().is_none());
        assert!(pv.as_double().is_none());
        assert!(pv.as_string().is_none());
    }

    #[kani::proof]
    fn parameter_type_mismatch_integer() {
        let val: bool = kani::any();
        let pv = ParameterValue::from_bool(val);
        assert!(pv.as_integer().is_none());
        assert!(pv.as_double().is_none());
        assert!(pv.as_string().is_none());
    }

    // ---- IntegerRange ----

    #[kani::proof]
    fn integer_range_contains_bounds() {
        let min: i64 = kani::any();
        let max: i64 = kani::any();
        // Constrain to bounded range to avoid subtraction overflow
        kani::assume(min >= -1_000_000 && min <= 1_000_000);
        kani::assume(max >= -1_000_000 && max <= 1_000_000);
        kani::assume(min <= max);
        let range = IntegerRange::new(min, max, 1);
        // Endpoints must be contained
        assert!(range.contains(min));
        assert!(range.contains(max));
    }

    #[kani::proof]
    fn integer_range_outside_bounds() {
        let min: i64 = kani::any();
        let max: i64 = kani::any();
        kani::assume(min <= max);
        kani::assume(min > i64::MIN); // So min-1 doesn't overflow
        kani::assume(max < i64::MAX); // So max+1 doesn't overflow
        let range = IntegerRange::new(min, max, 1);
        assert!(!range.contains(min - 1));
        assert!(!range.contains(max + 1));
    }

    // ---- FloatingPointRange ----

    #[kani::proof]
    fn float_range_contains_bounds() {
        let min: f64 = kani::any();
        let max: f64 = kani::any();
        // Finite bounds: `are_close` mirrors rclcpp's ULP formula, which yields
        // NaN for an infinite operand (Kani's NaN check). Infinity has its own
        // harness below (#7384).
        kani::assume(min.is_finite() && max.is_finite());
        kani::assume(min <= max);
        let range = FloatingPointRange::new(min, max, 0.0);
        assert!(range.contains(min));
        assert!(range.contains(max));
    }

    /// #7384: rclcpp parity, pinned. A finite range accepts `+inf`, because
    /// rclcpp's ULP endpoint test reads `inf <= inf` as "equal".
    #[kani::proof]
    fn float_range_accepts_positive_infinity_like_rclcpp() {
        let range = FloatingPointRange::new(0.0, 5.0, 0.0);
        assert!(range.contains(f64::INFINITY));
    }

    // ---- SetParameterResult ----

    // The retired SetParameterResult keeps this proof one release, like its tests.
    #[kani::proof]
    #[allow(deprecated)]
    fn set_result_success_only() {
        // Only Success should return true from is_success()
        assert!(SetParameterResult::Success.is_success());
        assert!(!SetParameterResult::ReadOnly.is_success());
        assert!(!SetParameterResult::TypeMismatch.is_success());
        assert!(!SetParameterResult::OutOfRange.is_success());
        assert!(!SetParameterResult::NotFound.is_success());
        assert!(!SetParameterResult::StorageFull.is_success());
    }
}

// The heap is what these need — the over-long values they build are a `Vec` and
// a `String`, which `alloc` has.
#[cfg(all(test, feature = "alloc"))]
mod issue_0323_tests {
    use super::*;

    /// issue 0323 — an over-long hosted `String` used to become
    /// `ParameterValue::NotSet` via `unwrap_or_default()`: a TYPE change the
    /// caller could not distinguish from deliberately clearing the parameter.
    #[test]
    fn oversize_string_is_rejected_not_silently_notset() {
        let long = "x".repeat(MAX_STRING_VALUE_LEN + 1);
        assert!(
            matches!(long.to_parameter_value(), ParameterValue::NotSet),
            "documenting the legacy infallible behaviour"
        );
        assert!(
            long.try_to_parameter_value().is_err(),
            "the fallible path must reject it"
        );
    }

    /// Issue 2647 -- a value is as large as its largest variant, and the
    /// string array is the product of two bounds. Its element count is
    /// `MAX_STRING_ARRAY_LEN`, never `MAX_ARRAY_LEN`, so an image with a
    /// `string` and a `double_array` but no `string_array` (which derives
    /// `MAX_STRING_ARRAY_LEN = 0`) does not pay their product in every slot.
    #[test]
    fn a_value_is_sized_by_the_string_array_bound_not_the_array_bound() {
        use core::mem::size_of;
        let string_array = size_of::<Vec<String<MAX_STRING_VALUE_LEN>, MAX_STRING_ARRAY_LEN>>();
        let largest_other = [
            size_of::<String<MAX_STRING_VALUE_LEN>>(),
            size_of::<Vec<bool, MAX_ARRAY_LEN>>(),
            size_of::<Vec<i64, MAX_ARRAY_LEN>>(),
            size_of::<Vec<f64, MAX_ARRAY_LEN>>(),
            size_of::<Vec<u8, MAX_BYTE_ARRAY_LEN>>(),
        ]
        .into_iter()
        .max()
        .unwrap();
        // The enum adds at most a tag and its alignment to its largest variant.
        let bound = string_array.max(largest_other) + 16;
        assert!(
            size_of::<ParameterValue>() <= bound,
            "ParameterValue is {} B, more than its largest variant ({} B) plus a tag",
            size_of::<ParameterValue>(),
            string_array.max(largest_other)
        );
        // And the string-array variant uses ITS bound: no element count but
        // `MAX_STRING_ARRAY_LEN` fits, whatever `MAX_ARRAY_LEN` is.
        let strings: alloc::vec::Vec<alloc::string::String> =
            (0..MAX_STRING_ARRAY_LEN).map(|_| "w".into()).collect();
        assert!(strings.clone().try_to_parameter_value().is_ok());
        let mut over = strings;
        over.push("w".into());
        assert!(over.try_to_parameter_value().is_err());
    }

    /// The array case: `unwrap_or_default()` yielded an EMPTY array.
    #[test]
    fn oversize_integer_array_is_rejected_not_silently_empty() {
        let big: alloc::vec::Vec<i64> = (0..(MAX_ARRAY_LEN as i64 + 1)).collect();
        match big.to_parameter_value() {
            ParameterValue::IntegerArray(v) => {
                assert!(v.is_empty(), "documenting the legacy empty-array behaviour")
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(big.try_to_parameter_value().is_err());
    }

    /// `Vec<String>` silently SKIPPED elements that did not fit.
    #[test]
    fn oversize_string_array_element_is_rejected_not_skipped() {
        let big: alloc::vec::Vec<alloc::string::String> = (0..(MAX_STRING_ARRAY_LEN + 1))
            .map(|i| i.to_string())
            .collect();
        assert!(big.try_to_parameter_value().is_err());
    }

    /// GitHub #5774: a string array filled in place replaces whatever the
    /// slot held, and a list past either bound leaves an EMPTY string array,
    /// never a shortened one.
    #[test]
    fn a_string_array_assigned_in_place_is_whole_or_empty() {
        let mut v = ParameterValue::Integer(7);
        assert!(v.assign_string_array(["stop", "go"]));
        match &v {
            ParameterValue::StringArray(a) => {
                assert_eq!(
                    a.iter().map(|s| s.as_str()).collect::<alloc::vec::Vec<_>>(),
                    ["stop", "go"]
                )
            }
            other => panic!("unexpected {other:?}"),
        }
        let too_many: alloc::vec::Vec<alloc::string::String> =
            (0..=MAX_STRING_ARRAY_LEN).map(|i| i.to_string()).collect();
        assert!(!v.assign_string_array(too_many.iter().map(|s| s.as_str())));
        assert!(matches!(&v, ParameterValue::StringArray(a) if a.is_empty()));
        let long = "w".repeat(MAX_STRING_VALUE_LEN + 1);
        assert!(v.assign_string_array(["ok"]));
        assert!(!v.assign_string_array(["fits", long.as_str()]));
        assert!(matches!(&v, ParameterValue::StringArray(a) if a.is_empty()));
        assert!(ParameterValue::from_string_array(["fits", long.as_str()]).is_none());
    }

    // -- phase-446 F2: a description has its own capacity and never vanishes --

    /// A description that fits is stored whole and reports nothing.
    #[test]
    fn a_description_that_fits_is_stored_whole() {
        let mut s: String<16> = String::new();
        assert!(!fit_description(&mut s, "wheel speed"));
        assert_eq!(s.as_str(), "wheel speed");
        // Exactly the capacity is still a fit.
        assert!(!fit_description(&mut s, "0123456789abcdef"));
        assert_eq!(s.len(), 16);
    }

    /// One byte too long used to store NOTHING (`let _ = push_str`, which is
    /// all-or-nothing). Now it keeps the prefix and says it cut.
    #[test]
    fn a_long_description_keeps_its_prefix_and_reports_the_cut() {
        let mut s: String<8> = String::new();
        assert!(fit_description(&mut s, "0123456789"));
        assert_eq!(s.as_str(), "01234567");
    }

    /// The cut never splits a character: `e-acute` is two bytes and `ruler`
    /// (U+1F4CF) four, so a cut inside either backs off to the boundary before
    /// it rather than producing invalid UTF-8.
    #[test]
    fn truncation_backs_off_to_a_character_boundary() {
        let mut s: String<5> = String::new();
        // "abcd" + e-acute (bytes 4..6): byte 5 is mid-character.
        assert!(fit_description(&mut s, "abcd\u{e9}f"));
        assert_eq!(s.as_str(), "abcd");
        let mut s: String<6> = String::new();
        // "ab" + a 4-byte character (bytes 2..6) fits exactly at 6.
        assert!(fit_description(&mut s, "ab\u{1f4cf}z"));
        assert_eq!(s.as_str(), "ab\u{1f4cf}");
        let mut s: String<5> = String::new();
        assert!(fit_description(&mut s, "ab\u{1f4cf}z"));
        assert_eq!(s.as_str(), "ab");
    }

    /// Capacity 0 is a stated "no descriptions": nothing is stored, and any
    /// non-empty description still reports, so the choice is visible.
    #[test]
    fn zero_capacity_stores_no_description_and_reports_it() {
        let mut s: String<0> = String::new();
        assert!(fit_description(&mut s, "anything"));
        assert!(s.is_empty());
        assert!(
            !fit_description(&mut s, ""),
            "an empty description loses nothing, so there is nothing to report"
        );
    }

    /// The descriptor records the cut, and a fitting description clears it.
    #[test]
    fn the_descriptor_remembers_a_truncated_description() {
        let long = "d".repeat(MAX_PARAM_DESCRIPTION_LEN + 3);
        let d = ParameterDescriptor::new("p", ParameterType::Bool)
            .unwrap()
            .with_description(&long);
        assert_eq!(d.description.len(), MAX_PARAM_DESCRIPTION_LEN);
        assert!(d.description_truncated());
        let mut d = d;
        assert!(!d.set_description(""));
        assert!(!d.description_truncated());
    }

    /// Issue 2686 -- a constraints text that does not fit is the
    /// constraints field's truncation, sized by its own knob, not a
    /// description that did not fit. The description here is intact.
    #[test]
    fn a_truncated_constraints_text_is_not_a_truncated_description() {
        let long = "c".repeat(MAX_PARAM_CONSTRAINTS_LEN + 1);
        let mut d = ParameterDescriptor::new("p", ParameterType::Bool)
            .unwrap()
            .with_description("fits");
        assert!(d.set_additional_constraints(&long));
        assert!(
            !d.description_truncated(),
            "the description is whole; only the constraints were cut"
        );
        assert!(d.constraints_truncated());
        let cut: heapless::Vec<DescriptorText, 2> = d.truncated_texts().collect();
        assert_eq!(cut.as_slice(), &[DescriptorText::Constraints]);
        assert_eq!(cut[0].knob(), "NROS_PARAMS_MAX_CONSTRAINTS_BYTES");
        assert_eq!(cut[0].field(), "additional_constraints");
        assert_eq!(cut[0].capacity(), MAX_PARAM_CONSTRAINTS_LEN);
        // Both cut: both reported, each under its own knob.
        d.set_description(&"d".repeat(MAX_PARAM_DESCRIPTION_LEN + 1));
        let both: heapless::Vec<DescriptorText, 2> = d.truncated_texts().collect();
        assert_eq!(
            both.as_slice(),
            &[DescriptorText::Description, DescriptorText::Constraints]
        );
        assert_eq!(both[0].knob(), "NROS_PARAMS_MAX_DESCRIPTION_BYTES");
    }
}
