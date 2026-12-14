//! Target facts in a SystemModel: which target a model's `measured:` facts
//! hold for, and the one reader of the fact nano-ros takes from them.
//!
//! The resolver folds a target's `measured:` section (its platform file,
//! `<stem>.system.<target>.yaml`) into the model's contracts, so a timer
//! path's `timer_jitter_ms` is that target's measured release jitter and
//! holds for that target only. Since rlm v0.3.42 the model names the target
//! (`meta.target`). A realizer building for another target reads its own
//! target's `measured:` instead (rlm register K20, model-boundary.md).
//!
//! nano-ros builds a model for another target in one place: a host census
//! model the host's own resolve refused is resolved again against the first
//! cross target's platform file (the census borrow, in `nros sync`).
//! [`refold_for_target`](crate::target_facts::refold_for_target) puts the host's own facts back before that model is
//! written, so every reader of [`timer_jitter_ms`](crate::target_facts::timer_jitter_ms) reads the facts of the
//! target the model is filed for.

use ros_launch_manifest_model::SystemModel;
use ros_launch_manifest_sched::EffectiveTrigger;
use ros_launch_manifest_types::measured::Measured;

/// The release jitter of timer path `path_ref` (`<node FQN>/<path>`), ms, as
/// the model states it for its target. `None` when the path is unknown, is
/// not a timer, or states no jitter. The `min_rate` tolerance
/// (`contract_monitors`) reads it here; `ftti_budget`'s release wait reads
/// the same field off the path it already holds.
pub fn timer_jitter_ms(model: &SystemModel, path_ref: &str) -> Option<f64> {
    let path = model.contracts.node_paths.get(path_ref)?;
    if !matches!(path.trigger, Some(EffectiveTrigger::Timer { .. })) {
        return None;
    }
    path.timer_jitter_ms
}

/// Re-fold a model resolved for another target onto `target` (register K20).
///
/// When `meta.target` names a target other than `target`, every timer path's
/// `timer_jitter_ms` is replaced by `target`'s own measured jitter
/// (`measured`, from its platform file), or cleared when `target` measured
/// none, and `meta.target` then names `target`. The `min_rate` gap rule reads
/// a cleared jitter as unverified; the FTTI release wait reads it as the
/// model field's "states none", as it reads any timer without one. Returns
/// whether anything
/// was re-folded; a model already for `target`, or one that names no target,
/// is left as it is.
pub fn refold_for_target(
    model: &mut SystemModel,
    target: &str,
    measured: Option<&Measured>,
) -> bool {
    if model.meta.target.as_deref().is_none_or(|t| t == target) {
        return false;
    }
    for (path_ref, path) in model.contracts.node_paths.iter_mut() {
        if !matches!(path.trigger, Some(EffectiveTrigger::Timer { .. })) {
            continue;
        }
        let (node, name) = path_ref.rsplit_once('/').unwrap_or(("", path_ref.as_str()));
        path.timer_jitter_ms = measured.and_then(|m| m.timer_jitter_ms(node, name));
    }
    model.meta.target = Some(target.to_string());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(target: Option<&str>) -> SystemModel {
        let meta_target = target.map_or(String::new(), |t| format!("  target: {t}\n"));
        let yaml = format!(
            "meta:\n  version: 1\n{meta_target}\
             structure:\n  scopes: {{}}\n  nodes: {{}}\n\
             contracts:\n  node_paths:\n    /ctrl/loop/tick:\n      input: []\n      \
             output: [/ctrl/loop/out]\n      trigger:\n        kind: timer\n        value:\n          \
             rate_hz: 10.0\n      timer_jitter_ms: 5.0\n    /ctrl/loop/on_in:\n      \
             input: [/ctrl/loop/in]\n      output: []\n      timer_jitter_ms: 7.0\n"
        );
        serde_yaml_ng::from_str(&yaml).expect("model")
    }

    fn measured(yaml: &str) -> Measured {
        serde_yaml_ng::from_str(yaml).expect("measured")
    }

    /// K20: the cross target's folded jitter is not the host's; the host's
    /// own measured jitter replaces it.
    #[test]
    fn a_model_for_another_target_takes_this_targets_measured_jitter() {
        let mut m = model(Some("zephyr"));
        let own = measured("timers: { loop/tick: { jitter: 2ms } }\n");
        assert!(refold_for_target(&mut m, "posix", Some(&own)));
        assert_eq!(timer_jitter_ms(&m, "/ctrl/loop/tick"), Some(2.0));
        assert_eq!(m.meta.target.as_deref(), Some("posix"));
        // Not a timer: left alone, and never read as a timer's jitter.
        assert_eq!(
            m.contracts.node_paths["/ctrl/loop/on_in"].timer_jitter_ms,
            Some(7.0)
        );
        assert_eq!(timer_jitter_ms(&m, "/ctrl/loop/on_in"), None);
    }

    /// K20: when this target measured nothing, the other target's jitter is
    /// cleared rather than kept, so the readers report it unknown.
    #[test]
    fn this_target_measuring_nothing_clears_the_other_targets_jitter() {
        let mut m = model(Some("zephyr"));
        assert!(refold_for_target(&mut m, "posix", None));
        assert_eq!(timer_jitter_ms(&m, "/ctrl/loop/tick"), None);
        let mut m = model(Some("zephyr"));
        assert!(refold_for_target(
            &mut m,
            "posix",
            Some(&measured("timers: {}\n"))
        ));
        assert_eq!(timer_jitter_ms(&m, "/ctrl/loop/tick"), None);
    }

    /// A model already for this target, or one naming none, is unchanged.
    #[test]
    fn a_model_for_this_target_is_left_alone() {
        for t in [Some("posix"), None] {
            let mut m = model(t);
            assert!(!refold_for_target(&mut m, "posix", None), "{t:?}");
            assert_eq!(timer_jitter_ms(&m, "/ctrl/loop/tick"), Some(5.0), "{t:?}");
        }
    }
}
