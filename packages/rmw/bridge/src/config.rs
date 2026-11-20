//! TOML-driven entrypoint.
//!
//! Lets a binary that links one or more RMW backends boot directly
//! from a `nros-bridge.toml` file — no backend name appears in source.
//! Selection lives entirely in the manifest (Cargo `[dependencies]`)
//! plus the config file.
//!
//! Note: this is the **bridge** config, distinct from the orchestration
//! `nros.toml` (component/system config). The bridge file is named
//! `nros-bridge.toml` to avoid the collision.
//!
//! # Schema
//!
//! ```toml
//! # nros-bridge.toml — sibling of the binary
//! [[node]]
//! name    = "field"
//! rmw     = "zenoh"
//! locator = "tcp/10.0.0.1:7447"
//!
//! [[node]]
//! name    = "control"
//! rmw     = "dds"
//! locator = "domain=0"
//!
//! [[bridge]]
//! type      = "std_msgs/Int32"
//! type_hash = "RIHS01_..."
//! from      = { node = "field",   topic = "/sensor/raw" }
//! to        = { node = "control", topic = "/sensor/raw" }
//! ```
//!
//! Run via [`run_from_config`]:
//!
//! ```ignore
//! fn main() -> Result<(), nros_bridge::ConfigError> {
//!     nros_bridge::run_from_config("nros-bridge.toml")
//! }
//! ```
//!
//! The runtime opens one session per `[[node]]`, registers each Node
//! against the matching backend, instantiates a [`PubSubBridge`] per
//! `[[bridge]]`, and spins forever. Any error (parse, open, wiring)
//! short-circuits with [`ConfigError`].

extern crate alloc;

use alloc::{boxed::Box, format, string::String, vec::Vec};
use core::fmt;
use std::{fs, path::Path};

use nros_node::executor::{Executor, SessionSpec};

use crate::PubSubBridge;

/// Top-level error type for [`run_from_config`]. Variants are
/// boxed-string for diagnostic clarity; the runtime never recovers
/// from these.
#[derive(Debug)]
pub enum ConfigError {
    Io(String),
    Parse(String),
    UnknownNode(String),
    OpenSession(String),
    BuildNode(String),
    BuildEntity(String),
    /// RFC-0088 D3 / phase-421 W3 — the two sides of a `[[bridge]]` do not
    /// agree on a serialization format, and the entry named no converter.
    /// The string names the config source and both formats.
    FormatMismatch(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(s) => write!(f, "config io: {s}"),
            ConfigError::Parse(s) => write!(f, "config parse: {s}"),
            ConfigError::UnknownNode(s) => write!(f, "bridge references unknown node: {s}"),
            ConfigError::OpenSession(s) => write!(f, "open_multi failed: {s}"),
            ConfigError::BuildNode(s) => write!(f, "create_node_on failed: {s}"),
            ConfigError::BuildEntity(s) => write!(f, "create entity failed: {s}"),
            ConfigError::FormatMismatch(s) => write!(f, "bridge serialization format: {s}"),
        }
    }
}

impl std::error::Error for ConfigError {}

#[derive(serde::Deserialize, Debug)]
struct ConfigFile {
    #[serde(default)]
    node: Vec<NodeCfg>,
    #[serde(default)]
    bridge: Vec<BridgeCfg>,
}

#[derive(serde::Deserialize, Debug, Clone)]
struct NodeCfg {
    name: String,
    rmw: String,
    #[serde(default)]
    locator: String,
    #[serde(default)]
    domain_id: u32,
    #[serde(default)]
    namespace: String,
    /// RFC-0109 D6 (phase-514 W3b) — what this session's domain RMW file
    /// hands its backend, `[["key", "value"], …]`, written by `nros sync`.
    #[serde(default)]
    properties: Vec<[String; 2]>,
}

