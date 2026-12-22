//! phase-463 W3 -- the census check: every delta between the contract and the
//! code the census saw, as a named verdict.
//!
//! # The three documents, and what each one is
//!
//! | document | what it states | who wrote it |
//! | --- | --- | --- |
//! | the CENSUS (`build/nros/census/<entry>.json`) | what the code CREATED, observed by running the entry's own native binary (phase-463 W2) | the machine |
//! | the CONTRACT (`<bringup>/launch/<stem>.contract.yaml`) | what the image is DECLARED to create | a person |
//! | the INVENTORY (`nros_entity_inventory.json`) | what the build DERIVED from the contract, and sized every pool from | the machine, from the person's document |
//!
//! Each of the three has had a reader for a while and no two of them were ever
//! compared. That is the whole defect phase-463 exists for: on the safety
//! island, deleting one `sub:` row from the contract produced zero diagnostics
//! on the host and `ExecutorFull` at boot on a board with no wired console.
//!
//! This module is the JOIN. It emits one [`Row`] per `(node, kind, name)` and
//! refuses when any row's severity is `error`.
//!
//! # The join key, and why it is the RESOLVED name
//!
//! The two sides spell an endpoint differently and neither spelling is the
//! other's:
//!
//! * the census records the topic AS THE CODE PASSED IT, plus the node's
//!   namespace -- so `/api/operation_mode/state`, resolved here from the
//!   written name, the node's namespace and the node's launch remaps exactly
//!   as the runtime resolves it ([`NodeRemaps`]);
//! * the contract names a per-node ENDPOINT ALIAS (`operation_mode_state`) and
//!   wires it to a topic in the `topics:` table
//!   (`sub: [mrm_handler/operation_mode_state]`).
//!
//! So the key both sides can state is the resolved topic (or service) name,
//! and the alias travels beside it because the alias is what a person edits.
//! An endpoint the contract declares under a node but wires to no topic has no
//! resolved name at all -- that is the `unwired` verdict, and it is exactly
//! the island's E3c, where the resolver drops the endpoint in silence.
//!
//! # The two directions have different severities, and only one is waivable
//!
//! * the UNDER direction (the code creates more than the contract declares) is
//!   an error with NO waiver. Every pool derives one short and the first catch
//!   is `ExecutorFull` on a board with no console.
//! * the OVER direction (the contract declares more than the code creates) is
//!   an error by default -- a contract is a statement about the code and a
//!   false one is a defect -- but it is waivable per row with a reason, in
//!   `system.toml` under `[census.waive]`, never in the contract (whose parser
//!   rejects unknown keys and whose schema is rlm's).
//!
//! `unwired` is in the OVER direction and is NOT waivable, which is what the
//! phase doc's verdict table says and this module implements: a waiver is a
//! person taking responsibility for a true statement that this check cannot
//! confirm, and an unwired row is not a statement that could be true -- it
//! names a topic the contract itself never declares, so there is nothing for a
//! waiver to stand behind.

use std::collections::{BTreeMap, BTreeSet};

use nros_orchestration_ir::qos_override::{
    declared_qos_rule::{
        PolicyVerdict, Role, depth_refused, durability_rank, policy_verdict, reliability_rank,
    },
    parse_durability, parse_reliability,
};
use ros_launch_manifest_types::{Manifest, ParamType, QosDecl};
use serde_json::Value;

/// What an entity row is. A closed set: an unrecognised census array is a
/// REFUSAL to read the census, never a kind this module skips, because a
/// skipped kind is exactly an under-report and under-reporting is the defect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Sub,
    Pub,
    Srv,
    Cli,
    ActionServer,
    ActionClient,
    Timer,
    Param,
}

impl Kind {
    /// The spelling a verdict row and a waiver key use. The `sub:` / `pub:` /
    /// `srv:` / `cli:` four are the CONTRACT's own keys, so a person reading a
    /// refusal reads the word they would type.
    pub fn tag(self) -> &'static str {
        match self {
            Kind::Sub => "sub",
            Kind::Pub => "pub",
            Kind::Srv => "srv",
            Kind::Cli => "cli",
            Kind::ActionServer => "action_server",
            Kind::ActionClient => "action_client",
            Kind::Timer => "timer",
            Kind::Param => "param",
        }
    }

    /// The word for what the code made, used in the prose of a refusal.
    fn noun(self) -> &'static str {
        match self {
            Kind::Sub => "subscription",
            Kind::Pub => "publisher",
            Kind::Srv => "service server",
            Kind::Cli => "service client",
            Kind::ActionServer => "action server",
            Kind::ActionClient => "action client",
            Kind::Timer => "timer",
            Kind::Param => "parameter",
        }
    }
}

/// How bad a row is. `None` is a `confirmed` row, which is reported and never
/// refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    None,
    Warning,
    Error,
}

impl Severity {
    pub fn tag(self) -> &'static str {
        match self {
            Severity::None => "ok",
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }
}

/// The verdict vocabulary, as phase-463 W3 fixes it.
///
/// Extended from play_launch phase 77's with the two directions the island
/// showed matter: an endpoint the CODE has and the contract does not
/// ([`Verdict::MissingInContract`]), and one the contract has and the code
/// does not ([`Verdict::Phantom`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// The code created it, the contract declares it, every fact agrees.
    Confirmed,
    /// The code created it; no contract row names it (island E3a).
    MissingInContract,
    /// The contract declares and wires it; the code never created it (E3b).
    Phantom,
    /// Declared under a node but absent from `topics:` / `services:` (E3c).
    Unwired,
    /// The code's history depth differs from the declared one (E2a).
    DepthMismatch,
    /// Reliability, durability or history differ.
    QosMismatch,
    /// The code's message type differs from the contract topic's (E4).
    TypeMismatch,
    /// A timer's launched period disagrees with the declared trigger rate.
    PeriodMismatch,
    /// The contract writes a timer trigger whose rate is still unresolved
    /// after the launch tree is resolved, so there is no period to compare
    /// against.
    UnresolvedRate,
    /// The code declares a parameter the node's `params:` does not.
    ParamMissingInContract,
    /// `params:` names a parameter the code never declares.
    ParamPhantom,
    /// Name agrees, type differs.
    ParamTypeMismatch,
    /// The contract declares it and the census never ran this node.
    Unobserved,
}

impl Verdict {
    pub fn tag(self) -> &'static str {
        match self {
            Verdict::Confirmed => "confirmed",
            Verdict::MissingInContract => "missing-in-contract",
            Verdict::Phantom => "phantom",
            Verdict::Unwired => "unwired",
            Verdict::DepthMismatch => "depth-mismatch",
            Verdict::QosMismatch => "qos-mismatch",
            Verdict::TypeMismatch => "type-mismatch",
            Verdict::PeriodMismatch => "period-mismatch",
            Verdict::UnresolvedRate => "unresolved-rate",
            Verdict::ParamMissingInContract => "param-missing-in-contract",
            Verdict::ParamPhantom => "param-phantom",
            Verdict::ParamTypeMismatch => "param-type-mismatch",
            Verdict::Unobserved => "unobserved",
        }
    }

    /// The severity before `--strict` and before any waiver.
    pub fn severity(self) -> Severity {
        match self {
            Verdict::Confirmed => Severity::None,
            Verdict::Unobserved => Severity::Warning,
            _ => Severity::Error,
        }
    }

    /// Can a person take responsibility for this row in `[census.waive]`?
    ///
    /// Only the two OVER-direction verdicts that are statements which could be
    /// true of a code path this census did not take: a `phantom` endpoint and
    /// a `param-phantom`. Everything else is either the UNDER direction (an
    /// image that dies at boot -- no waiver) or a disagreement about a FACT
    /// (a depth, a type, a period: a waiver would be a person asserting two
    /// different numbers are one number).
    pub fn waivable(self) -> bool {
        matches!(self, Verdict::Phantom | Verdict::ParamPhantom)
    }

    /// Why the severity is what it is. Printed with the refusal, because a
    /// person who has just been refused is the person who needs the argument.
    fn why(self) -> &'static str {
        match self {
            Verdict::Confirmed => "",
            Verdict::MissingInContract => {
                "every pool derives one short; the first catch is ExecutorFull on a board with \
                 no console"
            }
            Verdict::Phantom => {
                "safe for memory, but a false statement about the code, and it feeds the rate \
                 hierarchy and the causal checks"
            }
            Verdict::Unwired => {
                "the resolver drops it silently; the model and the inventory never see it"
            }
            // Sources: depth sizing phase-403 step 2; QoS pricing RFC-0100 W3;
            // the param refusal phase-446; the absence rule RFC-0078.
            Verdict::DepthMismatch => {
                "the arena is sized from the declaration, and boot refuses a declaration deeper \
                 than the code asks"
            }
            Verdict::QosMismatch => "a keep_all or transient-local endpoint prices differently",
            Verdict::TypeMismatch => "the bound inventory priced the wrong type",
            Verdict::PeriodMismatch => {
                "the sched task derivation and the rate hierarchy read the declared rate"
            }
            Verdict::ParamMissingInContract => {
                "the store has no slot counted for it; the build refuses it one step earlier"
            }
            Verdict::ParamPhantom => "a launch value that can reach nothing",
            Verdict::ParamTypeMismatch => {
                "play_launch rejects the launch value; the store's reader rejects the write"
            }
            Verdict::Unobserved => {
                "evidence absent is not evidence of absence, applied to structure"
            }
            Verdict::UnresolvedRate => {
                "a timer with no rate gives the rate hierarchy and every drain check nothing to \
                 read, and a dropped row would say the contract declares no timer at all"
            }
        }
    }
}

/// One verdict, for one `(node, kind, name)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The node as the contract names it (the launch-authoritative identity,
    /// RFC-0046, spelled the way `nodes.<n>` spells it).
    pub node: String,
    pub kind: Kind,
    /// The resolved topic or service name; the parameter name for a `param`
    /// row; the endpoint alias for an `unwired` row, which HAS no resolved
    /// name -- that is what makes it unwired.
    pub name: String,
    pub verdict: Verdict,
    /// What disagrees, in one line.
    pub detail: String,
    /// The file that should change and the line to add or remove.
    pub remedy: String,
    /// The reason from `[census.waive]`, when this row was waived.
    pub waiver: Option<String>,
}

impl Row {
    /// The key a `[census.waive]` entry names. Printed with every waivable
    /// refusal so the entry can be copied rather than reconstructed.
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.node, self.kind.tag(), self.name)
    }

    /// The severity after the waiver and after `--strict`.
    pub fn severity(&self, strict: bool) -> Severity {
        if self.waiver.is_some() {
            return Severity::None;
        }
        match self.verdict.severity() {
            Severity::Warning if strict => Severity::Error,
            other => other,
        }
    }
}

/// Everything the check produced.
#[derive(Debug, Clone)]
pub struct Report {
    pub rows: Vec<Row>,
    pub strict: bool,
    /// The contract's path, for the remedy lines.
    pub contract_path: String,
    /// Notes that are not verdicts: facts about what this check did NOT
    /// compare, so an absence reads as a decision rather than as agreement.
    pub notes: Vec<String>,
}

impl Report {
    pub fn confirmed(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.verdict == Verdict::Confirmed)
            .count()
    }

    pub fn errors(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.severity(self.strict) == Severity::Error)
            .count()
    }

    /// The nodes the contract declares something for and the census never ran.
    pub fn unobserved_nodes(&self) -> BTreeSet<&str> {
        self.of(Verdict::Unobserved)
            .map(|r| r.node.as_str())
            .collect()
    }

    pub fn warnings(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.severity(self.strict) == Severity::Warning)
            .count()
    }

    pub fn waived(&self) -> usize {
        self.rows.iter().filter(|r| r.waiver.is_some()).count()
    }

    /// Does this report refuse the build?
    pub fn refuses(&self) -> bool {
        self.errors() > 0
    }

    /// Every row of a given verdict, for a caller that wants one.
    pub fn of(&self, verdict: Verdict) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(move |r| r.verdict == verdict)
    }

    /// The whole report as a person reads it: the confirmed count, then one
    /// stanza per row that is not confirmed.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for row in &self.rows {
            if row.verdict == Verdict::Confirmed {
                continue;
            }
            let severity = row.severity(self.strict);
            out.push_str(&format!(
                "{} {} {} {} {}\n",
                severity.tag(),
                row.verdict.tag(),
                row.node,
                row.kind.tag(),
                row.name
            ));
            out.push_str(&format!("    {}\n", row.detail));
            for line in row.remedy.lines() {
                out.push_str(&format!("    {line}\n"));
            }
            match &row.waiver {
                Some(reason) => out.push_str(&format!(
                    "    waived in system.toml [census.waive.\"{}\"]: {}\n",
                    row.key(),
                    reason
                )),
                None if row.verdict.waivable() => out.push_str(&format!(
                    "    waivable: {}\n    add to system.toml:\n        \
                     [census.waive.\"{}\"]\n        reason = \"...\"\n",
                    row.verdict.why(),
                    row.key()
                )),
                None => out.push_str(&format!("    not waivable: {}\n", row.verdict.why())),
            }
        }
        for note in &self.notes {
            out.push_str(&format!("note: {note}\n"));
        }
        out.push_str(&format!(
            "census check: {} confirmed, {} error(s), {} warning(s), {} waived\n",
            self.confirmed(),
            self.errors(),
            self.warnings(),
            self.waived()
        ));
        out
    }
}

/// The three documents plus the waivers, as one argument.
pub struct Inputs<'a> {
    /// Either the wrapper `nros ws entity-census run` writes or the recorder
    /// document inside it; [`check`] accepts both.
    pub census: &'a Value,
    pub contract: &'a Manifest,
    pub contract_path: String,
    /// `nros_entity_inventory.json`, when the build wrote one. Optional
    /// because the census and the contract are what a delta is BETWEEN; the
    /// inventory is the derived third view, and its absence costs
    /// corroboration rather than correctness.
    pub inventory: Option<&'a Value>,
    /// `[census.waive]` from `system.toml`, keyed by [`Row::key`].
    pub waivers: &'a BTreeMap<String, String>,
    /// Turn warnings into errors (the merge queue's setting).
    pub strict: bool,
    /// Timer rates the parsed contract cannot state on its own.
    pub timers: &'a DeclaredTimers,
    /// Each node's launch remap rules, applied when a written name is resolved.
    pub remaps: &'a NodeRemaps,
}

// GitHub #6507.
/// Each node's launch remap rules (`<remap from= to=/>`), from the resolved model.
///
/// The census records the name the code WROTE, and the contract names the
/// topic the endpoint lands on after the launch's remaps. The runtime turns the
/// first into the second with `nros_core::names::resolve_name` (expand the
/// written name and each rule's `from`/`to` against the node, first matching
/// rule wins), and the check resolves through that same function, so the census
/// keeps one spelling and the remap semantics have one home.
///
/// The rules come from ONE source: the model's per-node `remaps`, keyed by the
/// node's fully qualified name. A launch `<remap>` already belongs to the node
/// it sits under, so a rule here can never hit a sibling node.
#[derive(Debug, Clone, Default)]
pub struct NodeRemaps {
    by_node: BTreeMap<String, Vec<(String, String)>>,
}

impl NodeRemaps {
    /// Add every node's remap rules from the resolved model, in launch order.
    pub fn add_model(&mut self, model: &ros_launch_manifest_model::SystemModel) {
        for (fqn, node) in &model.structure.nodes {
            if node.remaps.is_empty() {
                continue;
            }
            self.insert(
                fqn,
                node.remaps.iter().map(|r| (r.from.clone(), r.to.clone())),
            );
        }
    }

    /// Add rules for the node whose fully qualified name is `fqn`.
    pub fn insert(&mut self, fqn: &str, rules: impl IntoIterator<Item = (String, String)>) {
        self.by_node
            .entry(fqn.to_string())
            .or_default()
            .extend(rules);
    }

    fn rules(&self, fqn: &str) -> &[(String, String)] {
        self.by_node.get(fqn).map(Vec::as_slice).unwrap_or(&[])
    }
}

