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
    /// From the job's own start: nothing earlier was in hand, so R is the
    /// execution time alone (GitHub #7588).
    Start,
}

/// Every [`ResponseFrom`], with the name and number the file spells it by.
const RESPONSE_FROM: [(&str, u64, ResponseFrom); 5] = [
    ("none", 0, ResponseFrom::None),
    ("readiness", 1, ResponseFrom::Readiness),
    ("release", 2, ResponseFrom::Release),
    ("burst_readiness", 3, ResponseFrom::BurstReadiness),
    ("start", 4, ResponseFrom::Start),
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
    /// `None` when the file does not count misses.
    missed_deadlines: Option<u64>,
    /// Jobs the producer saw but could not measure (a trace's job cut off
    /// by the end of the capture or by a gap); 0 when not stated.
    excluded_jobs: u64,
}

/// A callback the producer saw and could not report, with its reason (a
/// trace's handle it could not join to the model, or whose events it could
/// not pair).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Refused {
    /// The callback, when the producer joined the handle to one.
    pub callback: Option<String>,
    /// The name the run gave it, when stated.
    pub name: Option<String>,
    /// Why it was not reported.
    pub reason: String,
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
    /// Records the run lost (a ring that overwrote, a gap in a capture),
    /// when stated. Above 0, an observed maximum under its bound may have
    /// missed a larger one, so it is a lower bound only.
    pub lost_records: Option<u64>,
    /// How far, µs, the producer's rounding can raise a time: an
    /// observation must clear its bound by more than this to be a miss.
    /// `run.rounding_margin_us` when stated, else 1 (a time floored or
    /// raised to whole µs).
    pub rounding_margin_us: u64,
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
    /// `within`, `above` (an error: the bound was not one), `at the bound`
    /// (over it by no more than the run's rounding), `no bound`,
    /// `lower bound only` (a response measured from readiness or a burst's
    /// readiness, which may start after the message arrived, or a run that
    /// lost records, so
    /// only an observation above the bound says anything), or `not
    /// measured` (missed deadlines a run that is not the executor's
    /// counters did not count).
    pub outcome: &'static str,
}

/// One callback's comparison.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CompareRow {
    /// The callback.
    pub callback: String,
    /// Jobs the run observed; 0 when the run never saw the callback.
    pub jobs: u64,
    /// Jobs the run saw and could not measure. Above 0, a maximum under its
    /// bound may have missed a larger one, so it is a lower bound only.
    pub excluded_jobs: u64,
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
    /// What the producer saw and could not report, each with its reason.
    pub refused: Vec<Refused>,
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
                missed_deadlines: opt("missed_deadlines")?,
                excluded_jobs: match &r["excluded_jobs"] {
                    Value::Null => 0,
                    n => n.as_u64().ok_or_else(|| {
                        format!("callbacks[{i}].excluded_jobs is not a count of jobs")
                    })?,
                },
            })
        })
        .collect()
}

fn refused_of(v: &Value) -> Result<Vec<Refused>, String> {
    let rows = match &v["refused"] {
        Value::Null => return Ok(Vec::new()),
        Value::Array(rows) => rows,
        other => return Err(format!("its `refused` is {other}, and should be a list")),
    };
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            Ok(Refused {
                callback: r["callback"].as_str().map(str::to_string),
                name: r["name"].as_str().map(str::to_string),
                reason: r["reason"]
                    .as_str()
                    .ok_or_else(|| format!("refused[{i}] gives no `reason`"))?
                    .to_string(),
            })
        })
        .collect()
}