#[derive(serde::Deserialize, Debug)]
struct BridgeCfg {
    #[serde(rename = "type")]
    type_name: String,
    #[serde(default)]
    type_hash: String,
    from: BridgeEndpointCfg,
    to: BridgeEndpointCfg,
    /// phase-267 W-B1 — ROS-form type name (`std_msgs/msg/Int32`) used to stage
    /// the Cyclone descriptor. `type` above is the DDS-mangled wire form
    /// (`std_msgs::msg::dds_::Int32_`) that pub/sub creation expects; the C
    /// descriptor builder mangles this ROS form into the same wire name, which
    /// is the registry's key, so `find_descriptor(mangled)` matches. Empty
    /// when the dest backend needs no staged descriptor (e.g. zenoh-only).
    #[serde(default)]
    ros_type: String,
    /// phase-267 W-B1 — flat field schema of the forwarded message, emitted by
    /// `nros sync` from the `.msg`. Drives runtime descriptor staging via
    /// [`nros_rmw::register_type_descriptor`]. Offsets are NOT carried (they
    /// are target-/compile-time only via `offset_of!`); the bridge computes a
    /// self-consistent C packing at startup, which is all the raw-forward path
    /// needs (it round-trips through the descriptor's own `m_size` buffer).
    #[serde(default)]
    fields: Vec<FieldCfg>,
    // RFC-0088 D3 — TODO(phase-421 W4): an optional `converter = "<name>"` key.
    //
    // Deliberately absent, not forgotten. A name can only become a
    // `&'static dyn SerializationFormatConverter` once something maps names to
    // converters, and that registry is the `serdes` provider family in W4.
    // Accepting the key now would resolve it to nothing — the same unchecked
    // claim W3 exists to delete. Until W4 lands, a cross-format bridge is built
    // in source with `PubSubBridge::with_converter`, and this file's error says
    // so by name.
}

/// One `{ name, type }` entry of a [`BridgeCfg::fields`] schema. `type` is the
/// `.msg` primitive name (`int32`, `float64`, `string`, …).
#[derive(serde::Deserialize, Debug, Clone)]
struct FieldCfg {
    name: String,
    #[serde(rename = "type")]
    ty: String,
}

#[derive(serde::Deserialize, Debug, Clone)]
struct BridgeEndpointCfg {
    node: String,
    topic: String,
}

/// Map a `.msg` primitive type name to a [`FieldType`]. Only the leaf types a
/// flat schema can carry are supported; nested / array / sequence fields are
/// rejected (the data-driven bridge demo forwards flat messages — richer
/// schemas need the typed `register::<M>` path). phase-267 W-B1.
fn field_type_from_str(s: &str) -> Result<nros_serdes::schema::FieldType, ConfigError> {
    use nros_serdes::schema::FieldType as F;
    Ok(match s {
        "bool" | "boolean" => F::Bool,
        "uint8" | "octet" | "byte" | "char" => F::Uint8,
        "int8" => F::Int8,
        "uint16" => F::Uint16,
        "int16" => F::Int16,
        "uint32" => F::Uint32,
        "int32" => F::Int32,
        "uint64" => F::Uint64,
        "int64" => F::Int64,
        "float32" | "float" => F::Float32,
        "float64" | "double" => F::Float64,
        "string" => F::String,
        "wstring" => F::WString,
        other => {
            return Err(ConfigError::Parse(format!(
                "unsupported bridge field type {other:?} (flat primitive/string only)"
            )));
        }
    })
}

/// Byte `(size, align)` of a leaf [`FieldType`] in the synthesised descriptor
/// struct. Mirrors `dynamic_type_builder.cpp::primitive_size_align`; strings are
/// pointer-sized. Only needs to be self-consistent — the raw-forward path
/// round-trips through the descriptor's own `m_size` buffer, never a host
/// struct, so these offsets need not match any Rust `offset_of!`. phase-267 W-B1.
fn leaf_size_align(ty: &nros_serdes::schema::FieldType) -> (usize, usize) {
    use nros_serdes::schema::FieldType as F;
    match ty {
        F::Bool | F::Uint8 | F::Int8 => (1, 1),
        F::Uint16 | F::Int16 => (2, 2),
        F::Uint32 | F::Int32 | F::Float32 => (4, 4),
        F::Uint64 | F::Int64 | F::Float64 => (8, 8),
        // string / wstring carry a `char*` in the synthesised struct.
        _ => (
            core::mem::size_of::<*const u8>(),
            core::mem::align_of::<*const u8>(),
        ),
    }
}

