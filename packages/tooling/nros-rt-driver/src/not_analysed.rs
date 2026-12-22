//! A road that does not run [`crate::compile`] says so, coded, when the
//! contract states timing that nothing then analyses.

// GitHub #7058 -- the build said only "derived schedule: declined", so a
// contract author could believe the image was checked.

use nros_orchestration_ir::{entry_groups::Declined, ros_launch_manifest_model::SystemModel};

use crate::{Diag, Diagnostic, Options, Report, render};

/// What the contract states that a response-time analysis would check: each
/// node path with a latency, jitter or supervision term, each event chain and
/// each hazard. A path that states only its trigger's rate counts when the
/// placement is authored: its priorities were chosen for it by hand.
fn timing_stated(model: &SystemModel, why: &Declined) -> Vec<String> {
    let c = &model.contracts;
    let authored = matches!(why, Declined::PlacementAuthored { .. });
    let paths = c.node_paths.iter().filter(|(_, p)| {
        p.max_latency_ms.is_some()
            || p.min_latency_ms.is_some()
            || p.max_jitter_ms.is_some()
            || p.supervise.is_some()
            || (authored && p.trigger.is_some())
    });
    paths
        .map(|(k, _)| k.clone())
        .chain(c.event_chains.keys().cloned())
        .chain(c.hazards.keys().cloned())
        .collect()
}

/// What `road` prints when it declined the derivation for `why`: the
/// `rt-not-analysed` warning when the contract states timing, nothing when
/// it states none (there was nothing to analyse). Its level is the lint's,
/// as the image's `[lints]` table sets it; the safety profile leaves it at
/// `warn`.
#[must_use]
pub fn not_analysed(road: &str, model: &SystemModel, why: &Declined, opts: &Options) -> Report {
    let stated = timing_stated(model, why);
    let Some(first) = stated.first() else {
        return Report::default();
    };
    let cause = match why {
        Declined::NoCallbackGroups => {
            "no node declares a callback group, so every callback runs on the default sched \
             task and nothing ranks them"
                .to_string()
        }
        Declined::PlacementAuthored { target_rtos } => format!(
            "every callback group's sched task has its priority written by hand for \
             `{target_rtos}` (`[tasks.*.{target_rtos}]`), and authored priorities are not \
             analysed yet"
        ),
    };
    let more = match stated.len() {
        1 => String::new(),
        n => format!(" and {} more", n - 1),
    };
    let table: Vec<(&str, nros_diagnostic_codes::Level)> =
        opts.lints.iter().map(|(n, l)| (n.as_str(), *l)).collect();
    let diag = Diag::RtNotAnalysed;
    let d = Diagnostic {
        diag,
        level: nros_diagnostic_codes::level(diag.entry(), &table, &[]),
        subject: "<system>".into(),
        message: format!(
            "the contract states timing ({first}{more}) and no response time was analysed: \
             {cause}"
        ),
        help: None,
    };
    let safety = !nros_orchestration_ir::derive::supervised_nodes(model).is_empty();
    render(road, safety, &[d])
}

#[cfg(test)]
mod tests {
    use super::*;
    use nros_diagnostic_codes::Level;

    /// One node `/n` whose path `tick` states `path`.
    fn model(path: &str) -> SystemModel {
        SystemModel::from_yaml_str(&format!(
            "meta:\n  version: 1\nstructure:\n  scopes:\n    d.launch.xml:\n      file: \
             d.launch.xml\n  nodes:\n    /n:\n      scope: d.launch.xml\n      pkg: p\n      \
             exec: n\n      node_name: n\n      namespace: /\ncontracts:\n  node_paths:\n    \
             /n/tick:\n      output: []\n{path}"
        ))
        .expect("the fixture parses")
    }

    const LATENCY: &str = "      max_latency_ms: 20.0\n";
    const RATE: &str = "      trigger: { kind: timer, value: { rate_hz: 100.0 } }\n";

    fn authored() -> Declined {
        Declined::PlacementAuthored {
            target_rtos: "freertos".into(),
        }
    }

    fn opts(lints: &[(&str, Level)]) -> Options {
        Options {
            lints: lints.iter().map(|(n, l)| (n.to_string(), *l)).collect(),
            ..Default::default()
        }
    }

    /// A stated latency that nothing analysed is one coded warning, for
    /// either reason, naming the path and the reason; it never stops a build
    /// by itself.
    #[test]
    fn stated_timing_that_nothing_analysed_is_a_coded_warning() {
        for why in [Declined::NoCallbackGroups, authored()] {
            let r = not_analysed("road", &model(LATENCY), &why, &opts(&[]));
            assert_eq!(r.lines.len(), 1, "{r:?}");
            let line = &r.lines[0];
            for part in ["road: warning[NROS-0052]", "/n/tick", "rt-not-analysed"] {
                assert!(line.contains(part), "no {part:?} in {line}");
            }
            assert!(r.error.is_none(), "{r:?}");
        }
        let authored_line = &not_analysed("r", &model(LATENCY), &authored(), &opts(&[])).lines[0];
        assert!(
            authored_line.contains("written by hand for `freertos`"),
            "{authored_line}"
        );
    }

    /// A safety image is warned too: the profile does not raise this lint.
    #[test]
    fn a_safety_image_is_warned_not_stopped() {
        let supervised = format!(
            "{LATENCY}      supervise:\n        route_deadline_ms: 20.0\n        reaction: /n/stop\n        mechanism: executor\n"
        );
        let m = model(&supervised);
        assert!(!nros_orchestration_ir::derive::supervised_nodes(&m).is_empty());
        let r = not_analysed("r", &m, &Declined::NoCallbackGroups, &opts(&[]));
        assert_eq!(r.lines.len(), 1, "{r:?}");
        assert!(r.error.is_none(), "{r:?}");
    }

    /// A trigger's rate is a reason to analyse only when the priorities were
    /// written by hand; a contract with no timing at all says nothing.
    #[test]
    fn a_rate_alone_counts_only_for_authored_priorities() {
        let none = not_analysed("r", &model(RATE), &Declined::NoCallbackGroups, &opts(&[]));
        assert_eq!(none, Report::default());
        let some = not_analysed("r", &model(RATE), &authored(), &opts(&[]));
        assert_eq!(some.lines.len(), 1, "{some:?}");
        assert_eq!(
            not_analysed("r", &model(""), &authored(), &opts(&[])),
            Report::default()
        );
    }

    /// The image's `[lints]` row sets the level: `allow` prints nothing,
    /// `deny` stops the build with the code.
    #[test]
    fn the_lints_table_sets_its_level() {
        let m = model(LATENCY);
        let why = Declined::NoCallbackGroups;
        let allowed = not_analysed("r", &m, &why, &opts(&[("rt-not-analysed", Level::Allow)]));
        assert_eq!(allowed, Report::default());
        let denied = not_analysed("r", &m, &why, &opts(&[("rt-not-analysed", Level::Deny)]));
        let e = denied.error.expect("deny stops the build");
        assert!(e.contains("NROS-0052"), "{e}");
    }
}
