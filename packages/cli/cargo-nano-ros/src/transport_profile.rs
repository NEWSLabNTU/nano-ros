// phase-601 W11 (RFC-0150 §6.3, §6.4, §6.6): the transport profile schema.
//
// A backend's `nros-rmw.toml` gains `[rmw.realtime]`, and a link driver gains
// `nros-link.toml`. Together they say what actually runs on a hop (the
// REALIZATION, §6.2) and how each QoS policy lowers onto each link class
// (§6.4). The build-time conformance check reads both.
//
// Rules this schema holds to, as RFC-0150 §6.4 states them:
// - Components form an ORDERED list in hop order, one per direction (`tx`,
//   `rx`), because a hop's delay is a sum in order and fragment-before-link
//   matters. `local` is the whole path of a sample published and taken in the
//   same image; absent, the backend states none, which is a gap.
// - Kinds: queue, server (task, executor-polled or, in `local`, publisher),
//   link, retransmit, fragment, relay, black-box.
// - Parameters are REFERENCES only: a knob's registry name, a board fact, or
//   an expression over facts. A literal value is a parse error, because a
//   value restated here would drift from the build that really sets it
//   (§6.6).
// - A lowering row is native, conditional (with a boolean over facts),
//   approximated (with its semantics stated) or unsupported, per QoS policy
//   and link class. A backend not yet profiled says `status = "unprofiled"`,
//   which the check reports as a finding, never as conformance.
// - A link is point-to-point, or `shared` naming the KIND of bus facts table
//   (§6.5); the deployment picks the instance (phase-601 W13).
// - A component, or a protocol control flow, may be present only under a
//   condition (`when`, over facts including `knob.<key>`); an unstated fact
//   counts it for δmax and demand and not for δmin.
//
// Unlike its sibling `rmw_descriptor.rs`, this module is NOT `include!`d by
// `build.rs`: nothing at build-script time reads it, so it uses `toml` and
// `serde` like the rest of the library.

use std::{collections::BTreeMap, fmt};

use serde::Deserialize;

/// The link classes of RFC-0150 §6.4. One per link profile; lowering rows are
/// keyed by them.
pub const LINK_CLASSES: &[&str] = &["stream", "datagram", "serial", "frame", "shm-ipc", "custom"];

/// The QoS policy values a lowering table may state a row for. A policy with
/// several values is keyed `<policy>.<value>`; one that is either set or not
/// is keyed by its name alone.
pub const POLICIES: &[&str] = &[
    "reliability.reliable",
    "reliability.best_effort",
    "durability.volatile",
    "durability.transient_local",
    "history.keep_last",
    "history.keep_all",
    "deadline",
    "lifespan",
    "liveliness.automatic",
    "liveliness.manual_by_topic",
];

/// Where a fact in a condition comes from: a component of the hop (by kind),
/// the link, the endpoint being checked, or one link FRAME (`frame.payload`:
/// at most `fragment.mtu`, or the whole message when nothing fragments). A
/// link's per-frame overhead is written over `frame.payload`, because the
/// link adds its header and check to every fragment, not once per message.
pub const FACT_SCOPES: &[&str] = &[
    // `knob.<registry key>`: the knob's value on this build (a bool is 1 or
    // 0), for a stage or a flow a knob switches (`knob.zenoh.tx_batch`).
    "knob",
    // `platform.<port>`: 1 when the image builds for the platform port
    // `<port>` (a `[port.<port>]` key of the backend's descriptor, spelled as
    // there), else 0. For a stage the port, not a knob, decides: a port fixes
    // its own threading mode, and a knob it never reads states nothing about
    // its build. GitHub #6852.
    "platform",
    "queue",
    "server",
    "link",
    "retransmit",
    "fragment",
    "relay",
    "endpoint",
    "frame",
];

// ------------------------------------------------------------ parameters

/// One parameter: always a reference, never a value (RFC-0150 §6.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Param {
    /// A knob, by its registry KEY, `<owner>.<name>` (`xrce.stream_history`):
    /// the one authored spelling of a `knobs.toml` or package `nros-knobs.toml`
    /// row, never a derived id or env name.
    Knob(String),
    /// A board fact, by dotted key `<group>.<name>` (`serial.baudrate`). The
    /// namespace is open; a key no resolver states leaves its condition unmet.
    Board(String),
    /// An expression over facts and protocol constants, e.g.
    /// `2 * frame.payload + 4`.
    Expr(Expr),
}