/// Build a `'static` [`Field`] slice from a bridge `fields` schema, computing a
/// self-consistent C packing for the offsets. Field names are NUL-terminated
/// and leaked (the C descriptor borrows them for the lifetime of the process —
/// the bridge runs forever, so the leak is bounded + intentional). phase-267 W-B1.
fn build_static_fields(
    fields: &[FieldCfg],
) -> Result<&'static [nros_serdes::schema::Field], ConfigError> {
    use nros_serdes::schema::Field;
    let mut out: Vec<Field> = Vec::with_capacity(fields.len());
    let mut running = 0usize;
    for f in fields {
        let ty = field_type_from_str(&f.ty)?;
        let (size, align) = leaf_size_align(&ty);
        let offset = running.div_ceil(align) * align;
        running = offset + size;
        let name: &'static str = Box::leak(format!("{}\0", f.name).into_boxed_str());
        out.push(Field { name, ty, offset });
    }
    Ok(Box::leak(out.into_boxed_slice()))
}

/// Stage the Cyclone descriptor for a bridge whose dest needs one, before the
/// raw publisher is created (`publisher_create` → `find_descriptor`). No-op when
/// the bridge carries no `fields` (e.g. zenoh→zenoh). On a non-Cyclone build the
/// registrar is absent and `register_type_descriptor` is itself a no-op.
/// phase-267 W-B1.
fn stage_descriptor(b: &BridgeCfg) -> Result<(), ConfigError> {
    if b.fields.is_empty() {
        return Ok(());
    }
    if b.ros_type.is_empty() {
        return Err(ConfigError::Parse(format!(
            "bridge for {:?} carries a field schema but no `ros_type` to stage it under",
            b.type_name
        )));
    }
    let fields = build_static_fields(&b.fields)?;
    let reg_name: &'static str = Box::leak(format!("{}\0", b.ros_type).into_boxed_str());
    nros_rmw::register_type_descriptor(reg_name, fields)
        .map_err(|e| ConfigError::BuildEntity(format!("stage descriptor {:?}: {e:?}", b.ros_type)))
}

/// Load `path` and run an Executor bound to whatever nodes / bridges
/// the file declares. Blocks until the executor exits.
///
/// Backend names in the file (`rmw = "zenoh"` etc.) MUST match
/// backends that this binary's manifest pulled in. Mismatches surface
/// as [`ConfigError::OpenSession`] when `Executor::open_multi`
/// rejects the spec.
pub fn run_from_config(path: impl AsRef<Path>) -> Result<(), ConfigError> {
    let raw = fs::read_to_string(path.as_ref())
        .map_err(|e| ConfigError::Io(format!("{}: {e}", path.as_ref().display())))?;
    // phase-421 W3 — carry the path so a wiring error can NAME the file the
    // user has to edit. `run_from_config_str` has no path to carry.
    run_from_config_source(&raw, &format!("{}", path.as_ref().display()), &mut || false)
}

/// Run a bridge from the config CONTENTS (not a file path).
///
/// The `nros::main!` macro `include_str!`s the `nros-bridge.toml` that
/// `nros sync` generated (so the config is embedded in the binary — no runtime
/// file path to get wrong) and hands the contents here. Identical wiring to
/// [`run_from_config`]; only the source differs.
pub fn run_from_config_str(raw: &str) -> Result<(), ConfigError> {
    run_from_config_source(raw, EMBEDDED_CONFIG_SOURCE, &mut || false)
}

