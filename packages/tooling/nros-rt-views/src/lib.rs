//! The real-time compiler's views, the ones real-time engineers judge a
//! system from, and their formats.
//!
//! Each view is drawn from the levels a compilation wrote (the timing,
//! dispatch and realized levels and the report, as versioned JSON) and never
//! computes anything of its own, so it always agrees with the verdicts:
//!
//! - [`Table`], the response-time table: per callback, C with its evidence,
//!   T, J, D, B, R, the slack, the rule that gave R and its verdict;
//! - [`LevelMap`], the priority and level map: per core, the levels, their
//!   kernel priorities and classes, and what runs in each;
//! - [`Utilisation`]: per core and per level, U, the bound that applies and
//!   the headroom.
//!
//! Each has a text form for diffs ([`Table::text`] and its siblings), a JSON
//! form with a versioned schema ([`VIEWS_VERSION`]), and all three render into
//! one self-contained HTML page ([`report_html`]) that needs no network.
//!
//! The text is for people and nothing should parse it. A view's JSON is an
//! interchange format: it is meant to be parsed by other tools, it is
//! versioned on its own (`nros-rt-view-<name>`), apart from the levels it is
//! drawn from, and every value that may be missing has one shape,
//! `{"kind": ..., "value" | "reason": ...}`, whatever its kind.
//!
//! The views show the dispatch level's placement as it records it: per node,
//! with the node's callback groups each level runs. A node whose groups sit
//! in more than one level is in each of them with its own groups, but no
//! group declaration names its callbacks, so which callbacks run where is not
//! known: its placement and every utilisation it touches read as refused
//! ([`SPLIT_REFUSED`]) rather than counting it twice, and the map lists its
//! groups under each level.
//!
//! A number the levels do not carry is never invented: a fact nobody stated
//! reads as [`Cell::Unstated`], and one the analysis cannot give yet reads as
//! [`Cell::Refused`] with the reason.

// RFC-0151 D10, M2-3 of #6327. The formats start here and move to
// ros-launch-manifest once they settle (user ruling, 2026-12-14), the path
// `rta.rs` took; so this crate reads the levels' JSON and depends on nothing
// of nano-ros.

use serde::Serialize;
use serde_json::Value;
use std::fmt::Write as _;

mod amalthea;
mod chains;
mod compare;
mod export;
mod html;
mod sensitivity;

pub use amalthea::{AMALTHEA_NS, export_amalthea};
pub use chains::{ChainRoute, ChainStep, ChainTerm, Chains};
pub use compare::{Check, Compare, CompareRow, OBSERVED_SCHEMA, Run};
pub use export::{EXPORT_VERSION, Graph, export_dot, export_json};
pub use html::report_html;
pub use sensitivity::{Sensitivity, SensitivityRow, TIGHT_PERCENT};

/// The version of every view's JSON. Raised when a field is renamed, removed
/// or changes meaning; adding a field keeps it.
// 2: a verdict with no bound is `unbounded` or `refused`, never
// `unanalysable` (#6711).
pub const VIEWS_VERSION: u32 = 2;

/// The level-file format these views read.
pub const LEVELS_VERSION: u64 = 5;

/// Why the blocking column has no value yet. The analysis charges blocking
/// from levels and the RMW's locks inside R, but does not record the term on
/// its own, and blocking from every other shared resource is not analysed.
// RFC-0151 D13 (blocking from shared resources) is the gap.
pub const BLOCKING_REFUSED: &str = "blocking is not recorded on its own yet: R includes the \
     blocking from levels and the RMW's stated locks, and blocking from other shared resources \
     is not analysed";

/// Why a node's placement, and any utilisation it is part of, is refused
/// when the node sits in more than one level.
// #6668: members carry their groups; a producer of group member lists is the
// follow-up that lets a split node's callbacks be placed.
pub const SPLIT_REFUSED: &str = "the node's callback groups sit in different levels, and no group \
     declaration names its callbacks, so which callbacks run in which level is not known";

/// The one JSON shape of every value that may be missing:
/// `{"kind": "us" | "ppm", "value": n}`, `{"kind": "unstated"}`, or
/// `{"kind": "refused", "reason": "..."}`.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Tagged<'a> {
    Us { value: i64 },
    Ppm { value: u64 },
    Unstated,
    Refused { reason: &'a str },
}