/// A knob or board key is `<word>.<name>[.<name>…]`, lowercase: the
/// registry key's shape. An id (`XRCE_MTU`) or env name is refused here, so a
/// profile cannot reach a knob by a spelling the registry derives.
fn dotted_key(k: &str, what: &str) -> Result<(), String> {
    let ok = k.split('.').count() >= 2
        && k.split('.').all(|w| {
            !w.is_empty()
                && w.starts_with(|c: char| c.is_ascii_lowercase())
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        });
    if ok {
        Ok(())
    } else {
        Err(format!(
            "`{what} = \"{k}\"`: a {what} is named by its dotted key, \
             `<owner>.<name>` in lowercase (e.g. `xrce.stream_history`)"
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefTable {
    knob: Option<String>,
    board: Option<String>,
    expr: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawParam {
    Ref(RefTable),
    Literal(toml::Value),
}

impl<'de> Deserialize<'de> for Param {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        match RawParam::deserialize(d)? {
            // RFC-0150 §6.6: below-QoS values belong to the build.
            RawParam::Literal(v) => Err(D::Error::custom(format!(
                "a parameter is a reference, never a value: `{v}` restates \
                 what the build sets. Write {{ knob = \"<registry name>\" }}, \
                 {{ board = \"<key>\" }} or {{ expr = \"...\" }}"
            ))),
            RawParam::Ref(RefTable { knob, board, expr }) => match (knob, board, expr) {
                (Some(k), None, None) => dotted_key(&k, "knob")
                    .map(|()| Param::Knob(k))
                    .map_err(D::Error::custom),
                (None, Some(b), None) => dotted_key(&b, "board")
                    .map(|()| Param::Board(b))
                    .map_err(D::Error::custom),
                (None, None, Some(e)) => Expr::parse(&e).map(Param::Expr).map_err(D::Error::custom),
                _ => Err(D::Error::custom(
                    "a parameter names exactly one of `knob`, `board` or `expr`",
                )),
            },
        }
    }
}

// ------------------------------------------------------------ components

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OnFull {
    OverwriteOldest,
    RefuseWrite,
    Block,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Drive {
    /// Its own task (or ISR); its placement is a `[[rmw.realtime.tasks]]` row.
    Task,
    /// No task of its own: the work is an `io` pseudo-callback the executor's
    /// spin releases (RFC-0150 §6.8, S7).
    ExecutorPolled,
    /// The publishing callback itself, inside its publish call: no hand-off
    /// to another thread. `local` only. The stage is done by the time that
    /// callback completes, so it takes at most the callback's response time
    /// in a hop's delay bound, and nothing in an arrival model, where the
    /// publisher's response time is already in the release jitter.
    // GitHub #6688.
    Publisher,
}

/// The level a claim is held to (RFC-0150 §6.7). A profile states it per
/// CLAIM, in its `[evidence]` table keyed by the claim's id (see
/// [`realtime_claims`], [`link_claims`]); a claim the table does not name is
/// `declared`. A level above `declared` counts only when a conformance-kit
/// record with the same claim id and the same [`RealtimeProfile::digest`]
/// passed (phase-601 W12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Evidence {
    Declared,
    Tested,
    Measured,
}

/// One element of a hop, in the order a message meets it (§6.3).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Component {
    Queue {
        /// Present only while this condition holds (#6133 review, 133: a
        /// stage a knob switches, e.g. zenoh-pico's `tx_batch`). Absent:
        /// always present.
        #[serde(default, deserialize_with = "de_opt_expr")]
        when: Option<Expr>,
        depth: Param,
        #[serde(default)]
        slot: Option<Param>,
        on_full: OnFull,
    },
    Server {
        /// Present only while this condition holds (#6133 review, 133: a
        /// stage a knob switches, e.g. zenoh-pico's `tx_batch`). Absent:
        /// always present.
        #[serde(default, deserialize_with = "de_opt_expr")]
        when: Option<Expr>,
        drive: Drive,
        /// The task row that drains it, for `drive = "task"`.
        #[serde(default)]
        task: Option<String>,
        /// The cost of one release, for `drive = "executor-polled"`.
        #[serde(default)]
        cost: Option<Param>,
    },
    /// The image's link: its facts come from the link profile.
    Link {
        /// Present only while this condition holds (#6133 review, 133: a
        /// stage a knob switches, e.g. zenoh-pico's `tx_batch`). Absent:
        /// always present.
        #[serde(default, deserialize_with = "de_opt_expr")]
        when: Option<Expr>,
    },
    Retransmit {
        /// Present only while this condition holds (#6133 review, 133: a
        /// stage a knob switches, e.g. zenoh-pico's `tx_batch`). Absent:
        /// always present.
        #[serde(default, deserialize_with = "de_opt_expr")]
        when: Option<Expr>,
        period: Param,
        /// Absent: retries WITHOUT LIMIT (XRCE's reliable stream). Nothing is
        /// lost then, and what is unbounded is latency: a hop's delay is
        /// bounded only when the link states `max_consecutive_loss`, and adds
        /// up to that many `period`s. Stated: the backend gives up after this
        /// many rounds, so no-loss needs `link.max_consecutive_loss <=
        /// retransmit.rounds`.
        #[serde(default)]
        rounds: Option<Param>,
    },
    Fragment {
        /// Present only while this condition holds (#6133 review, 133: a
        /// stage a knob switches, e.g. zenoh-pico's `tx_batch`). Absent:
        /// always present.
        #[serde(default, deserialize_with = "de_opt_expr")]
        when: Option<Expr>,
        mtu: Param,
        /// The most bytes the protocol adds to each MESSAGE before cutting
        /// it (zenoh's PUSH header, key expression, encoding, the rmw_zenoh
        /// attachment, length z-ints). So a message takes
        /// `ceil((endpoint.max_message + envelope) / mtu)` frames. Per-FRAME
        /// bytes are the link's overhead instead (XRCE's FRAGMENT
        /// subheader). Absent: 0.
        #[serde(default)]
        envelope: Option<Param>,
    },
    Relay {
        /// Present only while this condition holds (#6133 review, 133: a
        /// stage a knob switches, e.g. zenoh-pico's `tx_batch`). Absent:
        /// always present.
        #[serde(default, deserialize_with = "de_opt_expr")]
        when: Option<Expr>,
        name: String,
        /// Absent: unbounded (§6.5).
        #[serde(default)]
        turnaround: Option<Param>,
    },
    BlackBox {
        /// Present only while this condition holds (#6133 review, 133: a
        /// stage a knob switches, e.g. zenoh-pico's `tx_batch`). Absent:
        /// always present.
        #[serde(default, deserialize_with = "de_opt_expr")]
        when: Option<Expr>,
        #[serde(default)]
        delay_min: Option<Param>,
        #[serde(default)]
        delay_max: Option<Param>,
    },
}

impl Component {
    pub fn kind(&self) -> &'static str {
        match self {
            Component::Queue { .. } => "queue",
            Component::Server { .. } => "server",
            Component::Link { .. } => "link",
            Component::Retransmit { .. } => "retransmit",
            Component::Fragment { .. } => "fragment",
            Component::Relay { .. } => "relay",
            Component::BlackBox { .. } => "black-box",
        }
    }

    /// The condition this component is present under; `None`: always.
    ///
    /// The check reads an UNSTATED fact here as "either": the component is
    /// counted for δmax and a task's demand, and not for δmin, so neither bound
    /// is optimistic (RFC-0150 P2).
    pub fn when(&self) -> Option<&Expr> {
        match self {
            Component::Queue { when, .. }
            | Component::Server { when, .. }
            | Component::Link { when }
            | Component::Retransmit { when, .. }
            | Component::Fragment { when, .. }
            | Component::Relay { when, .. }
            | Component::BlackBox { when, .. } => when.as_ref(),
        }
    }

    /// Every parameter, with the field it fills.
    pub fn params(&self) -> Vec<(&'static str, &Param)> {
        let mut v = Vec::new();
        match self {
            Component::Queue { depth, slot, .. } => {
                v.push(("depth", depth));
                if let Some(s) = slot {
                    v.push(("slot", s));
                }
            }
            Component::Server { cost, .. } => {
                if let Some(c) = cost {
                    v.push(("cost", c));
                }
            }
            Component::Link { .. } => {}
            Component::Retransmit { period, rounds, .. } => {
                v.push(("period", period));
                if let Some(r) = rounds {
                    v.push(("rounds", r));
                }
            }
            Component::Fragment { mtu, envelope, .. } => {
                v.push(("mtu", mtu));
                if let Some(e) = envelope {
                    v.push(("envelope", e));
                }
            }
            Component::Relay { turnaround, .. } => {
                if let Some(t) = turnaround {
                    v.push(("turnaround", t));
                }
            }
            Component::BlackBox {
                delay_min,
                delay_max,
                ..
            } => {
                if let Some(d) = delay_min {
                    v.push(("delay_min", d));
                }
                if let Some(d) = delay_max {
                    v.push(("delay_max", d));
                }
            }
        }
        v
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRow {
    pub name: String,
    #[serde(default)]
    pub priority: Option<Param>,
    #[serde(default)]
    pub stack: Option<Param>,
}

/// A flow the PROTOCOL itself puts on the link, per session, whatever the
/// application publishes: zenoh's JOIN and KEEPALIVE frames, a heartbeat.
/// A shared-bus analysis counts it beside the application's flows, or its
/// bound is optimistic (#6133 review, 133).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlRow {
    pub name: String,
    /// The least time between two of these frames.
    pub period: Param,
    /// The most bytes one carries, as the link's payload (the link adds its
    /// per-frame overhead).
    pub bytes: Param,
    /// Present only while this condition holds; see [`Component::when`].
    #[serde(default, deserialize_with = "de_opt_expr")]
    pub when: Option<Expr>,
}

// GitHub #7203.
/// `[rmw.realtime.reconnect]`: a caller-driven session's reopen of a lost
/// link, one attempt per wake of its own, inside the executor's drain.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconnectRow {
    /// The backend never reopens a lost session by itself, and this says
    /// what happens instead. Stated alone: nothing is charged.
    #[serde(default)]
    pub never: Option<String>,
    /// The build reopens a session only while this holds (its reconnect
    /// switch); where it does not, nothing is charged.
    #[serde(default, deserialize_with = "de_opt_expr")]
    pub when: Option<Expr>,
    /// The bound, ms, of one attempt's wait for its handshake, from the
    /// build's own knobs: a knob or an expression, never a board fact.
    #[serde(default)]
    pub attempt: Option<Param>,
    /// The rest of one attempt (the connect, the teardown of a failed one,
    /// the replay after a good one): a board fact, as a cost is.
    #[serde(default)]
    pub overhead: Option<Param>,
    /// The least time, ms, between two attempts: a knob or an expression.
    #[serde(default)]
    pub rearm: Option<Param>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockRow {
    pub name: String,
    /// True when an application callback can hold it too (an S2 blocking term).
    #[serde(default)]
    pub shared_with_callbacks: bool,
}

// ------------------------------------------------------------ lowering

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Native,
    Conditional,
    Approximated,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoweringRow {
    pub status: Status,
    /// For `conditional`: the boolean over facts that must hold.
    #[serde(default, deserialize_with = "de_opt_expr")]
    pub when: Option<Expr>,
    /// For `approximated`: what the policy means here instead.
    #[serde(default)]
    pub semantics: Option<String>,
}

fn de_opt_expr<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Expr>, D::Error> {
    use serde::de::Error;
    let s: Option<String> = Option::deserialize(d)?;
    s.map(|s| Expr::parse(&s).map_err(D::Error::custom))
        .transpose()
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProfileStatus {
    /// Not written yet: every endpoint on this backend is a finding.
    Unprofiled,
    Profiled,
}

/// The code a profile describes, when that code is a submodule (phase-601
/// W13): its path and the commit the profile was checked against. A white-box
/// profile restates a topology a reviewer read in that code, so a pin move
/// that changes the code must be re-read. `just check
/// transport-profile-pins` refuses a `pin` that is not the submodule's
/// gitlink.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Describes {
    /// The submodule's path, from the repository root.
    pub submodule: String,
    /// The full commit id the profile was checked against.
    pub pin: String,
}

fn validate_describes(d: &Describes) -> Result<(), String> {
    if d.submodule.is_empty() || d.submodule.starts_with('/') || d.submodule.contains("..") {
        return Err(format!(
            "describes.submodule {:?} is a path from the repository root",
            d.submodule
        ));
    }
    if d.pin.len() != 40
        || !d
            .pin
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(format!(
            "describes.pin {:?} is a full 40-character commit id",
            d.pin
        ));
    }
    Ok(())
}

/// `[rmw.realtime.startup]`. Each absent bound is unknown, never zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartupRow {
    /// From boot to an open session, µs: transport links up, the session
    /// established (with its router or agent, where it has one).
    #[serde(default)]
    pub session_us: Option<u64>,
    /// From an open session to the image's peers discovered, µs.
    #[serde(default)]
    pub discovery_us: Option<u64>,
}

/// `[rmw.realtime]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RealtimeProfile {
    pub status: ProfileStatus,
    /// The submodule this profile's components were read from, if any.
    #[serde(default)]
    pub describes: Option<Describes>,
    #[serde(default)]
    pub tx: Vec<Component>,
    #[serde(default)]
    pub rx: Vec<Component>,
    /// The path of a sample published and taken in the SAME image, in hop
    /// order. Empty: the backend states none, never "no delay".
    // GitHub #6688.
    #[serde(default)]
    pub local: Vec<Component>,
    #[serde(default)]
    pub tasks: Vec<TaskRow>,
    #[serde(default)]
    pub locks: Vec<LockRow>,
    /// The protocol's own traffic per session.
    #[serde(default)]
    pub control: Vec<ControlRow>,
    /// `<policy key>` -> `<link class>` -> row.
    #[serde(default)]
    pub lowering: BTreeMap<String, BTreeMap<String, LoweringRow>>,
    // RFC-0150 S7.R11, #6309.
    /// `[rmw.realtime.startup]`: how long the backend takes to be up after
    /// boot. Read by the start-up horizon.
    #[serde(default)]
    pub startup: Option<StartupRow>,
    // GitHub #6861.
    /// The fewest bytes of any transport message the peer can send this
    /// backend (a keep-alive, an acknowledgement, a heartbeat: whichever is
    /// smallest), as a datagram's payload. On a datagram link each one is a
    /// frame that wakes a caller-mode drain, so it sets the drain's release
    /// rate there. Absent: unstated, and a datagram link's rate is a gap.
    #[serde(default)]
    pub min_message_bytes: Option<u64>,
    // GitHub #6832.
    /// Whether the backend accepts the executor's link callback
    /// (`set_link_callback`): its wake callback then stands for a delivered
    /// message alone, and link traffic with nothing in it for a callback is
    /// a drain of the boot level, not a pass. `None` when it states nothing,
    /// which the analysis reports as a gap.
    #[serde(default)]
    pub link_callback: Option<bool>,
    // GitHub #6832.
    /// The least time, ms, between two of a session's own deadlines (a
    /// keep-alive, a heartbeat): each wakes the boot level for a drive, on
    /// top of the drives its link's frames cause. `None` when it states
    /// nothing, which the analysis reports as a gap.
    #[serde(default)]
    pub session_deadline: Option<Param>,
    /// A part of the session's own deadlines nothing here rates (zenoh's
    /// lease check, paced on the peer's lease), named: the analysis reports it
    /// as a gap beside the rated part. `None` when every part is rated.
    #[serde(default)]
    pub session_deadline_unrated: Option<String>,
    // GitHub #7203.
    /// `[rmw.realtime.reconnect]`: how a session the executor drives reopens
    /// a lost link inside its drain. `None` when it states nothing, which the
    /// analysis reports as a gap on a caller-driven image.
    #[serde(default)]
    pub reconnect: Option<ReconnectRow>,
    /// Claim id (relative: `tx/0.server.cost`, `lowering/<policy>/<class>`)
    /// -> the level the author claims. Every key must name a claim of this
    /// profile ([`realtime_claims`]), so a reorder that orphans a level is a
    /// parse error rather than a level silently following another component.
    #[serde(default)]
    pub evidence: BTreeMap<String, Evidence>,
    /// [`digest`] of this table, set by [`parse_rmw_realtime`].
    #[serde(skip)]
    pub digest: String,
}