// Issue 3094.
/// What a check needs about timer triggers beyond the parsed contract.
///
/// The parser drops a `trigger.timer.rate` written as
/// `$(param …)`, because the value is known only once the launch tree is
/// resolved. So the parsed [`Manifest`] has no trigger for that path at all, and
/// the census's timer read as `missing-in-contract`. The resolved model has the
/// rate (`contracts.node_paths`), and the contract TEXT still says the path
/// is a timer, which is what lets a rate nothing resolved become a named
/// error instead of a dropped row.
#[derive(Debug, Clone, Default)]
pub struct DeclaredTimers {
    /// Resolved timer rates in Hz, keyed `<node fqn>/<path>` as the model's
    /// `contracts.node_paths` keys them.
    pub resolved_hz: BTreeMap<String, f64>,
    /// `(node, path)` pairs whose contract text writes `trigger.timer`.
    pub written: BTreeSet<(String, String)>,
}

impl DeclaredTimers {
    /// Add the resolved model's timer rates.
    pub fn add_model(&mut self, model: &ros_launch_manifest_model::SystemModel) {
        for (key, path) in &model.contracts.node_paths {
            if let Some(ros_launch_manifest_sched::EffectiveTrigger::Timer { rate_hz }) =
                path.trigger.as_ref()
            {
                self.resolved_hz.insert(key.clone(), *rate_hz);
            }
        }
    }