/// One value of a view. Its JSON has one shape whatever its kind:
/// `{"kind": "us", "value": n}`, `{"kind": "unstated"}` or
/// `{"kind": "refused", "reason": "..."}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cell {
    /// A duration in microseconds (negative only for a slack: a miss).
    Us(i64),
    /// Nobody stated the fact.
    Unstated,
    /// The analysis cannot give it, for the reason given.
    Refused(String),
}

impl Serialize for Cell {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Cell::Us(value) => Tagged::Us { value: *value },
            Cell::Unstated => Tagged::Unstated,
            Cell::Refused(reason) => Tagged::Refused { reason },
        }
        .serialize(s)
    }
}

impl Cell {
    fn of_us(v: &Value) -> Cell {
        v.as_u64()
            .and_then(|u| i64::try_from(u).ok())
            .map_or(Cell::Unstated, Cell::Us)
    }

    /// The cell as one table cell of text.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Cell::Us(us) => format!("{us}"),
            Cell::Unstated => "unstated".into(),
            Cell::Refused(_) => "refused".into(),
        }
    }
}

/// The levels one compilation of one image wrote, as read from its files.
#[derive(Clone, Debug)]
pub struct Levels {
    /// The image the files are named after.
    pub image: String,
    /// Whether the image is a safety image.
    pub safety: bool,
    pub(crate) tir: Value,
    pub(crate) dir: Value,
    pub(crate) rir: Value,
    pub(crate) report: Value,
}

impl Levels {
    /// The levels from the four files' JSON, in lowering order: the timing,
    /// dispatch and realized levels and the report. Refused, saying which,
    /// for a file that is not that level or that another format wrote.
    pub fn from_files(
        image: &str,
        tir: &Value,
        dir: &Value,
        rir: &Value,
        report: &Value,
    ) -> Result<Levels, String> {
        let body = |v: &Value, name: &str| -> Result<Value, String> {
            if v["schema"].as_str() != Some(&format!("nros-rt-{name}")) {
                return Err(format!("the {name} file is not the {name} level"));
            }
            match v["version"].as_u64() {
                Some(LEVELS_VERSION) => Ok(v[name].clone()),
                Some(other) => Err(format!(
                    "the {name} file is format {other}, and these views read format \
                     {LEVELS_VERSION}; rebuild the image with this nros"
                )),
                None => Err(format!("the {name} file has no `version`")),
            }
        };
        Ok(Levels {
            image: image.to_string(),
            safety: tir["safety"].as_bool().unwrap_or(false),
            tir: body(tir, "tir")?,
            dir: body(dir, "dir")?,
            rir: body(rir, "rir")?,
            report: body(report, "report")?,
        })
    }

    pub(crate) fn records(&self) -> &[Value] {
        self.tir["callback_records"]
            .as_array()
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn plans(&self) -> &[Value] {
        self.dir["levels"].as_array().map_or(&[], Vec::as_slice)
    }

    /// Every level a node is a member of, as (core, level index, kernel
    /// priority), from the dispatch level.
    fn levels_of(&self, node: &str) -> Vec<(Option<u64>, u64, Option<i64>)> {
        let mut out = Vec::new();
        for plan in self.plans() {
            for level in plan["levels"].as_array().map_or(&[][..], Vec::as_slice) {
                let member = level["members"]
                    .as_array()
                    .is_some_and(|m| m.iter().any(|m| m["node"].as_str() == Some(node)));
                if member {
                    out.push((
                        plan["core"].as_u64(),
                        level["index"].as_u64().unwrap_or(0),
                        level["priority"].as_i64(),
                    ));
                }
            }
        }
        out
    }

    /// Where a node runs: its one level, or refused when it sits in more
    /// than one ([`SPLIT_REFUSED`]).
    fn placement_of(&self, node: &str) -> Placement {
        let mut at = self.levels_of(node);
        match at.len() {
            0 => Placement::Unplaced,
            1 => {
                let (core, level, priority) = at.remove(0);
                Placement::Placed {
                    core,
                    level,
                    priority,
                }
            }
            _ => Placement::Refused(SPLIT_REFUSED.into()),
        }
    }

    fn is_split(&self, node: &str) -> bool {
        self.levels_of(node).len() > 1
    }

    fn verdict_of(&self, callback: &str) -> Option<&Value> {
        self.report["rta"].as_array()?.iter().find_map(|core| {
            core["verdicts"]
                .as_array()?
                .iter()
                .find(|v| v["callback"].as_str() == Some(callback))
        })
    }
}

/// Where a callback runs, from the dispatch level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Its node's one level.
    Placed {
        /// The core, when the image places work on cores.
        core: Option<u64>,
        /// The level, 0 the most urgent.
        level: u64,
        /// The level's kernel priority.
        priority: Option<i64>,
    },
    /// The dispatch level places nothing (it was not built, or holds no
    /// level with this node).
    Unplaced,
    /// The node sits in more than one level ([`SPLIT_REFUSED`]).
    Refused(String),
}