impl RealtimeProfile {
    /// Every component list with the name its rows and claims go by.
    pub fn directions(&self) -> [(&'static str, &Vec<Component>); 3] {
        [("tx", &self.tx), ("rx", &self.rx), ("local", &self.local)]
    }

    /// Who drives the receive path on a build whose facts `fact` states: a
    /// task of the backend's own only when an rx `server` row with
    /// `drive = "task"` is present on it (its condition holds, with every
    /// fact it reads stated). Anything else, an unstated fact included, is
    /// [`Drive::ExecutorPolled`]: the executor's caller drives the session,
    /// which charges the arrival a drain on the worker that runs it, the
    /// sound direction. `None` when the profile states no rx server.
    // GitHub #6852: unknown is never read as a task.
    pub fn rx_drive(&self, fact: &dyn Fn(&str) -> Option<f64>) -> Option<Drive> {
        let servers: Vec<(&Option<Expr>, &Drive)> = self
            .rx
            .iter()
            .filter_map(|c| match c {
                Component::Server { when, drive, .. } => Some((when, drive)),
                _ => None,
            })
            .collect();
        if servers.is_empty() {
            return None;
        }
        let task = servers.iter().any(|(when, drive)| {
            **drive == Drive::Task && when.as_ref().is_none_or(|w| w.holds(fact) == Ok(true))
        });
        Some(if task {
            Drive::Task
        } else {
            Drive::ExecutorPolled
        })
    }

    /// The cost of one release of the receive path's executor-polled server
    /// on a build whose facts `fact` states: the `cost` of the first
    /// `drive = "executor-polled"` rx server row that may be present on it
    /// (its condition holds, or reads a fact `fact` does not state). `None`
    /// when no such row states one.
    // GitHub #6852.
    pub fn rx_poll_cost(&self, fact: &dyn Fn(&str) -> Option<f64>) -> Option<&Param> {
        self.rx.iter().find_map(|c| match c {
            Component::Server {
                when,
                drive: Drive::ExecutorPolled,
                cost: Some(cost),
                ..
            } if when.as_ref().is_none_or(|w| w.holds(fact) != Ok(false)) => Some(cost),
            _ => None,
        })
    }
}

// ------------------------------------------------------------ hop stages

// GitHub #6597.
/// A parameter's value on a build, or the facts it reads that nobody states.
/// A knob is `knob.<key>` and a board fact `board.<key>` to `fact`.
pub fn param_value(param: &Param, fact: &dyn Fn(&str) -> Option<f64>) -> Result<f64, Vec<String>> {
    let v = match param {
        Param::Knob(k) => fact(&format!("knob.{k}")).ok_or_else(|| vec![format!("knob.{k}")])?,
        Param::Board(k) => fact(&format!("board.{k}")).ok_or_else(|| vec![format!("board.{k}")])?,
        Param::Expr(e) => e.value(fact).map_err(|u| u.0)?,
    };
    if v.is_finite() && v >= 0.0 {
        Ok(v)
    } else {
        Err(vec![format!(
            "{param:?} is not a non-negative number ({v})"
        )])
    }
}

// GitHub #6597.
/// One direction's components (`tx`, `rx` or `local` of a profile) present
/// on a build, as the hop stages the delay analysis reads, in order.
///
/// - A component whose `when` holds, or that has none, is present; one whose
///   `when` fails is absent; one whose `when` reads an unstated fact is an
///   `Unstated` stage naming it, since it may be there.
/// - A parameter that reads an unstated fact makes its component `Unstated`,
///   never zero. A time parameter is in ms, as the profiles state them.
/// - A `link` component is `link()`'s stage, or nothing when `link` returns
///   `None` (the caller emits the one link of a remote hop itself).
///
/// `whose` prefixes each missing fact (`the sender's`), since a remote hop's
/// `tx` is another image's build.
pub fn hop_stages(
    components: &[Component],
    fact: &dyn Fn(&str) -> Option<f64>,
    whose: &str,
    link: &mut dyn FnMut() -> Option<nros_orchestration_ir::guard_hops::HopStage>,
) -> Vec<nros_orchestration_ir::guard_hops::HopStage> {
    use nros_orchestration_ir::guard_hops::{HopStage, QueueFull};
    let name = |missing: Vec<String>| -> Vec<String> {
        missing
            .into_iter()
            .map(|m| {
                if whose.is_empty() {
                    m
                } else {
                    format!("{whose} {m}")
                }
            })
            .collect()
    };
    let unstated = |c: &Component, missing: Vec<String>| HopStage::Unstated {
        component: c.kind().to_string(),
        missing: name(missing),
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let count = |v: f64| v.floor() as u64;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let us = |ms: f64| (ms * 1000.0).ceil() as u64;
    let mut out = Vec::new();
    for c in components {
        if let Some(when) = c.when() {
            match when.holds(fact) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(u) => {
                    out.push(unstated(c, u.0));
                    continue;
                }
            }
        }
        let stage = (|| -> Result<Option<HopStage>, Vec<String>> {
            Ok(Some(match c {
                Component::Queue { depth, on_full, .. } => HopStage::Queue {
                    depth: count(param_value(depth, fact)?),
                    on_full: match on_full {
                        OnFull::OverwriteOldest => QueueFull::OverwriteOldest,
                        OnFull::RefuseWrite => QueueFull::RefuseWrite,
                        OnFull::Block => QueueFull::Block,
                    },
                },
                Component::Server { drive, task, .. } => match drive {
                    Drive::Task => HopStage::ServerTask {
                        task: task.clone().unwrap_or_default(),
                        // The best case is not stated; 0 only widens the
                        // jitter the stage adds.
                        rmin_us: 0,
                    },
                    Drive::ExecutorPolled => HopStage::ServerInLevel {},
                    Drive::Publisher => HopStage::ServerInPublisher {},
                },
                Component::Link { .. } => return Ok(link()),
                Component::Retransmit { period, rounds, .. } => HopStage::Retransmit {
                    round_us: us(param_value(period, fact)?),
                    limit: match rounds {
                        Some(r) => Some(count(param_value(r, fact)?)),
                        None => None,
                    },
                },
                Component::Fragment { mtu, .. } => HopStage::Fragment {
                    payload: count(param_value(mtu, fact)?),
                },
                Component::Relay { turnaround, .. } => HopStage::Relay {
                    turnaround_us: match turnaround {
                        Some(t) => Some(us(param_value(t, fact)?)),
                        None => None,
                    },
                },
                Component::BlackBox {
                    delay_min,
                    delay_max,
                    ..
                } => HopStage::BlackBox {
                    min_us: match delay_min {
                        Some(d) => us(param_value(d, fact)?),
                        None => 0,
                    },
                    max_us: match delay_max {
                        Some(d) => Some(us(param_value(d, fact)?)),
                        None => None,
                    },
                },
            }))
        })();
        match stage {
            Ok(Some(st)) => out.push(st),
            Ok(None) => {}
            Err(missing) => out.push(unstated(c, missing)),
        }
    }
    out
}

// ------------------------------------------------------------ link profile

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Medium {
    PointToPoint,
    Shared,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overhead {
    /// The most wire bytes a frame of a given payload can take: feeds δmax.
    pub worst: Param,
    /// The LEAST wire bytes a frame of a given payload can take: feeds δmin,
    /// which must be a lower bound, because δmax − δmin is the jitter the
    /// rules charge (RFC-0150 §6.7a). Never an average.
    #[serde(default)]
    pub min: Option<Param>,
}

/// `[link]` in `nros-link.toml`, beside a link driver (or the custom-transport
/// vtable).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkProfile {
    pub class: String,
    /// The submodule this link's driver lives in, if any.
    #[serde(default)]
    pub describes: Option<Describes>,
    pub medium: Medium,
    /// For `medium = "shared"`: the KIND of bus facts table it is analysed
    /// with (`can`), never an instance. The profile is written once beside
    /// its driver and serves every deployment, so WHICH bus a hop is on is
    /// the deployment's: the hop's locator (`can/can0#...`) or the board's
    /// interface picks the `[bus.<name>]` table of that kind (phase-601 W13,
    /// #6133 review with 133).
    #[serde(default)]
    pub bus: Option<String>,
    #[serde(default)]
    pub bandwidth: Option<Param>,
    #[serde(default)]
    pub mtu: Option<Param>,
    #[serde(default)]
    pub overhead: Option<Overhead>,
    /// Absent: loss is unbounded, so no reliable stage is bounded in time.
    #[serde(default)]
    pub max_consecutive_loss: Option<Param>,
    #[serde(default)]
    pub tasks: Vec<TaskRow>,
    /// Claim id (`max_consecutive_loss`, `bandwidth`, `overhead.worst`,
    /// `overhead.min`) -> the level claimed; see [`RealtimeProfile::evidence`].
    #[serde(default)]
    pub evidence: BTreeMap<String, Evidence>,
    /// [`digest`] of this table, set by [`parse_link_profile`].
    #[serde(skip)]
    pub digest: String,
}

// ------------------------------------------------------------ parsing

#[derive(Deserialize)]
struct RmwFile {
    rmw: Option<RmwTable>,
}

#[derive(Deserialize)]
struct RmwTable {
    realtime: Option<RealtimeProfile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkFile {
    link: LinkProfile,
}

/// `[rmw.realtime]` of an `nros-rmw.toml`, validated; `Ok(None)` when the
/// table is absent.
pub fn parse_rmw_realtime(text: &str, origin: &str) -> Result<Option<RealtimeProfile>, String> {
    let f: RmwFile = toml::from_str(text).map_err(|e| format!("{origin}: [rmw.realtime]: {e}"))?;
    let Some(mut p) = f.rmw.and_then(|r| r.realtime) else {
        return Ok(None);
    };
    validate_realtime(&p).map_err(|e| format!("{origin}: [rmw.realtime]: {e}"))?;
    let raw: toml::Value = toml::from_str(text).map_err(|e| format!("{origin}: {e}"))?;
    p.digest = digest(raw.get("rmw").and_then(|r| r.get("realtime")));
    Ok(Some(p))
}

/// The `[link]` of an `nros-link.toml`, validated.
pub fn parse_link_profile(text: &str, origin: &str) -> Result<LinkProfile, String> {
    let f: LinkFile = toml::from_str(text).map_err(|e| format!("{origin}: {e}"))?;
    let mut l = f.link;
    validate_link(&l).map_err(|e| format!("{origin}: [link]: {e}"))?;
    let raw: toml::Value = toml::from_str(text).map_err(|e| format!("{origin}: {e}"))?;
    l.digest = digest(raw.get("link"));
    Ok(l)
}

/// The ONE digest of a profile table (phase-601 W12's evidence records carry
/// it, and the conformance check compares it): sha256 over the PARSED table
/// with its `[evidence]` removed, serialised canonically (sorted keys, no
/// whitespace or comments), so an edit to what a claim says invalidates old
/// evidence while raising a claim's LEVEL, or reformatting, does not. Hex.
pub fn digest(table: Option<&toml::Value>) -> String {
    use sha2::{Digest, Sha256};
    let mut t = table
        .cloned()
        .unwrap_or(toml::Value::Table(Default::default()));
    if let toml::Value::Table(m) = &mut t {
        m.remove("evidence");
    }
    // serde_json's Map is ordered by key (its order-preserving feature is off), so this is
    // canonical whatever order the file wrote the keys in.
    let canon = serde_json::to_string(&t).unwrap_or_default();
    Sha256::digest(canon.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The claim ids of a `[rmw.realtime]` profile, RELATIVE to it (a kit
/// record prefixes `rmw/<rmw>/`): `<dir>/<i>.<kind>.<field>` for each STATED
/// timing claim of a component in hop order (`tx/0.server.cost`,
/// `rx/5.relay.turnaround`, `tx/2.black-box.delay_max`,
/// `tx/1.fragment.envelope`), and
/// `lowering/<policy>/<class>` for each lowering row, and `link_callback` and
/// `session_deadline` when each is stated. The kind is part of the
/// id so a reorder that swaps two components fails to resolve instead of
/// pointing a level at the other one.
pub fn realtime_claims(p: &RealtimeProfile) -> Vec<String> {
    let mut out = Vec::new();
    for (dir, list) in p.directions() {
        for (i, c) in list.iter().enumerate() {
            let stated: Vec<&str> = match c {
                Component::Server { cost, .. } => cost.iter().map(|_| "cost").collect(),
                // A protocol fact the kit can measure, unlike `mtu` (configuration).
                Component::Fragment { envelope, .. } => {
                    envelope.iter().map(|_| "envelope").collect()
                }
                Component::Relay { turnaround, .. } => {
                    turnaround.iter().map(|_| "turnaround").collect()
                }
                Component::BlackBox {
                    delay_min,
                    delay_max,
                    ..
                } => delay_min
                    .iter()
                    .map(|_| "delay_min")
                    .chain(delay_max.iter().map(|_| "delay_max"))
                    .collect(),
                _ => Vec::new(),
            };
            for field in stated {
                out.push(format!("{dir}/{i}.{}.{field}", c.kind()));
            }
        }
    }
    for (policy, rows) in &p.lowering {
        for class in rows.keys() {
            out.push(format!("lowering/{policy}/{class}"));
        }
    }
    if p.min_message_bytes.is_some() {
        out.push("min_message_bytes".to_string());
    }
    if p.link_callback.is_some() {
        out.push("link_callback".to_string());
    }
    if p.session_deadline.is_some() {
        out.push("session_deadline".to_string());
    }
    if p.reconnect.is_some() {
        out.push("reconnect".to_string());
    }
    out
}

/// The claim ids of a link profile, relative to it (`link/<link>.` prefixes
/// them in a record): each STATED one of `bandwidth`, `overhead.worst`,
/// `overhead.min`, `max_consecutive_loss`. `mtu` is configuration, not a
/// claim about the medium.
pub fn link_claims(l: &LinkProfile) -> Vec<String> {
    let mut out = Vec::new();
    if l.bandwidth.is_some() {
        out.push("bandwidth".to_string());
    }
    if let Some(o) = &l.overhead {
        out.push("overhead.worst".to_string());
        if o.min.is_some() {
            out.push("overhead.min".to_string());
        }
    }
    if l.max_consecutive_loss.is_some() {
        out.push("max_consecutive_loss".to_string());
    }
    out
}

/// Every `[evidence]` key names a claim of its profile.
fn check_evidence_keys(
    evidence: &BTreeMap<String, Evidence>,
    claims: &[String],
) -> Result<(), String> {
    for k in evidence.keys() {
        if !claims.iter().any(|c| c == k) {
            return Err(format!(
                "evidence: {k:?} names no claim of this profile (its claims: {claims:?}); \
                 a component moved or a field is no longer stated"
            ));
        }
    }
    Ok(())
}

fn validate_realtime(p: &RealtimeProfile) -> Result<(), String> {
    if p.status == ProfileStatus::Unprofiled
        && (p.directions().iter().any(|(_, list)| !list.is_empty()) || !p.lowering.is_empty())
    {
        return Err(
            "`status = \"unprofiled\"` states no components and no lowering; \
                    say `profiled` once they are written"
                .into(),
        );
    }
    if let Some(d) = &p.describes {
        validate_describes(d)?;
    }
    // GitHub #6832 -- a board fact states a cost, so it cannot name a period.
    if let Some(Param::Board(key)) = &p.session_deadline {
        return Err(format!(
            "`session_deadline` names the board fact `{key}`, which states a cost, not \
             a period; name a knob ({{ knob = \"...\" }}) or write an expression \
             ({{ expr = \"...\" }})"
        ));
    }
    // GitHub #7203 -- a cost is a board fact; a bound from the build's knobs
    // and a period are not.
    if let Some(r) = &p.reconnect {
        let attempt_fields = [&r.attempt, &r.overhead, &r.rearm];
        match &r.never {
            Some(_) if r.when.is_some() || attempt_fields.iter().any(|f| f.is_some()) => {
                return Err(
                    "`reconnect.never` is stated alone: a backend that never reopens a \
                            session has no attempt, overhead, re-arm or switch"
                        .into(),
                );
            }
            Some(_) => {}
            None if attempt_fields.iter().any(|f| f.is_none()) => {
                return Err(
                    "`[rmw.realtime.reconnect]` states `attempt`, `overhead` and \
                            `rearm`, or `never` alone"
                        .into(),
                );
            }
            None => {}
        }
        for (field, param) in [("attempt", &r.attempt), ("rearm", &r.rearm)] {
            if let Some(Param::Board(key)) = param {
                return Err(format!(
                    "`reconnect.{field}` names the board fact `{key}`; it is derived from \
                     the build's own knobs, so name a knob ({{ knob = \"...\" }}) or write an \
                     expression ({{ expr = \"...\" }})"
                ));
            }
        }
        if r.overhead
            .as_ref()
            .is_some_and(|o| !matches!(o, Param::Board(_)))
        {
            return Err(
                "`reconnect.overhead` is a cost the board states; name its fact \
                 ({ board = \"<backend>.reconnect_overhead\" })"
                    .into(),
            );
        }
    }
    let tasks: Vec<&str> = p.tasks.iter().map(|t| t.name.as_str()).collect();
    for (dir, list) in p.directions() {
        for (i, c) in list.iter().enumerate() {
            if dir == "local"
                && matches!(
                    c,
                    Component::Link { .. }
                        | Component::Fragment { .. }
                        | Component::Retransmit { .. }
                        | Component::Relay { .. }
                )
            {
                return Err(format!(
                    "local[{i}]: a sample that stays in the image meets no `{}`",
                    c.kind()
                ));
            }
            if let Component::Server {
                drive, task, cost, ..
            } = c
            {
                match (drive, task, cost) {
                    (Drive::Task, None, _) => {
                        return Err(format!("{dir}[{i}]: a `task` server names its task row"));
                    }
                    (Drive::Task, Some(t), _) if !tasks.contains(&t.as_str()) => {
                        return Err(format!(
                            "{dir}[{i}]: task {t:?} has no [[rmw.realtime.tasks]] row"
                        ));
                    }
                    (Drive::ExecutorPolled, Some(_), _) => {
                        return Err(format!(
                            "{dir}[{i}]: an executor-polled server has no task of its own; \
                             state its `cost` instead"
                        ));
                    }
                    (Drive::Publisher, _, _) if dir != "local" => {
                        return Err(format!(
                            "{dir}[{i}]: only a `local` server runs inside the publishing \
                             callback"
                        ));
                    }
                    (Drive::Publisher, t, c) if t.is_some() || c.is_some() => {
                        return Err(format!(
                            "{dir}[{i}]: a `publisher` server states no `task` and no `cost`: \
                             it runs in the publishing callback, whose execution time holds it"
                        ));
                    }
                    _ => {}
                }
            }
            for (field, param) in c.params() {
                if let Param::Expr(e) = param {
                    e.check_scopes()
                        .map_err(|m| format!("{dir}[{i}].{field}: {m}"))?;
                }
            }
            if let Some(e) = c.when() {
                e.check_scopes()
                    .map_err(|m| format!("{dir}[{i}].when: {m}"))?;
            }
        }
    }
    let mut seen = Vec::new();
    for c in &p.control {
        if seen.contains(&c.name.as_str()) {
            return Err(format!("control: {:?} is stated twice", c.name));
        }
        seen.push(c.name.as_str());
        for (field, param) in [("period", &c.period), ("bytes", &c.bytes)] {
            if let Param::Expr(e) = param {
                e.check_scopes()
                    .map_err(|m| format!("control.{}.{field}: {m}", c.name))?;
            }
        }
        if let Some(e) = &c.when {
            e.check_scopes()
                .map_err(|m| format!("control.{}.when: {m}", c.name))?;
        }
    }
    for (policy, rows) in &p.lowering {
        if !POLICIES.contains(&policy.as_str()) {
            return Err(format!(
                "lowering: unknown QoS policy {policy:?} (one of {POLICIES:?})"
            ));
        }
        for (class, row) in rows {
            if !LINK_CLASSES.contains(&class.as_str()) {
                return Err(format!(
                    "lowering.{policy}: unknown link class {class:?} (one of {LINK_CLASSES:?})"
                ));
            }
            let at = format!("lowering.{policy}.{class}");
            match (&row.status, &row.when, &row.semantics) {
                (Status::Conditional, None, _) => {
                    return Err(format!("{at}: a conditional row states `when`"));
                }
                (Status::Approximated, _, None) => {
                    return Err(format!("{at}: an approximated row states its `semantics`"));
                }
                (s, Some(_), _) if *s != Status::Conditional => {
                    return Err(format!("{at}: only a conditional row has `when`"));
                }
                _ => {}
            }
            if let Some(e) = &row.when {
                e.check_scopes().map_err(|m| format!("{at}.when: {m}"))?;
            }
        }
    }
    check_evidence_keys(&p.evidence, &realtime_claims(p))
}

fn validate_link(l: &LinkProfile) -> Result<(), String> {
    check_evidence_keys(&l.evidence, &link_claims(l))?;
    if let Some(d) = &l.describes {
        validate_describes(d)?;
    }
    if !LINK_CLASSES.contains(&l.class.as_str()) {
        return Err(format!(
            "unknown link class {:?} (one of {LINK_CLASSES:?})",
            l.class
        ));
    }
    match (&l.medium, &l.bus) {
        (Medium::Shared, None) => Err("a shared medium names its `bus` facts table".into()),
        (Medium::PointToPoint, Some(_)) => Err("only a shared medium names a `bus`".into()),
        _ => Ok(()),
    }
}

/// Every knob a profile references, with where, so a caller holding the knob
/// catalog can refuse a name it does not know.
pub fn knob_refs(p: &RealtimeProfile) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (dir, list) in p.directions() {
        for (i, c) in list.iter().enumerate() {
            for (field, param) in c.params() {
                if let Param::Knob(k) = param {
                    out.push((k.clone(), format!("{dir}[{i}].{field}")));
                }
            }
        }
    }
    for c in &p.control {
        for (field, param) in [("period", &c.period), ("bytes", &c.bytes)] {
            if let Param::Knob(k) = param {
                out.push((k.clone(), format!("control.{}.{field}", c.name)));
            }
        }
    }
    for t in &p.tasks {
        for (field, param) in [("priority", &t.priority), ("stack", &t.stack)] {
            if let Some(Param::Knob(k)) = param {
                out.push((k.clone(), format!("tasks.{}.{field}", t.name)));
            }
        }
    }
    out
}

// ------------------------------------------------------------ expressions

/// A boolean or numeric expression over facts (RFC-0150 §6.4's condition):
/// `and`, comparisons, `+ - * /`, `ceil`/`floor`, numbers and dotted facts.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Num(f64),
    Fact(String),
    Call(String, Box<Expr>),
    Bin(Box<Expr>, Op, Box<Expr>),
}

impl Eq for Expr {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    And,
    Le,
    Lt,
    Ge,
    Gt,
    EqEq,
    Add,
    Sub,
    Mul,
    Div,
}

/// Why an expression has no answer: the facts that were not stated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unstated(pub Vec<String>);

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Op(&'static str),
    LParen,
    RParen,
}

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch.is_ascii_digit() {
            let st = i;
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.') {
                i += 1;
            }
            let t: String = c[st..i].iter().collect();
            out.push(Tok::Num(
                t.parse().map_err(|_| format!("bad number {t:?}"))?,
            ));
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let st = i;
            while i < c.len()
                && (c[i].is_ascii_alphanumeric() || c[i] == '_' || c[i] == '.' || c[i] == '-')
            {
                i += 1;
            }
            out.push(Tok::Ident(c[st..i].iter().collect()));
        } else {
            let two: String = c[i..(i + 2).min(c.len())].iter().collect();
            let op: &'static str = match two.as_str() {
                "<=" => "<=",
                ">=" => ">=",
                "==" => "==",
                _ => match ch {
                    '<' => "<",
                    '>' => ">",
                    '+' => "+",
                    '-' => "-",
                    '*' => "*",
                    '/' => "/",
                    '(' => {
                        out.push(Tok::LParen);
                        i += 1;
                        continue;
                    }
                    ')' => {
                        out.push(Tok::RParen);
                        i += 1;
                        continue;
                    }
                    _ => return Err(format!("unexpected {ch:?}")),
                },
            };
            i += op.len();
            out.push(Tok::Op(op));
        }
    }
    Ok(out)
}