    /// Add the paths a contract's text writes as timers, whatever their rate.
    pub fn add_contract_text(&mut self, yaml: &str) -> Result<(), String> {
        let doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(yaml).map_err(|e| format!("contract is not YAML: {e}"))?;
        let Some(nodes) = doc.get("nodes").and_then(serde_yaml_ng::Value::as_mapping) else {
            return Ok(());
        };
        for (node, decl) in nodes {
            let (Some(node), Some(paths)) = (
                node.as_str(),
                decl.get("paths").and_then(serde_yaml_ng::Value::as_mapping),
            ) else {
                continue;
            };
            for (path, path_decl) in paths {
                let is_timer = path_decl
                    .get("trigger")
                    .and_then(|t| t.get("timer"))
                    .is_some();
                if let (true, Some(path)) = (is_timer, path.as_str()) {
                    self.written.insert((node.to_string(), path.to_string()));
                }
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The census side
// ---------------------------------------------------------------------------

/// One endpoint the code created, as the census recorded it.
#[derive(Debug, Clone)]
struct Observed {
    kind: Kind,
    /// The resolved name -- the join key.
    name: String,
    /// `package/msg/Name`, the contract's own spelling.
    type_name: String,
    depth: Option<u32>,
    reliability: Option<String>,
    durability: Option<String>,
    history: Option<String>,
}

#[derive(Debug, Clone)]
struct ObservedNode {
    /// The name the contract would use: the node's own name, without the
    /// namespace.
    key: String,
    /// The fully qualified name, which keys the model's `node_paths`.
    fqn: String,
    endpoints: Vec<Observed>,
    /// Periods in ms, one per timer row that is not a guard condition.
    timer_periods_ms: Vec<u64>,
    /// How many guard conditions this node opened. Not compared: the contract
    /// schema has no way to declare one (see [`Report::notes`]).
    guard_conditions: usize,
}

/// The recorder document, whether it arrived wrapped or bare.
fn recorder_doc(census: &Value) -> &Value {
    census.get("census").unwrap_or(census)
}

/// Resolve a written name the way the runtime does: an absolute name is
/// itself, a relative one hangs under the node's namespace, a private one
/// under the node's own fully qualified name -- and then the node's launch
/// remaps, first matching rule wins (`nros_core::names::resolve_name`, the
/// runtime's own function).
///
/// Returns the resolved name and whether a rule renamed it.
fn resolve(
    source: &str,
    namespace: &str,
    node_name: &str,
    rules: &[(String, String)],
) -> (String, bool) {
    let pairs = || rules.iter().map(|(f, t)| (f.as_str(), t.as_str()));
    let expanded = nros_core::names::expand_name(source, node_name, namespace);
    let resolved = nros_core::names::resolve_name(source, node_name, namespace, pairs());
    match (expanded, resolved) {
        (Ok(e), Ok(r)) => {
            let renamed = e != r;
            (r.to_string(), renamed)
        }
        // Over-long or empty: no runtime could register it either, and the
        // contract cannot name it. Keep the text so the row still prints.
        _ => (source.to_string(), false),
    }
}

/// Whether `rule` renames `source` on its own -- the same function asked with
/// one rule, so "matched" means exactly what it means at runtime.
fn rule_matches(source: &str, namespace: &str, node_name: &str, rule: &(String, String)) -> bool {
    let (_, renamed) = resolve(source, namespace, node_name, std::slice::from_ref(rule));
    renamed
}

fn source_name(entity: &Value, field: &str) -> Option<(String, String)> {
    let v = entity.get(field)?;
    let value = v.get("value")?.as_str()?.to_string();
    let kind = v.get("kind").and_then(Value::as_str).unwrap_or("absolute");
    Some((value, kind.to_string()))
}

/// `{package, name: "msg/Control", kind}` back to the contract's
/// `package/msg/Control`.
fn interface_type(entity: &Value) -> String {
    let Some(iface) = entity.get("interface") else {
        return String::new();
    };
    let package = iface.get("package").and_then(Value::as_str).unwrap_or("");
    let name = iface.get("name").and_then(Value::as_str).unwrap_or("");
    if package.is_empty() {
        return name.to_string();
    }
    format!("{package}/{name}")
}

/// The parameter and lifecycle service families the ENTRY registers on every
/// node's behalf, which no component declares and no contract can.
///
/// Excluded by the INTERFACE kind and not by the endpoint's name, which is the
/// distinction the phase doc draws: a user service that happens to be called
/// `get_parameters` is still checked, and an infra service under an unexpected
/// name is still excluded.
fn is_infra_interface(type_name: &str) -> bool {
    type_name.starts_with("rcl_interfaces/") || type_name.starts_with("lifecycle_msgs/")
}

fn qos_word(entity: &Value, field: &str) -> Option<String> {
    let word = entity.get("qos")?.get(field)?.as_str()?;
    // `system_default` is the recorder's spelling for "the node did not ask",
    // which is ABSENT and not a policy. Comparing it with a declared policy
    // would report a mismatch where nobody made two statements.
    (word != "system_default" && word != "unknown").then(|| word.to_string())
}

fn read_census(census: &Value, remaps: &NodeRemaps, notes: &mut Vec<String>) -> Vec<ObservedNode> {
    let doc = recorder_doc(census);
    let Some(nodes) = doc.get("nodes").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for node in nodes {
        let name = node
            .get("unresolved_name")
            .and_then(|n| n.get("value"))
            .and_then(Value::as_str)
            .or_else(|| node.get("id").and_then(Value::as_str))
            .unwrap_or("")
            .to_string();
        let namespace = node
            .get("namespace")
            .and_then(Value::as_str)
            .unwrap_or("/")
            .to_string();
        let key = name.trim_start_matches('/').to_string();
        let node_fqn = if namespace == "/" {
            format!("/{key}")
        } else {
            format!("{namespace}/{key}")
        };

        let rules = remaps.rules(&node_fqn);
        let mut rule_hit = vec![false; rules.len()];
        // (kind, resolved) -> the written sources that resolved to it, and
        // whether a rule did the renaming.
        let mut landed: BTreeMap<(Kind, String), (BTreeSet<String>, bool)> = BTreeMap::new();
        let mut endpoints = Vec::new();
        for (field, kind, name_field) in [
            ("subscribers", Kind::Sub, "unresolved_topic"),
            ("publishers", Kind::Pub, "unresolved_topic"),
            ("services", Kind::Srv, "unresolved_name"),
            ("service_clients", Kind::Cli, "unresolved_name"),
            ("actions", Kind::ActionServer, "unresolved_name"),
            ("action_clients", Kind::ActionClient, "unresolved_name"),
        ] {
            let Some(rows) = node.get(field).and_then(Value::as_array) else {
                continue;
            };
            for row in rows {
                // The recorded value IS the name as the code wrote it (`~/x`,
                // `chatter`, `/abs`); its `kind` restates the form the text
                // already carries, and `resolve` reads the form from the text
                // exactly as the runtime does. Never rebuild it from the kind:
                // a private name's value keeps its `~/` (GitHub #6507's first
                // version prefixed another, `~/~/x`).
                let Some((written, _kind)) = source_name(row, name_field) else {
                    continue;
                };
                let type_name = interface_type(row);
                if is_infra_interface(&type_name) {
                    continue;
                }
                let source = written;
                let (name, renamed) = resolve(&source, &namespace, &key, rules);
                for (i, rule) in rules.iter().enumerate() {
                    if !rule_hit[i] && rule_matches(&source, &namespace, &key, rule) {
                        rule_hit[i] = true;
                    }
                }
                let entry = landed.entry((kind, name.clone())).or_default();
                entry.0.insert(source);
                entry.1 |= renamed;
                endpoints.push(Observed {
                    kind,
                    name,
                    type_name,
                    depth: row
                        .get("qos")
                        .and_then(|q| q.get("depth"))
                        .and_then(Value::as_u64)
                        .map(|d| d as u32),
                    reliability: qos_word(row, "reliability"),
                    durability: qos_word(row, "durability"),
                    history: qos_word(row, "history"),
                });
            }
        }

        for ((kind, name), (sources, renamed)) in &landed {
            if *renamed && sources.len() > 1 {
                let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
                notes.push(format!(
                    "{key}: the launch remaps land {} written names on one {} `{name}` ({}); \
                     each is checked as its own row",
                    sources.len(),
                    kind.noun(),
                    sources.join(", ")
                ));
            }
        }
        for (rule, hit) in rules.iter().zip(&rule_hit) {
            if !hit {
                notes.push(format!(
                    "{key}: launch remap `{}` -> `{}` renamed nothing the census saw",
                    rule.0, rule.1
                ));
            }
        }

        let mut timer_periods_ms = Vec::new();
        let mut guard_conditions = 0usize;
        if let Some(rows) = node.get("timers").and_then(Value::as_array) {
            for row in rows {
                match row.get("kind").and_then(Value::as_str) {
                    // A device is a guard-shaped slot: noted, not compared.
                    Some("guard_condition") | Some("device") => guard_conditions += 1,
                    _ => timer_periods_ms
                        .push(row.get("period_ms").and_then(Value::as_u64).unwrap_or(0)),
                }
            }
        }
        timer_periods_ms.sort_unstable();

        out.push(ObservedNode {
            key,
            fqn: node_fqn,
            endpoints: fold_action_constituents(endpoints),
            timer_periods_ms,
            guard_conditions,
        });
    }
    out
}

/// An action as the RMW sees it is five endpoints under `<action>/_action/`:
/// three services and two topics. A recorder that reports those constituents
/// instead of an `actions` row (the C++ census, measured on phase-535 W4's
/// Zephyr action images) would otherwise read as five `missing-in-contract`
/// rows against a contract that declares the action in `actions:`. Folded the
/// way `leaf_entity_env::fold_action_constituents` folds a leaf census: a
/// `send_goal` service names the action (server when served, client when
/// called), and every endpoint under the same `<action>/_action/` goes with it.
fn fold_action_constituents(endpoints: Vec<Observed>) -> Vec<Observed> {
    const MARK: &str = "/_action/";
    let base_of = |o: &Observed| o.name.find(MARK).map(|i| o.name[..i].to_string());
    let mut actions: Vec<Observed> = Vec::new();
    let mut folded: Vec<String> = Vec::new();
    for o in &endpoints {
        if o.name.ends_with("/_action/send_goal") && matches!(o.kind, Kind::Srv | Kind::Cli) {
            let base = base_of(o).unwrap_or_default();
            actions.push(Observed {
                kind: if o.kind == Kind::Srv {
                    Kind::ActionServer
                } else {
                    Kind::ActionClient
                },
                name: base.clone(),
                type_name: o.type_name.trim_end_matches("_SendGoal").to_string(),
                depth: None,
                reliability: None,
                durability: None,
                history: None,
            });
            folded.push(base);
        }
    }
    if folded.is_empty() {
        return endpoints;
    }
    let mut out: Vec<Observed> = endpoints
        .into_iter()
        .filter(|o| !base_of(o).is_some_and(|b| folded.contains(&b)))
        .collect();
    out.extend(actions);
    out
}

/// Every parameter the code declared, as `(node, name, type)`. A row the code
/// only READ (`"read": true`) is not a declaration and is left to
/// [`read_census_param_reads`].
fn read_census_params(census: &Value) -> Vec<(String, String, String)> {
    let doc = recorder_doc(census);
    let Some(rows) = doc.get("parameters").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter(|row| !is_read_row(row))
        .filter_map(|row| {
            Some((
                row.get("node")
                    .and_then(Value::as_str)?
                    .trim_start_matches('/')
                    .to_string(),
                row.get("name").and_then(Value::as_str)?.to_string(),
                row.get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("not_set")
                    .to_string(),
            ))
        })
        .collect()
}

fn is_read_row(row: &Value) -> bool {
    row.get("read").and_then(Value::as_bool) == Some(true)
}

// Issue 2589.
/// Every launch parameter the code READ by name (`NodeContext::param`), as
/// `(node, name)`. A read has no type, so it claims a contract
/// row without a type comparison.
fn read_census_param_reads(census: &Value) -> Vec<(String, String)> {
    let doc = recorder_doc(census);
    let Some(rows) = doc.get("parameters").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter(|row| is_read_row(row))
        .filter_map(|row| {
            Some((
                row.get("node")
                    .and_then(Value::as_str)?
                    .trim_start_matches('/')
                    .to_string(),
                row.get("name").and_then(Value::as_str)?.to_string(),
            ))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// The contract side
// ---------------------------------------------------------------------------

/// One endpoint the contract declares, with the wiring resolved.
#[derive(Debug, Clone)]
struct Declared {
    node: String,
    kind: Kind,
    /// The per-node alias a person edits.
    alias: String,
    /// The resolved topic or service name, or `None` when the endpoint is
    /// wired to nothing -- the `unwired` case.
    wired: Option<String>,
    type_name: Option<String>,
    qos: QosDecl,
}

fn param_type_word(ty: ParamType) -> &'static str {
    match ty {
        ParamType::Bool => "bool",
        ParamType::Integer => "integer",
        ParamType::Double => "double",
        ParamType::String => "string",
        ParamType::ByteArray => "byte_array",
        ParamType::BoolArray => "bool_array",
        ParamType::IntegerArray => "integer_array",
        ParamType::DoubleArray => "double_array",
        ParamType::StringArray => "string_array",
    }
}

/// Every contract a model folds in, composed into the one the check reads.
///
/// A bringup whose launch includes a second node launch file carries one
/// `*.contract.yaml` per launch, and the model records each in `meta.inputs`.
/// The check used to read only the first, so every node of the others read as
/// `missing-in-contract`. Composition is a union of
/// what the census compares -- nodes, topics, services and actions -- the same
/// "compose, never pick one" rule the sizing descriptor follows:
///
/// - a NODE declared by two contracts must be declared identically;
/// - a TOPIC, SERVICE or ACTION named by two contracts must agree on its type,
///   and on every optional fact both state (QoS, rate, conditions, ...); its
///   publisher/subscriber (server/client) lists are unioned, since each
///   contract names its own side of the wire.
///
/// Anything else is a genuine conflict and is refused, naming both files.
/// The other contract sections are not read by the census, so they are taken
/// from the first contract unchanged.
// GitHub #5308 (NXP 175's multi-node image).
pub fn compose_contracts(contracts: &[(String, Manifest)]) -> Result<Manifest, String> {
    let Some(((_, first), rest)) = contracts.split_first() else {
        return Err("no contract to compose".to_string());
    };
    if rest.is_empty() {
        return Ok(first.clone());
    }
    let mut out = first.clone();
    // Which file stated each name first, for the conflict message.
    let first_path = &contracts[0].0;
    let mut node_from: BTreeMap<String, String> = out
        .nodes
        .keys()
        .map(|k| (k.clone(), first_path.clone()))
        .collect();
    let mut topic_from: BTreeMap<String, String> = out
        .topics
        .keys()
        .map(|k| (k.clone(), first_path.clone()))
        .collect();
    let mut srv_from: BTreeMap<String, String> = out
        .services
        .keys()
        .map(|k| (k.clone(), first_path.clone()))
        .collect();
    let mut act_from: BTreeMap<String, String> = out
        .actions
        .keys()
        .map(|k| (k.clone(), first_path.clone()))
        .collect();

    let conflict = |what: &str, name: &str, field: &str, a: &str, b: &str| {
        format!(
            "contracts disagree about {what} `{name}`: `{a}` and `{b}` both declare it, with a \
             different {field}. A model composes every contract it folds in, so the two must \
             agree; change one of them."
        )
    };
    // Every fact BOTH declarations state must be the same fact. Compared in
    // the serialized form, where an absent optional is an absent key, so a
    // fact only one contract states is never a conflict. `lists` are the
    // endpoint lists, which are unioned instead.
    fn facts_agree<T: serde::Serialize>(a: &T, b: &T, lists: &[&str]) -> bool {
        let (Ok(Value::Object(x)), Ok(Value::Object(y))) =
            (serde_json::to_value(a), serde_json::to_value(b))
        else {
            return false;
        };
        x.iter()
            .filter(|(k, _)| !lists.contains(&k.as_str()))
            .all(|(k, v)| y.get(k).is_none_or(|w| w == v))
    }
    fn union(a: &mut Vec<String>, b: &[String]) {
        for x in b {
            if !a.contains(x) {
                a.push(x.clone());
            }
        }
    }

    for (path, c) in rest {
        for (name, decl) in &c.nodes {
            match out.nodes.get(name) {
                None => {
                    out.nodes.insert(name.clone(), decl.clone());
                    node_from.insert(name.clone(), path.clone());
                }
                Some(have) => {
                    if serde_json::to_value(have).ok() != serde_json::to_value(decl).ok() {
                        return Err(conflict(
                            "node",
                            name,
                            "declaration",
                            &node_from[name],
                            path,
                        ));
                    }
                }
            }
        }
        for (name, decl) in &c.topics {
            let Some(have) = out.topics.get_mut(name) else {
                out.topics.insert(name.clone(), decl.clone());
                topic_from.insert(name.clone(), path.clone());
                continue;
            };
            let from = &topic_from[name];
            if have.msg_type != decl.msg_type {
                return Err(conflict("topic", name, "message type", from, path));
            }
            if !facts_agree(&*have, decl, &["pub", "sub"]) {
                return Err(conflict(
                    "topic",
                    name,
                    "QoS, rate or condition",
                    from,
                    path,
                ));
            }
            // The one optional fact the census reads, kept when only the
            // second contract states it.
            if have.qos.is_none() {
                have.qos.clone_from(&decl.qos);
            }
            union(&mut have.publishers, &decl.publishers);
            union(&mut have.subscribers, &decl.subscribers);
        }
        for (name, decl) in &c.services {
            let Some(have) = out.services.get_mut(name) else {
                out.services.insert(name.clone(), decl.clone());
                srv_from.insert(name.clone(), path.clone());
                continue;
            };
            let from = &srv_from[name];
            if have.srv_type != decl.srv_type {
                return Err(conflict("service", name, "service type", from, path));
            }
            if !facts_agree(&*have, decl, &["server", "client"]) {
                return Err(conflict(
                    "service",
                    name,
                    "condition or external side",
                    from,
                    path,
                ));
            }
            union(&mut have.server, &decl.server);
            union(&mut have.client, &decl.client);
        }
        for (name, decl) in &c.actions {
            let Some(have) = out.actions.get_mut(name) else {
                out.actions.insert(name.clone(), decl.clone());
                act_from.insert(name.clone(), path.clone());
                continue;
            };
            let from = &act_from[name];
            if have.action_type != decl.action_type {
                return Err(conflict("action", name, "action type", from, path));
            }
            if !facts_agree(&*have, decl, &["server", "client"]) {
                return Err(conflict(
                    "action",
                    name,
                    "condition, external side or call mode",
                    from,
                    path,
                ));
            }
            union(&mut have.server, &decl.server);
            union(&mut have.client, &decl.client);
        }
    }
    Ok(out)
}

fn read_contract(contract: &Manifest) -> Vec<Declared> {
    // The wiring, inverted once: `node/alias` to the topic (or service) that
    // names it. Inverting per endpoint would be the same walk once per row.
    let mut wiring: BTreeMap<(Kind, String), (String, String, Option<QosDecl>)> = BTreeMap::new();
    for (topic, decl) in &contract.topics {
        for who in &decl.publishers {
            wiring.insert(
                (Kind::Pub, who.clone()),
                (topic.clone(), decl.msg_type.clone(), decl.qos.clone()),
            );
        }
        for who in &decl.subscribers {
            wiring.insert(
                (Kind::Sub, who.clone()),
                (topic.clone(), decl.msg_type.clone(), decl.qos.clone()),
            );
        }
    }
    for (name, decl) in &contract.services {
        for who in &decl.server {
            wiring.insert(
                (Kind::Srv, who.clone()),
                (name.clone(), decl.srv_type.clone(), None),
            );
        }
        for who in &decl.client {
            wiring.insert(
                (Kind::Cli, who.clone()),
                (name.clone(), decl.srv_type.clone(), None),
            );
        }
    }
    for (name, decl) in &contract.actions {
        for who in &decl.server {
            wiring.insert(
                (Kind::ActionServer, who.clone()),
                (name.clone(), decl.action_type.clone(), None),
            );
        }
        for who in &decl.client {
            wiring.insert(
                (Kind::ActionClient, who.clone()),
                (name.clone(), decl.action_type.clone(), None),
            );
        }
    }

    let mut out = Vec::new();
    for (node, decl) in &contract.nodes {
        let mut push = |kind: Kind, alias: &String, endpoint_qos: Option<&QosDecl>| {
            let wired = wiring.get(&(kind, format!("{node}/{alias}")));
            out.push(Declared {
                node: node.clone(),
                kind,
                alias: alias.clone(),
                wired: wired.map(|(t, _, _)| t.clone()),
                type_name: wired.map(|(_, ty, _)| ty.clone()),
                qos: QosDecl::effective(wired.and_then(|(_, _, q)| q.as_ref()), endpoint_qos),
            });
        };
        for (alias, props) in &decl.subscribers {
            push(Kind::Sub, alias, props.qos.as_ref());
        }
        for (alias, props) in &decl.publishers {
            push(Kind::Pub, alias, props.qos.as_ref());
        }
        for alias in decl.srv.keys() {
            push(Kind::Srv, alias, None);
        }
        for (alias, props) in &decl.cli {
            push(Kind::Cli, alias, props.qos.as_ref());
        }
    }
    // Actions have NO node-level key: the contract schema's node declaration has
    // `pub`/`sub`/`srv`/`cli` and nothing for an action, so the top-level
    // `actions:` wiring (`server: [node/alias]`, `client: [...]`) is the whole
    // declaration. The loop above walks node keys only, so an action endpoint
    // was never declared here at all, and every one the code created read as
    // `missing-in-contract` -- with a remedy asking for a `nodes.<n>.action_server`
    // key the schema cannot hold. The wiring row IS the declaration.
    for ((kind, who), (name, ty, qos)) in &wiring {
        if !matches!(kind, Kind::ActionServer | Kind::ActionClient) {
            continue;
        }
        let Some((node, alias)) = who.rsplit_once('/') else {
            continue;
        };
        out.push(Declared {
            node: node.to_string(),
            kind: *kind,
            alias: alias.to_string(),
            wired: Some(name.clone()),
            type_name: Some(ty.clone()),
            qos: QosDecl::effective(qos.as_ref(), None),
        });
    }
    out
}

/// The node's timer-triggered paths: `(path, rate_hz, period_ms)` for each
/// one with a rate, and the paths whose rate nothing resolved.
///
/// A path is a timer if the parsed contract, the resolved model or the contract
/// text says so. The rate comes from the model when it has one, because that is
/// where a `$(param …)` rate has been evaluated against the launch tree
/// (issue 3094), and from the authored literal otherwise.
fn declared_timer_periods(
    contract: &Manifest,
    timers: &DeclaredTimers,
    node: &str,
    node_fqn: &str,
) -> (Vec<(String, f64, u64)>, Vec<String>) {
    let mut paths: BTreeMap<String, Option<f64>> = BTreeMap::new();
    if let Some(decl) = contract.nodes.get(node) {
        for (path, path_decl) in &decl.paths {
            if let Some(ros_launch_manifest_types::Trigger::Timer { rate_hz, .. }) =
                &path_decl.trigger
            {
                paths.insert(path.clone(), Some(*rate_hz).filter(|r| *r > 0.0));
            }
        }
    }
    for (written_node, path) in &timers.written {
        if written_node == node {
            paths.entry(path.clone()).or_insert(None);
        }
    }
    let prefix = format!("{node_fqn}/");
    for key in timers.resolved_hz.keys() {
        if let Some(path) = key.strip_prefix(&prefix)
            && !path.contains('/')
        {
            paths.entry(path.to_string()).or_insert(None);
        }
    }

    let mut out = Vec::new();
    let mut unresolved = Vec::new();
    for (path, authored) in paths {
        let resolved = timers
            .resolved_hz
            .get(&format!("{prefix}{path}"))
            .copied()
            .filter(|r| *r > 0.0);
        match resolved.or(authored) {
            Some(rate_hz) => {
                let ms = (1000.0 / rate_hz).round() as u64;
                out.push((path, rate_hz, ms));
            }
            None => unresolved.push(path),
        }
    }
    out.sort_by_key(|(_, _, ms)| *ms);
    (out, unresolved)
}

// ---------------------------------------------------------------------------
// The join
// ---------------------------------------------------------------------------

/// The row for a timer path whose rate nothing resolved (issue 3094).
fn unresolved_rate(node: &str, path: &str, observed_ms: Option<u64>, contract_path: &str) -> Row {
    let code = match observed_ms {
        Some(ms) => format!("the code launches a timer at {ms} ms"),
        None => "the code launches no timer left to pair with it".to_string(),
    };
    Row {
        node: node.to_string(),
        kind: Kind::Timer,
        name: path.to_string(),
        verdict: Verdict::UnresolvedRate,
        detail: format!(
            "`paths.{path}.trigger.timer` has no rate after the launch tree is resolved, so \
             there is no period to compare; {code}"
        ),
        remedy: format!(
            "check the census against the resolved model (`--model`), which evaluates a \
             `$(param …)` rate, and give that parameter a value in the launch file; or write \
             a literal rate in {contract_path}, under `nodes.{node}.paths.{path}.trigger`"
        ),
        waiver: None,
    }
}

/// Compare the three documents and emit one verdict per `(node, kind, name)`.
pub fn check(inputs: Inputs<'_>) -> Report {
    let mut notes: Vec<String> = Vec::new();
    let observed = read_census(inputs.census, inputs.remaps, &mut notes);
    let declared = read_contract(inputs.contract);
    let contract_path = inputs.contract_path.clone();
    let mut rows: Vec<Row> = Vec::new();

    let censused: BTreeSet<&str> = observed.iter().map(|n| n.key.as_str()).collect();

    // Which declared endpoints a census row claimed. A declared row nothing
    // claimed is the OVER direction.
    let mut claimed: BTreeSet<(String, Kind, String)> = BTreeSet::new();

    for node in &observed {
        for entity in &node.endpoints {
            let hit = declared.iter().find(|d| {
                d.node == node.key
                    && d.kind == entity.kind
                    && d.wired.as_deref() == Some(entity.name.as_str())
            });
            let Some(decl) = hit else {
                rows.push(missing_in_contract(node, entity, &contract_path));
                continue;
            };
            claimed.insert((decl.node.clone(), decl.kind, decl.alias.clone()));
            rows.extend(compare_facts(
                node,
                entity,
                decl,
                &contract_path,
                &mut notes,
            ));
        }

        // The timers, matched by period. A node's timer has no name on either
        // side: the contract names a PATH and the census names a period, so
        // the pairing is by sorted period and the leftovers are the verdicts.
        let (declared_periods, unresolved) =
            declared_timer_periods(inputs.contract, inputs.timers, &node.key, &node.fqn);
        // An observed period equal to a declared one pairs with it first, so
        // that a timer whose rate is unresolved cannot shift the sorted pairing
        // of the others onto the wrong periods.
        let mut observed_rest: Vec<u64> = Vec::new();
        let mut declared_rest: Vec<&(String, f64, u64)> = declared_periods.iter().collect();
        for observed_ms in node.timer_periods_ms.iter().copied() {
            if let Some(at) = declared_rest
                .iter()
                .position(|(_, _, ms)| *ms == observed_ms)
            {
                let (path, _, _) = declared_rest.remove(at);
                rows.push(Row {
                    node: node.key.clone(),
                    kind: Kind::Timer,
                    name: path.clone(),
                    verdict: Verdict::Confirmed,
                    detail: format!("{observed_ms} ms, as declared"),
                    remedy: String::new(),
                    waiver: None,
                });
            } else {
                observed_rest.push(observed_ms);
            }
        }
        observed_rest.sort_unstable();
        let mut unresolved = unresolved.into_iter();
        let mut left = observed_rest.into_iter().peekable();
        let mut right = declared_rest.into_iter().peekable();
        while left.peek().is_some() || right.peek().is_some() {
            match (left.peek().copied(), right.peek().copied()) {
                (Some(observed_ms), Some((path, rate_hz, declared_ms))) => {
                    left.next();
                    right.next();
                    if observed_ms == *declared_ms {
                        rows.push(Row {
                            node: node.key.clone(),
                            kind: Kind::Timer,
                            name: path.clone(),
                            verdict: Verdict::Confirmed,
                            detail: format!("{observed_ms} ms, as declared"),
                            remedy: String::new(),
                            waiver: None,
                        });
                    } else {
                        rows.push(Row {
                            node: node.key.clone(),
                            kind: Kind::Timer,
                            name: path.clone(),
                            verdict: Verdict::PeriodMismatch,
                            detail: format!(
                                "the code launches this timer at {observed_ms} ms; \
                                 `paths.{path}.trigger.timer.rate: {rate_hz}Hz` declares \
                                 {declared_ms} ms"
                            ),
                            remedy: format!(
                                "in {contract_path}, under `nodes.{}.paths.{path}.trigger`:\n    \
                                 timer: {{ rate: {}Hz }}\nor change the period the code passes \
                                 to {declared_ms}",
                                node.key,
                                round_rate(observed_ms)
                            ),
                            waiver: None,
                        });
                    }
                }
                (Some(observed_ms), None) => {
                    left.next();
                    if let Some(path) = unresolved.next() {
                        rows.push(unresolved_rate(
                            &node.key,
                            &path,
                            Some(observed_ms),
                            &contract_path,
                        ));
                        continue;
                    }
                    rows.push(Row {
                        node: node.key.clone(),
                        kind: Kind::Timer,
                        name: format!("{observed_ms}ms"),
                        verdict: Verdict::MissingInContract,
                        detail: format!(
                            "the code creates a timer at {observed_ms} ms; no path of \
                             `nodes.{}` declares a timer trigger for it",
                            node.key
                        ),
                        remedy: format!(
                            "in {contract_path}, under `nodes.{}.paths`:\n    <path_name>:\n      \
                             trigger: {{ timer: {{ rate: {}Hz }} }}\n      output: [...]",
                            node.key,
                            round_rate(observed_ms)
                        ),
                        waiver: None,
                    });
                }
                (None, Some((path, rate_hz, declared_ms))) => {
                    right.next();
                    rows.push(Row {
                        node: node.key.clone(),
                        kind: Kind::Timer,
                        name: path.clone(),
                        verdict: Verdict::Phantom,
                        detail: format!(
                            "`paths.{path}` declares a timer trigger at {rate_hz} Hz \
                             ({declared_ms} ms); the code creates no such timer"
                        ),
                        remedy: format!(
                            "in {contract_path}, remove `nodes.{}.paths.{path}.trigger.timer` \
                             or give the node the timer it declares",
                            node.key
                        ),
                        waiver: None,
                    });
                }
                (None, None) => break,
            }
        }
        for path in unresolved {
            rows.push(unresolved_rate(&node.key, &path, None, &contract_path));
        }

        if node.guard_conditions > 0 {
            notes.push(format!(
                "{}: {} guard condition(s) observed and not compared -- the contract schema has \
                 no way to declare one, so an absent row here is not a delta",
                node.key, node.guard_conditions
            ));
        }
    }

    // The OVER direction: declared and not claimed.
    for decl in &declared {
        if claimed.contains(&(decl.node.clone(), decl.kind, decl.alias.clone())) {
            continue;
        }
        if !censused.contains(decl.node.as_str()) {
            rows.push(Row {
                node: decl.node.clone(),
                kind: decl.kind,
                name: decl.wired.clone().unwrap_or_else(|| decl.alias.clone()),
                verdict: Verdict::Unobserved,
                detail: format!(
                    "the contract declares this {}; the census never ran `{}`",
                    decl.kind.noun(),
                    decl.node
                ),
                // Issue 2394: the user-tier home is `nros configure --census`.
                remedy: format!(
                    "run `nros configure --census` with an image that launches `{}`, or accept \
                     that this row is unchecked",
                    decl.node
                ),
                waiver: None,
            });
            continue;
        }
        let Some(wired) = decl.wired.clone() else {
            rows.push(Row {
                node: decl.node.clone(),
                kind: decl.kind,
                name: decl.alias.clone(),
                verdict: Verdict::Unwired,
                detail: format!(
                    "`nodes.{}.{}.{}` is declared and no `{}:` entry names \
                     `{}/{}`, so the resolver drops it",
                    decl.node,
                    decl.kind.tag(),
                    decl.alias,
                    wiring_table(decl.kind),
                    decl.node,
                    decl.alias
                ),
                remedy: format!(
                    "in {contract_path}, either wire it under `{}:`:\n    <name>:\n      \
                     type: <package>/<kind>/<Name>\n      {}: [{}/{}]\nor remove \
                     `nodes.{}.{}.{}`",
                    wiring_table(decl.kind),
                    wiring_side(decl.kind),
                    decl.node,
                    decl.alias,
                    decl.node,
                    decl.kind.tag(),
                    decl.alias
                ),
                waiver: None,
            });
            continue;
        };
        rows.push(Row {
            node: decl.node.clone(),
            kind: decl.kind,
            name: wired.clone(),
            verdict: Verdict::Phantom,
            detail: format!(
                "the contract declares and wires this {} as `{}`; the code never created it",
                decl.kind.noun(),
                wired
            ),
            remedy: format!(
                "in {contract_path}, remove `nodes.{}.{}.{}` and its `{}` entry, or give the \
                 code the {} it declares",
                decl.node,
                decl.kind.tag(),
                decl.alias,
                wired,
                decl.kind.noun()
            ),
            waiver: None,
        });
    }

    rows.extend(check_params(
        inputs.census,
        inputs.contract,
        &censused,
        &contract_path,
    ));

    if let Some(inventory) = inputs.inventory {
        notes.extend(inventory_notes(inventory, &rows));
    }

    // The waivers, applied last: a waiver names a ROW, and a row exists only
    // once the join has produced it.
    for row in &mut rows {
        if !row.verdict.waivable() {
            continue;
        }
        if let Some(reason) = inputs.waivers.get(&row.key()) {
            row.waiver = Some(reason.clone());
        }
    }

    rows.sort_by(|a, b| {
        (&a.node, a.kind, &a.name, a.verdict).cmp(&(&b.node, b.kind, &b.name, b.verdict))
    });

    Report {
        rows,
        strict: inputs.strict,
        contract_path,
        notes,
    }
}

fn round_rate(period_ms: u64) -> f64 {
    if period_ms == 0 {
        return 0.0;
    }
    (1000.0 / period_ms as f64 * 100.0).round() / 100.0
}

fn wiring_table(kind: Kind) -> &'static str {
    match kind {
        Kind::Sub | Kind::Pub => "topics",
        Kind::Srv | Kind::Cli => "services",
        _ => "actions",
    }
}

fn wiring_side(kind: Kind) -> &'static str {
    match kind {
        Kind::Sub => "sub",
        Kind::Pub => "pub",
        Kind::Srv | Kind::ActionServer => "server",
        _ => "client",
    }
}

/// The UNDER direction, stated so a person can fix it in one edit: the node,
/// the entity, the file, and both lines the contract needs.
fn missing_in_contract(node: &ObservedNode, entity: &Observed, contract_path: &str) -> Row {
    let alias = entity
        .name
        .rsplit('/')
        .next()
        .unwrap_or(&entity.name)
        .to_string();
    let qos = match entity.depth {
        Some(depth) => format!(" {{ qos: {{ depth: {depth} }} }}"),
        None => " {}".to_string(),
    };
    let type_name = if entity.type_name.is_empty() {
        "<package>/<kind>/<Name>"
    } else {
        entity.type_name.as_str()
    };
    // An action has no node-level key to add (see `read_contract`): the
    // `actions:` wiring row is the one line it needs.
    if matches!(entity.kind, Kind::ActionServer | Kind::ActionClient) {
        return Row {
            node: node.key.clone(),
            kind: entity.kind,
            name: entity.name.clone(),
            verdict: Verdict::MissingInContract,
            detail: format!(
                "the code creates this {} on `{}`; no `actions:` entry names `{}/<alias>` \
                 as its {}",
                entity.kind.noun(),
                entity.name,
                node.key,
                wiring_side(entity.kind),
            ),
            remedy: format!(
                "in {contract_path}, wire it under `actions:` (the alias is the author's; \
                 `{alias}` is this name's last segment):\n    {}:\n      type: {type_name}\n      \
                 {}: [{}/{alias}]",
                entity.name,
                wiring_side(entity.kind),
                node.key,
            ),
            waiver: None,
        };
    }
    Row {
        node: node.key.clone(),
        kind: entity.kind,
        name: entity.name.clone(),
        verdict: Verdict::MissingInContract,
        detail: format!(
            "the code creates this {} on `{}`; no `{}:` row of `nodes.{}` is wired to it, so \
             no `{}:` entry names it either",
            entity.kind.noun(),
            entity.name,
            entity.kind.tag(),
            node.key,
            wiring_table(entity.kind)
        ),
        remedy: format!(
            "in {contract_path}, add under `nodes.{}.{}` (the alias is the author's; `{alias}` \
             is this name's last segment):\n    {alias}:{qos}\nand wire it under \
             `{}`:\n    {}:\n      type: {}\n      {}: [{}/{alias}]",
            node.key,
            entity.kind.tag(),
            wiring_table(entity.kind),
            entity.name,
            type_name,
            wiring_side(entity.kind),
            node.key,
        ),
        waiver: None,
    }
}

/// A recorded or declared reliability word, ranked by the declared-QoS rule.
fn reliability_word_rank(word: &str) -> Option<u8> {
    parse_reliability(word).and_then(reliability_rank)
}

/// A recorded or declared durability word, ranked by the declared-QoS rule.
fn durability_word_rank(word: &str) -> Option<u8> {
    parse_durability(word).and_then(durability_rank)
}

/// Facts that must agree once both sides name the same endpoint.
fn compare_facts(
    node: &ObservedNode,
    entity: &Observed,
    decl: &Declared,
    contract_path: &str,
    notes: &mut Vec<String>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let base = |verdict: Verdict, detail: String, remedy: String| Row {
        node: node.key.clone(),
        kind: entity.kind,
        name: entity.name.clone(),
        verdict,
        detail,
        remedy,
        waiver: None,
    };

    if let Some(declared_type) = decl.type_name.as_deref()
        && !entity.type_name.is_empty()
        && declared_type != entity.type_name
    {
        rows.push(base(
            Verdict::TypeMismatch,
            format!(
                "the code's message type is `{}`; `topics.{}.type` says `{declared_type}`",
                entity.type_name, entity.name
            ),
            format!(
                "in {contract_path}, under `{}.{}`:\n    type: {}",
                wiring_table(entity.kind),
                entity.name,
                entity.type_name
            ),
        ));
    }

    // GitHub #6514 -- the declared-QoS rule the executor applies at
    // registration, and `contract_join` at build: ONE rule
    // (`declared_qos_rule`), so the census check refuses exactly what boot
    // would refuse. A deeper declaration than the code asks is refused; a
    // shallower one is taken at boot with a warning, which is a note here.
    if let (Some(observed), Some(declared)) = (entity.depth, decl.qos.depth)
        && observed != declared
        && !depth_refused(observed, declared)
    {
        notes.push(format!(
            "{}: {} `{}`: the code asks history depth {observed}; the build reserved \
             {declared}; taken at boot. Raise `nodes.{}.{}.{}.qos.depth` to keep more",
            node.key,
            entity.kind.noun(),
            entity.name,
            decl.node,
            decl.kind.tag(),
            decl.alias
        ));
    }
    if let (Some(observed), Some(declared)) = (entity.depth, decl.qos.depth)
        && depth_refused(observed, declared)
    {
        rows.push(base(
            Verdict::DepthMismatch,
            format!(
                "the code passes history depth {observed}; the contract declares {declared}, \
                 deeper: taking it would widen a queue the code narrowed"
            ),
            format!(
                "in {contract_path}, under `nodes.{}.{}.{}`:\n    qos: {{ depth: {observed} }}\n\
                 or change the depth the code passes to {declared}",
                decl.node,
                decl.kind.tag(),
                decl.alias
            ),
        ));
    }

    // Reliability and durability are request-vs-offered matched, so which
    // direction is refused depends on the role (`policy_verdict`). An endpoint
    // that is neither a publisher nor a subscription has no rule at boot, and
    // `contract_join` compares none, so a difference there is a note.
    let role = match entity.kind {
        Kind::Pub => Some(Role::Publisher),
        Kind::Sub => Some(Role::Subscription),
        _ => None,
    };
    for (what, observed, declared, rank) in [
        (
            "reliability",
            &entity.reliability,
            &decl.qos.reliability,
            reliability_word_rank as fn(&str) -> Option<u8>,
        ),
        (
            "durability",
            &entity.durability,
            &decl.qos.durability,
            durability_word_rank,
        ),
    ] {
        let (Some(observed), Some(declared)) = (observed.as_deref(), declared.as_deref()) else {
            continue;
        };
        if observed == declared {
            continue;
        }
        let verdict = match role {
            Some(role) => policy_verdict(role, rank(observed), rank(declared)),
            None => PolicyVerdict::Take,
        };
        match verdict {
            PolicyVerdict::Refuse => rows.push(base(
                Verdict::QosMismatch,
                format!(
                    "the code passes {what} `{observed}`; the contract declares `{declared}`: \
                     taking it would {}",
                    role.map_or("change what the code asked", Role::refusal_reason)
                ),
                format!(
                    "in {contract_path}, under `nodes.{}.{}.{}.qos`:\n    {what}: {observed}",
                    decl.node,
                    decl.kind.tag(),
                    decl.alias
                ),
            )),
            PolicyVerdict::Take => notes.push(format!(
                "{}: {} `{}`: the code passes {what} `{observed}`; the build reserved \
                 `{declared}`; taken at boot",
                node.key,
                entity.kind.noun(),
                entity.name
            )),
            PolicyVerdict::TakeSilently => {}
        }
    }

    // History is no part of the declared-QoS rule: `keep_all` against a
    // declared `keep_last` prices a different arena, so it stays an error.
    if let (Some(observed), Some(declared)) =
        (entity.history.as_deref(), decl.qos.history.as_deref())
        && observed != declared
    {
        rows.push(base(
            Verdict::QosMismatch,
            format!("the code passes history `{observed}`; the contract declares `{declared}`"),
            format!(
                "in {contract_path}, under `nodes.{}.{}.{}.qos`:\n    history: {observed}",
                decl.node,
                decl.kind.tag(),
                decl.alias
            ),
        ));
    }

    if rows.is_empty() {
        rows.push(base(
            Verdict::Confirmed,
            format!(
                "declared as `nodes.{}.{}.{}`",
                decl.node,
                decl.kind.tag(),
                decl.alias
            ),
            String::new(),
        ));
    }
    rows
}

/// The parameter half. Its two directions are the same two, under their own
/// verdict names because the remedy is a different block of the same file.
fn check_params(
    census: &Value,
    contract: &Manifest,
    censused: &BTreeSet<&str>,
    contract_path: &str,
) -> Vec<Row> {
    let observed = read_census_params(census);
    let mut rows = Vec::new();
    let mut claimed: BTreeSet<(String, String)> = BTreeSet::new();

    for (node, name, ty) in &observed {
        let Some(decl) = contract.nodes.get(node) else {
            continue;
        };
        // `params:` absent is "not stated", which is a different statement
        // from `params: {}` ("declares none"). Not stated means this check has
        // nothing to compare, and guessing here would turn a silence into an
        // accusation.
        let Some(params) = decl.params.as_ref() else {
            continue;
        };
        let Some(declared) = params.get(name) else {
            rows.push(Row {
                node: node.clone(),
                kind: Kind::Param,
                name: name.clone(),
                verdict: Verdict::ParamMissingInContract,
                detail: format!(
                    "the code declares parameter `{name}` ({ty}); `nodes.{node}.params` does not"
                ),
                remedy: format!(
                    "in {contract_path}, add under `nodes.{node}.params`:\n    {name}: \
                     {{ type: {ty} }}"
                ),
                waiver: None,
            });
            continue;
        };
        claimed.insert((node.clone(), name.clone()));
        let declared_word = param_type_word(declared.ty);
        if declared_word != ty {
            rows.push(Row {
                node: node.clone(),
                kind: Kind::Param,
                name: name.clone(),
                verdict: Verdict::ParamTypeMismatch,
                detail: format!(
                    "the code declares `{name}` as {ty}; the contract declares {declared_word}"
                ),
                remedy: format!(
                    "in {contract_path}, under `nodes.{node}.params.{name}`:\n    type: {ty}"
                ),
                waiver: None,
            });
        } else {
            rows.push(Row {
                node: node.clone(),
                kind: Kind::Param,
                name: name.clone(),
                verdict: Verdict::Confirmed,
                detail: format!("declared as `nodes.{node}.params.{name}: {{ type: {ty} }}`"),
                remedy: String::new(),
                waiver: None,
            });
        }
    }

    // Issue 2589 -- a parameter the code reads by name and never declares.
    // A read carries no type, so it claims the row and nothing more: no type
    // comparison, and a read of a name the contract does not declare is left
    // alone (a launch value for it is already refused at resolve time).
    for (node, name) in read_census_param_reads(census) {
        let key = (node.clone(), name.clone());
        if claimed.contains(&key) {
            continue;
        }
        let Some(declared) = contract
            .nodes
            .get(&node)
            .and_then(|d| d.params.as_ref())
            .and_then(|p| p.get(&name))
        else {
            continue;
        };
        rows.push(Row {
            node: node.clone(),
            kind: Kind::Param,
            name: name.clone(),
            verdict: Verdict::Confirmed,
            detail: format!(
                "read by name as `nodes.{node}.params.{name}` ({}); a read states no type",
                param_type_word(declared.ty)
            ),
            remedy: String::new(),
            waiver: None,
        });
        claimed.insert(key);
    }

    for (node, decl) in &contract.nodes {
        let Some(params) = decl.params.as_ref() else {
            continue;
        };
        for (name, param) in params {
            if claimed.contains(&(node.clone(), name.clone())) {
                continue;
            }
            if !censused.contains(node.as_str()) {
                rows.push(Row {
                    node: node.clone(),
                    kind: Kind::Param,
                    name: name.clone(),
                    verdict: Verdict::Unobserved,
                    detail: format!(
                        "the contract declares parameter `{name}`; the census never ran `{node}`"
                    ),
                    // Issue 2394: the user-tier home is `nros configure --census`.
                    remedy: format!(
                        "run `nros configure --census` with an image that launches `{node}`"
                    ),
                    waiver: None,
                });
                continue;
            }
            rows.push(Row {
                node: node.clone(),
                kind: Kind::Param,
                name: name.clone(),
                verdict: Verdict::ParamPhantom,
                detail: format!(
                    "`nodes.{node}.params.{name}` ({}) names a parameter the code never \
                     declares, so a launch value for it can reach nothing",
                    param_type_word(param.ty)
                ),
                remedy: format!("in {contract_path}, remove `nodes.{node}.params.{name}`"),
                waiver: None,
            });
        }
    }

    rows
}

/// What the DERIVED view adds. It is not a fourth opinion about an endpoint:
/// it is the record of what the pools were actually sized from, so a refusal
/// can say what the image would have been built with.
fn inventory_notes(inventory: &Value, rows: &[Row]) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(status) = inventory.get("status").and_then(Value::as_str)
        && status != "derived"
    {
        notes.push(format!(
            "the entity inventory is `{status}`, so no pool size was derived from this contract \
             at all"
        ));
        return notes;
    }
    let short = rows
        .iter()
        .filter(|r| r.verdict == Verdict::MissingInContract)
        .count();
    if short > 0
        && let Some(max_cbs) = inventory.get("max_cbs").and_then(Value::as_u64)
    {
        notes.push(format!(
            "the inventory derived max_cbs = {max_cbs} from this contract; {short} row(s) the \
             code creates are not in it, so the executor arena is sized short"
        ));
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The safety island's contract, reproduced in tree: four C++ nodes, 11
    /// subscriptions, 14 publishers, 2 service servers, 2 service clients, 4
    /// timers and 21 parameters. Comments trimmed; every declaration kept.
    ///
    /// This is the acceptance fixture and not a minimal one on purpose. The
    /// defect this phase exists for was found on THIS contract, and a
    /// three-row fixture would not have shown that the omission (E3a) is
    /// invisible to every other host layer.
    const ISLAND_CONTRACT: &str = r#"
version: 1

nodes:
  mrm_comfortable_stop_operator:
    params:
      update_rate: { type: integer }
      min_acceleration: { type: double }
      max_jerk: { type: double }
      min_jerk: { type: double }
    srv:
      operate: {}
    paths:
      on_timer:
        trigger: { timer: { rate: 10Hz } }
        output: [status]
    pub:
      max_velocity_candidates: { min_rate: 10Hz }
      clear_velocity_limit: { min_rate: 10Hz }
      status: { min_rate: 10Hz }

  mrm_emergency_stop_operator:
    params:
      update_rate: { type: integer }
      target_acceleration: { type: double }
      target_jerk: { type: double }
    srv:
      operate: {}
    paths:
      on_timer:
        trigger: { timer: { rate: 30Hz } }
        output: [emergency_control_cmd, status]
    sub:
      control_cmd: { min_rate: 30Hz, qos: { depth: 1 }, sampled: true }
    pub:
      emergency_control_cmd: { min_rate: 30Hz }
      status: { min_rate: 30Hz }

  mrm_handler:
    params:
      update_rate: { type: integer }
      timeout_operation_mode_availability: { type: double }
      timeout_call_mrm_behavior: { type: double }
      timeout_cancel_mrm_behavior: { type: double }
      use_emergency_holding: { type: bool }
      timeout_emergency_recovery: { type: double }
      use_parking_after_stopped: { type: bool }
      use_pull_over: { type: bool }
      use_comfortable_stop: { type: bool }
      turning_hazard_on.emergency: { type: bool }
      turning_indicator_on.emergency: { type: bool }
    cli:
      comfortable_stop_operate: {}
      emergency_stop_operate: {}
    paths:
      on_timer:
        trigger: { timer: { rate: 10Hz } }
        output:
          - mrm_state
          - turn_indicators_cmd
          - hazard_lights_cmd
          - gear_cmd_out
          - emergency_holding
    sub:
      operation_mode_availability: { min_rate: 10Hz, qos: { depth: 1 } }
      kinematic_state: { min_rate: 10Hz, qos: { depth: 1 } }
      control_mode: { min_rate: 10Hz, qos: { depth: 1 } }
      comfortable_stop_status: { min_rate: 10Hz, qos: { depth: 1 } }
      emergency_stop_status: { min_rate: 10Hz, qos: { depth: 1 } }
      gear_cmd_in: { min_rate: 10Hz, qos: { depth: 1 } }
      operation_mode_state: { min_rate: 10Hz, qos: { depth: 1 } }
    pub:
      mrm_state: { min_rate: 10Hz }
      gear_cmd_out: { min_rate: 10Hz }
      hazard_lights_cmd: { min_rate: 10Hz }
      turn_indicators_cmd: { min_rate: 10Hz }
      emergency_holding: { min_rate: 10Hz }

  stop_mode_operator:
    params:
      rate: { type: double }
      stop_hold_acceleration: { type: double }
      enable_auto_parking: { type: bool }
    paths:
      on_timer:
        trigger: { timer: { rate: 30Hz } }
        output: [control, gear, turn_indicators, hazard_lights]
    sub:
      steering_status: { min_rate: 30Hz, qos: { depth: 1 } }
      velocity_status: { min_rate: 30Hz, qos: { depth: 1 } }
      route_state: { min_rate: 30Hz, qos: { depth: 1 } }
    pub:
      control: { min_rate: 30Hz }
      gear: { min_rate: 30Hz }
      hazard_lights: { min_rate: 30Hz }
      turn_indicators: { min_rate: 30Hz }

topics:
  /system/mrm/comfortable_stop/status:
    type: tier4_system_msgs/msg/MrmBehaviorStatus
    pub: [mrm_comfortable_stop_operator/status]
    sub: [mrm_handler/comfortable_stop_status]
    rate: 10Hz
  /system/mrm/emergency_stop/status:
    type: tier4_system_msgs/msg/MrmBehaviorStatus
    pub: [mrm_emergency_stop_operator/status]
    sub: [mrm_handler/emergency_stop_status]
    rate: 30Hz
  /control/command/control_cmd:
    type: autoware_control_msgs/msg/Control
    external: pub
    sub: [mrm_emergency_stop_operator/control_cmd]
    rate: 30Hz
  /system/operation_mode/availability:
    type: tier4_system_msgs/msg/OperationModeAvailability
    external: pub
    sub: [mrm_handler/operation_mode_availability]
    rate: 10Hz
  /localization/kinematic_state:
    type: nav_msgs/msg/Odometry
    external: pub
    sub: [mrm_handler/kinematic_state]
    rate: 10Hz
  /vehicle/status/control_mode:
    type: autoware_vehicle_msgs/msg/ControlModeReport
    external: pub
    sub: [mrm_handler/control_mode]
    rate: 10Hz
  /control/command/gear_cmd:
    type: autoware_vehicle_msgs/msg/GearCommand
    external: pub
    sub: [mrm_handler/gear_cmd_in]
    rate: 10Hz
  /api/operation_mode/state:
    type: autoware_adapi_v1_msgs/msg/OperationModeState
    external: pub
    sub: [mrm_handler/operation_mode_state]
    rate: 10Hz
  /vehicle/status/steering_status:
    type: autoware_vehicle_msgs/msg/SteeringReport
    external: pub
    sub: [stop_mode_operator/steering_status]
    rate: 30Hz
  /vehicle/status/velocity_status:
    type: autoware_vehicle_msgs/msg/VelocityReport
    external: pub
    sub: [stop_mode_operator/velocity_status]
    rate: 30Hz
  /planning/route_state:
    type: autoware_planning_msgs/msg/RouteState
    external: pub
    sub: [stop_mode_operator/route_state]
    rate: 30Hz
  /planning/scenario_planning/max_velocity_candidates:
    type: autoware_internal_planning_msgs/msg/VelocityLimit
    external: sub
    pub: [mrm_comfortable_stop_operator/max_velocity_candidates]
    rate: 10Hz
  /planning/scenario_planning/clear_velocity_limit:
    type: autoware_internal_planning_msgs/msg/VelocityLimitClearCommand
    external: sub
    pub: [mrm_comfortable_stop_operator/clear_velocity_limit]
    rate: 10Hz
  /system/emergency/control_cmd:
    type: autoware_control_msgs/msg/Control
    external: sub
    pub: [mrm_emergency_stop_operator/emergency_control_cmd]
    rate: 30Hz
  /system/fail_safe/mrm_state:
    type: autoware_adapi_v1_msgs/msg/MrmState
    external: sub
    pub: [mrm_handler/mrm_state]
    rate: 10Hz
  /system/emergency/gear_cmd:
    type: autoware_vehicle_msgs/msg/GearCommand
    external: sub
    pub: [mrm_handler/gear_cmd_out]
    rate: 10Hz
  /system/emergency/hazard_lights_cmd:
    type: autoware_vehicle_msgs/msg/HazardLightsCommand
    external: sub
    pub: [mrm_handler/hazard_lights_cmd]
    rate: 10Hz
  /system/emergency/turn_indicators_cmd:
    type: autoware_vehicle_msgs/msg/TurnIndicatorsCommand
    external: sub
    pub: [mrm_handler/turn_indicators_cmd]
    rate: 10Hz
  /system/fail_safe/emergency_holding:
    type: tier4_system_msgs/msg/EmergencyHoldingState
    external: sub
    pub: [mrm_handler/emergency_holding]
    rate: 10Hz
  /system/stop_mode/control:
    type: autoware_control_msgs/msg/Control
    external: sub
    pub: [stop_mode_operator/control]
    rate: 30Hz
  /system/stop_mode/gear:
    type: autoware_vehicle_msgs/msg/GearCommand
    external: sub
    pub: [stop_mode_operator/gear]
    rate: 30Hz
  /system/stop_mode/hazard_lights:
    type: autoware_vehicle_msgs/msg/HazardLightsCommand
    external: sub
    pub: [stop_mode_operator/hazard_lights]
    rate: 30Hz
  /system/stop_mode/turn_indicators:
    type: autoware_vehicle_msgs/msg/TurnIndicatorsCommand
    external: sub
    pub: [stop_mode_operator/turn_indicators]
    rate: 30Hz

services:
  /system/mrm/comfortable_stop/operate:
    type: tier4_system_msgs/srv/OperateMrm
    server: [mrm_comfortable_stop_operator/operate]
    client: [mrm_handler/comfortable_stop_operate]
  /system/mrm/emergency_stop/operate:
    type: tier4_system_msgs/srv/OperateMrm
    server: [mrm_emergency_stop_operator/operate]
    client: [mrm_handler/emergency_stop_operate]
"#;

    const CONTRACT_PATH: &str = "src/safety_island_bringup/launch/safety_island.contract.yaml";

    fn manifest(yaml: &str) -> Manifest {
        ros_launch_manifest_types::parse_manifest_str(yaml).expect("the fixture contract parses")
    }

    /// One endpoint row in the recorder's shape: the topic AS THE CODE WROTE
    /// IT (absolute on the island) and the interface split the way
    /// `parse_interface` splits it.
    fn endpoint(name_field: &str, topic: &str, ty: &str, depth: u32) -> Value {
        let (package, leaf) = ty.split_once('/').unwrap_or(("", ty));
        json!({
            "id": topic,
            name_field: { "value": topic, "kind": "absolute" },
            "interface": { "package": package, "name": leaf, "kind": "message" },
            "qos": {
                "reliability": "reliable",
                "durability": "volatile",
                "history": "keep_last",
                "depth": depth,
                "liveliness": "system_default",
            },
        })
    }

    fn node(name: &str, period_ms: u64) -> Value {
        json!({
            "id": name,
            "unresolved_name": { "value": name, "kind": "relative" },
            "namespace": null,
            "publishers": [],
            "subscribers": [],
            "services": [],
            "service_clients": [],
            "actions": [],
            "action_clients": [],
            "timers": [ { "id": "on_timer", "kind": "wall", "period_ms": period_ms } ],
        })
    }

    fn push(node: &mut Value, field: &str, row: Value) {
        node.get_mut(field)
            .and_then(Value::as_array_mut)
            .expect("the field exists")
            .push(row);
    }

    fn param(node: &str, name: &str, ty: &str) -> Value {
        json!({ "node": node, "name": name, "type": ty })
    }

    /// The census the island's native entry writes: 11 / 14 / 2 / 2 / 4 / 21.
    fn island_census() -> Value {
        let mut comfortable = node("mrm_comfortable_stop_operator", 100);
        push(
            &mut comfortable,
            "services",
            endpoint(
                "unresolved_name",
                "/system/mrm/comfortable_stop/operate",
                "tier4_system_msgs/srv/OperateMrm",
                10,
            ),
        );
        for (topic, ty) in [
            (
                "/planning/scenario_planning/max_velocity_candidates",
                "autoware_internal_planning_msgs/msg/VelocityLimit",
            ),
            (
                "/planning/scenario_planning/clear_velocity_limit",
                "autoware_internal_planning_msgs/msg/VelocityLimitClearCommand",
            ),
            (
                "/system/mrm/comfortable_stop/status",
                "tier4_system_msgs/msg/MrmBehaviorStatus",
            ),
        ] {
            push(
                &mut comfortable,
                "publishers",
                endpoint("unresolved_topic", topic, ty, 10),
            );
        }

        let mut emergency = node("mrm_emergency_stop_operator", 33);
        push(
            &mut emergency,
            "subscribers",
            endpoint(
                "unresolved_topic",
                "/control/command/control_cmd",
                "autoware_control_msgs/msg/Control",
                1,
            ),
        );
        push(
            &mut emergency,
            "services",
            endpoint(
                "unresolved_name",
                "/system/mrm/emergency_stop/operate",
                "tier4_system_msgs/srv/OperateMrm",
                10,
            ),
        );
        for (topic, ty) in [
            (
                "/system/emergency/control_cmd",
                "autoware_control_msgs/msg/Control",
            ),
            (
                "/system/mrm/emergency_stop/status",
                "tier4_system_msgs/msg/MrmBehaviorStatus",
            ),
        ] {
            push(
                &mut emergency,
                "publishers",
                endpoint("unresolved_topic", topic, ty, 10),
            );
        }

        let mut handler = node("mrm_handler", 100);
        for (topic, ty) in [
            (
                "/system/operation_mode/availability",
                "tier4_system_msgs/msg/OperationModeAvailability",
            ),
            ("/localization/kinematic_state", "nav_msgs/msg/Odometry"),
            (
                "/vehicle/status/control_mode",
                "autoware_vehicle_msgs/msg/ControlModeReport",
            ),
            (
                "/system/mrm/comfortable_stop/status",
                "tier4_system_msgs/msg/MrmBehaviorStatus",
            ),
            (
                "/system/mrm/emergency_stop/status",
                "tier4_system_msgs/msg/MrmBehaviorStatus",
            ),
            (
                "/control/command/gear_cmd",
                "autoware_vehicle_msgs/msg/GearCommand",
            ),
            // The seventh. The CMakeLists ENTITIES list omitted it and so,
            // later, did the contract row that replaced that list.
            (
                "/api/operation_mode/state",
                "autoware_adapi_v1_msgs/msg/OperationModeState",
            ),
        ] {
            push(
                &mut handler,
                "subscribers",
                endpoint("unresolved_topic", topic, ty, 1),
            );
        }
        for name in [
            "/system/mrm/comfortable_stop/operate",
            "/system/mrm/emergency_stop/operate",
        ] {
            push(
                &mut handler,
                "service_clients",
                endpoint(
                    "unresolved_name",
                    name,
                    "tier4_system_msgs/srv/OperateMrm",
                    10,
                ),
            );
        }
        for (topic, ty) in [
            (
                "/system/fail_safe/mrm_state",
                "autoware_adapi_v1_msgs/msg/MrmState",
            ),
            (
                "/system/emergency/gear_cmd",
                "autoware_vehicle_msgs/msg/GearCommand",
            ),
            (
                "/system/emergency/hazard_lights_cmd",
                "autoware_vehicle_msgs/msg/HazardLightsCommand",
            ),
            (
                "/system/emergency/turn_indicators_cmd",
                "autoware_vehicle_msgs/msg/TurnIndicatorsCommand",
            ),
            (
                "/system/fail_safe/emergency_holding",
                "tier4_system_msgs/msg/EmergencyHoldingState",
            ),
        ] {
            push(
                &mut handler,
                "publishers",
                endpoint("unresolved_topic", topic, ty, 10),
            );
        }

        let mut stop_mode = node("stop_mode_operator", 33);
        for (topic, ty) in [
            (
                "/vehicle/status/steering_status",
                "autoware_vehicle_msgs/msg/SteeringReport",
            ),
            (
                "/vehicle/status/velocity_status",
                "autoware_vehicle_msgs/msg/VelocityReport",
            ),
            (
                "/planning/route_state",
                "autoware_planning_msgs/msg/RouteState",
            ),
        ] {
            push(
                &mut stop_mode,
                "subscribers",
                endpoint("unresolved_topic", topic, ty, 1),
            );
        }
        for (topic, ty) in [
            (
                "/system/stop_mode/control",
                "autoware_control_msgs/msg/Control",
            ),
            (
                "/system/stop_mode/gear",
                "autoware_vehicle_msgs/msg/GearCommand",
            ),
            (
                "/system/stop_mode/hazard_lights",
                "autoware_vehicle_msgs/msg/HazardLightsCommand",
            ),
            (
                "/system/stop_mode/turn_indicators",
                "autoware_vehicle_msgs/msg/TurnIndicatorsCommand",
            ),
        ] {
            push(
                &mut stop_mode,
                "publishers",
                endpoint("unresolved_topic", topic, ty, 10),
            );
        }

        let parameters: Vec<Value> = [
            ("mrm_comfortable_stop_operator", "update_rate", "integer"),
            (
                "mrm_comfortable_stop_operator",
                "min_acceleration",
                "double",
            ),
            ("mrm_comfortable_stop_operator", "max_jerk", "double"),
            ("mrm_comfortable_stop_operator", "min_jerk", "double"),
            ("mrm_emergency_stop_operator", "update_rate", "integer"),
            (
                "mrm_emergency_stop_operator",
                "target_acceleration",
                "double",
            ),
            ("mrm_emergency_stop_operator", "target_jerk", "double"),
            ("mrm_handler", "update_rate", "integer"),
            (
                "mrm_handler",
                "timeout_operation_mode_availability",
                "double",
            ),
            ("mrm_handler", "timeout_call_mrm_behavior", "double"),
            ("mrm_handler", "timeout_cancel_mrm_behavior", "double"),
            ("mrm_handler", "use_emergency_holding", "bool"),
            ("mrm_handler", "timeout_emergency_recovery", "double"),
            ("mrm_handler", "use_parking_after_stopped", "bool"),
            ("mrm_handler", "use_pull_over", "bool"),
            ("mrm_handler", "use_comfortable_stop", "bool"),
            ("mrm_handler", "turning_hazard_on.emergency", "bool"),
            ("mrm_handler", "turning_indicator_on.emergency", "bool"),
            ("stop_mode_operator", "rate", "double"),
            ("stop_mode_operator", "stop_hold_acceleration", "double"),
            ("stop_mode_operator", "enable_auto_parking", "bool"),
        ]
        .iter()
        .map(|(n, name, ty)| param(n, name, ty))
        .collect();

        json!({
            "schema": "nros.entity_census/1",
            "entry": "island_entry",
            "census": {
                "version": 2,
                "nodes": [comfortable, emergency, handler, stop_mode],
                "parameters": parameters,
            },
        })
    }

    fn no_waivers() -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    fn run(census: &Value, contract: &Manifest, waivers: &BTreeMap<String, String>) -> Report {
        check(Inputs {
            census,
            contract,
            contract_path: CONTRACT_PATH.to_string(),
            inventory: None,
            waivers,
            strict: false,
            timers: &DeclaredTimers::default(),
            remaps: &NodeRemaps::default(),
        })
    }

    // GitHub #5308 -- a bringup whose launch includes a second node
    // launch carries one contract per launch; the model folds in both.
    const TALKER_CONTRACT: &str = r#"
version: 1
nodes:
  talker:
    paths:
      on_timer:
        trigger: { timer: { rate: 10Hz } }
        output: [chatter]
    pub:
      chatter: { min_rate: 10Hz }
topics:
  /chatter:
    type: std_msgs/msg/String
    pub: [talker/chatter]
"#;
    const LISTENER_CONTRACT: &str = r#"
version: 1
nodes:
  listener:
    sub:
      chatter: {}
topics:
  /chatter:
    type: std_msgs/msg/String
    sub: [listener/chatter]
"#;

    fn talker_listener_census() -> Value {
        let mut talker = node("talker", 100);
        push(
            &mut talker,
            "publishers",
            endpoint("unresolved_topic", "/chatter", "std_msgs/msg/String", 10),
        );
        let mut listener = node("listener", 100);
        listener["timers"] = json!([]);
        push(
            &mut listener,
            "subscribers",
            endpoint("unresolved_topic", "/chatter", "std_msgs/msg/String", 10),
        );
        json!({ "census": { "nodes": [talker, listener], "parameters": [] } })
    }

    fn two_contracts(second: &str) -> Vec<(String, Manifest)> {
        vec![
            (
                "launch/talker.contract.yaml".to_string(),
                manifest(TALKER_CONTRACT),
            ),
            (
                "launch/listener.contract.yaml".to_string(),
                manifest(second),
            ),
        ]
    }

    // GitHub #6507 -- the census records the WRITTEN name; the launch remaps
    // turn it into the name the contract states.

    fn run_with_remaps(census: &Value, contract: &Manifest, remaps: &NodeRemaps) -> Report {
        check(Inputs {
            census,
            contract,
            contract_path: CONTRACT_PATH.to_string(),
            inventory: None,
            waivers: &no_waivers(),
            strict: false,
            timers: &DeclaredTimers::default(),
            remaps,
        })
    }

    /// A census row as the C/C++ recorder writes it since #6246: the written
    /// spelling and its kind.
    fn written(name_field: &str, value: &str, kind: &str, ty: &str) -> Value {
        let mut row = endpoint(name_field, value, ty, 10);
        row[name_field] = json!({ "value": value, "kind": kind });
        row
    }

    fn remaps(rows: &[(&str, &str, &str)]) -> NodeRemaps {
        let mut out = NodeRemaps::default();
        for (fqn, from, to) in rows {
            out.insert(fqn, [(from.to_string(), to.to_string())]);
        }
        out
    }

    fn untimed(name: &str) -> Value {
        let mut n = node(name, 0);
        n["timers"] = json!([]);
        n
    }

    const READING: &str = "tutorial_msgs/msg/Reading";

    /// The book's tutorial: `<remap from="/reading" to="/sensor/reading"/>`
    /// on both nodes, and a contract that names the remapped topic.
    const SENSOR_CONTRACT: &str = r#"
version: 1
nodes:
  sensor_node:
    pub:
      reading: {}
  monitor_node:
    sub:
      reading: {}
topics:
  /sensor/reading:
    type: tutorial_msgs/msg/Reading
    pub: [sensor_node/reading]
    sub: [monitor_node/reading]
"#;

    fn sensor_census() -> Value {
        let mut sensor = untimed("sensor_node");
        push(
            &mut sensor,
            "publishers",
            written("unresolved_topic", "/reading", "absolute", READING),
        );
        let mut monitor = untimed("monitor_node");
        push(
            &mut monitor,
            "subscribers",
            written("unresolved_topic", "/reading", "absolute", READING),
        );
        json!({ "census": { "nodes": [sensor, monitor], "parameters": [] } })
    }

    #[test]
    fn a_launch_remap_resolves_the_written_name_to_the_contracts_topic() {
        let contract = manifest(SENSOR_CONTRACT);
        let census = sensor_census();
        let rules = remaps(&[
            ("/sensor_node", "/reading", "/sensor/reading"),
            ("/monitor_node", "/reading", "/sensor/reading"),
        ]);
        let report = run_with_remaps(&census, &contract, &rules);
        assert_eq!(report.errors(), 0, "{}", report.render());
        assert_eq!(report.warnings(), 0, "{}", report.render());
        assert_eq!(
            report.of(Verdict::Confirmed).count(),
            2,
            "{}",
            report.render()
        );
        assert!(report.notes.is_empty(), "{:?}", report.notes);

        // The remap step is what makes it pass: without the rules the same
        // census is the four errors the tutorial hit.
        let without = run_with_remaps(&census, &contract, &NodeRemaps::default());
        assert_eq!(
            without.of(Verdict::MissingInContract).count(),
            2,
            "{}",
            without.render()
        );
        assert_eq!(
            without.of(Verdict::Phantom).count(),
            2,
            "{}",
            without.render()
        );
    }

    #[test]
    fn a_relative_rule_resolves_under_a_namespaced_node() {
        let contract = manifest(
            r#"
version: 1
nodes:
  talker:
    pub:
      out: {}
topics:
  /robot/out:
    type: std_msgs/msg/String
    pub: [talker/out]
"#,
        );
        let mut talker = untimed("talker");
        talker["namespace"] = json!("/robot");
        push(
            &mut talker,
            "publishers",
            written(
                "unresolved_topic",
                "chatter",
                "relative",
                "std_msgs/msg/String",
            ),
        );
        let census = json!({ "census": { "nodes": [talker], "parameters": [] } });
        // Both sides of the rule are relative: `chatter` and `out` expand under `/robot`.
        let rules = remaps(&[("/robot/talker", "chatter", "out")]);
        let report = run_with_remaps(&census, &contract, &rules);
        assert_eq!(report.errors(), 0, "{}", report.render());
        assert_eq!(
            report.of(Verdict::Confirmed).count(),
            1,
            "{}",
            report.render()
        );
    }

    /// GitHub #6507 -- the reader against the REAL recorder's output, not a
    /// hand-built row. The golden probe sidecar is written by the recorder's
    /// own serializer (`nros::node_metadata`'s
    /// `the_golden_probe_sidecar_is_what_the_recorder_writes` fails when the two
    /// differ), so a spelling the reader and the recorder disagree on fails
    /// here. A hand-built `{"value": "x", "kind": "private"}` is how the
    /// `~/~/x` defect passed.
    #[test]
    fn the_reader_resolves_the_recorders_own_rows() {
        let golden: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/orchestration/probe_sidecar_golden.json"
        ))
        .expect("the golden sidecar is JSON");
        let mut notes = Vec::new();
        let nodes = read_census(&golden, &NodeRemaps::default(), &mut notes);
        let planner = nodes
            .iter()
            .find(|n| n.key == "planner")
            .expect("the golden sidecar's planner node");
        assert_eq!(planner.fqn, "/demo/planner");
        let mut got: Vec<(Kind, &str)> = planner
            .endpoints
            .iter()
            .map(|e| (e.kind, e.name.as_str()))
            .collect();
        got.sort();
        let mut want = vec![
            (Kind::Pub, "/demo/path"),           // relative
            (Kind::Sub, "/odom"),                // absolute
            (Kind::Srv, "/demo/planner/reset"),  // private `~/reset`
            (Kind::ActionServer, "/demo/route"), // relative
            (Kind::ActionClient, "/fibonacci"),  // absolute
            (Kind::Cli, "/add_two_ints"),        // absolute
            (Kind::Cli, "/sum"),                 // v15: with a reply callback
        ];
        want.sort();
        assert_eq!(
            got, want,
            "the infra rows (`/rosout`, get_parameters) are excluded"
        );
        assert!(notes.is_empty(), "{notes:?}");
    }

    /// The recorder files a private name with its `~/`
    /// (`{"value": "~/status", "kind": "private"}`); with no remap it resolves
    /// under the node's fully qualified name, once.
    #[test]
    fn a_private_name_as_recorded_resolves_under_the_node_fqn() {
        let contract = manifest(
            r#"
version: 1
nodes:
  talker:
    pub:
      status: {}
topics:
  /robot/talker/status:
    type: std_msgs/msg/String
    pub: [talker/status]
"#,
        );
        let mut talker = untimed("talker");
        talker["namespace"] = json!("/robot");
        push(
            &mut talker,
            "publishers",
            written(
                "unresolved_topic",
                "~/status",
                "private",
                "std_msgs/msg/String",
            ),
        );
        let census = json!({ "census": { "nodes": [talker], "parameters": [] } });
        let report = run_with_remaps(&census, &contract, &NodeRemaps::default());
        assert_eq!(report.errors(), 0, "{}", report.render());
        assert_eq!(
            report.of(Verdict::Confirmed).count(),
            1,
            "{}",
            report.render()
        );
    }

    #[test]
    fn a_private_rule_resolves_against_the_node_fqn() {
        let contract = manifest(
            r#"
version: 1
nodes:
  talker:
    pub:
      x: {}
topics:
  /wire:
    type: std_msgs/msg/String
    pub: [talker/x]
"#,
        );
        let mut talker = untimed("talker");
        push(
            &mut talker,
            "publishers",
            written("unresolved_topic", "~/x", "private", "std_msgs/msg/String"),
        );
        let census = json!({ "census": { "nodes": [talker], "parameters": [] } });
        let rules = remaps(&[("/talker", "~/x", "/wire")]);
        let report = run_with_remaps(&census, &contract, &rules);
        assert_eq!(report.errors(), 0, "{}", report.render());
        assert_eq!(
            report.of(Verdict::Confirmed).count(),
            1,
            "{}",
            report.render()
        );
    }

    #[test]
    fn a_nodes_rule_does_not_rename_a_sibling() {
        let contract = manifest(
            r#"
version: 1
nodes:
  talker:
    pub:
      chatter: {}
  listener:
    sub:
      chatter: {}
topics:
  /remapped:
    type: std_msgs/msg/String
    pub: [talker/chatter]
  /chatter:
    type: std_msgs/msg/String
    sub: [listener/chatter]
"#,
        );
        let mut talker = untimed("talker");
        push(
            &mut talker,
            "publishers",
            written(
                "unresolved_topic",
                "/chatter",
                "absolute",
                "std_msgs/msg/String",
            ),
        );
        let mut listener = untimed("listener");
        push(
            &mut listener,
            "subscribers",
            written(
                "unresolved_topic",
                "/chatter",
                "absolute",
                "std_msgs/msg/String",
            ),
        );
        let census = json!({ "census": { "nodes": [talker, listener], "parameters": [] } });
        let rules = remaps(&[("/talker", "/chatter", "/remapped")]);
        let report = run_with_remaps(&census, &contract, &rules);
        assert_eq!(report.errors(), 0, "{}", report.render());
        let confirmed: Vec<(&str, &str)> = report
            .of(Verdict::Confirmed)
            .map(|r| (r.node.as_str(), r.name.as_str()))
            .collect();
        assert!(
            confirmed.contains(&("listener", "/chatter")),
            "{}",
            report.render()
        );
    }

    #[test]
    fn rules_for_no_censused_node_leave_the_report_unchanged() {
        let contract = manifest(ISLAND_CONTRACT);
        let census = island_census();
        let plain = run_with_remaps(&census, &contract, &NodeRemaps::default());
        let elsewhere = run_with_remaps(
            &census,
            &contract,
            &remaps(&[("/not_in_this_image", "/a", "/b")]),
        );
        assert_eq!(plain.render(), elsewhere.render());
    }

    #[test]
    fn a_rule_that_matched_nothing_is_a_note_not_a_refusal() {
        let contract = manifest(SENSOR_CONTRACT);
        let census = sensor_census();
        let mut rules = remaps(&[
            ("/sensor_node", "/reading", "/sensor/reading"),
            ("/monitor_node", "/reading", "/sensor/reading"),
        ]);
        rules.insert("/sensor_node", [("/nothing".to_string(), "/x".to_string())]);
        let report = run_with_remaps(&census, &contract, &rules);
        assert_eq!(report.errors(), 0, "{}", report.render());
        assert_eq!(report.warnings(), 0, "{}", report.render());
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.contains("`/nothing` -> `/x` renamed nothing")),
            "{:?}",
            report.notes
        );
    }

