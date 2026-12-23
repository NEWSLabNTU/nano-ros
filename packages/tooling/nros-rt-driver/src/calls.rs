//! The call checks every road makes once it knows the image's levels (RFC-0108
//! D8.3, RFC-0151 D6).
//!
//! A blocking call whose server cannot run before the client, an async client
//! with no timeout, and a call the rule cannot judge. Here too, since it is
//! levelled by the same `[lints]` table and safety profile: a fault reaction
//! whose hop is not bounded (`rt-profile-reaction`, the analysable profile). The levels they judge are
//! the sched task table the road bakes, which exists only once the road has
//! applied the derived or the authored schedule, so the road builds the
//! [`ImageLevels`] and calls [`check_calls`] with them; it prints the result
//! through the same [`crate::Report`] as [`crate::compile`]'s.

// GitHub #6326 -- RFC-0151 M1: no uncoded refusal reaches a user.

use nros_orchestration_ir::{
    blocking_calls::{self, ImageLevels},
    fault_reaction,
    ros_launch_manifest_model::SystemModel,
};

use crate::{Checked, Diag, Diagnostic, Options, SAFETY_DENY};

/// Run the call checks on `model` over `levels`. The image's `[lints]` table
/// (`opts`) levels the two lints, after the safety profile on an image that
/// supervises a deadline; the blocking-call refusal is a hard error no table
/// lowers.
#[must_use]
pub fn check_calls(model: &SystemModel, levels: &ImageLevels, opts: &Options) -> Checked {
    let safety = !nros_orchestration_ir::derive::supervised_nodes(model).is_empty();
    let deny: &[&str] = if safety { SAFETY_DENY } else { &[] };
    let table: Vec<(&str, crate::Level)> =
        opts.lints.iter().map(|(n, l)| (n.as_str(), *l)).collect();
    let coded = |diag: Diag, subject: &str, message: String| Diagnostic {
        diag,
        level: nros_diagnostic_codes::level(diag.entry(), &table, deny),
        subject: subject.to_string(),
        message,
        help: None,
    };
    let (refused, reports) = match blocking_calls::check_model(model, levels) {
        Ok(reports) => (Vec::new(), reports),
        Err(e) => (e.refused, Vec::new()),
    };
    let mut diagnostics: Vec<Diagnostic> = refused
        .iter()
        .map(|f| coded(Diag::RtCallUnanswerable, &f.client, f.render()))
        .collect();
    diagnostics.extend(
        reports
            .iter()
            .map(|f| coded(Diag::RtCallUnjudged, &f.client, f.render())),
    );
    diagnostics.extend(
        blocking_calls::unbounded_calls(model, levels)
            .iter()
            .map(|f| coded(Diag::RtCallUnbounded, &f.client, f.render())),
    );
    // GitHub #7291 -- a reaction whose hop is unknown and whose floor fits
    // `within`: nothing shows it holds (rlm owner's ruling on #7295). A floor
    // over `within` is a refusal of `check_contract`'s, not this.
    diagnostics.extend(
        fault_reaction::reaction_hops(model)
            .iter()
            .filter(|h| h.within_ms.is_some() && !h.exceeds_within())
            .filter_map(|h| {
                let why = h.unknown()?;
                Some(coded(
                    Diag::RtProfileReaction,
                    &h.endpoint,
                    format!("{h}; {why}"),
                ))
            }),
    );
    Checked {
        safety,
        diagnostics,
    }
}

/// The image's level for `e2e-plain-subscription` (NROS-0067), lowered to
/// what a generated companion table states per row: the image's `[lints]` row
/// first, then the safety profile (deny on an image that supervises a
/// deadline), then the lint's default (warn). The road applies it to every row
/// no subscriber requires ([`nros_orchestration_ir::e2e_companion::apply_plain_level`]).
// GitHub #7556 follow-up (manager ruling 2026-12-23).
#[must_use]
pub fn plain_subscription_level(
    model: &SystemModel,
    opts: &Options,
) -> nros_orchestration_ir::e2e_companion::PlainLevel {
    let safety = !nros_orchestration_ir::derive::supervised_nodes(model).is_empty();
    plain_subscription_level_for(safety, opts)
}