struct Parser {
    t: Vec<Tok>,
    i: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn and(&mut self) -> Result<Expr, String> {
        let mut l = self.cmp()?;
        while matches!(self.peek(), Some(Tok::Ident(w)) if w == "and") {
            self.i += 1;
            l = Expr::Bin(Box::new(l), Op::And, Box::new(self.cmp()?));
        }
        Ok(l)
    }
    fn cmp(&mut self) -> Result<Expr, String> {
        let l = self.sum()?;
        let op = match self.peek() {
            Some(Tok::Op("<=")) => Op::Le,
            Some(Tok::Op("<")) => Op::Lt,
            Some(Tok::Op(">=")) => Op::Ge,
            Some(Tok::Op(">")) => Op::Gt,
            Some(Tok::Op("==")) => Op::EqEq,
            _ => return Ok(l),
        };
        self.i += 1;
        Ok(Expr::Bin(Box::new(l), op, Box::new(self.sum()?)))
    }
    fn sum(&mut self) -> Result<Expr, String> {
        let mut l = self.prod()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("+")) => Op::Add,
                Some(Tok::Op("-")) => Op::Sub,
                _ => return Ok(l),
            };
            self.i += 1;
            l = Expr::Bin(Box::new(l), op, Box::new(self.prod()?));
        }
    }
    fn prod(&mut self) -> Result<Expr, String> {
        let mut l = self.atom()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("*")) => Op::Mul,
                Some(Tok::Op("/")) => Op::Div,
                _ => return Ok(l),
            };
            self.i += 1;
            l = Expr::Bin(Box::new(l), op, Box::new(self.atom()?));
        }
    }
    fn atom(&mut self) -> Result<Expr, String> {
        let t = self.t.get(self.i).cloned().ok_or("unexpected end")?;
        self.i += 1;
        match t {
            Tok::Num(n) => Ok(Expr::Num(n)),
            Tok::LParen => {
                let e = self.and()?;
                match self.t.get(self.i) {
                    Some(Tok::RParen) => {
                        self.i += 1;
                        Ok(e)
                    }
                    _ => Err("missing `)`".into()),
                }
            }
            Tok::Ident(w) if w == "ceil" || w == "floor" => {
                if self.t.get(self.i) != Some(&Tok::LParen) {
                    return Err(format!("`{w}` takes `(`"));
                }
                self.i += 1;
                let e = self.and()?;
                if self.t.get(self.i) != Some(&Tok::RParen) {
                    return Err("missing `)`".into());
                }
                self.i += 1;
                Ok(Expr::Call(w, Box::new(e)))
            }
            Tok::Ident(w) if w == "and" => Err("`and` needs a left side".into()),
            Tok::Ident(w) => Ok(Expr::Fact(w)),
            other => Err(format!("unexpected {other:?}")),
        }
    }
}

impl Expr {
    pub fn parse(s: &str) -> Result<Expr, String> {
        let mut p = Parser { t: lex(s)?, i: 0 };
        let e = p.and().map_err(|m| format!("{s:?}: {m}"))?;
        if p.i != p.t.len() {
            return Err(format!("{s:?}: trailing input"));
        }
        Ok(e)
    }

    /// Every fact the expression reads.
    pub fn facts(&self) -> Vec<&str> {
        match self {
            Expr::Num(_) => vec![],
            Expr::Fact(f) => vec![f.as_str()],
            Expr::Call(_, e) => e.facts(),
            Expr::Bin(l, _, r) => {
                let mut v = l.facts();
                v.extend(r.facts());
                v
            }
        }
    }

    /// Refuse a fact outside the scopes a hop can state.
    pub fn check_scopes(&self) -> Result<(), String> {
        for f in self.facts() {
            let scope = f.split('.').next().unwrap_or("");
            if !f.contains('.') || !FACT_SCOPES.contains(&scope) {
                return Err(format!(
                    "fact {f:?} is not `<scope>.<name>` with a scope in {FACT_SCOPES:?}"
                ));
            }
        }
        Ok(())
    }

    /// The numeric value; `Err` names every unstated fact. Booleans are 1 or 0.
    pub fn value(&self, fact: &dyn Fn(&str) -> Option<f64>) -> Result<f64, Unstated> {
        let missing: Vec<String> = self
            .facts()
            .into_iter()
            .filter(|f| fact(f).is_none())
            .map(str::to_string)
            .collect();
        if !missing.is_empty() {
            return Err(Unstated(missing));
        }
        Ok(self.eval(fact))
    }

    /// The condition's verdict. An unstated fact means UNMET, never true
    /// (RFC-0150 P2): `Err` names the facts that were missing.
    pub fn holds(&self, fact: &dyn Fn(&str) -> Option<f64>) -> Result<bool, Unstated> {
        self.value(fact).map(|v| v != 0.0)
    }