impl Serialize for Placement {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Shape<'a> {
            Placed {
                core: Option<u64>,
                level: u64,
                priority: Option<i64>,
            },
            Unplaced,
            Refused {
                reason: &'a str,
            },
        }
        match self {
            Placement::Placed {
                core,
                level,
                priority,
            } => Shape::Placed {
                core: *core,
                level: *level,
                priority: *priority,
            },
            Placement::Unplaced => Shape::Unplaced,
            Placement::Refused(reason) => Shape::Refused { reason },
        }
        .serialize(s)
    }
}

impl Placement {
    /// The (core, level, priority) columns as text.
    fn columns(&self) -> [String; 3] {
        match self {
            Placement::Placed {
                core,
                level,
                priority,
            } => [opt(*core), level.to_string(), opt(*priority)],
            Placement::Unplaced => ["-".into(), "-".into(), "-".into()],
            Placement::Refused(_) => ["refused".into(), "refused".into(), "refused".into()],
        }
    }
}

/// One callback's row of the response-time table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Row {
    /// The callback.
    pub callback: String,
    /// The node it belongs to.
    pub node: String,
    /// Its core, level and the level's kernel priority.
    pub placement: Placement,
    /// C, its worst-case execution time.
    pub c: Cell,
    /// Where C comes from (declared, measured, ...), when stated.
    pub c_evidence: Option<String>,
    /// T, its period or minimum inter-arrival.
    pub t: Cell,
    /// J, its release jitter.
    pub j: Cell,
    /// D, its relative deadline.
    pub d: Cell,
    /// B, its blocking: [`BLOCKING_REFUSED`] until recorded.
    pub b: Cell,
    /// R, its worst-case response time.
    pub r: Cell,
    /// D - R: negative is a miss.
    pub slack: Cell,
    /// The rule that gave R.
    pub rule: Option<String>,
    /// `meets`, `meets-weakly-hard`, `misses`, `unbounded`, `refused`, or
    /// `not-analysed` when no analysis ran.
    pub verdict: String,
    /// The facts the bound left out, by kind.
    pub gaps: Vec<String>,
}

/// The response-time table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Table {
    /// The view's schema name, `nros-rt-view-table`.
    pub schema: &'static str,
    /// [`VIEWS_VERSION`].
    pub version: u32,
    /// The image.
    pub image: String,
    /// Whether it is a safety image.
    pub safety: bool,
    /// One row per callback the timing level records, in its order.
    pub rows: Vec<Row>,
}