/// [`plain_subscription_level`] for a road that already knows whether the
/// image is a safety image (it supervises a deadline).
#[must_use]
pub fn plain_subscription_level_for(
    safety: bool,
    opts: &Options,
) -> nros_orchestration_ir::e2e_companion::PlainLevel {
    use nros_orchestration_ir::e2e_companion::PlainLevel;
    let deny: &[&str] = if safety { SAFETY_DENY } else { &[] };
    let table: Vec<(&str, crate::Level)> =
        opts.lints.iter().map(|(n, l)| (n.as_str(), *l)).collect();
    match nros_diagnostic_codes::level(Diag::E2ePlainSubscription.entry(), &table, deny) {
        crate::Level::Allow => PlainLevel::Allow,
        crate::Level::Warn => PlainLevel::Warn,
        crate::Level::Deny | crate::Level::Forbid => PlainLevel::Deny,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Level;

    /// GitHub #7556 follow-up -- a plain image warns, a safety image denies,
    /// and the image's own `[lints]` row wins over both.
    #[test]
    fn a_plain_subscription_is_warned_on_a_plain_image_and_denied_on_a_safety_one() {
        use nros_orchestration_ir::e2e_companion::PlainLevel;
        let none = Options::default();
        assert_eq!(
            plain_subscription_level(&model("", false), &none),
            PlainLevel::Warn
        );
        assert_eq!(
            plain_subscription_level(&model("", true), &none),
            PlainLevel::Deny
        );
        assert_eq!(
            plain_subscription_level(
                &model("", true),
                &lints("e2e-plain-subscription", Level::Warn)
            ),
            PlainLevel::Warn
        );
        assert_eq!(
            plain_subscription_level(
                &model("", false),
                &lints("e2e-plain-subscription", Level::Allow)
            ),
            PlainLevel::Allow
        );
    }

    /// `/c` calls `/add`, served by `/srv`, with the client contract
    /// `client`; `supervised` adds a `supervise:` path on `/c`.
    fn model(client: &str, supervised: bool) -> SystemModel {
        let supervise = if supervised {
            "      supervise:\n        route_deadline_ms: 30.0\n        reaction: /c/beat\n        \
             mechanism: timer\n"
        } else {
            ""
        };
        SystemModel::from_yaml_str(&format!(
            "meta:\n  version: 1\nstructure:\n  scopes:\n    /: {{}}\n  nodes:\n    /c:\n      \
             scope: /\n      pkg: p\n      exec: c\n    /srv:\n      scope: /\n      pkg: p\n      \
             exec: srv\n  services:\n    /add:\n      type: x/srv/Add\n      server: [/srv/add]\n      \
             client: [/c/add]\nexecution: {{}}\ncontracts:\n  node_paths:\n    /c/beat:\n      \
             output: [/c/add]\n{supervise}  cli_endpoints:\n    /c/add:\n{client}"
        ))
        .expect("the fixture parses")
    }

    /// Both nodes on one level.
    fn one_level() -> ImageLevels {
        ImageLevels::one_level(["c", "srv"])
    }

    fn codes(c: &Checked) -> Vec<(Diag, Level)> {
        c.diagnostics.iter().map(|d| (d.diag, d.level)).collect()
    }

    fn lints(row: &str, level: Level) -> Options {
        Options {
            lints: vec![(row.to_string(), level)],
            ..Options::default()
        }
    }

    /// A blocking call to the client's own level is a hard error, coded, on a
    /// plain image too; the road's report stops on it naming the client.
    #[test]
    fn a_blocking_call_to_the_clients_own_level_is_a_hard_error() {
        let c = check_calls(
            &model("      call: blocking\n", false),
            &one_level(),
            &Options::default(),
        );
        assert_eq!(codes(&c), [(Diag::RtCallUnanswerable, Level::Forbid)]);
        let why = c.report("codegen entry").error.expect("it stops");
        assert!(
            why.contains("NROS-0058") && why.contains("`/c/add` calls `/srv/add`"),
            "{why}"
        );
    }

    /// An async client with no timeout warns on a plain image and stops a
    /// safety image, where the image's own `[lints]` row accepts it; a stated
    /// timeout clears it on both.
    #[test]
    fn an_async_client_without_a_timeout_warns_and_stops_a_safety_image() {
        let open = "      call: async\n";
        let plain = check_calls(&model(open, false), &one_level(), &Options::default());
        assert_eq!(codes(&plain), [(Diag::RtCallUnbounded, Level::Warn)]);
        assert_eq!(plain.report("r").error, None);

        let safety = check_calls(&model(open, true), &one_level(), &Options::default());
        assert_eq!(codes(&safety), [(Diag::RtCallUnbounded, Level::Deny)]);
        let why = safety.report("r").error.expect("a safety image stops");
        assert!(
            why.contains("NROS-0059") && why.contains("rt-call-unbounded = \"warn\""),
            "{why}"
        );
        let accepted = check_calls(
            &model(open, true),
            &one_level(),
            &lints("rt-call-unbounded", Level::Warn),
        );
        assert_eq!(accepted.report("r").error, None);

        let bounded = "      call: async\n      timeout_ms: 500.0\n";
        for supervised in [false, true] {
            let c = check_calls(
                &model(bounded, supervised),
                &one_level(),
                &Options::default(),
            );
            assert_eq!(codes(&c), []);
        }
    }

    /// `/c/x`'s fault reaction is `/c/tick`, a 10 Hz timer path with
    /// `max_latency` 5 ms and `within` 500 ms; `jitter` states its release
    /// jitter or leaves it unstated, and `supervised` adds a `supervise:` path.
    fn reaction_model(jitter: Option<f64>, supervised: bool) -> SystemModel {
        let supervise = if supervised {
            "      supervise:\n        route_deadline_ms: 30.0\n        reaction: /c/beat\n        \
             mechanism: timer\n"
        } else {
            ""
        };
        let jitter = jitter.map_or(String::new(), |j| format!("      timer_jitter_ms: {j}\n"));
        SystemModel::from_yaml_str(&format!(
            "meta:\n  version: 1\nstructure:\n  scopes:\n    /: {{}}\n  nodes:\n    /c:\n      \
             scope: /\n      pkg: p\n      exec: c\nexecution: {{}}\ncontracts:\n  sub_endpoints:\n    \
             /c/x:\n      max_outage_ms: 200.0\n      on_violation:\n        on: [omission]\n        \
             reaction: /c/tick\n        within_ms: 500.0\n  node_paths:\n    /c/beat:\n      \
             output: [/c/y]\n{supervise}    /c/tick:\n      output: [/c/y]\n      trigger:\n        \
             kind: timer\n        value:\n          rate_hz: 10.0\n{jitter}      max_latency_ms: 5.0\n"
        ))
        .expect("the fixture parses")
    }

    /// GitHub #7291 -- a fault reaction whose hop is not bounded (an unstated
    /// jitter, its floor 105 ms within 500 ms) warns on a plain image, stops a
    /// safety image unless its `[lints]` accepts it, and a stated jitter clears
    /// it on both.
    #[test]
    fn an_unbounded_reaction_hop_warns_and_stops_a_safety_image() {
        let plain = check_calls(
            &reaction_model(None, false),
            &one_level(),
            &Options::default(),
        );
        assert_eq!(codes(&plain), [(Diag::RtProfileReaction, Level::Warn)]);
        assert!(
            plain.diagnostics[0]
                .message
                .contains("at least 105.00 ms, from the period and max_latency; jitter unstated"),
            "{}",
            plain.diagnostics[0].message
        );
        assert_eq!(plain.report("r").error, None);

        let safety = check_calls(
            &reaction_model(None, true),
            &one_level(),
            &Options::default(),
        );
        assert_eq!(codes(&safety), [(Diag::RtProfileReaction, Level::Deny)]);
        let why = safety.report("r").error.expect("a safety image stops");
        assert!(why.contains("NROS-0068"), "{why}");
        for row in ["rt-profile-reaction", "nros::analysable"] {
            let raw = [(row.to_string(), "warn".to_string())].into();
            let opts = Options {
                lints: crate::lint_table(&raw, "system.toml").expect("a known row"),
                ..Options::default()
            };
            let accepted = check_calls(&reaction_model(None, true), &one_level(), &opts);
            assert_eq!(accepted.report("r").error, None, "{row}");
        }

        for supervised in [false, true] {
            let c = check_calls(
                &reaction_model(Some(0.5), supervised),
                &one_level(),
                &Options::default(),
            );
            assert_eq!(codes(&c), []);
        }
    }

    /// A client that states no `call:` to a server it cannot wait for is a
    /// warning the build goes on past, safety image included.
    #[test]
    fn an_unstated_call_is_a_warning() {
        for supervised in [false, true] {
            let c = check_calls(
                &model("      timeout_ms: 500.0\n", supervised),
                &one_level(),
                &Options::default(),
            );
            assert_eq!(codes(&c), [(Diag::RtCallUnjudged, Level::Warn)]);
            assert_eq!(c.report("r").error, None);
        }
    }
}