    fn eval(&self, fact: &dyn Fn(&str) -> Option<f64>) -> f64 {
        let b = |x: bool| if x { 1.0 } else { 0.0 };
        match self {
            Expr::Num(n) => *n,
            Expr::Fact(f) => fact(f).unwrap_or(f64::NAN),
            Expr::Call(w, e) => {
                let v = e.eval(fact);
                if w == "ceil" { v.ceil() } else { v.floor() }
            }
            Expr::Bin(l, op, r) => {
                let (l, r) = (l.eval(fact), r.eval(fact));
                match op {
                    Op::And => b(l != 0.0 && r != 0.0),
                    Op::Le => b(l <= r),
                    Op::Lt => b(l < r),
                    Op::Ge => b(l >= r),
                    Op::Gt => b(l > r),
                    Op::EqEq => b(l == r),
                    Op::Add => l + r,
                    Op::Sub => l - r,
                    Op::Mul => l * r,
                    Op::Div => l / r,
                }
            }
        }
    }
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expr::Num(n) => write!(f, "{n}"),
            Expr::Fact(s) => write!(f, "{s}"),
            Expr::Call(w, e) => write!(f, "{w}({e})"),
            Expr::Bin(l, op, r) => {
                let o = match op {
                    Op::And => "and",
                    Op::Le => "<=",
                    Op::Lt => "<",
                    Op::Ge => ">=",
                    Op::Gt => ">",
                    Op::EqEq => "==",
                    Op::Add => "+",
                    Op::Sub => "-",
                    Op::Mul => "*",
                    Op::Div => "/",
                };
                write!(f, "({l} {o} {r})")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // XRCE over serial, the shape phase-601 W13 writes (illustrative values:
    // every parameter a reference).
    const XRCE: &str = r#"
[rmw]
cpp_define = "X"

[rmw.realtime]
status = "profiled"

[[rmw.realtime.tx]]
kind = "server"
drive = "executor-polled"
cost = { board = "xrce.drive_io_cost" }

[[rmw.realtime.tx]]
kind = "queue"
depth = { knob = "xrce.stream_history" }
slot = { knob = "xrce.transport_mtu" }
on_full = "refuse-write"

[[rmw.realtime.tx]]
kind = "fragment"
mtu = { knob = "xrce.transport_mtu" }

[[rmw.realtime.tx]]
kind = "retransmit"
period = { knob = "xrce.heartbeat_ms" }

[[rmw.realtime.tx]]
kind = "link"

[[rmw.realtime.tx]]
kind = "relay"
name = "xrce-agent"

[rmw.realtime.lowering."reliability.reliable"]
serial = { status = "conditional", when = "ceil(endpoint.max_message / fragment.mtu) <= queue.depth" }
frame = { status = "unsupported" }

[rmw.realtime.lowering."history.keep_all"]
serial = { status = "approximated", semantics = "KEEP_LAST(pool size) under static pools" }

[rmw.realtime.evidence]
"tx/0.server.cost" = "measured"
"lowering/reliability.reliable/serial" = "tested"
"#;

    #[test]
    fn a_full_profile_parses_in_hop_order() {
        let p = parse_rmw_realtime(XRCE, "x").unwrap().unwrap();
        let kinds: Vec<_> = p.tx.iter().map(Component::kind).collect();
        assert_eq!(
            kinds,
            ["server", "queue", "fragment", "retransmit", "link", "relay"]
        );
        let knobs: Vec<_> = knob_refs(&p).into_iter().map(|(k, _)| k).collect();
        assert_eq!(
            knobs,
            [
                "xrce.stream_history",
                "xrce.transport_mtu",
                "xrce.transport_mtu",
                "xrce.heartbeat_ms"
            ]
        );
        assert_eq!(
            p.lowering["reliability.reliable"]["frame"].status,
            Status::Unsupported
        );
    }

    #[test]
    fn no_realtime_table_is_none_and_unprofiled_parses() {
        assert_eq!(
            parse_rmw_realtime("[rmw]\ncpp_define = \"X\"\n", "x").unwrap(),
            None
        );
        let p = parse_rmw_realtime("[rmw.realtime]\nstatus = \"unprofiled\"\n", "x")
            .unwrap()
            .unwrap();
        assert_eq!(p.status, ProfileStatus::Unprofiled);
    }

    fn refused(text: &str, needle: &str) {
        let e = parse_rmw_realtime(text, "x").unwrap_err();
        assert!(e.contains(needle), "{needle:?} not in {e}");
    }

    // GitHub #6832.
    #[test]
    // GitHub #7203.
    fn a_reconnect_bound_is_from_knobs_its_overhead_a_board_fact_and_a_claim() {
        let head = "[rmw.realtime]\nstatus = \"unprofiled\"\n[rmw.realtime.reconnect]\n";
        let row = |attempt: &str, overhead: &str, rearm: &str| {
            format!("{head}attempt = {attempt}\noverhead = {overhead}\nrearm = {rearm}\n")
        };
        let ok = row(
            "{ expr = \"2 * knob.zenoh.socket_timeout_ms\" }",
            "{ board = \"zenoh.reconnect_overhead\" }",
            "{ expr = \"1000\" }",
        );
        let p = parse_rmw_realtime(&ok, "x")
            .unwrap_or_else(|e| panic!("{e}"))
            .unwrap();
        assert!(p.reconnect.is_some());
        assert_eq!(realtime_claims(&p), ["reconnect"]);
        let never = format!("{head}never = \"the session stays down\"\n");
        assert!(
            parse_rmw_realtime(&never, "x")
                .unwrap_or_else(|e| panic!("{e}"))
                .unwrap()
                .reconnect
                .is_some_and(|r| r.never.is_some())
        );
        for bad in [
            row(
                "{ board = \"net.rtt\" }",
                "{ board = \"zenoh.reconnect_overhead\" }",
                "{ expr = \"1000\" }",
            ),
            row(
                "{ expr = \"200\" }",
                "{ board = \"zenoh.reconnect_overhead\" }",
                "{ board = \"net.rearm\" }",
            ),
            row(
                "{ expr = \"200\" }",
                "{ expr = \"50\" }",
                "{ expr = \"1000\" }",
            ),
            format!("{head}attempt = {{ expr = \"200\" }}\n"),
            format!("{head}never = \"x\"\nrearm = {{ expr = \"1000\" }}\n"),
        ] {
            assert!(parse_rmw_realtime(&bad, "x").is_err(), "{bad}");
        }
    }

    #[test]
    fn a_session_deadline_is_a_knob_or_an_expression_and_a_claim() {
        let head = "[rmw.realtime]\nstatus = \"unprofiled\"\nlink_callback = true\n";
        refused(
            &format!("{head}session_deadline = {{ board = \"net.lease\" }}\n"),
            "states a cost, not a period",
        );
        for d in ["{ knob = \"xrce.heartbeat_ms\" }", "{ expr = \"3333\" }"] {
            let p = parse_rmw_realtime(&format!("{head}session_deadline = {d}\n"), "x")
                .unwrap()
                .unwrap();
            assert!(p.session_deadline.is_some());
            assert_eq!(p.link_callback, Some(true));
            assert_eq!(realtime_claims(&p), ["link_callback", "session_deadline"]);
        }
    }

    #[test]
    fn a_literal_parameter_is_a_parse_error() {
        refused(
            "[rmw.realtime]\nstatus = \"profiled\"\n[[rmw.realtime.tx]]\nkind = \"fragment\"\nmtu = 512\n",
            "never a value",
        );
    }

    #[test]
    fn unknown_names_are_refused() {
        let base = "[rmw.realtime]\nstatus = \"profiled\"\n";
        refused(
            &format!("{base}[[rmw.realtime.tx]]\nkind = \"cache\"\n"),
            "cache",
        );
        refused(
            &format!("{base}[[rmw.realtime.tx]]\nkind = \"link\"\nspeed = 1\n"),
            "speed",
        );
        refused(&format!("{base}bogus = 1\n"), "bogus");
        refused(
            &format!(
                "{base}[rmw.realtime.lowering.\"reliability.reliable\"]\ncan = {{ status = \"native\" }}\n"
            ),
            "unknown link class",
        );
        refused(
            &format!(
                "{base}[rmw.realtime.lowering.\"ownership\"]\nserial = {{ status = \"native\" }}\n"
            ),
            "unknown QoS policy",
        );
        refused(
            &format!(
                "{base}[rmw.realtime.lowering.deadline]\nserial = {{ status = \"conditional\", when = \"bus.load < 1\" }}\n"
            ),
            "not `<scope>.<name>`",
        );
    }

    #[test]
    fn each_status_states_what_it_needs() {
        let base = "[rmw.realtime]\nstatus = \"profiled\"\n[rmw.realtime.lowering.deadline]\n";
        refused(
            &format!("{base}serial = {{ status = \"conditional\" }}\n"),
            "states `when`",
        );
        refused(
            &format!("{base}serial = {{ status = \"approximated\" }}\n"),
            "semantics",
        );
        refused(
            &format!("{base}serial = {{ status = \"native\", when = \"link.mtu > 1\" }}\n"),
            "only a conditional",
        );
        refused(
            "[rmw.realtime]\nstatus = \"unprofiled\"\n[[rmw.realtime.tx]]\nkind = \"link\"\n",
            "unprofiled",
        );
    }

    #[test]
    fn a_server_states_its_drive_correctly() {
        let base =
            "[rmw.realtime]\nstatus = \"profiled\"\n[[rmw.realtime.tx]]\nkind = \"server\"\n";
        refused(&format!("{base}drive = \"task\"\n"), "names its task row");
        refused(
            &format!("{base}drive = \"task\"\ntask = \"rx\"\n"),
            "no [[rmw.realtime.tasks]]",
        );
        refused(
            &format!("{base}drive = \"executor-polled\"\ntask = \"rx\"\n"),
            "no task of its own",
        );
        let ok = format!(
            "{base}drive = \"task\"\ntask = \"rx\"\n[[rmw.realtime.tasks]]\nname = \"rx\"\npriority = {{ knob = \"test.priority\" }}\n"
        );
        assert!(parse_rmw_realtime(&ok, "x").is_ok());
    }

    #[test]
    fn a_condition_with_an_unstated_fact_is_unmet() {
        let e = Expr::parse("ceil(endpoint.max_message / fragment.mtu) <= queue.depth").unwrap();
        let facts = |m: f64| {
            move |f: &str| match f {
                "endpoint.max_message" => Some(m),
                "fragment.mtu" => Some(512.0),
                "queue.depth" => Some(2.0),
                _ => None,
            }
        };
        assert_eq!(e.holds(&facts(1000.0)), Ok(true));
        assert_eq!(e.holds(&facts(1100.0)), Ok(false));
        let none = |f: &str| if f == "queue.depth" { Some(2.0) } else { None };
        assert_eq!(
            e.holds(&none),
            Err(Unstated(vec![
                "endpoint.max_message".into(),
                "fragment.mtu".into()
            ]))
        );
        let and = Expr::parse("link.max_consecutive_loss <= retransmit.rounds and 1 < 2").unwrap();
        assert!(and.holds(&|_| None).is_err());
        assert!(
            Expr::parse("1 <").is_err()
                && Expr::parse("ceil 1").is_err()
                && Expr::parse("and 1").is_err()
        );
    }

    #[test]
    fn a_reference_names_a_dotted_key() {
        let link = |p: &str| {
            parse_link_profile(
                &format!(
                    "[link]\nclass = \"serial\"\nmedium = \"point-to-point\"\nbandwidth = {p}\n"
                ),
                "x",
            )
        };
        assert!(link("{ board = \"serial.baudrate\" }").is_ok());
        for bad in [
            "{ board = \"baud\" }",
            "{ knob = \"XRCE_MTU\" }",
            "{ knob = \"NROS_XRCE_MTU\" }",
            "{ knob = \"xrce.\" }",
        ] {
            let err = link(bad).unwrap_err();
            assert!(err.contains("dotted key"), "{bad}: {err}");
        }
    }

    #[test]
    fn a_stage_a_knob_switches_states_its_condition() {
        let base = "[rmw.realtime]\nstatus = \"profiled\"\n";
        let p = parse_rmw_realtime(
            &format!(
                "{base}[[rmw.realtime.tx]]\nkind = \"queue\"\ndepth = {{ knob = \"zenoh.tx_batch_depth\" }}\non_full = \"refuse-write\"\nwhen = \"knob.zenoh.tx_batch\"\n[[rmw.realtime.tx]]\nkind = \"link\"\n"
            ),
            "x",
        )
        .unwrap()
        .unwrap();
        let w = p.tx[0].when().expect("the queue's condition");
        assert_eq!(
            w.holds(&|f| (f == "knob.zenoh.tx_batch").then_some(1.0)),
            Ok(true)
        );
        assert_eq!(
            w.holds(&|f| (f == "knob.zenoh.tx_batch").then_some(0.0)),
            Ok(false)
        );
        assert!(w.holds(&|_| None).is_err(), "unstated is neither");
        assert!(p.tx[1].when().is_none());
        refused(
            &format!("{base}[[rmw.realtime.tx]]\nkind = \"link\"\nwhen = \"zenoh.tx_batch\"\n"),
            "tx[0].when",
        );
    }

    #[test]
    fn a_fragment_states_what_the_protocol_adds_to_each_message() {
        let base = "[rmw.realtime]\nstatus = \"profiled\"\n[[rmw.realtime.tx]]\nkind = \"fragment\"\nmtu = { knob = \"zenoh.frag_mtu\" }\n";
        let p = parse_rmw_realtime(
            &format!("{base}envelope = {{ expr = \"40\" }}\n[rmw.realtime.evidence]\n\"tx/0.fragment.envelope\" = \"tested\"\n"),
            "x",
        )
        .unwrap()
        .unwrap();
        assert_eq!(realtime_claims(&p), ["tx/0.fragment.envelope"]);
        assert_eq!(p.evidence["tx/0.fragment.envelope"], Evidence::Tested);
        // Absent (XRCE): nothing to claim, so no level may be stated for it.
        let x = parse_rmw_realtime(base, "x").unwrap().unwrap();
        assert!(realtime_claims(&x).is_empty());
        refused(
            &format!("{base}[rmw.realtime.evidence]\n\"tx/0.fragment.envelope\" = \"tested\"\n"),
            "names no claim",
        );
    }

    #[test]
    fn the_protocol_states_its_own_traffic() {
        let base = "[rmw.realtime]\nstatus = \"profiled\"\n";
        let join = "[[rmw.realtime.control]]\nname = \"join\"\nperiod = { knob = \"zenoh.lease_ms\" }\nbytes = { expr = \"32\" }\n";
        let p = parse_rmw_realtime(&format!("{base}{join}"), "x")
            .unwrap()
            .unwrap();
        assert_eq!(p.control[0].name, "join");
        assert_eq!(
            knob_refs(&p),
            [(
                "zenoh.lease_ms".to_string(),
                "control.join.period".to_string()
            )]
        );
        refused(&format!("{base}{join}{join}"), "stated twice");
        refused(
            &format!(
                "{base}[[rmw.realtime.control]]\nname = \"k\"\nperiod = 100\nbytes = {{ expr = \"8\" }}\n"
            ),
            "",
        );
    }

    #[test]
    fn a_level_is_keyed_by_the_claim_it_is_about() {
        let p = parse_rmw_realtime(XRCE, "x").unwrap().unwrap();
        assert_eq!(
            realtime_claims(&p),
            [
                "tx/0.server.cost",
                "lowering/history.keep_all/serial",
                "lowering/reliability.reliable/frame",
                "lowering/reliability.reliable/serial",
            ]
        );
        assert_eq!(p.evidence["tx/0.server.cost"], Evidence::Measured);
        assert_eq!(
            p.evidence["lowering/reliability.reliable/serial"],
            Evidence::Tested
        );
        // An id whose index or kind no longer matches (index 1 is the queue,
        // which states no timing claim) does not resolve.
        let moved = XRCE.replace("\"tx/0.server.cost\"", "\"tx/1.server.cost\"");
        refused(&moved, "names no claim");
        // The level is not a field of a component any more.
        let inline = XRCE.replace(
            "cost = { board = \"xrce.drive_io_cost\" }\n",
            "cost = { board = \"xrce.drive_io_cost\" }\nevidence = \"measured\"\n",
        );
        assert!(parse_rmw_realtime(&inline, "x").is_err());
    }

    #[test]
    fn the_digest_pins_what_a_profile_claims_not_its_levels_or_layout() {
        let d = |t: &str| parse_rmw_realtime(t, "x").unwrap().unwrap().digest;
        let base = d(XRCE);
        assert_eq!(base.len(), 64);
        // Raising a level leaves the digest: the record that justified it holds.
        assert_eq!(base, d(&XRCE.replace("= \"tested\"", "= \"measured\"")));
        // Comments and the [rmw] table around it are not the profile.
        assert_eq!(
            base,
            d(&format!(
                "# a comment\n{}",
                XRCE.replace("cpp_define = \"X\"", "cpp_define = \"Y\"")
            ))
        );
        // What a claim SAYS is.
        assert_ne!(
            base,
            d(&XRCE.replace("xrce.drive_io_cost", "xrce.drive_io_cost_v2"))
        );
        let link = |t: &str| parse_link_profile(t, "x").unwrap().digest;
        let l = "[link]\nclass = \"serial\"\nmedium = \"point-to-point\"\nmax_consecutive_loss = { board = \"uart.loss\" }\n";
        assert_eq!(
            link(l),
            link(&format!(
                "{l}[link.evidence]\nmax_consecutive_loss = \"measured\"\n"
            ))
        );
        assert!(
            parse_link_profile(
                &format!("{l}[link.evidence]\nbandwidth = \"measured\"\n"),
                "x"
            )
            .unwrap_err()
            .contains("names no claim")
        );
    }

    #[test]
    fn a_link_overhead_states_a_bound_not_an_average() {
        let link = |o: &str| {
            parse_link_profile(
                &format!(
                    "[link]\nclass = \"serial\"\nmedium = \"point-to-point\"\noverhead = {o}\n"
                ),
                "x",
            )
        };
        let l = link("{ worst = { expr = \"2 * frame.payload + 4\" }, min = { expr = \"frame.payload + 4\" } }").unwrap();
        assert!(l.overhead.unwrap().min.is_some());
        assert!(link("{ worst = { expr = \"2 * frame.payload + 4\" }, typical = { expr = \"frame.payload\" } }").is_err());
    }

    #[test]
    fn link_profiles() {
        let serial = "[link]\nclass = \"serial\"\nmedium = \"point-to-point\"\nbandwidth = { board = \"serial.baudrate\" }\noverhead = { worst = { expr = \"2 * frame.payload + 4\" } }\n";
        let l = parse_link_profile(serial, "x").unwrap();
        assert_eq!(l.class, "serial");
        assert!(l.max_consecutive_loss.is_none());
        let can = "[link]\nclass = \"frame\"\nmedium = \"shared\"\nbus = \"can0\"\n";
        assert_eq!(
            parse_link_profile(can, "x").unwrap().bus.as_deref(),
            Some("can0")
        );
        assert!(
            parse_link_profile("[link]\nclass = \"frame\"\nmedium = \"shared\"\n", "x")
                .unwrap_err()
                .contains("bus")
        );
        assert!(
            parse_link_profile(
                "[link]\nclass = \"tcp\"\nmedium = \"point-to-point\"\n",
                "x"
            )
            .unwrap_err()
            .contains("link class")
        );
        assert!(
            parse_link_profile(
                "[link]\nclass = \"serial\"\nmedium = \"point-to-point\"\nmtu = 64\n",
                "x"
            )
            .unwrap_err()
            .contains("never a value")
        );
    }

    #[test]
    fn describes_names_a_submodule_and_a_full_commit() {
        let pin = "0123456789abcdef0123456789abcdef01234567";
        let ok = format!(
            "[link]\nclass = \"serial\"\nmedium = \"point-to-point\"\n\
             describes = {{ submodule = \"third-party/x\", pin = \"{pin}\" }}\n"
        );
        let l = parse_link_profile(&ok, "x").unwrap();
        assert_eq!(l.describes.unwrap().submodule, "third-party/x");
        let rt = format!(
            "[rmw.realtime]\nstatus = \"unprofiled\"\n\
             describes = {{ submodule = \"a/b\", pin = \"{pin}\" }}\n"
        );
        assert!(
            parse_rmw_realtime(&rt, "x")
                .unwrap()
                .unwrap()
                .describes
                .is_some()
        );
        for (bad, needle) in [
            (
                "describes = { submodule = \"a/b\", pin = \"0123abc\" }",
                "40-character",
            ),
            (
                "describes = { submodule = \"/abs\", pin = \"0123456789abcdef0123456789abcdef01234567\" }",
                "repository root",
            ),
            (
                "describes = { submodule = \"a/b\", pin = \"0123456789ABCDEF0123456789abcdef01234567\" }",
                "40-character",
            ),
            ("describes = { submodule = \"a/b\" }", "pin"),
        ] {
            let t = format!("[link]\nclass = \"serial\"\nmedium = \"point-to-point\"\n{bad}\n");
            let e = parse_link_profile(&t, "x").unwrap_err();
            assert!(e.contains(needle), "{bad}: {e}");
        }
    }

    /// Every knob key the XRCE profile can name: the shared `knobs.toml` and
    /// the backend's own `nros-knobs.toml` (`key = "..."` under `[[knob]]`).
    fn registry_knob_keys() -> std::collections::BTreeSet<String> {
        let pkgs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut keys = std::collections::BTreeSet::new();
        for rel in [
            "tooling/nros-zephyr-build/knobs.toml",
            "rmw/xrce/nros-rmw-xrce/nros-knobs.toml",
        ] {
            let doc: toml::Value =
                toml::from_str(&std::fs::read_to_string(pkgs.join(rel)).unwrap()).unwrap();
            for row in doc
                .get("knob")
                .and_then(|k| k.as_array())
                .into_iter()
                .flatten()
            {
                if let Some(k) = row.get("key").and_then(|k| k.as_str()) {
                    keys.insert(k.to_string());
                }
            }
        }
        assert!(
            keys.len() > 50,
            "the registry read found {} knobs",
            keys.len()
        );
        keys
    }

    // GitHub #6688.
    #[test]
    fn a_local_path_is_its_own_list_and_holds_nothing_a_link_needs() {
        let base = "[rmw.realtime]\nstatus = \"profiled\"\n";
        let parse = |rows: &str| parse_rmw_realtime(&format!("{base}{rows}"), "x");
        let publisher = "kind = \"server\"\ndrive = \"publisher\"\n";

        let p = parse(&format!("[[rmw.realtime.local]]\n{publisher}"))
            .unwrap()
            .unwrap();
        assert_eq!(p.local.len(), 1);
        assert!(p.tx.is_empty() && p.rx.is_empty());

        let refused = |rows: &str, why: &str| {
            let e = parse(rows).expect_err(rows);
            assert!(e.contains(why), "{e}");
        };
        refused(
            "[[rmw.realtime.local]]\nkind = \"link\"\n",
            "local[0]: a sample that stays in the image meets no `link`",
        );
        for dir in ["tx", "rx"] {
            refused(
                &format!("[[rmw.realtime.{dir}]]\n{publisher}"),
                "only a `local` server runs inside the publishing callback",
            );
        }
        refused(
            &format!("[[rmw.realtime.local]]\n{publisher}cost = {{ board = \"a.b\" }}\n"),
            "states no `task` and no `cost`",
        );
        let unprofiled =
            format!("[rmw.realtime]\nstatus = \"unprofiled\"\n[[rmw.realtime.local]]\n{publisher}");
        assert!(parse_rmw_realtime(&unprofiled, "x").is_err());
    }

    // GitHub #6688: zenoh delivers in the publish call, into the receive ring
    // its remote samples use too.
    #[test]
    fn zenoh_states_its_same_image_path() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../rmw/zenoh/nros-rmw-zenoh/nros-rmw.toml");
        let text = std::fs::read_to_string(path).unwrap();
        let p = parse_rmw_realtime(&text, "zenoh").unwrap().unwrap();
        assert!(
            matches!(
                p.local[0],
                Component::Server {
                    drive: Drive::Publisher,
                    ..
                }
            ),
            "{:?}",
            p.local
        );
        assert_eq!(p.local.len(), 2);
        assert_eq!(Some(&p.local[1]), p.rx.last());
    }