    #[test]
    fn two_written_names_landing_on_one_topic_are_flagged() {
        let contract = manifest(SENSOR_CONTRACT);
        let mut census = sensor_census();
        // A second publisher, already writing the remapped name.
        push(
            &mut census["census"]["nodes"][0],
            "publishers",
            written("unresolved_topic", "/sensor/reading", "absolute", READING),
        );
        let rules = remaps(&[
            ("/sensor_node", "/reading", "/sensor/reading"),
            ("/monitor_node", "/reading", "/sensor/reading"),
        ]);
        let report = run_with_remaps(&census, &contract, &rules);
        assert!(
            report.notes.iter().any(|n| n.contains("sensor_node")
                && n.contains("2 written names")
                && n.contains("/reading, /sensor/reading")),
            "{:?}",
            report.notes
        );
    }

    #[test]
    fn two_node_launches_each_with_a_contract_are_both_counted() {
        let census = talker_listener_census();

        // One contract read, as before: the other launch's node is missing.
        let first_only = manifest(TALKER_CONTRACT);
        let report = run(&census, &first_only, &no_waivers());
        assert!(
            report
                .of(Verdict::MissingInContract)
                .any(|r| r.node == "listener"),
            "{}",
            report.render()
        );

        // Both composed: every row confirmed, in either order.
        for order in [two_contracts(LISTENER_CONTRACT), {
            let mut v = two_contracts(LISTENER_CONTRACT);
            v.reverse();
            v
        }] {
            let composed = compose_contracts(&order).expect("the two contracts agree");
            assert_eq!(composed.nodes.len(), 2);
            let chatter = &composed.topics["/chatter"];
            assert_eq!(chatter.publishers, vec!["talker/chatter".to_string()]);
            assert_eq!(chatter.subscribers, vec!["listener/chatter".to_string()]);
            let report = run(&census, &composed, &no_waivers());
            assert_eq!(report.errors(), 0, "{}", report.render());
            assert_eq!(report.warnings(), 0, "{}", report.render());
        }
    }