/// [`run_from_config_str`] that returns once `stop()` answers `true`, or a
/// numeric `NROS_ENTRY_SPIN_MS` deadline passes, having closed the sessions it
/// opened.
///
/// The bridge crate has no platform layer, so it cannot ask whether a
/// termination signal arrived (that guard lives in `nros-platform`): the
/// `nros::main!` entry asks and hands the answer in as `stop`. The bounded run
/// is read HERE, where `config` already has `std`, so the emitted entry names
/// no `std` path. Without `stop` the loop would have no exit at all, so a
/// signal would kill a bridge with every session open and a bounded observer
/// could only report it as hung.
pub fn run_from_config_str_until(
    raw: &str,
    stop: &mut dyn FnMut() -> bool,
) -> Result<(), ConfigError> {
    let deadline = std::env::var("NROS_ENTRY_SPIN_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .map(|ms| std::time::Instant::now() + std::time::Duration::from_millis(ms));
    run_from_config_source(raw, EMBEDDED_CONFIG_SOURCE, &mut || {
        stop() || deadline.is_some_and(|d| std::time::Instant::now() >= d)
    })
}

/// Label used for a config whose bytes were baked in by `nros::main!` and so
/// have no path on disk. Appears in diagnostics where a file name would.
const EMBEDDED_CONFIG_SOURCE: &str = "<nros-bridge.toml baked by nros::main!>";

/// Shared body of [`run_from_config`] and [`run_from_config_str`]. `source`
/// names where `raw` came from, for diagnostics only.
fn run_from_config_source(
    raw: &str,
    source: &str,
    stop: &mut dyn FnMut() -> bool,
) -> Result<(), ConfigError> {
    let mut cfg: ConfigFile =
        toml::from_str(raw).map_err(|e| ConfigError::Parse(format!("{e}")))?;
    apply_node_env_overrides(&mut cfg.node)?;

    // Build one SessionSpec per [[node]]. The first node's session is
    // the primary; the rest open as extras.
    if cfg.node.is_empty() {
        return Err(ConfigError::Parse(
            "config must declare at least one [[node]]".into(),
        ));
    }
    let props: Vec<Vec<(&str, &str)>> = cfg
        .node
        .iter()
        .map(|n| {
            n.properties
                .iter()
                .map(|[k, v]| (k.as_str(), v.as_str()))
                .collect()
        })
        .collect();
    let mut specs: Vec<SessionSpec<'_>> = Vec::with_capacity(cfg.node.len());
    for (n, props) in cfg.node.iter().zip(&props) {
        let spec = SessionSpec::new(n.rmw.as_str(), n.locator.as_str())
            .domain_id(n.domain_id)
            .node_name(n.name.as_str())
            .namespace(if n.namespace.is_empty() {
                "/"
            } else {
                n.namespace.as_str()
            })
            .properties(props);
        specs.push(spec);
    }

    let mut exec =
        Executor::open_multi(&specs).map_err(|e| ConfigError::OpenSession(format!("{e:?}")))?;

    // Register every Node so create_node_on can resolve them. We
    // intentionally drop each `Node` immediately after creation —
    // bridges work off raw subscription / publisher handles
    // constructed via `create_node_on` calls below.
    for n in &cfg.node {
        let _ = exec
            .create_node_on_with_domain(
                n.name.as_str(),
                n.rmw.as_str(),
                Some(n.domain_id),
                loc_opt(&n.locator),
            )
            .map_err(|e| ConfigError::BuildNode(format!("{}: {e:?}", n.name)))?;
    }

    // Build every bridge. Each bridge re-derives the per-Node session
    // via `create_node_on` (idempotent — node_builder dedupes on
    // rmw + locator) then creates the source subscription / dest
    // publisher and hands them to `PubSubBridge::new`.
    let mut bridges: Vec<Box<dyn PumpableBridge>> = Vec::new();
    for b in &cfg.bridge {
        let src_rmw = node_rmw(&cfg.node, &b.from.node)?;
        let dst_rmw = node_rmw(&cfg.node, &b.to.node)?;
        let src_domain = node_domain(&cfg.node, &b.from.node)?;
        let dst_domain = node_domain(&cfg.node, &b.to.node)?;
        let src_locator = node_locator(&cfg.node, &b.from.node);
        let dst_locator = node_locator(&cfg.node, &b.to.node);

        let mut src_node = exec
            .create_node_on_with_domain(
                b.from.node.as_str(),
                src_rmw,
                Some(src_domain),
                src_locator,
            )
            .map_err(|e| ConfigError::BuildNode(format!("{}: {e:?}", b.from.node)))?;
        let sub = src_node
            .create_polling_subscription_raw(
                b.from.topic.as_str(),
                b.type_name.as_str(),
                b.type_hash.as_str(),
            )
            .map_err(|e| ConfigError::BuildEntity(format!("sub on {}: {e:?}", b.from.node)))?;

        // Stage the dest descriptor BEFORE the raw publisher — `publisher_create`
        // resolves it via `find_descriptor` and fails `PublisherCreationFailed`
        // (issue 0107) otherwise. No-op for backends/types that carry no schema.
        stage_descriptor(b)?;

        let mut dst_node = exec
            .create_node_on_with_domain(b.to.node.as_str(), dst_rmw, Some(dst_domain), dst_locator)
            .map_err(|e| ConfigError::BuildNode(format!("{}: {e:?}", b.to.node)))?;
        let pubr = dst_node
            .create_publisher_raw(
                b.to.topic.as_str(),
                b.type_name.as_str(),
                b.type_hash.as_str(),
            )
            .map_err(|e| ConfigError::BuildEntity(format!("pub on {}: {e:?}", b.to.node)))?;

        // `'static` origin needed by `PubSubBridge::new` — leak the
        // backend name string. Config-driven entrypoint is one-shot
        // per process; the leak is O(bridges) and bounded.
        let origin: &'static str = Box::leak(src_rmw.to_string().into_boxed_str());
        // RFC-0088 D3 / phase-421 W3 — the bridge forwards bytes untouched, so
        // it refuses when the two sides do not agree on what those bytes are.
        // Re-word the crate error into one that names the FILE, because the
        // user's next action is editing that file.
        let bridge = PubSubBridge::new(sub, pubr, origin).map_err(|e| {
            ConfigError::FormatMismatch(bridge_format_error(source, b, src_rmw, dst_rmw, &e))
        })?;
        bridges.push(Box::new(bridge));
    }

    // Spin loop: drive each bridge once per executor tick. The
    // executor's own `spin` would only drain dispatched
    // callbacks; bridges live outside the callback registry by
    // design (they own their handles), so the loop here is explicit.
    use std::time::Duration;
    while !stop() {
        exec.spin_once(Duration::from_millis(10));
        for b in bridges.iter_mut() {
            // Forward every queued sample. Errors short-circuit the
            // loop body but not the whole runtime — a single backend
            // hiccup should not kill the bridge daemon.
            let _ = b.pump();
        }
    }
    // The bridges own subscription / publisher handles on the executor's
    // sessions, so they go first; then the sessions close, as the board
    // funnels close theirs (issue 1732).
    drop(bridges);
    if let Err(e) = exec.close() {
        nros_log::log_error!(
            nros_log::get_logger("nros_bridge"),
            "nros: closing the bridge sessions failed: {:?}",
            e
        );
    }
    // Same line the board funnels end on (`nros_tests::output::ENTRY_COMPLETE_MARKER`).
    nros_log::log_info!(
        nros_log::get_logger("nros_bridge"),
        "nros: application complete"
    );
    Ok(())
}

/// Render a [`crate::BridgeError`] into a config-level message: which file,
/// which `[[bridge]]`, which two backends, and both format names. phase-421 W3.
fn bridge_format_error(
    source: &str,
    b: &BridgeCfg,
    src_rmw: &str,
    dst_rmw: &str,
    e: &crate::BridgeError,
) -> String {
    // The config key lands with the `serdes` provider family, phase-421 W4.
    format!(
        "{source}: [[bridge]] type = {:?} from {}:{} ({src_rmw}) to {}:{} ({dst_rmw}): {e}. \
         A cross-format bridge must name a converter; build it in source with \
         PubSubBridge::with_converter (a `converter = \"…\"` config key is not read yet).",
        b.type_name, b.from.node, b.from.topic, b.to.node, b.to.topic,
    )
}

fn node_rmw<'a>(nodes: &'a [NodeCfg], name: &str) -> Result<&'a str, ConfigError> {
    nodes
        .iter()
        .find(|n| n.name == name)
        .map(|n| n.rmw.as_str())
        .ok_or_else(|| ConfigError::UnknownNode(name.into()))
}

