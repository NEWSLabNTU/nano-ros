//! Bound against observation: per callback, the observed maxima of a run
//! beside the bounds the analysis gave.

// GitHub #6329 (RFC-0151 M5, D10 "Comparison of bound and observation"). The
// observation file is `nros.rt.observed/1`: the per-callback counters the
// RFC describes (job count, missed deadlines, maxima of response and
// execution time), from whatever produced them. A trace reduces to the same
// rows.

use serde::Serialize;
use serde_json::Value;
use std::fmt::Write as _;

use crate::{Levels, VIEWS_VERSION};

/// The observation file's schema.
pub const OBSERVED_SCHEMA: &str = "nros.rt.observed/1";

// GitHub #6329 (manager approval and wtf, 2026-12-23): what a response
// time was measured from decides whether it can count as within its bound.
// The values are the executor's `ResponseFrom` discriminants; BurstReadiness
// is #7464's (3). The readout beside the enum lands with #7464, and its test
// maps every variant to the names here.
/// What a recorded response time was measured from: the executor's
/// `ResponseFrom`, spelled by name with its number in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResponseFrom {
    /// Not measured: no response check.
    None,
    /// From when the executor first found the callback ready.
    Readiness,
    /// From the release.
    Release,
    /// From when the executor found the burst ready.
    BurstReadiness,
}

/// Every [`ResponseFrom`], with the name and number the file spells it by.
const RESPONSE_FROM: [(&str, u64, ResponseFrom); 4] = [
    ("none", 0, ResponseFrom::None),
    ("readiness", 1, ResponseFrom::Readiness),
    ("release", 2, ResponseFrom::Release),
    ("burst_readiness", 3, ResponseFrom::BurstReadiness),
];

/// The `response_from` of row `i`, `{ "name": …, "value": … }`: refused
/// when the name is unknown or its number disagrees.
fn response_from_of(i: usize, v: &Value) -> Result<ResponseFrom, String> {
    let name = v["name"].as_str().ok_or_else(|| {
        format!(
            "callbacks[{i}].response_from has no `name`; say what the response time was \
             measured from ({})",
            RESPONSE_FROM.map(|(n, ..)| n).join(", ")
        )
    })?;
    let value = v["value"]
        .as_u64()
        .ok_or_else(|| format!("callbacks[{i}].response_from has no `value`"))?;
    match RESPONSE_FROM.iter().find(|(n, ..)| *n == name) {
        Some((_, number, from)) if *number == value => Ok(*from),
        Some((_, number, _)) => Err(format!(
            "callbacks[{i}].response_from is `{name}` = {value}, and `{name}` is {number}: \
             the run's executor and this tool disagree on what the response was measured from"
        )),
        None => Err(format!(
            "callbacks[{i}].response_from names `{name}`, which this tool does not know ({})",
            RESPONSE_FROM.map(|(n, ..)| n).join(", ")
        )),
    }
}

/// One callback's counters, as the run recorded them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Observed {
    callback: String,
    jobs: u64,
    max_response_us: Option<u64>,
    response_from: Option<ResponseFrom>,
    max_exec_us: Option<u64>,
    missed_deadlines: u64,
}

/// The run a file of observations comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Run {
    /// The image the run executed.
    pub image: String,
    /// The commit it was built from, when stated.
    pub commit: Option<String>,
    /// What recorded it (`counters`, `trace`).
    pub source: String,
}

/// One comparison of an observed maximum with its bound.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Check {
    /// The quantity: `response` (R), `execution` (C) or `deadline` (missed
    /// deadlines against a verdict that meets).
    pub what: &'static str,
    /// The bound, µs (for `deadline`, D).
    pub bound_us: Option<u64>,
    /// The observed maximum, µs (for `deadline`, the misses counted).
    pub observed: u64,
    /// `within`, `above` (an error: the bound was not one), `no bound`, or
    /// `lower bound only` (a timer's response measured from readiness,
    /// which starts at or after its release, so only an observation above
    /// the bound says anything).
    pub outcome: &'static str,
}

/// One callback's comparison.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CompareRow {
    /// The callback.
    pub callback: String,
    /// Jobs the run observed; 0 when the run never saw the callback.
    pub jobs: u64,
    /// Each comparison made.
    pub checks: Vec<Check>,
}

/// The comparison view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Compare {
    /// `nros-rt-view-compare`.
    pub schema: &'static str,
    /// [`VIEWS_VERSION`].
    pub version: u32,
    /// The image the levels are for.
    pub image: String,
    /// The run the observations come from.
    pub run: Run,
    /// Per callback of the levels, in their order.
    pub rows: Vec<CompareRow>,
    /// Observed callbacks the levels do not have: the run is of another
    /// build, or the callback ids disagree.
    pub unknown: Vec<String>,
}

fn observed_of(v: &Value) -> Result<Vec<Observed>, String> {
    let rows = v["callbacks"]
        .as_array()
        .ok_or("it has no `callbacks` list")?;
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            let callback = r["callback"]
                .as_str()
                .ok_or_else(|| format!("callbacks[{i}] has no `callback`"))?
                .to_string();
            let opt = |k: &str| -> Result<Option<u64>, String> {
                match &r[k] {
                    Value::Null => Ok(None),
                    n => n
                        .as_u64()
                        .map(Some)
                        .ok_or_else(|| format!("callbacks[{i}].{k} is not a count of µs")),
                }
            };
            let max_response_us = opt("max_response_us")?;
            let response_from = match (&r["response_from"], max_response_us) {
                (Value::Null, None) => None,
                (Value::Null, Some(_)) => {
                    return Err(format!(
                        "callbacks[{i}] has a `max_response_us` and no `response_from`: say \
                         what the response time was measured from ({})",
                        RESPONSE_FROM.map(|(n, ..)| n).join(", ")
                    ));
                }
                (v, _) => Some(response_from_of(i, v)?),
            };
            Ok(Observed {
                callback,
                jobs: opt("jobs")?.unwrap_or(0),
                max_response_us,
                response_from,
                max_exec_us: opt("max_exec_us")?,
                missed_deadlines: opt("missed_deadlines")?.unwrap_or(0),
            })
        })
        .collect()
}