impl Table {
    /// The table of `levels`.
    #[must_use]
    pub fn of(levels: &Levels) -> Table {
        let rows = levels
            .records()
            .iter()
            .map(|rec| {
                let callback = rec["callback"].as_str().unwrap_or("?").to_string();
                let node = rec["node"].as_str().unwrap_or("?").to_string();
                let placed = levels.placement_of(&node);
                let d = Cell::of_us(&rec["deadline_us"]);
                let verdict = levels.verdict_of(&callback);
                let (r, verdict_name) = match verdict.map(|v| &v["outcome"]) {
                    None => (
                        Cell::Refused(
                            "not analysed: a level above the analysis stopped, or it placed \
                             nothing"
                                .into(),
                        ),
                        "not-analysed",
                    ),
                    Some(o) => outcome(o),
                };
                let slack = match (&d, &r) {
                    (Cell::Us(d), Cell::Us(r)) => Cell::Us(d - r),
                    (_, Cell::Refused(why)) => Cell::Refused(why.clone()),
                    _ => Cell::Unstated,
                };
                Row {
                    callback,
                    node,
                    placement: placed,
                    c: Cell::of_us(&rec["exec_us"]),
                    c_evidence: evidence(&rec["exec_evidence"]),
                    t: Cell::of_us(&rec["period_us"]),
                    j: Cell::of_us(&rec["jitter_us"]),
                    d,
                    b: Cell::Refused(BLOCKING_REFUSED.into()),
                    r,
                    slack,
                    rule: verdict.and_then(|v| v["rule"].as_str()).map(str::to_string),
                    verdict: verdict_name.to_string(),
                    gaps: verdict
                        .and_then(|v| v["gaps"].as_array())
                        .map(|g| {
                            g.iter()
                                .filter_map(|g| g["dim"].as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default(),
                }
            })
            .collect();
        Table {
            schema: "nros-rt-view-table",
            version: VIEWS_VERSION,
            image: levels.image.clone(),
            safety: levels.safety,
            rows,
        }
    }

    /// The table as aligned text, one row per callback, then each refused
    /// cell's reason once.
    #[must_use]
    pub fn text(&self) -> String {
        let head = [
            "callback", "core", "level", "prio", "C", "evidence", "T", "J", "D", "B", "R", "slack",
            "rule", "verdict",
        ];
        let rows: Vec<Vec<String>> = self
            .rows
            .iter()
            .map(|r| {
                let [core, level, prio] = r.placement.columns();
                vec![
                    r.callback.clone(),
                    core,
                    level,
                    prio,
                    r.c.text(),
                    r.c_evidence.clone().unwrap_or_else(|| "-".into()),
                    r.t.text(),
                    r.j.text(),
                    r.d.text(),
                    r.b.text(),
                    r.r.text(),
                    r.slack.text(),
                    r.rule.clone().unwrap_or_else(|| "-".into()),
                    r.verdict.clone(),
                ]
            })
            .collect();
        let mut out = format!(
            "# response-time table: {}{} (times in us)\n",
            self.image,
            if self.safety { ", safety image" } else { "" }
        );
        out.push_str(&aligned(&head, &rows));
        let mut reasons: Vec<String> = Vec::new();
        for r in &self.rows {
            if let Placement::Refused(why) = &r.placement {
                let line = format!("placement of {} refused: {why}", r.node);
                if !reasons.contains(&line) {
                    reasons.push(line);
                }
            }
            for (col, cell) in [("B", &r.b), ("R", &r.r), ("slack", &r.slack)] {
                if let Cell::Refused(why) = cell {
                    let line = format!("{col} refused: {why}");
                    if !reasons.contains(&line) {
                        reasons.push(line);
                    }
                }
            }
        }
        for line in reasons {
            let _ = writeln!(out, "{line}");
        }
        out
    }
}

fn outcome(o: &Value) -> (Cell, &'static str) {
    let us = |v: &Value| Cell::of_us(v);
    match o["kind"].as_str() {
        Some("meets") => (us(&o["r_us"]), "meets"),
        Some("meets_weakly_hard") => (us(&o["r_us"]), "meets-weakly-hard"),
        Some("misses") => match o["r_us"].as_u64() {
            Some(_) => (us(&o["r_us"]), "misses"),
            None => (
                Cell::Refused(format!(
                    "no bound: {}",
                    o["why"]
                        .as_str()
                        .unwrap_or("the work above it never lets up")
                )),
                "misses",
            ),
        },
        Some("unbounded") => (
            Cell::Refused(format!(
                "no bound until stated: {}",
                o["missing"]
                    .as_array()
                    .map(|m| m
                        .iter()
                        .filter_map(|g| g["reason"].as_str())
                        .collect::<Vec<_>>()
                        .join("; "))
                    .unwrap_or_default()
            )),
            "unbounded",
        ),
        Some("refused") => (
            Cell::Refused(format!(
                "no rule for {}: {}",
                o["construct"].as_str().unwrap_or("a construct"),
                o["rule"].as_str().unwrap_or("")
            )),
            "refused",
        ),
        _ => (
            Cell::Refused("an outcome these views do not know".into()),
            "unknown",
        ),
    }
}

/// Evidence as the level writes it, one word: `"declared"`, `"measured"`.
fn evidence(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// One level of the map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MapLevel {
    /// Its index, 0 the most urgent.
    pub index: u64,
    /// Its kernel priority.
    pub priority: Option<i64>,
    /// The kernel scheduling classes its nodes run in.
    pub classes: Vec<String>,
    /// The nodes in it.
    pub nodes: Vec<String>,
    /// For each of [`Self::nodes`] whose groups the level records, the ids
    /// of the groups it runs here.
    pub groups: std::collections::BTreeMap<String, Vec<String>>,
    /// Those of [`Self::nodes`] that also sit in another level
    /// ([`SPLIT_REFUSED`]): their callbacks are not listed, since the levels
    /// do not say which run here.
    pub split_nodes: Vec<String>,
    /// The callbacks that run in it: those of its nodes that sit in no other
    /// level.
    pub callbacks: Vec<String>,
}

/// One core of the map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MapCore {
    /// The core, when the image places work on cores.
    pub core: Option<u64>,
    /// How the levels were formed (`per-rank`, ...).
    pub method: Option<String>,
    /// The most levels the target allows, and who said so.
    pub max_levels: Option<u64>,
    /// Where `max_levels` comes from.
    pub cap_source: Option<String>,
    /// The levels, most urgent first.
    pub levels: Vec<MapLevel>,
    /// The priority bands reserved for the kernel and the transport.
    pub reserved: Cell,
}

/// The priority and level map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LevelMap {
    /// `nros-rt-view-levels`.
    pub schema: &'static str,
    /// [`VIEWS_VERSION`].
    pub version: u32,
    /// The image.
    pub image: String,
    /// One entry per core; empty when no dispatch level was built.
    pub cores: Vec<MapCore>,
    /// Why there are no cores, when there are none.
    pub refused: Option<String>,
}

impl LevelMap {
    /// The map of `levels`.
    #[must_use]
    pub fn of(levels: &Levels) -> LevelMap {
        let class_of = |node: &str| -> Option<String> {
            levels.rir["realized"]
                .as_array()?
                .iter()
                .find(|r| r["name"].as_str() == Some(node))
                .and_then(|r| r["sched_class"].as_str().map(str::to_string))
        };
        let cores: Vec<MapCore> = levels
            .plans()
            .iter()
            .map(|plan| MapCore {
                core: plan["core"].as_u64(),
                method: plan["method"].as_str().map(str::to_string),
                max_levels: plan["max_levels"].as_u64(),
                cap_source: plan["cap_source"].as_str().map(str::to_string),
                levels: plan["levels"]
                    .as_array()
                    .map_or(&[][..], Vec::as_slice)
                    .iter()
                    .map(|l| {
                        let nodes: Vec<String> = l["members"]
                            .as_array()
                            .map_or(&[][..], Vec::as_slice)
                            .iter()
                            .filter_map(|m| m["node"].as_str().map(str::to_string))
                            .collect();
                        let groups = l["members"]
                            .as_array()
                            .map_or(&[][..], Vec::as_slice)
                            .iter()
                            .filter_map(|m| {
                                let ids: Vec<String> = m["groups"]
                                    .as_array()?
                                    .iter()
                                    .filter_map(|g| g.as_str().map(str::to_string))
                                    .collect();
                                Some((m["node"].as_str()?.to_string(), ids))
                            })
                            .collect();
                        let mut classes: Vec<String> =
                            nodes.iter().filter_map(|n| class_of(n)).collect();
                        classes.sort();
                        classes.dedup();
                        let split_nodes: Vec<String> = nodes
                            .iter()
                            .filter(|n| levels.is_split(n))
                            .cloned()
                            .collect();
                        let callbacks = levels
                            .records()
                            .iter()
                            .filter(|r| {
                                r["node"].as_str().is_some_and(|n| {
                                    nodes.iter().any(|m| m == n)
                                        && !split_nodes.iter().any(|m| m == n)
                                })
                            })
                            .filter_map(|r| r["callback"].as_str().map(str::to_string))
                            .collect();
                        MapLevel {
                            index: l["index"].as_u64().unwrap_or(0),
                            priority: l["priority"].as_i64(),
                            classes,
                            nodes,
                            groups,
                            split_nodes,
                            callbacks,
                        }
                    })
                    .collect(),
                reserved: Cell::Refused(
                    "the reserved bands are not in the levels yet; `nros-plan.json` records \
                     the image's priority plan"
                        .into(),
                ),
            })
            .collect();
        let refused = cores
            .is_empty()
            .then(|| "no dispatch level was built, so nothing is placed".to_string());
        LevelMap {
            schema: "nros-rt-view-levels",
            version: VIEWS_VERSION,
            image: levels.image.clone(),
            cores,
            refused,
        }
    }