    // phase-601 W13: XRCE over serial, as the backend's descriptor states it.
    #[test]
    fn the_xrce_profile_is_written_in_hop_order_and_names_real_knobs() {
        let pkg =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rmw/xrce/nros-rmw-xrce");
        let text = std::fs::read_to_string(pkg.join("nros-rmw.toml")).unwrap();
        let p = parse_rmw_realtime(&text, "xrce").unwrap().unwrap();
        assert_eq!(p.status, ProfileStatus::Profiled);
        let tx: Vec<_> = p.tx.iter().map(Component::kind).collect();
        assert_eq!(tx, ["queue", "fragment", "retransmit", "link", "relay"]);
        let rx: Vec<_> = p.rx.iter().map(Component::kind).collect();
        assert_eq!(rx, ["link", "server", "queue"]);
        assert!(p.locks.iter().any(|l| l.shared_with_callbacks));
        let known = registry_knob_keys();
        let refs = knob_refs(&p);
        assert!(refs.iter().any(|(k, _)| k == "xrce.heartbeat_ms"));
        for (k, at) in &refs {
            assert!(known.contains(k), "{at}: knob {k:?} is not in the registry");
        }
        // Every QoS policy has a serial row.
        for policy in POLICIES {
            assert!(
                p.lowering
                    .get(*policy)
                    .and_then(|r| r.get("serial"))
                    .is_some(),
                "no serial row for {policy}"
            );
        }
        let link = std::fs::read_to_string(pkg.join("nros-link.toml")).unwrap();
        let l = parse_link_profile(&link, "xrce link").unwrap();
        assert_eq!(l.class, "serial");
        assert_eq!(l.medium, Medium::PointToPoint);
        if let Some(Param::Knob(k)) = &l.mtu {
            assert!(
                known.contains(k),
                "link mtu knob {k:?} is not in the registry"
            );
        } else {
            panic!("the link's mtu names a knob");
        }
        assert_eq!(
            p.describes.as_ref().map(|d| &d.submodule),
            l.describes.as_ref().map(|d| &d.submodule)
        );
    }

