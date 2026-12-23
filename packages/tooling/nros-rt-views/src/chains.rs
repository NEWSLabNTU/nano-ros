//! The chain waterfall: per event chain and input route, each step's terms,
//! their sum against the chain's latency requirement, and the verdict.

// GitHub #6329 (RFC-0151 M5, the waterfall row of D10): drawn from the
// `chain-compose` verdicts the report level carries.

use serde::Serialize;
use serde_json::Value;
use std::fmt::Write as _;

use crate::{Levels, VIEWS_VERSION};

/// One term of a step: a known duration with its evidence, or the gap that
/// leaves it unknown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChainTerm {
    /// The term (`response`, `sampling`, `source`, ...).
    pub name: String,
    /// Its bound in µs, when known.
    pub us: Option<u64>,
    /// What the bound rests on, when known.
    pub evidence: Option<String>,
    /// Why it is not known, when it is not.
    pub gap: Option<String>,
}

/// One step of a route: the callback and the hop that reaches it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChainStep {
    /// `<node>/<callback>`.
    pub callback: String,
    /// The topic the step reads.
    pub topic: String,
    /// Its terms, in the order the analysis summed them.
    pub terms: Vec<ChainTerm>,
}

/// One input route of one chain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChainRoute {
    /// The `event_chains` entry.
    pub chain: String,
    /// Which input route, from 0.
    pub input_route: u64,
    /// Each step, source first.
    pub steps: Vec<ChainStep>,
    /// The bound in µs: reaction time and data age alike, under
    /// [`Self::premises`]. `None` when the route is not bounded.
    pub bound_us: Option<u64>,
    /// The chain's `max_latency` in µs, when it states one.
    pub max_latency_us: Option<u64>,
    /// `meets`, `misses`, `bounded` (no requirement), `not shown`
    /// (unbounded against a requirement), `unbounded`, or `refused`.
    pub verdict: String,
    /// The premises under which one bound answers both metrics.
    pub premises: Vec<String>,
    /// For a route that is not bounded: each gap, or the construct the
    /// analysis refuses and the rule it breaks.
    pub reasons: Vec<String>,
}

/// The chain waterfall view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Chains {
    /// `nros-rt-view-chains`.
    pub schema: &'static str,
    /// [`VIEWS_VERSION`].
    pub version: u32,
    /// The image.
    pub image: String,
    /// Whether it is a safety image.
    pub safety: bool,
    /// Whether the chain analysis ran. `false` when a level above it
    /// stopped, which is not the same as an image with no chains.
    pub analysed: bool,
    /// Every route, in the order the analysis wrote them.
    pub routes: Vec<ChainRoute>,
}

fn callback_of(v: &Value) -> String {
    format!(
        "{}/{}",
        v["node"].as_str().unwrap_or("?"),
        v["callback"].as_str().unwrap_or("?")
    )
}

/// A gap in the user's words.
fn gap_text(g: &Value) -> String {
    let s = |k: &str| g[k].as_str().unwrap_or("?").to_string();
    match g["kind"].as_str() {
        Some("fact") => match g["endpoint"].as_str() {
            Some(e) => format!(
                "`{}` on `{e}` is not stated (it bounds {})",
                s("field"),
                s("bounds")
            ),
            None => format!("`{}` is not stated (it bounds {})", s("field"), s("bounds")),
        },
        Some("unsettled") => "the in-image fixed point did not settle".into(),
        Some("step") => format!("{}: {}", callback_of(&g["step"]), s("why")),
        Some("overwrite") => format!(
            "{} on `{}`: {}",
            callback_of(&g["step"]),
            s("endpoint"),
            s("why")
        ),
        Some("not_analysed") => {
            format!("{}: {} is not analysed", callback_of(&g["step"]), s("what"))
        }
        _ => g.to_string(),
    }
}

fn term_of(t: &Value) -> ChainTerm {
    let name = t["name"].as_str().unwrap_or("?").to_string();
    let v = &t["value"];
    if let Some(k) = v.get("known") {
        ChainTerm {
            name,
            us: k["us"].as_u64(),
            evidence: k["evidence"].as_str().map(str::to_string),
            gap: None,
        }
    } else {
        ChainTerm {
            name,
            us: None,
            evidence: None,
            gap: Some(v.get("gap").map_or_else(|| v.to_string(), gap_text)),
        }
    }
}

