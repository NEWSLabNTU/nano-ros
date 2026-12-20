//! The contract-level checks every road makes before it compiles (RFC-0151
//! D6, L1).
//!
//! The contract's QoS against the `qos_overrides.*` parameters, each hazard's
//! FTTI against the declared latencies, the S1 stop on a safety image, and
//! the contract's fault reaction against the sched task table and against
//! what can start it (rlm K34). Every road
//! calls [`check_contract`] once, in this order, and renders the coded result
//! through the same [`Report`] as [`crate::compile`]'s, so no road chooses
//! which of them it runs or how its refusal reads.

// GitHub #6326 -- RFC-0151 M1: no uncoded refusal reaches a user.

use nros_orchestration_ir::{
    callback_record::{self, FixedPointFollows},
    fault_reaction, ftti_budget, qos_agreement,
    ros_launch_manifest_model::SystemModel,
    violation_agreement,
};

use crate::{Diag, Diagnostic, Level, Report, render};

/// The result of the contract-level checks, which a road renders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checked {
    /// Whether the image is a safety image: its contract supervises a deadline.
    pub safety: bool,
    /// Every finding, coded. From [`check_contract`] none is a lint, so each
    /// is `forbid`; [`crate::check_calls`] levels its lints.
    pub diagnostics: Vec<Diagnostic>,
}

impl Checked {
    /// What `road` prints, and the error it stops on when any check refused.
    #[must_use]
    pub fn report(&self, road: &str) -> Report {
        render(road, self.safety, &self.diagnostics)
    }
}

fn refused(diag: Diag, subject: &str, message: String) -> Diagnostic {
    Diagnostic {
        diag,
        level: nros_diagnostic_codes::level(diag.entry(), &[], &[]),
        subject: subject.to_string(),
        message,
        help: None,
    }
}

/// Run the contract-level checks on `model`, `origin` naming it (the model
/// file, as the road prints it). `follows` says whether this road runs
/// [`crate::compile`] on the image afterwards, so the S1 stop leaves a
/// release derived later to its fixed point.
#[must_use]
pub fn check_contract(model: &SystemModel, follows: FixedPointFollows, origin: &str) -> Checked {
    let mut out = Checked {
        safety: !nros_orchestration_ir::derive::supervised_nodes(model).is_empty(),
        diagnostics: Vec::new(),
    };
    if let Err(e) = qos_agreement::check_model(model) {
        out.diagnostics.push(refused(
            Diag::ContractQosDisagreement,
            origin,
            e.to_string(),
        ));
    }
    if let Err(e) = ftti_budget::check_model(model) {
        out.diagnostics
            .push(refused(Diag::ContractFttiOverrun, origin, e.to_string()));
    }
    if let Err(e) = callback_record::check_model(model, follows) {
        for t in &e.unanalysable {
            out.diagnostics.push(refused(
                Diag::RtSafetyUnbounded,
                &t.callback,
                format!(
                    "this {} has nothing that bounds its arrivals, which adds interference no \
                     analysis can bound; {}",
                    t.kind.as_str(),
                    callback_record::fix_for(t)
                ),
            ));
        }
    }
    if let Err(e) = violation_agreement::check_model(model) {
        out.diagnostics.push(refused(
            Diag::ContractFaultReactionDisagreement,
            origin,
            e.to_string(),
        ));
    }
    // rlm K34 -- each fault reaction is a path the violation starts, and its
    // hop fits the subscriber's `within`.
    if let Err(e) = fault_reaction::check_model(model) {
        out.diagnostics.push(refused(
            Diag::ContractFaultReactionDisagreement,
            origin,
            e.to_string(),
        ));
    }
    debug_assert!(out.diagnostics.iter().all(|d| d.level == Level::Forbid));
    out
}