    // The framing arithmetic the link profile states, checked against the
    // client's own encoder rules: a worst-case frame escapes every byte but
    // the BEGIN flag.
    #[test]
    fn the_xrce_framing_overhead_matches_the_encoder() {
        let pkg =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rmw/xrce/nros-rmw-xrce");
        let l = parse_link_profile(
            &std::fs::read_to_string(pkg.join("nros-link.toml")).unwrap(),
            "xrce link",
        )
        .unwrap();
        let o = l.overhead.unwrap();
        let eval = |p: &Param, payload: f64| match p {
            Param::Expr(e) => e
                .value(&|f| (f == "frame.payload").then_some(payload))
                .unwrap(),
            _ => panic!("overhead is an expression"),
        };
        for payload in [0.0, 1.0, 120.0, 504.0] {
            // flag + (src, dst, len 2, header 8 + payload, crc 2)
            let inner = 1.0 + 1.0 + 2.0 + (payload + 8.0) + 2.0;
            assert_eq!(eval(&o.worst, payload), 1.0 + 2.0 * inner);
            assert_eq!(eval(o.min.as_ref().unwrap(), payload), 1.0 + inner);
        }
    }

    // Acceptance (#6112): every in-tree backend's descriptor parses and
    // validates, unprofiled until phase-601 W13 writes its tables.
    #[test]
    fn every_in_tree_backend_states_a_realtime_profile() {
        let rmw = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rmw");
        let mut seen = Vec::new();
        for backend in [
            "zenoh/nros-rmw-zenoh",
            "xrce/nros-rmw-xrce",
            "cyclonedds/nros-rmw-cyclonedds",
            "uorb/nros-rmw-uorb",
        ] {
            let path = rmw.join(backend).join("nros-rmw.toml");
            let text = std::fs::read_to_string(&path).unwrap();
            let p = parse_rmw_realtime(&text, &path.display().to_string()).unwrap();
            assert!(p.is_some(), "{} has no [rmw.realtime]", path.display());
            seen.push(backend);
        }
        assert_eq!(seen.len(), 4);
    }

