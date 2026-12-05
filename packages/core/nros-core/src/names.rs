//! ROS 2 name expansion: a source-level name to its fully-qualified form.
//!
//! The one spelling of ROS name expansion, shared by the runtime and the build
//! tooling. `nros_node::names` re-exports everything here, beside the remap
//! resolution that builds on it.

// Issue 2927 -- moved here from `nros-node::names`, which the build tooling
// cannot depend on (a heavy, build-script crate); the tooling needs the same
// expansion to join a probe's WRITTEN endpoint name with the RESOLVED name a
// contract states. No runtime caller changed.

/// Maximum bytes in a fully-qualified resolved entity name. Matches
/// `nros::node_metadata::METADATA_STRING_CAPACITY` (the source-name bound
/// entering the resolution seam).
pub const MAX_RESOLVED_NAME_LEN: usize = 128;

/// Owned storage for a resolved (fully-qualified) entity name.
pub type ResolvedName = heapless::String<MAX_RESOLVED_NAME_LEN>;

/// A node's fully-qualified name, joined from its two halves.
///
/// `/robot` + `talker` -> `/robot/talker`; the root namespace collapses, so
/// `/` + `talker` is `/talker` and never `//talker`. The namespace may be given
/// with or without a leading `/`, and empty means root — the same input rules
/// [`expand_name`] already accepts, because this IS `expand_name`'s private-name
/// branch under the name people look for.
///
/// # Why a named function for one call
///
/// The join is three lines and the tree already contained THREE of them —
/// `Node::fully_qualified_name`, the inline build in
/// `Executor::register_parameter_services`, and this branch — which is the
/// "one shared helper, never a second spelling" rule pointing at itself. It is
/// also not discoverable: nothing says that `expand_name("~", …)` is how you
/// ask for a node's own name, so the fourth caller writes a fourth copy and
/// gets the root case wrong. `//talker` is the failure this exists to stop.
///
/// The counterpart in ROS 2 is `rcl_node_get_fully_qualified_name` /
/// `rclcpp::Node::get_fully_qualified_name`, but both answer only for the
/// CALLER'S OWN node. Neither project has this one — the join for a node you
/// DISCOVERED — because their graph APIs hand back two parallel arrays and
/// leave correlating them to you. Ours delivers both halves in one visitor
/// call, so the join is the only step left.
#[allow(clippy::result_unit_err)] // as `expand_name`, which this is — no_std, no Error type
pub fn fully_qualified_name(node_name: &str, namespace: &str) -> Result<ResolvedName, ()> {
    expand_name("~", node_name, namespace)
}

/// Expand a source-level ROS name to its fully-qualified form (ROS 2 name
/// expansion rules):
///
/// - `/absolute/name` → unchanged.
/// - `~` / `~/rest` (private) → `/<ns>/<node>` / `/<ns>/<node>/rest`
///   (`ns == "/"` collapses: `/<node>/rest`).
/// - `relative/name` → `/<ns>/relative/name` (`ns == "/"` collapses:
///   `/relative/name`).
///
/// `namespace` may be given with or without a leading `/`; empty means root.
/// Errors on: empty `source`, a private name with an empty `node_name`, or a
/// result exceeding [`MAX_RESOLVED_NAME_LEN`].
#[allow(clippy::result_unit_err)] // matches the RuntimeCtx seam precedent — no_std, no Error type
pub fn expand_name(source: &str, node_name: &str, namespace: &str) -> Result<ResolvedName, ()> {
    if source.is_empty() {
        return Err(());
    }
    let mut out = ResolvedName::new();
    if source.starts_with('/') {
        out.push_str(source)?;
        return Ok(out);
    }
    push_namespace(&mut out, namespace)?;
    if let Some(rest) = source.strip_prefix('~') {
        if node_name.is_empty() {
            return Err(());
        }
        out.push('/')?;
        out.push_str(node_name)?;
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        if !rest.is_empty() {
            out.push('/')?;
            out.push_str(rest)?;
        }
    } else {
        out.push('/')?;
        out.push_str(source)?;
    }
    Ok(out)
}

/// Append a normalized namespace: leading `/` guaranteed, trailing `/`
/// stripped, root (`""` / `"/"`) appends nothing (the caller's `/` before the
/// next segment is the only separator — the "ns=/ collapse").
fn push_namespace(out: &mut ResolvedName, namespace: &str) -> Result<(), ()> {
    let ns = namespace.trim_end_matches('/');
    if ns.is_empty() {
        return Ok(());
    }
    if !ns.starts_with('/') {
        out.push('/')?;
    }
    out.push_str(ns)
}
