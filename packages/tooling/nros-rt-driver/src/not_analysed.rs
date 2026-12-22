//! What a road does when it declines the derivation: an image whose
//! priorities are all written by hand is analysed as written, and one with no
//! callback group says, coded, when its contract states timing that nothing
//! then analyses.

// GitHub #7058 -- the build said only "derived schedule: declined", so a
// contract author could believe the image was checked.

use nros_orchestration_ir::{entry_groups::Declined, ros_launch_manifest_model::SystemModel};

use crate::{Compilation, Diag, Diagnostic, Inputs, Options, Report, SAFETY_DENY, Target, render};

/// What [`declined`] did for the road.
#[derive(Debug)]
pub struct DeclineReport {
    /// What the road prints, and the error that stops it.
    pub report: Report,
    /// The analysis of the authored priorities, for the road to write out as
    /// it writes a derived schedule's levels. `None` when nothing was
    /// analysed. Its schedule allocates nothing, and the road applies none of
    /// it: the authored table is the image's.
    pub analysed: Option<Compilation>,
}

/// What `road` does after it declined the derivation for `why`.
///
/// Every sched task authored: [`compile`](crate::compile) runs over the
/// authored levels and reports its verdicts and gaps in the derivation's own
/// coded stream. It moves no level: an authored placement is a pin, and with
/// every group pinned there is nothing to allocate. No callback group:
/// nothing is analysed, and the `rt-not-analysed` warning (NROS-0052) says so
/// when the contract states timing.
///
/// # Panics
///
/// When the analysis of an all-authored image allocates a sched task or a
/// placement. That is a bug in the derivation, and building on it would put
/// a number nobody wrote on the image.
#[must_use]
pub fn declined(
    road: &str,
    inputs: &Inputs<'_>,
    target: &Target<'_>,
    why: &Declined,
    opts: &Options,
) -> DeclineReport {
    match why {
        Declined::NoCallbackGroups => DeclineReport {
            report: not_analysed(road, inputs.model, opts),
            analysed: None,
        },
        Declined::PlacementAuthored { target_rtos } => {
            let c = crate::compile(inputs, target, opts);
            assert!(
                c.schedule.sched_tasks.is_empty() && c.schedule.placements.is_empty(),
                "the analysis of an image authored for `{target_rtos}` allocated {:?} {:?}",
                c.schedule.sched_tasks.keys().collect::<Vec<_>>(),
                c.schedule.placements.keys().collect::<Vec<_>>(),
            );
            let mut report = c.report(road);
            report.lines.insert(
                0,
                format!(
                    "{road}: the authored priorities for `{target_rtos}` are analysed as \
                     written; no level is moved"
                ),
            );
            DeclineReport {
                report,
                analysed: Some(c),
            }
        }
    }
}

/// What the contract states that a response-time analysis would check: each
/// node path with a latency, jitter or supervision term, each event chain and
/// each hazard.
fn timing_stated(model: &SystemModel) -> Vec<String> {
    let c = &model.contracts;
    let paths = c.node_paths.iter().filter(|(_, p)| {
        p.max_latency_ms.is_some()
            || p.min_latency_ms.is_some()
            || p.max_jitter_ms.is_some()
            || p.supervise.is_some()
    });
    paths
        .map(|(k, _)| k.clone())
        .chain(c.event_chains.keys().cloned())
        .chain(c.hazards.keys().cloned())
        .collect()
}

/// What `road` prints when it declined the derivation because no node
/// declares a callback group: the `rt-not-analysed` warning when the contract
/// states timing, nothing when it states none (there was nothing to analyse).
/// Its level is the lint's, as the image's `[lints]` table sets it; the
/// safety profile leaves it at `warn`.
fn not_analysed(road: &str, model: &SystemModel, opts: &Options) -> Report {
    let stated = timing_stated(model);
    let Some(first) = stated.first() else {
        return Report::default();
    };
    let cause = "no node declares a callback group, so every callback runs on the default \
                 sched task and nothing ranks them";
    let more = match stated.len() {
        1 => String::new(),
        n => format!(" and {} more", n - 1),
    };
    let table: Vec<(&str, nros_diagnostic_codes::Level)> =
        opts.lints.iter().map(|(n, l)| (n.as_str(), *l)).collect();
    let safety = !nros_orchestration_ir::derive::supervised_nodes(model).is_empty();
    let deny: &[&str] = if safety { SAFETY_DENY } else { &[] };
    let diag = Diag::RtNotAnalysed;
    let d = Diagnostic {
        diag,
        level: nros_diagnostic_codes::level(diag.entry(), &table, deny),
        subject: "<system>".into(),
        message: format!(
            "the contract states timing ({first}{more}) and no response time was analysed: \
             {cause}"
        ),
        help: None,
    };
    let mut all = vec![d];
    all.extend(hazards_unsupervised(model, opts));
    render(road, safety, &all)
}