    /// The map as text: per core, one line per level.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = format!("# priority and level map: {}\n", self.image);
        if let Some(why) = &self.refused {
            let _ = writeln!(out, "refused: {why}");
        }
        for c in &self.cores {
            let _ = writeln!(
                out,
                "core {}: {} levels of at most {} ({}), method {}",
                opt(c.core),
                c.levels.len(),
                opt(c.max_levels),
                c.cap_source.as_deref().unwrap_or("-"),
                c.method.as_deref().unwrap_or("-"),
            );
            let head = ["level", "prio", "class", "nodes", "callbacks"];
            let rows: Vec<Vec<String>> = c
                .levels
                .iter()
                .map(|l| {
                    vec![
                        l.index.to_string(),
                        opt(l.priority),
                        dash_join(&l.classes),
                        dash_join(
                            &l.nodes
                                .iter()
                                .map(|n| {
                                    if l.split_nodes.contains(n) {
                                        match l.groups.get(n).filter(|g| !g.is_empty()) {
                                            Some(g) => format!("{n} (split: {})", g.join(", ")),
                                            None => format!("{n} (split)"),
                                        }
                                    } else {
                                        n.clone()
                                    }
                                })
                                .collect::<Vec<_>>(),
                        ),
                        dash_join(&l.callbacks),
                    ]
                })
                .collect();
            out.push_str(&aligned(&head, &rows));
            if let Cell::Refused(why) = &c.reserved {
                let _ = writeln!(out, "reserved bands refused: {why}");
            }
        }
        out
    }
}