    #[test]
    fn two_contracts_that_disagree_about_a_topic_are_refused_naming_both() {
        let err = compose_contracts(&two_contracts(
            &LISTENER_CONTRACT.replace("std_msgs/msg/String", "std_msgs/msg/Int32"),
        ))
        .unwrap_err();
        assert!(
            err.contains("/chatter")
                && err.contains("message type")
                && err.contains("talker.contract.yaml")
                && err.contains("listener.contract.yaml"),
            "{err}"
        );

        // So is a QoS both state differently; a QoS only one states is not.
        let qos = |d: u32| {
            LISTENER_CONTRACT.replace(
                "    sub: [listener/chatter]\n",
                &format!("    sub: [listener/chatter]\n    qos: {{ depth: {d} }}\n"),
            )
        };
        compose_contracts(&two_contracts(&qos(5))).expect("one side states QoS");
        let err = compose_contracts(&[
            ("a.contract.yaml".to_string(), manifest(&qos(5))),
            ("b.contract.yaml".to_string(), manifest(&qos(7))),
        ])
        .unwrap_err();
        assert!(err.contains("topic `/chatter`"), "{err}");

        // A node both contracts declare, differently, is refused too.
        let twice = TALKER_CONTRACT.replace("rate: 10Hz }", "rate: 20Hz }");
        let err = compose_contracts(&[
            ("a.contract.yaml".to_string(), manifest(TALKER_CONTRACT)),
            ("b.contract.yaml".to_string(), manifest(&twice)),
        ])
        .unwrap_err();
        assert!(err.contains("node `talker`"), "{err}");

        // The same node declared identically by both is not a conflict.
        compose_contracts(&[
            ("a.contract.yaml".to_string(), manifest(TALKER_CONTRACT)),
            ("b.contract.yaml".to_string(), manifest(TALKER_CONTRACT)),
        ])
        .expect("identical declarations compose");
    }