/// phase-267 #113 — apply per-node env overrides over the baked config.
///
/// For each `[[node]]` named `<N>`, `NROS_BRIDGE_<N>_LOCATOR` overrides its
/// `locator` and `NROS_BRIDGE_<N>_DOMAIN` its `domain_id` (`<N>` upper-cased,
/// non-alphanumerics → `_`). An empty value is unset (the baked value stands).
/// Lets a deployed bridge be re-pointed at a different router / DDS domain —
/// and a test point it at an ephemeral router + unique domain — without a
/// rebuild. `run_from_config` bakes the config via `include_str!`, so without
/// this the endpoints are compile-time fixed.
///
/// RFC-0140 D9 (phase-581 W13): both are patterned `env` rows, read through
/// `nros_env` and compared with the `[[domain]]` the node came from: a value
/// that differs from the stated one warns once per variable, and a domain that
/// is not a number refuses the start (it used to be dropped in silence).
fn apply_node_env_overrides(nodes: &mut [NodeCfg]) -> Result<(), ConfigError> {
    for n in nodes.iter_mut() {
        let key = env_key(&n.name);
        let source = format!("[[domain]] {}", n.name);
        let loc_var = format!("NROS_BRIDGE_{key}_LOCATOR");
        let stated_loc = (!n.locator.is_empty()).then_some(n.locator.as_str());
        if let Some(loc) = nros_env::get_name(&loc_var).filter(|l| !l.is_empty()) {
            // Text never fails to parse; this is the comparison and its warning.
            let _ = nros_env::resolve_named_from(&loc_var, stated_loc, &source, "locator");
            // The override replaces the session's wiring WHOLE, as
            // `ZENOH_SESSION_CONFIG_URI` replaces a baked table (RFC-0109
            // D6a): kept, a file's `connect` would outrank the locator and
            // the override would be silently unread.
            n.locator = loc.to_string();
            n.properties.clear();
        }
        let dom_var = format!("NROS_BRIDGE_{key}_DOMAIN");
        match nros_env::resolve_named_from(&dom_var, Some(n.domain_id), &source, "id") {
            Ok(Some(d)) => n.domain_id = d,
            Ok(None) => {}
            Err(()) => {
                return Err(ConfigError::Parse(format!(
                    "{dom_var}={} is not a domain id (a decimal number)",
                    nros_env::get_name(&dom_var).unwrap_or_default()
                )));
            }
        }
    }
    Ok(())
}