fn check(what: &'static str, bound: Option<u64>, observed: u64) -> Check {
    Check {
        what,
        bound_us: bound,
        observed,
        outcome: match bound {
            None => "no bound",
            Some(b) if observed > b => "above",
            Some(_) => "within",
        },
    }
}

impl Compare {
    /// `levels`' bounds beside the observations in `observed` (an
    /// [`OBSERVED_SCHEMA`] document). Refused, saying why, for a document
    /// that is not one, or one of a different image.
    pub fn of(levels: &Levels, observed: &Value) -> Result<Compare, String> {
        match observed["schema"].as_str() {
            Some(OBSERVED_SCHEMA) => {}
            Some(other) => {
                return Err(format!(
                    "it is `{other}`, and `nros rt compare` reads `{OBSERVED_SCHEMA}`"
                ));
            }
            None => {
                return Err(format!(
                    "it has no `schema`; it should be `{OBSERVED_SCHEMA}`"
                ));
            }
        }
        let run = Run {
            image: observed["run"]["image"]
                .as_str()
                .ok_or("its `run` names no `image`")?
                .to_string(),
            commit: observed["run"]["commit"].as_str().map(str::to_string),
            source: observed["run"]["source"]
                .as_str()
                .unwrap_or("unstated")
                .to_string(),
        };
        if run.image != levels.image {
            return Err(format!(
                "the run is of image `{}`, and these levels are of `{}`",
                run.image, levels.image
            ));
        }
        let obs = observed_of(observed)?;
        let mut rows = Vec::new();
        for rec in levels.records() {
            let callback = rec["callback"].as_str().unwrap_or("?").to_string();
            let Some(o) = obs.iter().find(|o| o.callback == callback) else {
                rows.push(CompareRow {
                    callback,
                    jobs: 0,
                    checks: Vec::new(),
                });
                continue;
            };
            let verdict = levels.verdict_of(&callback);
            let r_bound = verdict.and_then(|v| v["outcome"]["r_us"].as_u64());
            let meets = verdict.and_then(|v| v["outcome"]["kind"].as_str()) == Some("meets");
            let mut checks = Vec::new();
            if let Some(r) = o.max_response_us {
                match o.response_from {
                    None | Some(ResponseFrom::None) => {}
                    Some(ResponseFrom::Readiness) if rec["kind"].as_str() == Some("timer") => {
                        let mut c = check("response", r_bound, r);
                        if c.outcome == "within" {
                            c.outcome = "lower bound only";
                        }
                        checks.push(c);
                    }
                    Some(_) => checks.push(check("response", r_bound, r)),
                }
            }
            if let Some(c) = o.max_exec_us {
                checks.push(check("execution", rec["exec_us"].as_u64(), c));
            }
            if o.missed_deadlines > 0 {
                // A miss against a verdict that meets is the same defect: the
                // bound was not one. Against any other verdict the analysis
                // already said it could miss.
                checks.push(Check {
                    what: "deadline",
                    bound_us: rec["deadline_us"].as_u64(),
                    observed: o.missed_deadlines,
                    outcome: if meets { "above" } else { "no bound" },
                });
            }
            rows.push(CompareRow {
                callback,
                jobs: o.jobs,
                checks,
            });
        }
        let unknown = obs
            .iter()
            .filter(|o| !rows.iter().any(|r| r.callback == o.callback))
            .map(|o| o.callback.clone())
            .collect();
        Ok(Compare {
            schema: "nros-rt-view-compare",
            version: VIEWS_VERSION,
            image: levels.image.clone(),
            run,
            rows,
            unknown,
        })
    }

    /// Every observation above its bound, as (callback, check).
    pub fn above(&self) -> impl Iterator<Item = (&str, &Check)> {
        self.rows.iter().flat_map(|r| {
            r.checks
                .iter()
                .filter(|c| c.outcome == "above")
                .map(move |c| (r.callback.as_str(), c))
        })
    }

    /// The comparison as text: per callback, each observed maximum beside
    /// its bound.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = format!(
            "# bound against observation: {} (run: {}{}; times in us)\n\
             # R is the response-time analysis's bound, not end to end: time in transport \
             before the executor sees a message is not in it\n",
            self.image,
            self.run.source,
            self.run
                .commit
                .as_deref()
                .map_or_else(String::new, |c| format!(" at {c}"))
        );
        for r in &self.rows {
            if r.checks.is_empty() {
                let _ = writeln!(
                    out,
                    "{}: {}",
                    r.callback,
                    if r.jobs == 0 {
                        "not observed"
                    } else {
                        "observed, no maxima recorded"
                    }
                );
                continue;
            }
            for c in &r.checks {
                let what = match c.what {
                    "response" => "R",
                    "execution" => "C",
                    _ => "missed deadlines",
                };
                let bound = c.bound_us.map_or_else(|| "-".into(), |b| b.to_string());
                let _ = writeln!(
                    out,
                    "{}: {what} observed {} over {} job(s), bound {bound}: {}",
                    r.callback, c.observed, r.jobs, c.outcome
                );
            }
        }
        for u in &self.unknown {
            let _ = writeln!(out, "{u}: observed, and not a callback of these levels");
        }
        out
    }
}