// GitHub #7445, user ruling 2026-12-22.
/// One `rt-hazard-unsupervised` warning per hazard the contract declares at
/// an ASIL, when no node path is supervised: nothing enforces a deadline at
/// run time. Nothing on an image that supervises a path.
pub(crate) fn hazards_unsupervised(model: &SystemModel, opts: &Options) -> Vec<Diagnostic> {
    if !nros_orchestration_ir::derive::supervised_nodes(model).is_empty() {
        return Vec::new();
    }
    let table: Vec<(&str, nros_diagnostic_codes::Level)> =
        opts.lints.iter().map(|(n, l)| (n.as_str(), *l)).collect();
    let diag = Diag::RtHazardUnsupervised;
    model
        .contracts
        .hazards
        .iter()
        .filter_map(|(name, h)| {
            let integrity = h.integrity.as_deref()?;
            let asil = integrity.to_ascii_uppercase();
            (asil.starts_with("ASIL") && !asil.ends_with("QM")).then(|| Diagnostic {
                diag,
                level: nros_diagnostic_codes::level(diag.entry(), &table, &[]),
                subject: name.clone(),
                message: format!(
                    "hazard `{name}` is {integrity} and no node path is supervised \
                     (`supervise:`), so no run-time deadline enforcement backs it"
                ),
                help: None,
            })
        })
        .collect()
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

    fn opts(lints: &[(&str, Level)]) -> Options {
        Options {
            lints: lints.iter().map(|(n, l)| (n.to_string(), *l)).collect(),
            ..Default::default()
        }
    }

    /// A stated latency that nothing analysed is one coded warning naming
    /// the path and the reason; it never stops a build by itself.
    #[test]
    fn stated_timing_that_nothing_analysed_is_a_coded_warning() {
        let r = not_analysed("road", &model(LATENCY), &opts(&[]));
        assert_eq!(r.lines.len(), 1, "{r:?}");
        let line = &r.lines[0];
        for part in [
            "road: warning[NROS-0052]",
            "/n/tick",
            "rt-not-analysed",
            "no node declares a callback group",
        ] {
            assert!(line.contains(part), "no {part:?} in {line}");
        }
        assert!(r.error.is_none(), "{r:?}");
    }

    /// A safety image stops (user ruling 2026-12-22): the safety profile
    /// raises the lint to `deny`, and only the image's own `[lints]` row
    /// accepting it lets the build go on.
    #[test]
    fn a_safety_image_whose_timing_nothing_analysed_stops() {
        let supervised = format!(
            "{LATENCY}      supervise:\n        route_deadline_ms: 20.0\n        reaction: /n/stop\n        mechanism: executor\n"
        );
        let m = model(&supervised);
        assert!(!nros_orchestration_ir::derive::supervised_nodes(&m).is_empty());
        let r = not_analysed("r", &m, &opts(&[]));
        let e = r.error.expect("a safety image stops");
        assert!(e.contains("NROS-0052"), "{e}");
        let accepted = not_analysed("r", &m, &opts(&[("rt-not-analysed", Level::Warn)]));
        assert!(accepted.error.is_none(), "{accepted:?}");
        let plain = not_analysed("r", &model(LATENCY), &opts(&[]));
        assert!(
            plain.error.is_none(),
            "an image that supervises nothing: {plain:?}"
        );
    }

    /// `model(path)` with one hazard at `integrity`.
    fn with_hazard(path: &str, integrity: &str) -> SystemModel {
        let mut m = model(path);
        m.contracts.hazards.insert(
            "brake_loss".into(),
            serde_json::from_value(serde_json::json!({ "integrity": integrity }))
                .expect("a hazard"),
        );
        m
    }

    /// An ASIL hazard on an image that supervises no path is one warning
    /// naming the hazard; a QM hazard, or a supervised image, says nothing.
    #[test]
    fn an_asil_hazard_with_no_supervised_path_is_a_warning_naming_it() {
        let o = opts(&[]);
        let found = hazards_unsupervised(&with_hazard(LATENCY, "ASIL_D"), &o);
        assert_eq!(found.len(), 1, "{found:?}");
        let d = &found[0];
        assert_eq!(d.diag, Diag::RtHazardUnsupervised);
        assert_eq!(d.level, Level::Warn);
        for part in ["brake_loss", "ASIL_D", "no run-time deadline enforcement"] {
            assert!(d.message.contains(part), "no {part:?} in {}", d.message);
        }
        assert_eq!(hazards_unsupervised(&with_hazard(LATENCY, "QM"), &o), []);
        let supervised = format!(
            "{LATENCY}      supervise:\n        route_deadline_ms: 20.0\n        reaction: /n/stop\n        mechanism: executor\n"
        );
        assert_eq!(
            hazards_unsupervised(&with_hazard(&supervised, "ASIL_D"), &o),
            []
        );
        let allowed = opts(&[("rt-hazard-unsupervised", Level::Allow)]);
        let quiet = hazards_unsupervised(&with_hazard(LATENCY, "ASIL_B"), &allowed);
        assert!(quiet.iter().all(|d| d.level == Level::Allow), "{quiet:?}");
    }

    /// A trigger's rate alone is no timing to analyse, and a contract with no
    /// timing at all says nothing.
    #[test]
    fn a_rate_alone_or_no_timing_says_nothing() {
        assert_eq!(
            not_analysed("r", &model(RATE), &opts(&[])),
            Report::default()
        );
        assert_eq!(not_analysed("r", &model(""), &opts(&[])), Report::default());
    }

    /// The image's `[lints]` row sets the level: `allow` prints nothing,
    /// `deny` stops the build with the code.
    #[test]
    fn the_lints_table_sets_its_level() {
        let m = model(LATENCY);
        let allowed = not_analysed("r", &m, &opts(&[("rt-not-analysed", Level::Allow)]));
        assert_eq!(allowed, Report::default());
        let denied = not_analysed("r", &m, &opts(&[("rt-not-analysed", Level::Deny)]));
        let e = denied.error.expect("deny stops the build");
        assert!(e.contains("NROS-0052"), "{e}");
    }
}