    /// Issue 3094 -- the island's contract as the island wrote it: the
    /// `mrm_handler` rate comes from a launch parameter, which the parser
    /// cannot evaluate, so the parsed contract has no trigger for that path.
    fn island_contract_with_param_rate() -> String {
        let literal = "      on_timer:\n        trigger: { timer: { rate: 10Hz } }\n        output:\n          - mrm_state";
        assert_eq!(
            ISLAND_CONTRACT.matches(literal).count(),
            1,
            "the fixture moved"
        );
        ISLAND_CONTRACT.replace(
            literal,
            "      on_timer:\n        trigger: { timer: { rate: $(param update_rate) Hz } }\n        output:\n          - mrm_state",
        )
    }

    fn run_with_timers(census: &Value, contract: &Manifest, timers: &DeclaredTimers) -> Report {
        check(Inputs {
            census,
            contract,
            contract_path: CONTRACT_PATH.to_string(),
            inventory: None,
            waivers: &no_waivers(),
            strict: false,
            timers,
            remaps: &NodeRemaps::default(),
        })
    }

    #[test]
    fn a_param_timer_rate_is_read_from_the_resolved_model() {
        let yaml = island_contract_with_param_rate();
        let contract = manifest(&yaml);
        let mut timers = DeclaredTimers::default();
        timers
            .add_contract_text(&yaml)
            .expect("the fixture is YAML");
        timers
            .resolved_hz
            .insert("/mrm_handler/on_timer".to_string(), 10.0);

        let report = run_with_timers(&island_census(), &contract, &timers);

        assert_eq!(report.errors(), 0, "{}", report.render());
        assert_eq!(report.confirmed(), 54, "{}", report.render());
        assert!(
            report.rows.iter().any(|r| r.node == "mrm_handler"
                && r.name == "on_timer"
                && r.verdict == Verdict::Confirmed),
            "{}",
            report.render()
        );
    }