/// `observed` against `bound`. A producer rounds every time upward (to its
/// clock's resolution, to whole µs), so an observation that clears the
/// bound by no more than `margin` may be the rounding alone: it is `at the
/// bound`, neither within nor a miss.
fn check(what: &'static str, bound: Option<u64>, observed: u64, margin: u64) -> Check {
    Check {
        what,
        bound_us: bound,
        observed,
        outcome: match bound {
            None => "no bound",
            Some(b) if observed > b.saturating_add(margin) => "above",
            Some(b) if observed > b => "at the bound",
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
            rounding_margin_us: 1,
            lost_records: match &observed["run"]["lost_records"] {
                Value::Null => None,
                v => Some(v.as_u64().ok_or_else(|| {
                    format!(
                        "the run's `lost_records` is {v}: it should be the count of records the \
                         run lost, 0 or more"
                    )
                })?),
            },
        };
        let lost = run.lost_records.unwrap_or(0) > 0;
        let run = Run {
            rounding_margin_us: match &observed["run"]["rounding_margin_us"] {
                Value::Null => 1,
                v => v.as_u64().ok_or_else(|| {
                    format!(
                        "the run's `rounding_margin_us` is {v}: it should be how far, in whole \
                         µs, the run's rounding can raise a time"
                    )
                })?,
            },
            ..run
        };
        if run.image != levels.image {
            return Err(format!(
                "the run is of image `{}`, and these levels are of `{}`",
                run.image, levels.image
            ));
        }
        let obs = observed_of(observed)?;
        let refused = refused_of(observed)?;
        let mut rows = Vec::new();
        for rec in levels.records() {
            let callback = rec["callback"].as_str().unwrap_or("?").to_string();
            let Some(o) = obs.iter().find(|o| o.callback == callback) else {
                rows.push(CompareRow {
                    callback,
                    jobs: 0,
                    excluded_jobs: 0,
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
                    // GitHub #7073/#7589 (ruled 2026-12-23): readiness, and a
                    // burst's readiness, are stamped no earlier than an
                    // instant the message is proven present (a scan, or the
                    // previous job's end), which may be after it arrived, and
                    // a job's start (#7588) is later still. So the R measured
                    // from them is a lower bound: above its bound is a real
                    // miss, under it says nothing.
                    Some(
                        ResponseFrom::Readiness
                        | ResponseFrom::BurstReadiness
                        | ResponseFrom::Start,
                    ) => {
                        let mut c = check("response", r_bound, r, run.rounding_margin_us);
                        if c.outcome == "within" {
                            c.outcome = "lower bound only";
                        }
                        checks.push(c);
                    }
                    Some(_) => checks.push(check("response", r_bound, r, run.rounding_margin_us)),
                }
            }
            if let Some(c) = o.max_exec_us {
                checks.push(check(
                    "execution",
                    rec["exec_us"].as_u64(),
                    c,
                    run.rounding_margin_us,
                ));
            }
            match o.missed_deadlines {
                // A miss against a verdict that meets is the same defect: the
                // bound was not one. Against any other verdict the analysis
                // already said it could miss.
                Some(m) if m > 0 => checks.push(Check {
                    what: "deadline",
                    bound_us: rec["deadline_us"].as_u64(),
                    observed: m,
                    outcome: if meets { "above" } else { "no bound" },
                }),
                Some(_) => {}
                // GitHub #7073: the executor's counters always count misses,
                // so only their file may leave the count out to mean none.
                // Anything else (a trace) that leaves it out did not count
                // them, and that is said, never read as no misses.
                None if run.source != "counters" => checks.push(Check {
                    what: "deadline",
                    bound_us: rec["deadline_us"].as_u64(),
                    observed: 0,
                    outcome: "not measured",
                }),
                None => {}
            }
            // GitHub #7073: a job the producer saw and could not measure (cut
            // off by the end of a capture) may have been the longest, so the
            // row's maxima are lower bounds, as for a lost record.
            if lost || o.excluded_jobs > 0 {
                for c in &mut checks {
                    if c.outcome == "within" {
                        c.outcome = "lower bound only";
                    }
                }
            }
            rows.push(CompareRow {
                callback,
                jobs: o.jobs,
                excluded_jobs: o.excluded_jobs,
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
            refused,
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
        if let Some(n) = self.run.lost_records.filter(|n| *n > 0) {
            let _ = writeln!(
                out,
                "# the run lost {n} record(s): a maximum under its bound may have missed a \
                 larger one, so it is a lower bound only"
            );
        }
        for r in &self.rows {
            let refused = self
                .refused
                .iter()
                .find(|f| f.callback.as_deref() == Some(r.callback.as_str()));
            if let Some(f) = refused.filter(|_| r.checks.is_empty() && r.jobs == 0) {
                let _ = writeln!(
                    out,
                    "{}: not reported (the {} saw it and refused it: {})",
                    r.callback, self.run.source, f.reason
                );
                continue;
            }
            if r.excluded_jobs > 0 {
                let _ = writeln!(
                    out,
                    "{}: {} job(s) not measured (cut off by the end of the capture or a gap), so \
                     a maximum under its bound is a lower bound only",
                    r.callback, r.excluded_jobs
                );
            }
            if r.checks.is_empty() {
                let _ = writeln!(
                    out,
                    "{}: {}",
                    r.callback,
                    if r.jobs == 0 && self.run.lost_records.is_some_and(|n| n > 0) {
                        "not observed (the run lost records, so it may have run)"
                    } else if r.jobs == 0 {
                        "not observed"
                    } else {
                        "observed, no maxima recorded"
                    }
                );
                continue;
            }
            for c in &r.checks {
                if c.outcome == "not measured" {
                    let _ = writeln!(
                        out,
                        "{}: missed deadlines not measured (the {} did not count them)",
                        r.callback, self.run.source
                    );
                    continue;
                }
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
        // Every refusal the rows above did not already print.
        for f in self.refused.iter().filter(|f| {
            f.callback.as_deref().is_none_or(|c| {
                !self
                    .rows
                    .iter()
                    .any(|r| r.callback == c && r.checks.is_empty() && r.jobs == 0)
            })
        }) {
            let who = f
                .callback
                .as_deref()
                .or(f.name.as_deref())
                .unwrap_or("a callback");
            let _ = writeln!(
                out,
                "{who}: refused by the {}: {}",
                self.run.source, f.reason
            );
        }
        out
    }
}