/// A utilisation: parts per million, or refused. Its JSON is the one tagged
/// shape of [`Cell`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Share {
    /// U in parts per million (1_000_000 is the whole core).
    Ppm(u64),
    /// The analysis cannot give it, for the reason given.
    Refused(String),
}

impl Serialize for Share {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Share::Ppm(value) => Tagged::Ppm { value: *value },
            Share::Refused(reason) => Tagged::Refused { reason },
        }
        .serialize(s)
    }
}

impl Share {
    /// As a percentage with one decimal, or `refused`.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Share::Ppm(p) => format!("{}.{}%", p / 10_000, (p % 10_000) / 1_000),
            Share::Refused(_) => "refused".into(),
        }
    }
}

/// One level's utilisation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UtilLevel {
    /// The level, 0 the most urgent.
    pub index: u64,
    /// Σ C/T over its callbacks.
    pub u: Share,
}

/// One core's utilisation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UtilCore {
    /// The core, when the image places work on cores.
    pub core: Option<u64>,
    /// Each level's share.
    pub levels: Vec<UtilLevel>,
    /// The core's total.
    pub u: Share,
    /// The bound that applies, as a share, and what it is.
    pub bound: Share,
    /// What the bound is.
    pub bound_rule: String,
    /// The bound less the total.
    pub headroom: Share,
}

/// The utilisation view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Utilisation {
    /// `nros-rt-view-utilisation`.
    pub schema: &'static str,
    /// [`VIEWS_VERSION`].
    pub version: u32,
    /// The image.
    pub image: String,
    /// One entry per core.
    pub cores: Vec<UtilCore>,
    /// Why there are no cores, when there are none.
    pub refused: Option<String>,
}