    #[test]
    fn a_param_timer_rate_nothing_resolved_is_a_named_error_not_a_missing_timer() {
        let yaml = island_contract_with_param_rate();
        let contract = manifest(&yaml);
        let mut timers = DeclaredTimers::default();
        timers
            .add_contract_text(&yaml)
            .expect("the fixture is YAML");

        let report = run_with_timers(&island_census(), &contract, &timers);

        let unresolved: Vec<&Row> = report.of(Verdict::UnresolvedRate).collect();
        assert_eq!(unresolved.len(), 1, "{}", report.render());
        assert_eq!(unresolved[0].node, "mrm_handler");
        assert_eq!(unresolved[0].name, "on_timer");
        assert!(
            unresolved[0].detail.contains("100 ms"),
            "{}",
            unresolved[0].detail
        );
        assert_eq!(
            report.of(Verdict::MissingInContract).count(),
            0,
            "{}",
            report.render()
        );
        assert_eq!(report.errors(), 1, "{}", report.render());
        assert!(!Verdict::UnresolvedRate.waivable());
    }

    #[test]
    fn an_unresolved_rate_does_not_shift_the_other_timers_pairing() {
        // Two timers on one node, one of them unresolved: the resolved one must
        // still pair with its own period whichever sorts first.
        let yaml = r#"
version: 1
nodes:
  n:
    paths:
      fast:
        trigger: { timer: { rate: $(param fast_rate) Hz } }
      slow:
        trigger: { timer: { rate: 1Hz } }
"#;
        let contract = manifest(yaml);
        let mut timers = DeclaredTimers::default();
        timers.add_contract_text(yaml).expect("the fixture is YAML");
        let mut n = node("n", 10);
        n["timers"]
            .as_array_mut()
            .expect("timers")
            .push(json!({ "id": "t2", "kind": "wall", "period_ms": 1000 }));
        let census = json!({ "census": { "version": 2, "nodes": [n], "parameters": [] } });

        let report = run_with_timers(&census, &contract, &timers);

        let timer_rows: Vec<(&str, Verdict)> = report
            .rows
            .iter()
            .filter(|r| r.kind == Kind::Timer)
            .map(|r| (r.name.as_str(), r.verdict))
            .collect();
        assert!(
            timer_rows.contains(&("slow", Verdict::Confirmed)),
            "{}",
            report.render()
        );
        assert!(
            timer_rows.contains(&("fast", Verdict::UnresolvedRate)),
            "{}",
            report.render()
        );
        assert_eq!(timer_rows.len(), 2, "{}", report.render());
    }

    #[test]
    fn the_pristine_island_contract_confirms_every_row() {
        let census = island_census();
        let contract = manifest(ISLAND_CONTRACT);
        let report = run(&census, &contract, &no_waivers());

        assert_eq!(report.errors(), 0, "{}", report.render());
        assert_eq!(report.warnings(), 0, "{}", report.render());
        assert_eq!(
            report.confirmed(),
            54,
            "33 entity rows and 21 parameter rows:\n{}",
            report.render()
        );
        let entities = report
            .rows
            .iter()
            .filter(|r| r.verdict == Verdict::Confirmed && r.kind != Kind::Param)
            .count();
        assert_eq!(entities, 33, "{}", report.render());
    }

    /// E3a, the island's own defect: one `sub:` row and its topic deleted,
    /// nothing else changed. Every other host layer reported zero errors.
    #[test]
    fn e3a_the_omitted_subscription_is_missing_in_contract() {
        let census = island_census();
        let yaml = ISLAND_CONTRACT
            .replace(
                "      operation_mode_state: { min_rate: 10Hz, qos: { depth: 1 } }\n",
                "",
            )
            .replace(
                "  /api/operation_mode/state:\n    type: \
                 autoware_adapi_v1_msgs/msg/OperationModeState\n    external: pub\n    sub: \
                 [mrm_handler/operation_mode_state]\n    rate: 10Hz\n",
                "",
            );
        let contract = manifest(&yaml);
        let report = run(&census, &contract, &no_waivers());

        let missing: Vec<&Row> = report.of(Verdict::MissingInContract).collect();
        assert_eq!(missing.len(), 1, "{}", report.render());
        let row = missing[0];
        assert_eq!(row.node, "mrm_handler");
        assert_eq!(row.kind, Kind::Sub);
        assert_eq!(row.name, "/api/operation_mode/state");
        assert!(
            row.detail.contains("nodes.mrm_handler")
                && row.detail.contains("/api/operation_mode/state"),
            "the refusal names the node and the endpoint: {}",
            row.detail
        );
        assert!(
            row.remedy.contains(CONTRACT_PATH)
                && row.remedy.contains("state: { qos: { depth: 1 } }")
                && row
                    .remedy
                    .contains("autoware_adapi_v1_msgs/msg/OperationModeState"),
            "the refusal names the file and both lines: {}",
            row.remedy
        );
        assert!(!row.verdict.waivable(), "the UNDER direction has no waiver");
        assert_eq!(report.errors(), 1, "{}", report.render());
        assert!(report.refuses());
    }

    /// E3b: a sub the code never creates, declared and wired.
    #[test]
    fn e3b_a_declared_endpoint_the_code_never_creates_is_a_waivable_phantom() {
        let census = island_census();
        let yaml = ISLAND_CONTRACT
            .replace(
                "      gear_cmd_in: { min_rate: 10Hz, qos: { depth: 1 } }\n",
                "      gear_cmd_in: { min_rate: 10Hz, qos: { depth: 1 } }\n      phantom_in: \
                 { min_rate: 10Hz, qos: { depth: 1 } }\n",
            )
            .replace(
                "topics:\n",
                concat!(
                    "topics:\n",
                    "  /system/phantom:\n",
                    "    type: std_msgs/msg/Int32\n",
                    "    external: pub\n",
                    "    sub: [mrm_handler/phantom_in]\n",
                    "    rate: 10Hz\n",
                ),
            );
        let contract = manifest(&yaml);
        let report = run(&census, &contract, &no_waivers());

        let phantom: Vec<&Row> = report.of(Verdict::Phantom).collect();
        assert_eq!(phantom.len(), 1, "{}", report.render());
        assert_eq!(phantom[0].name, "/system/phantom");
        assert_eq!(phantom[0].key(), "mrm_handler:sub:/system/phantom");
        assert_eq!(report.errors(), 1, "{}", report.render());

        // The OVER direction is waivable per row, in system.toml and never in
        // the contract.
        let mut waivers = BTreeMap::new();
        waivers.insert(
            "mrm_handler:sub:/system/phantom".to_string(),
            "created only in the diagnostics build".to_string(),
        );
        let waived = run(&census, &contract, &waivers);
        assert_eq!(waived.errors(), 0, "{}", waived.render());
        assert_eq!(waived.waived(), 1);
        assert!(
            waived
                .render()
                .contains("created only in the diagnostics build"),
            "a waived row still prints, with its reason: {}",
            waived.render()
        );
    }

    /// E3c: declared under the node, wired to no topic. The resolver drops it
    /// and nothing downstream ever sees it.
    #[test]
    fn e3c_a_declared_endpoint_wired_to_no_topic_is_unwired() {
        let census = island_census();
        let yaml = ISLAND_CONTRACT.replace(
            "      gear_cmd_in: { min_rate: 10Hz, qos: { depth: 1 } }\n",
            "      gear_cmd_in: { min_rate: 10Hz, qos: { depth: 1 } }\n      dangling: \
             { min_rate: 10Hz, qos: { depth: 1 } }\n",
        );
        let contract = manifest(&yaml);
        let report = run(&census, &contract, &no_waivers());

        let unwired: Vec<&Row> = report.of(Verdict::Unwired).collect();
        assert_eq!(unwired.len(), 1, "{}", report.render());
        assert_eq!(unwired[0].name, "dangling");
        assert!(
            unwired[0].detail.contains("the resolver drops it"),
            "{}",
            unwired[0].detail
        );
        assert!(
            !unwired[0].verdict.waivable(),
            "a waiver would stand behind a statement that names a topic the contract does not \
             declare"
        );
        assert_eq!(report.errors(), 1, "{}", report.render());
    }

    /// E4: the contract prices the wrong message type.
    #[test]
    fn e4_a_type_the_code_does_not_use_is_a_type_mismatch() {
        let census = island_census();
        let yaml = ISLAND_CONTRACT.replace(
            "  /localization/kinematic_state:\n    type: nav_msgs/msg/Odometry",
            "  /localization/kinematic_state:\n    type: nav_msgs/msg/Path",
        );
        let contract = manifest(&yaml);
        let report = run(&census, &contract, &no_waivers());

        let rows: Vec<&Row> = report.of(Verdict::TypeMismatch).collect();
        assert_eq!(rows.len(), 1, "{}", report.render());
        assert!(
            rows[0].detail.contains("nav_msgs/msg/Odometry")
                && rows[0].detail.contains("nav_msgs/msg/Path"),
            "both types are named: {}",
            rows[0].detail
        );
        assert_eq!(report.errors(), 1, "{}", report.render());
    }

    /// E2a: the declared depth is what the arena is sized from, so both
    /// numbers belong in the refusal.
    #[test]
    fn e2a_a_depth_the_code_does_not_pass_is_a_depth_mismatch_naming_both() {
        let census = island_census();
        let yaml = ISLAND_CONTRACT.replace(
            "      kinematic_state: { min_rate: 10Hz, qos: { depth: 1 } }",
            "      kinematic_state: { min_rate: 10Hz, qos: { depth: 10 } }",
        );
        let contract = manifest(&yaml);
        let report = run(&census, &contract, &no_waivers());

        let rows: Vec<&Row> = report.of(Verdict::DepthMismatch).collect();
        assert_eq!(rows.len(), 1, "{}", report.render());
        assert!(
            rows[0].detail.contains("depth 1") && rows[0].detail.contains("declares 10"),
            "both numbers: {}",
            rows[0].detail
        );
        assert_eq!(report.errors(), 1, "{}", report.render());
    }

    // GitHub #6514 -- the census check applies the declared-QoS rule boot
    // applies (`declared_qos_rule`), not plain inequality.

    /// One publisher and one subscription on `/t`, each with the given QoS
    /// words and depth, against a contract that declares `declared` on both.
    fn qos_case(pub_qos: (&str, &str, u32), sub_qos: (&str, &str, u32), declared: &str) -> Report {
        let row = |field: &str, (rel, dur, depth): (&str, &str, u32)| {
            let mut r = endpoint(field, "/t", "std_msgs/msg/String", depth);
            r["qos"]["reliability"] = json!(rel);
            r["qos"]["durability"] = json!(dur);
            r
        };
        let mut talker = node("talker", 0);
        talker["timers"] = json!([]);
        push(&mut talker, "publishers", row("unresolved_topic", pub_qos));
        let mut listener = node("listener", 0);
        listener["timers"] = json!([]);
        push(
            &mut listener,
            "subscribers",
            row("unresolved_topic", sub_qos),
        );
        let census = json!({ "census": { "nodes": [talker, listener], "parameters": [] } });
        let contract = manifest(&format!(
            "version: 1\nnodes:\n  talker:\n    pub:\n      t: {{ qos: {declared} }}\n  \
             listener:\n    sub:\n      t: {{ qos: {declared} }}\ntopics:\n  /t:\n    \
             type: std_msgs/msg/String\n    pub: [talker/t]\n    sub: [listener/t]\n"
        ));
        run(&census, &contract, &no_waivers())
    }

    #[test]
    fn a_shallower_declared_depth_is_taken_at_boot_and_is_a_note() {
        // The book's tutorial: the code asks 10, the contract reserves 1.
        let report = qos_case(
            ("reliable", "volatile", 10),
            ("reliable", "volatile", 10),
            "{ depth: 1 }",
        );
        assert_eq!(report.errors(), 0, "{}", report.render());
        assert_eq!(report.of(Verdict::DepthMismatch).count(), 0);
        assert_eq!(
            report.of(Verdict::Confirmed).count(),
            2,
            "{}",
            report.render()
        );
        assert!(
            report.notes.iter().any(|n| n.contains("talker")
                && n.contains("asks history depth 10; the build reserved 1; taken at boot")),
            "{:?}",
            report.notes
        );
    }

    #[test]
    fn a_deeper_declared_depth_is_refused() {
        let report = qos_case(
            ("reliable", "volatile", 1),
            ("reliable", "volatile", 1),
            "{ depth: 10 }",
        );
        assert_eq!(
            report.of(Verdict::DepthMismatch).count(),
            2,
            "{}",
            report.render()
        );
        assert_eq!(report.errors(), 2, "{}", report.render());
    }