/// Env-var-safe form of a node name: upper-case, non-alphanumerics → `_`.
fn env_key(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// Configured domain id of a `[[node]]`. An extra RMW session's participant
/// domain follows the node builder's `domain_id`, not the `SessionSpec`'s, so
/// the bridge must thread it explicitly (phase-267 issue 0109).
/// `Some(locator)` when non-empty, else `None` (rmw-default). An agent-based
/// backend (xrce) MUST carry a locator; DDS/multicast (cyclonedds) carries none.
fn loc_opt(locator: &str) -> Option<&str> {
    (!locator.is_empty()).then_some(locator)
}

/// Configured locator of a `[[node]]` (the xrce agent addr; empty → `None`).
fn node_locator<'a>(nodes: &'a [NodeCfg], name: &str) -> Option<&'a str> {
    nodes
        .iter()
        .find(|n| n.name == name)
        .and_then(|n| loc_opt(&n.locator))
}

fn node_domain(nodes: &[NodeCfg], name: &str) -> Result<u32, ConfigError> {
    nodes
        .iter()
        .find(|n| n.name == name)
        .map(|n| n.domain_id)
        .ok_or_else(|| ConfigError::UnknownNode(name.into()))
}

/// Trait-object façade so [`run_from_config`] can store bridges of
/// different `RX_BUF` / `TX_BUF` generic instantiations in one Vec.
trait PumpableBridge {
    fn pump(&mut self) -> Result<usize, nros_node::NodeError>;
}