impl Utilisation {
    /// The utilisation of `levels`.
    #[must_use]
    pub fn of(levels: &Levels) -> Utilisation {
        let map = LevelMap::of(levels);
        let share_of = |callbacks: &[String]| -> Share {
            let mut ppm = 0u64;
            let mut unstated = Vec::new();
            for cb in callbacks {
                let rec = levels
                    .records()
                    .iter()
                    .find(|r| r["callback"].as_str() == Some(cb));
                let c = rec.and_then(|r| r["exec_us"].as_u64());
                let t = rec.and_then(|r| r["period_us"].as_u64()).filter(|t| *t > 0);
                match (c, t) {
                    (Some(c), Some(t)) => {
                        ppm += (u128::from(c) * 1_000_000).div_ceil(u128::from(t)) as u64;
                    }
                    _ => unstated.push(cb.clone()),
                }
            }
            if unstated.is_empty() {
                Share::Ppm(ppm)
            } else {
                Share::Refused(format!("C or T is not stated for {}", unstated.join(", ")))
            }
        };
        let cores: Vec<UtilCore> = map
            .cores
            .iter()
            .map(|c| {
                let levels: Vec<UtilLevel> = c
                    .levels
                    .iter()
                    .map(|l| UtilLevel {
                        index: l.index,
                        u: if l.split_nodes.is_empty() {
                            share_of(&l.callbacks)
                        } else {
                            Share::Refused(format!("{SPLIT_REFUSED}: {}", l.split_nodes.join(", ")))
                        },
                    })
                    .collect();
                let all: Vec<String> = c.levels.iter().flat_map(|l| l.callbacks.clone()).collect();
                let mut split: Vec<String> = c
                    .levels
                    .iter()
                    .flat_map(|l| l.split_nodes.clone())
                    .collect();
                split.sort();
                split.dedup();
                let u = if split.is_empty() {
                    share_of(&all)
                } else {
                    Share::Refused(format!("{SPLIT_REFUSED}: {}", split.join(", ")))
                };
                // TODO(RFC-0151 D14): U <= 1 is the necessary bound for a
                // partitioned core, which is every scheduler today; a cluster
                // spanning m cores needs U <= m.
                let bound = Share::Ppm(1_000_000);
                let headroom = match &u {
                    Share::Ppm(p) if *p <= 1_000_000 => Share::Ppm(1_000_000 - p),
                    Share::Ppm(_) => Share::Refused("the core is overloaded: U is above 1".into()),
                    Share::Refused(why) => Share::Refused(why.clone()),
                };
                UtilCore {
                    core: c.core,
                    levels,
                    u,
                    bound,
                    bound_rule: "necessary: a core cannot run more than all of its time; \
                                 sufficiency is the response-time table's"
                        .into(),
                    headroom,
                }
            })
            .collect();
        Utilisation {
            schema: "nros-rt-view-utilisation",
            version: VIEWS_VERSION,
            image: levels.image.clone(),
            cores,
            refused: map.refused,
        }
    }

    /// The utilisation as text.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = format!("# utilisation: {}\n", self.image);
        if let Some(why) = &self.refused {
            let _ = writeln!(out, "refused: {why}");
        }
        for c in &self.cores {
            let _ = writeln!(
                out,
                "core {}: U {} of bound {} ({}), headroom {}",
                opt(c.core),
                c.u.text(),
                c.bound.text(),
                c.bound_rule,
                c.headroom.text()
            );
            let rows: Vec<Vec<String>> = c
                .levels
                .iter()
                .map(|l| vec![l.index.to_string(), l.u.text()])
                .collect();
            out.push_str(&aligned(&["level", "U"], &rows));
            let mut reasons: Vec<&str> = Vec::new();
            for s in c.levels.iter().map(|l| &l.u).chain([&c.u]) {
                if let Share::Refused(why) = s
                    && !reasons.contains(&why.as_str())
                {
                    reasons.push(why);
                }
            }
            for why in reasons {
                let _ = writeln!(out, "U refused: {why}");
            }
        }
        out
    }
}

/// The unchecked assumptions the report states, one sentence each.
fn assumptions(levels: &Levels) -> Vec<String> {
    levels.report["assumptions"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|a| {
            let text = a["text"].as_str().unwrap_or("");
            // GitHub #6767: a stated assumption has no issue to replace it.
            match a["issue"].as_u64() {
                Some(n) => format!("{text} (unchecked, #{n})"),
                None => format!("{text} (stated by the board, unchecked)"),
            }
        })
        .collect()
}

/// The report's findings, for the HTML page: `(code, level, subject,
/// message)`.
fn findings(levels: &Levels) -> Vec<(String, String, String, String)> {
    levels.report["findings"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|f| {
            let s = |k: &str| f[k].as_str().unwrap_or("").to_string();
            (s("code"), s("level"), s("subject"), s("message"))
        })
        .collect()
}

fn opt<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map_or_else(|| "-".into(), |v| v.to_string())
}

fn dash_join(v: &[String]) -> String {
    if v.is_empty() {
        "-".into()
    } else {
        v.join(", ")
    }
}

/// Rows laid out in columns two spaces apart, the header first.
fn aligned(head: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = head.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (w, cell) in widths.iter_mut().zip(r) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let mut l = String::new();
        for (i, (cell, w)) in cells.iter().zip(&widths).enumerate() {
            if i + 1 == cells.len() {
                l.push_str(cell);
            } else {
                let _ = write!(l, "{cell:<w$}  ");
            }
        }
        l.trim_end().to_string() + "\n"
    };
    let mut out = line(head.to_vec());
    for r in rows {
        out.push_str(&line(r.iter().map(String::as_str).collect()));
    }
    out
}

#[cfg(test)]
mod tests;