    /// The policy table, as `contract_join` and the executor read it: a
    /// subscription is refused for asking LESS than declared, a publisher for
    /// offering MORE; the other direction is taken.
    #[test]
    fn a_policy_divergence_is_refused_per_role_in_the_rxo_direction() {
        // (policy, publisher's word, subscription's word, declared, refused roles)
        let cases: [(&str, &str, &str, &str, &[Kind]); 4] = [
            // declared reliable: the reader asked less (refused), the writer offered less (taken)
            (
                "reliability",
                "best_effort",
                "best_effort",
                "reliable",
                &[Kind::Sub],
            ),
            // declared best_effort: the writer offered more (refused), the reader asked more (taken)
            (
                "reliability",
                "reliable",
                "reliable",
                "best_effort",
                &[Kind::Pub],
            ),
            (
                "durability",
                "volatile",
                "volatile",
                "transient_local",
                &[Kind::Sub],
            ),
            (
                "durability",
                "transient_local",
                "transient_local",
                "volatile",
                &[Kind::Pub],
            ),
        ];
        for (what, pub_word, sub_word, declared, refused) in cases {
            let (pq, sq) = if what == "reliability" {
                ((pub_word, "volatile", 10), (sub_word, "volatile", 10))
            } else {
                (("reliable", pub_word, 10), ("reliable", sub_word, 10))
            };
            let report = qos_case(pq, sq, &format!("{{ {what}: {declared} }}"));
            let kinds: Vec<Kind> = report.of(Verdict::QosMismatch).map(|r| r.kind).collect();
            assert_eq!(
                kinds,
                refused,
                "{what} declared {declared}: {}",
                report.render()
            );
            assert_eq!(report.errors(), 1, "{}", report.render());
            assert!(
                report.notes.iter().any(|n| n.contains("taken at boot")),
                "the taken side is a note: {:?}",
                report.notes
            );
        }
    }

    #[test]
    fn a_timer_at_a_period_the_contract_does_not_declare_is_a_period_mismatch() {
        let mut census = island_census();
        census["census"]["nodes"][3]["timers"][0]["period_ms"] = json!(50);
        let contract = manifest(ISLAND_CONTRACT);
        let report = run(&census, &contract, &no_waivers());

        let rows: Vec<&Row> = report.of(Verdict::PeriodMismatch).collect();
        assert_eq!(rows.len(), 1, "{}", report.render());
        assert_eq!(rows[0].node, "stop_mode_operator");
        assert!(
            rows[0].detail.contains("50 ms") && rows[0].detail.contains("33 ms"),
            "{}",
            rows[0].detail
        );
    }

    #[test]
    fn a_parameter_the_contract_does_not_declare_refuses_one_build_before_the_board() {
        let mut census = island_census();
        census["census"]["parameters"]
            .as_array_mut()
            .expect("the parameter array")
            .push(param("mrm_handler", "undeclared_knob", "integer"));
        let contract = manifest(ISLAND_CONTRACT);
        let report = run(&census, &contract, &no_waivers());

        let rows: Vec<&Row> = report.of(Verdict::ParamMissingInContract).collect();
        assert_eq!(rows.len(), 1, "{}", report.render());
        assert!(
            rows[0]
                .remedy
                .contains("undeclared_knob: { type: integer }"),
            "{}",
            rows[0].remedy
        );
        assert_eq!(report.errors(), 1, "{}", report.render());
    }

    #[test]
    fn a_contract_parameter_the_code_never_declares_is_a_waivable_param_phantom() {
        let census = island_census();
        let yaml = ISLAND_CONTRACT.replace(
            "      use_pull_over: { type: bool }\n",
            "      use_pull_over: { type: bool }\n      never_declared: { type: bool }\n",
        );
        let contract = manifest(&yaml);
        let report = run(&census, &contract, &no_waivers());

        let rows: Vec<&Row> = report.of(Verdict::ParamPhantom).collect();
        assert_eq!(rows.len(), 1, "{}", report.render());
        assert_eq!(rows[0].key(), "mrm_handler:param:never_declared");
        assert!(rows[0].verdict.waivable());
    }

    /// Issue 2589 -- a parameter the code only reads by name (`ctx.param`)
    /// claims its contract row, whatever type the contract states, and a read
    /// of a name the contract does not declare raises nothing.
    #[test]
    fn a_parameter_the_code_reads_by_name_is_not_a_phantom() {
        let mut census = island_census();
        let params = census["census"]["parameters"]
            .as_array_mut()
            .expect("the parameter array");
        for name in ["read_only_by_name", "not_in_the_contract"] {
            params.push(json!({ "node": "mrm_handler", "name": name,
                                "type": "not_set", "read": true }));
        }
        let yaml = ISLAND_CONTRACT.replace(
            "      use_pull_over: { type: bool }\n",
            "      use_pull_over: { type: bool }\n      read_only_by_name: { type: integer }\n",
        );
        let contract = manifest(&yaml);
        let report = run(&census, &contract, &no_waivers());

        assert_eq!(
            report.of(Verdict::ParamPhantom).count(),
            0,
            "{}",
            report.render()
        );
        assert_eq!(
            report.of(Verdict::ParamMissingInContract).count(),
            0,
            "{}",
            report.render()
        );
        assert_eq!(
            report.of(Verdict::ParamTypeMismatch).count(),
            0,
            "{}",
            report.render()
        );
        assert!(
            report
                .of(Verdict::Confirmed)
                .any(|r| r.key() == "mrm_handler:param:read_only_by_name"),
            "{}",
            report.render()
        );
        assert_eq!(report.errors(), 0, "{}", report.render());
    }

    #[test]
    fn a_parameter_whose_type_disagrees_is_a_param_type_mismatch() {
        let census = island_census();
        let yaml = ISLAND_CONTRACT.replace(
            "      use_pull_over: { type: bool }",
            "      use_pull_over: { type: integer }",
        );
        let contract = manifest(&yaml);
        let report = run(&census, &contract, &no_waivers());

        let rows: Vec<&Row> = report.of(Verdict::ParamTypeMismatch).collect();
        assert_eq!(rows.len(), 1, "{}", report.render());
        assert!(
            rows[0].detail.contains("bool") && rows[0].detail.contains("integer"),
            "{}",
            rows[0].detail
        );
    }

    /// Evidence absent is not evidence of absence -- until the merge queue
    /// says it is.
    #[test]
    fn a_node_the_census_never_ran_is_a_warning_and_strict_makes_it_an_error() {
        let mut census = island_census();
        census["census"]["nodes"]
            .as_array_mut()
            .expect("the node array")
            .remove(3);
        census["census"]["parameters"]
            .as_array_mut()
            .expect("the parameter array")
            .retain(|p| p["node"] != json!("stop_mode_operator"));
        let contract = manifest(ISLAND_CONTRACT);
        let report = run(&census, &contract, &no_waivers());

        assert_eq!(report.errors(), 0, "{}", report.render());
        // Three subs, four publishers and three parameters of the node that
        // was not run.
        assert_eq!(report.warnings(), 10, "{}", report.render());
        assert!(
            report
                .of(Verdict::Unobserved)
                .all(|r| r.node == "stop_mode_operator")
        );

        let strict = check(Inputs {
            census: &census,
            contract: &contract,
            contract_path: CONTRACT_PATH.to_string(),
            inventory: None,
            waivers: &no_waivers(),
            strict: true,
            timers: &DeclaredTimers::default(),
            remaps: &NodeRemaps::default(),
        });
        assert_eq!(strict.errors(), 10, "{}", strict.render());
        assert!(strict.refuses());
    }

    /// The runtime's own service families are registered by the ENTRY, not by
    /// node code, and no contract can declare them. Excluded by the interface
    /// kind, so a user service under one of those names is still checked.
    #[test]
    fn the_parameter_services_are_excluded_by_interface_kind() {
        let mut census = island_census();
        for name in [
            "get_parameters",
            "set_parameters",
            "list_parameters",
            "describe_parameters",
            "get_parameter_types",
            "set_parameters_atomically",
        ] {
            let row = endpoint(
                "unresolved_name",
                &format!("/mrm_handler/{name}"),
                "rcl_interfaces/srv/GetParameters",
                10,
            );
            census["census"]["nodes"][2]["services"]
                .as_array_mut()
                .expect("the service array")
                .push(row);
        }
        let contract = manifest(ISLAND_CONTRACT);
        let report = run(&census, &contract, &no_waivers());
        assert_eq!(report.errors(), 0, "{}", report.render());
        assert_eq!(report.confirmed(), 54, "{}", report.render());
    }

    #[test]
    fn a_guard_condition_is_a_note_and_not_a_delta() {
        let mut census = island_census();
        census["census"]["nodes"][2]["timers"]
            .as_array_mut()
            .expect("the timer array")
            .push(json!({ "id": "gc", "kind": "guard_condition", "period_ms": 0 }));
        let contract = manifest(ISLAND_CONTRACT);
        let report = run(&census, &contract, &no_waivers());
        assert_eq!(report.errors(), 0, "{}", report.render());
        assert!(
            report.notes.iter().any(|n| n.contains("guard condition")),
            "{:?}",
            report.notes
        );
    }

    /// The waivers live in `system.toml` because the contract's parser rejects
    /// a key it does not know -- which is the property that makes
    /// `[census.waive]` unrepresentable there rather than merely discouraged.
    #[test]
    fn the_contract_parser_rejects_a_census_block() {
        let yaml = format!("{ISLAND_CONTRACT}\ncensus:\n  waive:\n    a: {{ reason: no }}\n");
        let err = ros_launch_manifest_types::parse_manifest_str(&yaml)
            .expect_err("an unknown key is a parse error, not a skip")
            .to_string();
        assert!(err.contains("census"), "{err}");
    }

    /// The derived view is not a fourth opinion: it is the record of what the
    /// pools were sized from, so a refusal can say what the image would have
    /// been built with.
    #[test]
    fn the_inventory_says_what_the_image_would_have_been_sized_with() {
        let census = island_census();
        let yaml = ISLAND_CONTRACT.replace(
            "      operation_mode_state: { min_rate: 10Hz, qos: { depth: 1 } }\n",
            "",
        );
        let contract = manifest(&yaml);
        let inventory = json!({ "status": "derived", "max_cbs": 18, "components": [] });
        let report = check(Inputs {
            census: &census,
            contract: &contract,
            contract_path: CONTRACT_PATH.to_string(),
            inventory: Some(&inventory),
            waivers: &no_waivers(),
            strict: false,
            timers: &DeclaredTimers::default(),
            remaps: &NodeRemaps::default(),
        });
        assert!(
            report.notes.iter().any(|n| n.contains("max_cbs = 18")),
            "{:?}",
            report.notes
        );
    }

    /// A bare recorder document -- what the binary itself writes, without the
    /// verb's provenance wrapper -- reads the same.
    /// phase-535 W4 — a recorder that reports an action as its five RMW
    /// constituents still confirms the contract's one `actions:` row, on both
    /// sides of the action.
    #[test]
    fn an_action_reported_as_its_constituents_confirms_the_action_row() {
        let ty = "example_interfaces/action/Fibonacci";
        let mut server = node("fib_server", 500);
        for svc in ["send_goal", "cancel_goal", "get_result"] {
            let iface = match svc {
                "send_goal" => format!("{ty}_SendGoal"),
                "cancel_goal" => "action_msgs/srv/CancelGoal".to_string(),
                _ => format!("{ty}_GetResult"),
            };
            push(
                &mut server,
                "services",
                endpoint(
                    "unresolved_name",
                    &format!("/fibonacci/_action/{svc}"),
                    &iface,
                    10,
                ),
            );
        }
        for topic in ["feedback", "status"] {
            push(
                &mut server,
                "publishers",
                endpoint(
                    "unresolved_topic",
                    &format!("/fibonacci/_action/{topic}"),
                    "action_msgs/msg/GoalStatusArray",
                    10,
                ),
            );
        }
        let mut client = node("fib_client", 500);
        push(
            &mut client,
            "service_clients",
            endpoint(
                "unresolved_name",
                "/fibonacci/_action/send_goal",
                &format!("{ty}_SendGoal"),
                10,
            ),
        );
        push(
            &mut client,
            "subscribers",
            endpoint(
                "unresolved_topic",
                "/fibonacci/_action/feedback",
                "action_msgs/msg/GoalStatusArray",
                10,
            ),
        );
        let census = json!({ "census": { "nodes": [server, client], "parameters": [] } });
        let contract = manifest(
            "version: 1\nnodes:\n  fib_server:\n    paths:\n      on_timer:\n        \
             trigger: { timer: { rate: 2Hz } }\n        output: []\n  fib_client:\n    \
             paths:\n      on_timer:\n        trigger: { timer: { rate: 2Hz } }\n        \
             output: []\nactions:\n  /fibonacci:\n    type: \
             example_interfaces/action/Fibonacci\n    server: [fib_server/fibonacci]\n    \
             client: [fib_client/fibonacci]\n",
        );
        let report = run(&census, &contract, &no_waivers());
        assert_eq!(report.errors(), 0, "{}", report.render());
        assert_eq!(
            report.confirmed(),
            4,
            "two timers and the action on each side:\n{}",
            report.render()
        );
    }

    #[test]
    fn a_bare_recorder_document_is_accepted_too() {
        let census = island_census();
        let bare = census.get("census").expect("the recorder document").clone();
        let contract = manifest(ISLAND_CONTRACT);
        let report = run(&bare, &contract, &no_waivers());
        assert_eq!(report.confirmed(), 54, "{}", report.render());
        assert_eq!(report.errors(), 0, "{}", report.render());
    }

    /// An action is declared ONLY by the top-level `actions:` wiring -- the
    /// contract schema has no node-level key for one. Both sides of the
    /// wiring must count as declared, and an unwired one must be told to add
    /// the wiring row, never a `nodes.<n>.action_server` key that cannot parse.
    #[test]
    fn actions_declared_only_by_their_wiring_are_confirmed() {
        const ACTION_CONTRACT: &str = r#"
version: 1

nodes:
  fib_server: {}
  fib_client: {}

actions:
  /fibonacci:
    type: example_interfaces/action/Fibonacci
    server: [fib_server/fibonacci]
    client: [fib_client/fibonacci]
"#;
        let mut server = node("fib_server", 100);
        server["timers"] = json!([]);
        push(
            &mut server,
            "actions",
            endpoint(
                "unresolved_name",
                "/fibonacci",
                "example_interfaces/action/Fibonacci",
                10,
            ),
        );
        let mut client = node("fib_client", 100);
        client["timers"] = json!([]);
        push(
            &mut client,
            "action_clients",
            endpoint(
                "unresolved_name",
                "/fibonacci",
                "example_interfaces/action/Fibonacci",
                10,
            ),
        );
        let census = json!({
            "schema": "nros.entity_census/1",
            "entry": "action_entry",
            "census": { "version": 2, "nodes": [server, client], "parameters": [] },
        });

        let report = run(&census, &manifest(ACTION_CONTRACT), &no_waivers());
        assert_eq!(report.errors(), 0, "{}", report.render());
        assert_eq!(
            report.of(Verdict::MissingInContract).count(),
            0,
            "{}",
            report.render()
        );
        for kind in [Kind::ActionServer, Kind::ActionClient] {
            assert!(
                report
                    .rows
                    .iter()
                    .any(|r| r.kind == kind && r.verdict == Verdict::Confirmed),
                "the {kind:?} the wiring declares is confirmed:\n{}",
                report.render()
            );
        }

        // Drop the client's wiring: now it is genuinely missing, and the remedy
        // is the wiring row.
        let unwired = ACTION_CONTRACT.replace("    client: [fib_client/fibonacci]\n", "");
        let report = run(&census, &manifest(&unwired), &no_waivers());
        let missing: Vec<&Row> = report.of(Verdict::MissingInContract).collect();
        assert_eq!(missing.len(), 1, "{}", report.render());
        assert_eq!(missing[0].kind, Kind::ActionClient);
        assert!(
            missing[0].remedy.contains("actions:")
                && missing[0].remedy.contains("client: [fib_client/fibonacci]")
                && !missing[0].remedy.contains("nodes."),
            "the remedy is the `actions:` wiring row, not a node key: {}",
            missing[0].remedy
        );
    }
}