fn route_of(r: &Value) -> ChainRoute {
    let steps = r["segments"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|s| ChainStep {
            callback: callback_of(&s["step"]),
            topic: s["hop"]["topic"].as_str().unwrap_or("?").to_string(),
            terms: s["terms"]
                .as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .map(term_of)
                .collect(),
        })
        .collect();
    let verdict = &r["verdict"];
    let bound_us = match verdict["kind"].as_str() {
        Some("bounded") => verdict["bound"]["us"].as_u64(),
        _ => None,
    };
    let reasons: Vec<String> = match verdict["kind"].as_str() {
        Some("unbounded") => verdict["gaps"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|pair| {
                let step = pair[0].as_u64().unwrap_or(0);
                format!("step {step}: {}", gap_text(&pair[1]))
            })
            .collect(),
        Some("unanalysable") => vec![format!(
            "{} is not analysed: {}",
            verdict["construct"].as_str().unwrap_or("?"),
            verdict["rule"].as_str().unwrap_or("?")
        )],
        _ => Vec::new(),
    };
    let verdict = match (r["judged"]["kind"].as_str(), verdict["kind"].as_str()) {
        (Some("meets"), _) => "meets",
        (Some("misses"), _) => "misses",
        (_, Some("unanalysable")) => "refused",
        (Some("not_shown"), _) => "not shown",
        (_, Some("bounded")) => "bounded",
        _ => "unbounded",
    };
    ChainRoute {
        chain: r["chain"].as_str().unwrap_or("?").to_string(),
        input_route: r["input_route_index"].as_u64().unwrap_or(0),
        steps,
        bound_us,
        max_latency_us: r["max_latency_us"].as_u64(),
        verdict: verdict.into(),
        premises: r["premises"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|p| p.as_str().map(str::to_string))
            .collect(),
        reasons,
    }
}

impl Chains {
    /// The view of `levels`' chain verdicts.
    #[must_use]
    pub fn of(levels: &Levels) -> Chains {
        let chains = &levels.report["chains"];
        Chains {
            schema: "nros-rt-view-chains",
            version: VIEWS_VERSION,
            image: levels.image.clone(),
            safety: levels.safety,
            analysed: !chains.is_null(),
            routes: chains
                .as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .map(route_of)
                .collect(),
        }
    }

    /// Only the routes of `chain`.
    #[must_use]
    pub fn only(mut self, chain: &str) -> Chains {
        self.routes.retain(|r| r.chain == chain);
        self
    }

    /// The waterfall as text: per route, each step's terms with a running
    /// total, the sum against the requirement, and the verdict.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = format!(
            "# chain waterfall: {}{} (times in us)\n",
            self.image,
            if self.safety { ", safety image" } else { "" }
        );
        if !self.analysed {
            out.push_str("not analysed: a level above the chain analysis stopped with an error\n");
            return out;
        }
        if self.routes.is_empty() {
            out.push_str("the image's contract states no event chain\n");
            return out;
        }
        for r in &self.routes {
            let _ = writeln!(
                out,
                "\n## {} (input route {}): {}",
                r.chain, r.input_route, r.verdict
            );
            let mut total: Option<u64> = Some(0);
            for s in &r.steps {
                let _ = writeln!(out, "  {} <- {}", s.callback, s.topic);
                for t in &s.terms {
                    match (t.us, &t.gap) {
                        (Some(us), _) => {
                            total = total.map(|n| n + us);
                            let _ = writeln!(
                                out,
                                "    {:<12} {:>9}  [{}]  total {}",
                                t.name,
                                us,
                                t.evidence.as_deref().unwrap_or("-"),
                                total.map_or_else(|| "-".into(), |n| n.to_string())
                            );
                        }
                        (None, gap) => {
                            total = None;
                            let _ = writeln!(
                                out,
                                "    {:<12} {:>9}  {}",
                                t.name,
                                "-",
                                gap.as_deref().unwrap_or("unknown")
                            );
                        }
                    }
                }
            }
            match (r.bound_us, r.max_latency_us) {
                (Some(b), Some(m)) => {
                    let _ = writeln!(
                        out,
                        "  bound {b} against max_latency {m}: {}; reaction time and data age alike",
                        r.verdict
                    );
                }
                (Some(b), None) => {
                    let _ = writeln!(
                        out,
                        "  bound {b}, no max_latency stated; reaction time and data age alike"
                    );
                }
                (None, Some(m)) => {
                    let _ = writeln!(out, "  no bound against max_latency {m}: {}", r.verdict);
                }
                (None, None) => {
                    let _ = writeln!(out, "  no bound, no max_latency stated");
                }
            }
            if r.bound_us.is_some() {
                for p in &r.premises {
                    let _ = writeln!(out, "  premise: {p}");
                }
            }
            for why in &r.reasons {
                let _ = writeln!(out, "  {why}");
            }
        }
        out
    }
}
