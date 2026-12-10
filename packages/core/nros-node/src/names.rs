//! ROS 2 name expansion + launch remap resolution.
//!
//! The ONE resolution seam both entry-codegen twins funnel through: the Rust
//! `ExecutorSink` (nros `node_runtime`) and the C-ABI registration paths
//! (nros-c / nros-cpp via the executor-side remap table) call these functions
//! so the two languages can never drift on name semantics.
//!
//! Scope: **basic name remapping only** — a rule matches when its expanded
//! `from` equals the expanded source name (exact FQN comparison, no
//! wildcards, no node-name prefixes). First matching rule wins.
//!
//! ## Two stores, one seam
//!
//! The rules themselves are held in two different places, and this module is
//! the only thing both reach: the C and C++ roads store
//! `executor::spin::RemapRule` in the executor's fixed table (filled by
//! `Executor::declare_remap`, which the generated entry calls before the
//! component configure), while the Rust road stores a bare
//! `&[(&str, &str)]` on `nros_platform::RuntimeCtx` that `nros::main!` bakes
//! per component and `ExecutorSink` threads to `create_entity`. Neither road
//! reads the other's store. So anything about PRECEDENCE has to live here to
//! be true of both — see [`resolve_name_layered`].

// Issue 2927 -- name expansion lives in `nros-core` (the build tooling joins
// a probe's written names with it too); re-exported so every caller here is
// unchanged. The remap resolution moved with it, for the same reason:
// the build-time endpoint join resolves a probe row per node instance by the
// runtime's own rule.
pub use nros_core::names::{
    MAX_RESOLVED_NAME_LEN, ResolvedName, expand_name, fully_qualified_name, remap_layered,
    resolve_name, resolve_name_layered,
};

/// Stage the name an endpoint was WRITTEN as while a registration creates it
/// under its resolved name, so a recording backend behind the RMW vtable files
/// the code's own spelling. Held across the call that creates the endpoint;
/// see `nros_rmw_cffi::written_name`. A no-op without the cffi runtime.
#[cfg(feature = "rmw-cffi")]
pub use nros_rmw_cffi::WrittenNameScope;

/// See the `rmw-cffi` form: without the cffi runtime there is no vtable for a
/// spelling to cross, so staging does nothing.
#[cfg(not(feature = "rmw-cffi"))]
#[must_use = "the written name is staged only while the scope is alive"]
pub struct WrittenNameScope;

#[cfg(not(feature = "rmw-cffi"))]
impl WrittenNameScope {
    /// Stages nothing.
    pub fn enter(_written: &str, _resolved: &str) -> Self {
        Self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_passes_through() {
        assert_eq!(
            expand_name("/scan", "lidar", "/sensing").unwrap().as_str(),
            "/scan"
        );
    }

    #[test]
    fn relative_expands_against_namespace() {
        assert_eq!(
            expand_name("scan", "lidar", "/sensing").unwrap().as_str(),
            "/sensing/scan"
        );
        // Namespace without a leading slash normalizes.
        assert_eq!(
            expand_name("scan", "lidar", "sensing").unwrap().as_str(),
            "/sensing/scan"
        );
    }

    #[test]
    fn relative_root_namespace_collapses() {
        assert_eq!(expand_name("scan", "lidar", "/").unwrap().as_str(), "/scan");
        assert_eq!(expand_name("scan", "lidar", "").unwrap().as_str(), "/scan");
    }

    #[test]
    fn private_expands_against_node_fqn() {
        assert_eq!(
            expand_name("~/input/points", "filter", "/sensing")
                .unwrap()
                .as_str(),
            "/sensing/filter/input/points"
        );
        // ns=/ collapse.
        assert_eq!(
            expand_name("~/status", "filter", "/").unwrap().as_str(),
            "/filter/status"
        );
        // Bare `~` names the node itself.
        assert_eq!(
            expand_name("~", "filter", "/sensing").unwrap().as_str(),
            "/sensing/filter"
        );
    }

    #[test]
    fn private_without_node_name_errors() {
        assert!(expand_name("~/x", "", "/").is_err());
    }

    #[test]
    fn empty_source_errors() {
        assert!(expand_name("", "n", "/").is_err());
    }

    #[test]
    fn oversized_result_errors() {
        let long = "x".repeat(MAX_RESOLVED_NAME_LEN);
        assert!(expand_name(&long, "n", "/ns").is_err());
    }

    #[test]
    fn remap_matches_on_expanded_fqn() {
        // `from` written relative, source written private — both expand to the
        // same FQN, so the rule fires; `to` expands as well.
        let remaps = [("filter/input/points", "/sensing/points_raw")];
        let r = resolve_name("~/input/points", "filter", "/", remaps).unwrap();
        assert_eq!(r.as_str(), "/sensing/points_raw");
    }

    #[test]
    fn first_matching_rule_wins() {
        let remaps = [("/a", "/first"), ("/a", "/second")];
        assert_eq!(
            resolve_name("/a", "n", "/", remaps).unwrap().as_str(),
            "/first"
        );
    }

    // ---------------------------------------------------------------------
    // The precedence between remap CHANNELS (`resolve_name_layered`).
    //
    // `first_matching_rule_wins` above is precedence WITHIN one channel, and
    // it is iterator order. These three pin the other axis: a fallback rule
    // can never outrank an authoritative one, and declaration order cannot
    // change that.
    // ---------------------------------------------------------------------

    #[test]
    fn authoritative_rule_wins_over_a_fallback_for_the_same_name() {
        // The mutation this refuses: concatenating the two channels into one
        // flat iterator. Written that way the fallback rule is FIRST, so
        // `first_matching_rule_wins` would hand it the name.
        let launch = [("/a", "/from_launch")];
        let argv = [("/a", "/from_argv")];
        assert_eq!(
            resolve_name_layered("/a", "n", "/", launch, argv)
                .unwrap()
                .as_str(),
            "/from_launch"
        );
        // Same assertion with the flat concatenation spelled out, so the test
        // says what it is protecting against rather than only what it wants.
        assert_eq!(
            resolve_name("/a", "n", "/", argv.into_iter().chain(launch))
                .unwrap()
                .as_str(),
            "/from_argv"
        );
    }

    #[test]
    fn fallback_applies_where_the_authoritative_sched_task_has_no_rule() {
        let launch = [("/b", "/from_launch")];
        let argv = [("/a", "/from_argv")];
        assert_eq!(
            resolve_name_layered("/a", "n", "/", launch, argv)
                .unwrap()
                .as_str(),
            "/from_argv"
        );
    }

    #[test]
    fn resolve_name_is_the_all_authoritative_case() {
        let remaps = [("/a", "/one")];
        assert_eq!(
            resolve_name("/a", "n", "/", remaps).unwrap().as_str(),
            resolve_name_layered("/a", "n", "/", remaps, core::iter::empty::<(&str, &str)>())
                .unwrap()
                .as_str(),
        );
    }

    #[test]
    fn no_match_returns_expansion() {
        let remaps = [("/other", "/elsewhere")];
        assert_eq!(
            resolve_name("chatter", "n", "/ns", remaps)
                .unwrap()
                .as_str(),
            "/ns/chatter"
        );
    }

    #[test]
    fn relative_to_expands_against_namespace() {
        let remaps = [("chatter", "chatter_remapped")];
        assert_eq!(
            resolve_name("chatter", "n", "/ns", remaps)
                .unwrap()
                .as_str(),
            "/ns/chatter_remapped"
        );
    }
}