impl<const RX: usize, const TX: usize, const CV: usize> PumpableBridge
    for PubSubBridge<RX, TX, CV>
{
    fn pump(&mut self) -> Result<usize, nros_node::NodeError> {
        PubSubBridge::pump(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fc(name: &str, ty: &str) -> FieldCfg {
        FieldCfg {
            name: name.into(),
            ty: ty.into(),
        }
    }

    #[test]
    fn build_static_fields_packs_self_consistent_offsets() {
        // phase-267 W-B1 — int8 then int32: int8 at 0, int32 aligned to 4. The
        // raw-forward path only needs self-consistent C packing (it round-trips
        // through the descriptor's own buffer), not the host `offset_of!`.
        let fields = build_static_fields(&[fc("flag", "int8"), fc("count", "int32")]).unwrap();
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].offset, 0);
        assert_eq!(fields[1].offset, 4);
        // Names are NUL-terminated for the C descriptor.
        assert_eq!(fields[0].name, "flag\0");
        assert_eq!(fields[1].name, "count\0");
    }

    #[test]
    fn field_type_from_str_rejects_unknown() {
        assert!(field_type_from_str("int32").is_ok());
        assert!(field_type_from_str("not_a_type").is_err());
    }

    #[test]
    fn env_key_uppercases_and_sanitizes() {
        assert_eq!(env_key("s0"), "S0");
        assert_eq!(env_key("field-control.1"), "FIELD_CONTROL_1");
    }

    /// RFC-0109 D6 (phase-514 W3b) — a node's domain-file properties parse,
    /// a multi-line document among them.
    #[test]
    fn a_node_carries_its_domain_file_properties() {
        let cfg: ConfigFile = toml::from_str(
            "[[node]]\nname = \"s0\"\nrmw = \"cyclonedds\"\ndomain_id = 5\n\
             properties = [[\"config\", \"<CycloneDDS>\\n</CycloneDDS>\"]]\n",
        )
        .unwrap();
        assert_eq!(
            cfg.node[0].properties,
            [[
                "config".to_string(),
                "<CycloneDDS>\n</CycloneDDS>".to_string()
            ]]
        );
    }

    #[test]
    fn apply_node_env_overrides_replaces_locator_and_domain() {
        // Unique var names so the test is parallel-safe (env is process-global).
        unsafe {
            std::env::set_var("NROS_BRIDGE_ENVT_LOCATOR", "tcp/10.0.0.9:7448");
            std::env::set_var("NROS_BRIDGE_ENVT_DOMAIN", "42");
        }
        let mut nodes = vec![NodeCfg {
            name: "envt".into(),
            rmw: "zenoh".into(),
            locator: "tcp/127.0.0.1:7447".into(),
            domain_id: 0,
            namespace: String::new(),
            properties: vec![["connect".into(), "tcp/127.0.0.1:7500".into()]],
        }];
        apply_node_env_overrides(&mut nodes).unwrap();
        assert_eq!(nodes[0].locator, "tcp/10.0.0.9:7448");
        assert_eq!(nodes[0].domain_id, 42);
        // The locator replaces the domain file's wiring rather than losing
        // to its `connect`.
        assert!(nodes[0].properties.is_empty());
        unsafe {
            std::env::remove_var("NROS_BRIDGE_ENVT_LOCATOR");
            std::env::remove_var("NROS_BRIDGE_ENVT_DOMAIN");
        }
    }

    /// RFC-0140 D9 (phase-581 W13): a domain that is not a number refuses
    /// the start instead of being dropped in silence; an empty locator is
    /// unset, so the `[[domain]]`'s stands.
    #[test]
    fn a_malformed_bridge_domain_is_refused_and_an_empty_locator_is_unset() {
        unsafe {
            std::env::set_var("NROS_BRIDGE_ENVBAD_DOMAIN", "seven");
            std::env::set_var("NROS_BRIDGE_ENVBAD_LOCATOR", "");
        }
        let mut nodes = vec![NodeCfg {
            name: "envbad".into(),
            rmw: "zenoh".into(),
            locator: "tcp/127.0.0.1:7447".into(),
            domain_id: 3,
            namespace: String::new(),
            properties: Vec::new(),
        }];
        let e = apply_node_env_overrides(&mut nodes).unwrap_err();
        assert!(
            format!("{e}").contains("NROS_BRIDGE_ENVBAD_DOMAIN=seven is not a domain id"),
            "{e}"
        );
        assert_eq!(nodes[0].locator, "tcp/127.0.0.1:7447");
        assert_eq!(nodes[0].domain_id, 3);
        unsafe {
            std::env::remove_var("NROS_BRIDGE_ENVBAD_DOMAIN");
            std::env::remove_var("NROS_BRIDGE_ENVBAD_LOCATOR");
        }
    }

    #[test]
    fn stage_descriptor_errs_when_fields_present_without_ros_type() {
        let b = BridgeCfg {
            type_name: "std_msgs::msg::dds_::Int32_".into(),
            type_hash: String::new(),
            from: BridgeEndpointCfg {
                node: "s0".into(),
                topic: "/c".into(),
            },
            to: BridgeEndpointCfg {
                node: "s1".into(),
                topic: "/c".into(),
            },
            ros_type: String::new(),
            fields: vec![fc("data", "int32")],
        };
        assert!(stage_descriptor(&b).is_err());
    }
}
