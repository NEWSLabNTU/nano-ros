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
//   matters.
// - Kinds: queue, server (task or executor-polled), link, retransmit,
//   fragment, relay, black-box.
// - Parameters are REFERENCES only: a knob's registry name, a board fact, or
//   an expression over facts. A literal value is a parse error, because a
//   value restated here would drift from the build that really sets it
//   (§6.6).
// - A lowering row is native, conditional (with a boolean over facts),
//   approximated (with its semantics stated) or unsupported, per QoS policy
//   and link class. A backend not yet profiled says `status = "unprofiled"`,
//   which the check reports as a finding, never as conformance.
// - A link is point-to-point, or `shared` naming a bus facts table (§6.5;
//   the table itself is phase-601 W13).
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
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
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
        depth: Param,
        #[serde(default)]
        slot: Option<Param>,
        on_full: OnFull,
    },
    Server {
        drive: Drive,
        /// The task row that drains it, for `drive = "task"`.
        #[serde(default)]
        task: Option<String>,
        /// The cost of one release, for `drive = "executor-polled"`.
        #[serde(default)]
        cost: Option<Param>,
        #[serde(default)]
        evidence: Option<Evidence>,
    },
    /// The image's link: its facts come from the link profile.
    Link {},
    Retransmit {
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
        /// The size of one frame the protocol hands the link.
        mtu: Param,
        /// The protocol's own bytes in every frame (its message header and
        /// fragment subheader), so a frame carries `mtu - header` bytes of the
        /// message (phase-601 W13). Absent: 0, the whole frame is payload.
        #[serde(default)]
        header: Option<Param>,
    },
    Relay {
        name: String,
        /// Absent: unbounded (§6.5).
        #[serde(default)]
        turnaround: Option<Param>,
        #[serde(default)]
        evidence: Option<Evidence>,
    },
    BlackBox {
        #[serde(default)]
        delay_min: Option<Param>,
        #[serde(default)]
        delay_max: Option<Param>,
        #[serde(default)]
        evidence: Option<Evidence>,
    },
}

impl Component {
    pub fn kind(&self) -> &'static str {
        match self {
            Component::Queue { .. } => "queue",
            Component::Server { .. } => "server",
            Component::Link {} => "link",
            Component::Retransmit { .. } => "retransmit",
            Component::Fragment { .. } => "fragment",
            Component::Relay { .. } => "relay",
            Component::BlackBox { .. } => "black-box",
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
            Component::Link {} => {}
            Component::Retransmit { period, rounds } => {
                v.push(("period", period));
                if let Some(r) = rounds {
                    v.push(("rounds", r));
                }
            }
            Component::Fragment { mtu, header } => {
                v.push(("mtu", mtu));
                if let Some(h) = header {
                    v.push(("header", h));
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
    #[serde(default)]
    pub tasks: Vec<TaskRow>,
    #[serde(default)]
    pub locks: Vec<LockRow>,
    /// `<policy key>` -> `<link class>` -> row.
    #[serde(default)]
    pub lowering: BTreeMap<String, BTreeMap<String, LoweringRow>>,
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
    /// For `medium = "shared"`: the bus facts table (phase-601 W13).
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
    let Some(p) = f.rmw.and_then(|r| r.realtime) else {
        return Ok(None);
    };
    validate_realtime(&p).map_err(|e| format!("{origin}: [rmw.realtime]: {e}"))?;
    Ok(Some(p))
}

/// The `[link]` of an `nros-link.toml`, validated.
pub fn parse_link_profile(text: &str, origin: &str) -> Result<LinkProfile, String> {
    let f: LinkFile = toml::from_str(text).map_err(|e| format!("{origin}: {e}"))?;
    validate_link(&f.link).map_err(|e| format!("{origin}: [link]: {e}"))?;
    Ok(f.link)
}

fn validate_realtime(p: &RealtimeProfile) -> Result<(), String> {
    if p.status == ProfileStatus::Unprofiled
        && (!p.tx.is_empty() || !p.rx.is_empty() || !p.lowering.is_empty())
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
    let tasks: Vec<&str> = p.tasks.iter().map(|t| t.name.as_str()).collect();
    for (dir, list) in [("tx", &p.tx), ("rx", &p.rx)] {
        for (i, c) in list.iter().enumerate() {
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
                    _ => {}
                }
            }
            for (field, param) in c.params() {
                if let Param::Expr(e) = param {
                    e.check_scopes()
                        .map_err(|m| format!("{dir}[{i}].{field}: {m}"))?;
                }
            }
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
    Ok(())
}

fn validate_link(l: &LinkProfile) -> Result<(), String> {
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
    for (dir, list) in [("tx", &p.tx), ("rx", &p.rx)] {
        for (i, c) in list.iter().enumerate() {
            for (field, param) in c.params() {
                if let Param::Knob(k) = param {
                    out.push((k.clone(), format!("{dir}[{i}].{field}")));
                }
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
evidence = "measured"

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
            assert_eq!(eval(o.typical.as_ref().unwrap(), payload), 1.0 + inner);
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
}