    // phase-601 W13 -- the in-tree profiles, read as the files they are.
    fn in_tree(rel: &str) -> (std::path::PathBuf, String) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(rel);
        let text = std::fs::read_to_string(&path).unwrap();
        (path, text)
    }

    /// Every knob a profile names, as a `{ knob = }` parameter or a `knob.`
    /// fact in an expression, with where.
    fn every_knob(p: &RealtimeProfile) -> Vec<(String, String)> {
        let mut out = knob_refs(p);
        let mut exprs: Vec<(String, &Expr)> = Vec::new();
        for (dir, list) in p.directions() {
            for (i, c) in list.iter().enumerate() {
                if let Some(w) = c.when() {
                    exprs.push((format!("{dir}[{i}].when"), w));
                }
                for (field, param) in c.params() {
                    if let Param::Expr(e) = param {
                        exprs.push((format!("{dir}[{i}].{field}"), e));
                    }
                }
            }
        }
        for c in &p.control {
            if let Some(w) = &c.when {
                exprs.push((format!("control.{}.when", c.name), w));
            }
            for (field, param) in [("period", &c.period), ("bytes", &c.bytes)] {
                if let Param::Expr(e) = param {
                    exprs.push((format!("control.{}.{field}", c.name), e));
                }
            }
        }
        for (at, e) in exprs {
            for f in e.facts() {
                if let Some(k) = f.strip_prefix("knob.") {
                    out.push((k.to_string(), at.clone()));
                }
            }
        }
        out
    }

    /// The registry keys of the knob catalogs a backend's profile may name:
    /// its own `nros-knobs.toml` and the shared one.
    fn registry_keys(own: &str) -> std::collections::BTreeSet<String> {
        let mut keys = std::collections::BTreeSet::new();
        for rel in [own, "tooling/nros-zephyr-build/knobs.toml"] {
            let (_, text) = in_tree(rel);
            let doc: toml::Value = toml::from_str(&text).unwrap();
            for k in doc["knob"].as_array().unwrap() {
                if let Some(key) = k.get("key").and_then(|v| v.as_str()) {
                    keys.insert(key.to_string());
                }
            }
        }
        keys
    }

    /// The zenoh-pico profile states what zenoh-pico does over a frame link
    /// (its multicast CAN transport): no retransmission, so reliable is
    /// unsupported and best effort native (RFC-0150 §6.4's own example);
    /// stages a knob switches carry a `when`; the protocol's JOIN and
    /// KEEPALIVE frames are control rows a shared-bus analysis counts.
    #[test]
    fn the_zenoh_profile_states_its_frame_link_behaviour() {
        let (path, text) = in_tree("rmw/zenoh/nros-rmw-zenoh/nros-rmw.toml");
        let p = parse_rmw_realtime(&text, &path.display().to_string())
            .unwrap()
            .unwrap();
        assert_eq!(p.status, ProfileStatus::Profiled);
        let row = |policy: &str| &p.lowering[policy]["frame"];
        assert_eq!(row("reliability.reliable").status, Status::Unsupported);
        assert_eq!(row("reliability.best_effort").status, Status::Native);
        assert_eq!(row("durability.volatile").status, Status::Native);
        assert_eq!(row("history.keep_all").status, Status::Approximated);
        let kinds: Vec<&str> = p.tx.iter().map(|c| c.kind()).collect();
        assert_eq!(kinds, ["black-box", "fragment", "link"]);
        // zenoh's per-message envelope is stated, so it is a claim the kit
        // can measure.
        assert!(matches!(
            &p.tx[1],
            Component::Fragment {
                envelope: Some(_),
                ..
            }
        ));
        assert!(realtime_claims(&p).contains(&"tx/1.fragment.envelope".to_string()));
        // The batch stage is present only while batching is on, and states
        // no upper bound: a try-flush can be deferred without limit.
        assert!(p.tx[0].when().is_some());
        assert!(matches!(
            &p.tx[0],
            Component::BlackBox {
                delay_max: None,
                ..
            }
        ));
        // The two read paths are exclusive, one per threading mode.
        let servers: Vec<&Component> = p.rx.iter().filter(|c| c.kind() == "server").collect();
        assert_eq!(servers.len(), 2);
        assert!(servers.iter().all(|c| c.when().is_some()));
        let control: Vec<&str> = p.control.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(control, ["join", "keepalive"]);
    }

    /// Every knob the zenoh profile names exists in a knob registry, so a
    /// typo is a test failure rather than a fact no resolver ever states
    /// (which would read as "unstated" and quietly take the conservative
    /// branch forever).
    #[test]
    fn every_knob_the_zenoh_profile_names_is_registered() {
        let (path, text) = in_tree("rmw/zenoh/nros-rmw-zenoh/nros-rmw.toml");
        let p = parse_rmw_realtime(&text, &path.display().to_string())
            .unwrap()
            .unwrap();
        let keys = registry_keys("rmw/zenoh/nros-rmw-zenoh/nros-knobs.toml");
        let named = every_knob(&p);
        assert!(named.len() >= 8, "the walk found the knobs: {named:?}");
        let unknown: Vec<_> = named.iter().filter(|(k, _)| !keys.contains(k)).collect();
        assert!(
            unknown.is_empty(),
            "knobs no registry declares: {unknown:?}"
        );
    }

    // GitHub #6852 -- the drive mode the descriptor states is the shim's.
    /// zpico.c's `ZPICO_DRIVE_THREAD` condition, as its terms: each is
    /// `Z_FEATURE_MULTI_THREAD == 1` or `!defined(<macro>)`. A term of any
    /// other shape fails, so a change to the macro is a change to this test.
    fn shim_drive_thread_terms() -> Vec<String> {
        let (_, c) = in_tree("rmw/zenoh/zpico-sys/c/zpico/zpico.c");
        let lines: Vec<&str> = c.lines().collect();
        let define = lines
            .iter()
            .position(|l| l.trim() == "#define ZPICO_DRIVE_THREAD 1")
            .expect("zpico.c defines ZPICO_DRIVE_THREAD");
        let start = (0..define)
            .rev()
            .find(|&i| lines[i].trim_start().starts_with("#if"))
            .expect("the define sits under an #if");
        let cond: String = lines[start..define]
            .iter()
            .map(|l| l.trim().trim_end_matches('\\').trim())
            .collect::<Vec<_>>()
            .join(" ");
        cond.trim_start_matches("#if")
            .split("&&")
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    }

    /// The shim's answer for a build with `defined` macros and this
    /// `Z_FEATURE_MULTI_THREAD`.
    fn shim_drives_a_thread(terms: &[String], defined: &[String], multi_thread: u8) -> bool {
        terms.iter().all(|t| {
            if t == "Z_FEATURE_MULTI_THREAD == 1" {
                multi_thread == 1
            } else if let Some(m) = t
                .strip_prefix("!defined(")
                .and_then(|m| m.strip_suffix(')'))
            {
                !defined.iter().any(|d| d == m)
            } else {
                panic!("a term of ZPICO_DRIVE_THREAD this test cannot read: `{t}`")
            }
        })
    }

    /// For every port the zenoh descriptor builds, every link it can build it
    /// with, and either value of `zenoh.multi_thread`, the descriptor's rx
    /// drive is a task exactly when the shim's macro chooses THREAD mode.
    ///
    /// The macros a port's build defines are its `[port.*]` `defines` and
    /// `defines_kv`. Its `Z_FEATURE_MULTI_THREAD` is the `defines_kv` value;
    /// where the port states none, POSIX takes the knob (nros-zpico-build's
    /// `posix_multi_thread`) and so does Zephyr (its module maps
    /// `CONFIG_NROS_ZENOH_MULTI_THREAD`), and any other port gets the
    /// generated config header's default, 0. A bare-metal build with a
    /// serial link alone swaps `ZPICO_SMOLTCP` for `ZPICO_SERIAL` (the
    /// zpico build runner's step 6).
    #[test]
    fn rx_drive_agrees_with_the_shim_on_every_port() {
        let terms = shim_drive_thread_terms();
        assert!(terms.len() >= 4, "{terms:?}");
        let (path, text) = in_tree("rmw/zenoh/nros-rmw-zenoh/nros-rmw.toml");
        let p = parse_rmw_realtime(&text, &path.display().to_string())
            .unwrap()
            .unwrap();
        let doc: toml::Value = toml::from_str(&text).unwrap();
        let ports = doc["port"].as_table().unwrap();
        let strs = |v: Option<&toml::Value>| -> Vec<String> {
            v.and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|d| d.as_str().map(str::to_string))
                .collect()
        };
        let mut checked = Vec::new();
        for (port, t) in ports {
            let kv = t.get("defines_kv").and_then(toml::Value::as_table);
            let mut defined = strs(t.get("defines"));
            defined.extend(kv.into_iter().flat_map(|kv| kv.keys().cloned()));
            // A conditional define the macro reads would make the answer
            // depend on a capability this test does not walk.
            let conditional: Vec<String> = t
                .get("defines_conditional")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|d| d.get("name")?.as_str().map(str::to_string))
                .collect();
            assert!(
                !conditional
                    .iter()
                    .any(|d| terms.iter().any(|t| t.contains(d.as_str()))),
                "{port}: the macro reads a conditional define"
            );
            let mut links = vec![("as stated", defined.clone())];
            if defined.iter().any(|d| d == "ZPICO_SMOLTCP") {
                let serial = defined
                    .iter()
                    .map(|d| {
                        if d == "ZPICO_SMOLTCP" {
                            "ZPICO_SERIAL".to_string()
                        } else {
                            d.clone()
                        }
                    })
                    .collect();
                links.push(("serial only", serial));
            }
            let stated_mt = kv
                .and_then(|kv| kv.get("Z_FEATURE_MULTI_THREAD"))
                .and_then(toml::Value::as_str)
                .map(|v| v.parse::<u8>().unwrap());
            for knob in [0u8, 1] {
                let mt = match (stated_mt, port.as_str()) {
                    (Some(mt), _) => mt,
                    (None, "posix" | "zephyr") => knob,
                    (None, _) => 0,
                };
                for (link, defined) in &links {
                    let shim = shim_drives_a_thread(&terms, defined, mt);
                    let fact = |f: &str| match f.strip_prefix("platform.") {
                        Some(name) => Some(if name == port { 1.0 } else { 0.0 }),
                        None => (f == "knob.zenoh.multi_thread").then_some(f64::from(knob)),
                    };
                    let drive = p.rx_drive(&fact).unwrap();
                    assert_eq!(
                        drive == Drive::Task,
                        shim,
                        "port `{port}`, link {link}, zenoh.multi_thread = {knob}: the shim \
                         drives a thread: {shim}, the descriptor says {drive:?}"
                    );
                    checked.push((port.clone(), shim));
                }
            }
        }
        // Both modes are reached, so neither side is constant.
        assert!(checked.iter().any(|(_, t)| *t) && checked.iter().any(|(_, t)| !*t));
        for port in [
            "posix",
            "zephyr",
            "freertos",
            "nuttx",
            "threadx",
            "bare-metal",
        ] {
            assert!(checked.iter().any(|(p, _)| p == port), "{port} unchecked");
        }
    }

    /// ThreadX sets `Z_FEATURE_MULTI_THREAD = 1` and still runs zenoh in
    /// caller mode, so the knob at 1 does not make its drive a task; nor on
    /// a bare-metal build.
    #[test]
    fn threadx_and_bare_metal_with_multi_thread_on_are_driven_by_the_caller() {
        let (path, text) = in_tree("rmw/zenoh/nros-rmw-zenoh/nros-rmw.toml");
        let p = parse_rmw_realtime(&text, &path.display().to_string())
            .unwrap()
            .unwrap();
        for port in ["threadx", "bare-metal"] {
            let fact = |f: &str| match f.strip_prefix("platform.") {
                Some(name) => Some(if name == port { 1.0 } else { 0.0 }),
                None => (f == "knob.zenoh.multi_thread").then_some(1.0),
            };
            assert_eq!(p.rx_drive(&fact), Some(Drive::ExecutorPolled), "{port}");
        }
    }

    /// A build whose platform or knob nobody states is driven by the caller:
    /// unknown is never read as a task of the backend's own.
    #[test]
    fn an_unstated_drive_is_the_callers() {
        let (path, text) = in_tree("rmw/zenoh/nros-rmw-zenoh/nros-rmw.toml");
        let p = parse_rmw_realtime(&text, &path.display().to_string())
            .unwrap()
            .unwrap();
        assert_eq!(p.rx_drive(&|_| None), Some(Drive::ExecutorPolled));
        // The knob alone, at 1, says nothing about the port.
        let knob_only = |f: &str| (f == "knob.zenoh.multi_thread").then_some(1.0);
        assert_eq!(p.rx_drive(&knob_only), Some(Drive::ExecutorPolled));
        // A port the rows do not name is caller mode.
        let other = |f: &str| {
            f.starts_with("platform.")
                .then_some(0.0)
                .or_else(|| (f == "knob.zenoh.multi_thread").then_some(1.0))
        };
        assert_eq!(p.rx_drive(&other), Some(Drive::ExecutorPolled));
    }

    /// XRCE's read path is always the caller's.
    #[test]
    fn the_xrce_drive_is_always_the_callers() {
        let (path, text) = in_tree("rmw/xrce/nros-rmw-xrce/nros-rmw.toml");
        let p = parse_rmw_realtime(&text, &path.display().to_string())
            .unwrap()
            .unwrap();
        assert_eq!(p.rx_drive(&|_| Some(1.0)), Some(Drive::ExecutorPolled));
    }

    /// Every `platform.<port>` the zenoh profile names is a port its
    /// descriptor builds, so a misspelt port cannot read as "another port"
    /// and quietly take caller mode where the build runs a thread.
    #[test]
    fn every_platform_the_zenoh_profile_names_is_one_of_its_ports() {
        let (path, text) = in_tree("rmw/zenoh/nros-rmw-zenoh/nros-rmw.toml");
        let p = parse_rmw_realtime(&text, &path.display().to_string())
            .unwrap()
            .unwrap();
        let doc: toml::Value = toml::from_str(&text).unwrap();
        let ports = doc["port"].as_table().unwrap();
        let mut named = 0;
        for c in &p.rx {
            for f in c.when().map(Expr::facts).unwrap_or_default() {
                if let Some(port) = f.strip_prefix("platform.") {
                    named += 1;
                    assert!(ports.contains_key(port), "`{f}` names no [port.{port}]");
                }
            }
        }
        assert!(named >= 4);
    }

    /// The registry check is not vacuous: a misspelt knob is caught.
    #[test]
    fn the_knob_registry_check_catches_a_misspelt_knob() {
        let p = parse_rmw_realtime(
            "[rmw.realtime]\nstatus = \"profiled\"\n[[rmw.realtime.tx]]\nkind = \"link\"\n\
             when = \"knob.zenoh.tx_bacth == 1\"\n",
            "x",
        )
        .unwrap()
        .unwrap();
        let keys = registry_keys("rmw/zenoh/nros-rmw-zenoh/nros-knobs.toml");
        let named = every_knob(&p);
        assert_eq!(named.len(), 1);
        assert!(!keys.contains(&named[0].0));
    }

    /// The CAN FD medium's profile: one shared medium, analysed with a bus
    /// table of kind `can`, stating no loss of its own (the bus's error
    /// model does).
    #[test]
    fn the_can_link_profile_is_a_shared_frame_medium() {
        let (path, text) = in_tree("drivers/can/nros-link.toml");
        let l = parse_link_profile(&text, &path.display().to_string()).unwrap();
        assert_eq!(l.class, "frame");
        assert_eq!(l.medium, Medium::Shared);
        assert_eq!(l.bus.as_deref(), Some("can"));
        assert!(l.max_consecutive_loss.is_none());
        assert!(l.overhead.as_ref().is_some_and(|o| o.min.is_some()));
    }

    /// The IP media: a stream (TCP) and a datagram (UDP) profile, each a
    /// shared medium read with a `[net.<name>]` table, stating the IP stack's
    /// bytes only (no protocol framing) and no loss bound.
    #[test]
    fn the_ip_link_profiles_are_shared_media_with_no_loss_bound() {
        for (file, class, worst_hdr, min_hdr) in [
            ("drivers/net/links/stream/nros-link.toml", "stream", 100, 40),
            (
                "drivers/net/links/datagram/nros-link.toml",
                "datagram",
                48,
                28,
            ),
        ] {
            let (path, text) = in_tree(file);
            let l = parse_link_profile(&text, &path.display().to_string()).unwrap();
            assert_eq!(l.class, class);
            assert_eq!(l.medium, Medium::Shared);
            assert_eq!(l.bus.as_deref(), Some("net"));
            assert!(l.max_consecutive_loss.is_none(), "{file}");
            assert!(l.describes.is_none(), "{file}: the medium is no protocol's");
            assert_eq!(l.tasks.len(), 1);
            let o = l.overhead.as_ref().unwrap();
            let at = |p: &Param| match p {
                Param::Expr(e) => e.value(&|f| (f == "frame.payload").then_some(1000.0)).ok(),
                other => panic!("{other:?}"),
            };
            assert_eq!(at(&o.worst), Some(1000.0 + f64::from(worst_hdr)), "{file}");
            assert_eq!(
                at(o.min.as_ref().unwrap()),
                Some(1000.0 + f64::from(min_hdr)),
                "{file}"
            );
        }
    }

    /// #6309 -- `[rmw.realtime.startup]` states the session set-up and
    /// discovery bounds; each absent one stays unknown, and a key the table
    /// does not know is refused rather than read as unstated.
    #[test]
    fn the_startup_table_states_session_and_discovery() {
        let base = "[rmw.realtime]\nstatus = \"unprofiled\"\n";
        let p = parse_rmw_realtime(
            &format!("{base}[rmw.realtime.startup]\nsession_us = 200000\n"),
            "x",
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            p.startup,
            Some(StartupRow {
                session_us: Some(200_000),
                discovery_us: None,
            })
        );
        assert_eq!(
            parse_rmw_realtime(base, "x").unwrap().unwrap().startup,
            None
        );
        assert!(
            parse_rmw_realtime(&format!("{base}[rmw.realtime.startup]\nsession = 1\n"), "x")
                .is_err()
        );
    }

    // GitHub #6597.
    #[test]
    fn hop_stages_read_the_build_and_never_default_a_missing_fact() {
        use nros_orchestration_ir::guard_hops::{HopStage, QueueFull};
        let p = parse_rmw_realtime(XRCE, "t").unwrap().unwrap();
        let knobs = |f: &str| match f {
            "knob.xrce.stream_history" => Some(4.0),
            "knob.xrce.transport_mtu" => Some(120.0),
            "knob.xrce.heartbeat_ms" => Some(2.5),
            _ => None,
        };
        let mut links = 0;
        let got = hop_stages(&p.tx, &knobs, "", &mut || {
            links += 1;
            Some(HopStage::BlackBox {
                min_us: 0,
                max_us: Some(1),
            })
        });
        assert_eq!(links, 1);
        assert_eq!(
            got,
            [
                HopStage::ServerInLevel {},
                HopStage::Queue {
                    depth: 4,
                    on_full: QueueFull::RefuseWrite
                },
                HopStage::Fragment { payload: 120 },
                // 2.5 ms, in µs.
                HopStage::Retransmit {
                    round_us: 2500,
                    limit: None
                },
                HopStage::BlackBox {
                    min_us: 0,
                    max_us: Some(1)
                },
                // No turnaround stated: unbounded, not zero.
                HopStage::Relay {
                    turnaround_us: None
                },
            ]
        );
        // With no knob, each component that reads one is a gap naming it,
        // with whose build it is; a `link` the caller skips is nothing.
        let got = hop_stages(&p.tx, &|_| None, "the sender's", &mut || None);
        assert_eq!(got.len(), 5, "{got:?}");
        assert_eq!(
            got[1],
            HopStage::Unstated {
                component: "queue".into(),
                missing: vec!["the sender's knob.xrce.stream_history".into()],
            }
        );
    }

    // GitHub #6597.
    #[test]
    fn a_when_decides_presence_and_an_unstated_one_is_a_gap() {
        use nros_orchestration_ir::guard_hops::HopStage;
        let text = "[rmw.realtime]\nstatus = \"profiled\"\n\
            [[rmw.realtime.tx]]\nkind = \"black-box\"\nwhen = \"knob.a.batch == 1\"\n\
            delay_min = { expr = \"0\" }\ndelay_max = { knob = \"a.flush_ms\" }\n";
        let p = parse_rmw_realtime(text, "t").unwrap().unwrap();
        let on = |f: &str| match f {
            "knob.a.batch" => Some(1.0),
            "knob.a.flush_ms" => Some(50.0),
            _ => None,
        };
        let off = |f: &str| (f == "knob.a.batch").then_some(0.0);
        assert_eq!(
            hop_stages(&p.tx, &on, "", &mut || None),
            [HopStage::BlackBox {
                min_us: 0,
                max_us: Some(50_000)
            }]
        );
        assert!(hop_stages(&p.tx, &off, "", &mut || None).is_empty());
        assert_eq!(
            hop_stages(&p.tx, &|_| None, "", &mut || None),
            [HopStage::Unstated {
                component: "black-box".into(),
                missing: vec!["knob.a.batch".into()],
            }]
        );
    }
}
