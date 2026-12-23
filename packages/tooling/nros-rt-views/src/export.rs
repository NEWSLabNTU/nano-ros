//! `nros rt export`: the levels in forms other tools read.
//!
//! - **json**: one versioned document holding the four level files, for a
//!   script that wants them together;
//! - **dot**: Graphviz graphs of the image: the level graph (per core, each
//!   level with its kernel priority and the callbacks in it, most urgent
//!   first), the topic graph (publishing paths, topics, the callbacks they
//!   release and the paths those run) and the chain graph (each event
//!   chain's input routes, step by step).

// GitHub #6330 (RFC-0151 M6, D10 "Formats").

use serde_json::{Value, json};
use std::fmt::Write as _;

use crate::Levels;

/// The version of the JSON export. Raised when a field is renamed, removed
/// or changes meaning; adding one keeps it.
pub const EXPORT_VERSION: u32 = 1;

/// Which Graphviz graph to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Graph {
    /// Per core, the levels and the callbacks in each.
    Levels,
    /// Publishing paths, topics, the callbacks they release, the paths run.
    Topics,
    /// Each event chain's input routes, step by step.
    Chains,
}

/// The four levels in one versioned document.
#[must_use]
pub fn export_json(levels: &Levels) -> Value {
    json!({
        "schema": "nros-rt-export",
        "version": EXPORT_VERSION,
        "image": levels.image,
        "safety": levels.safety,
        "tir": levels.tir,
        "dir": levels.dir,
        "rir": levels.rir,
        "report": levels.report,
    })
}

/// `s` as a quoted DOT identifier.
fn q(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// `graph` of `levels` as a DOT digraph.
#[must_use]
pub fn export_dot(levels: &Levels, graph: Graph) -> String {
    match graph {
        Graph::Levels => level_graph(levels),
        Graph::Topics => topic_graph(levels),
        Graph::Chains => chain_graph(levels),
    }
}

fn header(out: &mut String, name: &str, levels: &Levels) {
    let _ = writeln!(out, "digraph {} {{", q(&format!("{} {name}", levels.image)));
    let _ = writeln!(out, "  rankdir=LR;");
    let _ = writeln!(out, "  node [fontname=\"Helvetica\", fontsize=10];");
    let _ = writeln!(
        out,
        "  label={}; labelloc=t;",
        q(&format!(
            "{}{}: {name}",
            levels.image,
            if levels.safety { " (safety image)" } else { "" }
        ))
    );
}

fn level_graph(levels: &Levels) -> String {
    let mut out = String::new();
    header(&mut out, "levels", levels);
    let records = levels.records();
    for (p, plan) in levels.plans().iter().enumerate() {
        let core = plan["core"]
            .as_u64()
            .map_or_else(|| "any core".to_string(), |c| format!("core {c}"));
        let _ = writeln!(out, "  subgraph {} {{", q(&format!("cluster_core_{p}")));
        let _ = writeln!(out, "    label={};", q(&core));
        let mut previous: Option<String> = None;
        for level in plan["levels"].as_array().map_or(&[][..], Vec::as_slice) {
            let index = level["index"].as_u64().unwrap_or(0);
            let id = format!("core{p}_L{index}");
            let prio = level["priority"]
                .as_i64()
                .map_or_else(|| "-".to_string(), |v| v.to_string());
            let _ = writeln!(out, "    subgraph {} {{", q(&format!("cluster_{id}")));
            let _ = writeln!(
                out,
                "      label={};",
                q(&format!("level {index}, priority {prio}"))
            );
            let _ = writeln!(out, "      {} [shape=point];", q(&id));
            for m in level["members"].as_array().map_or(&[][..], Vec::as_slice) {
                let node = m["node"].as_str().unwrap_or("?");
                for r in records.iter().filter(|r| r["node"].as_str() == Some(node)) {
                    let cb = r["callback"].as_str().unwrap_or("?");
                    let _ = writeln!(out, "      {} [shape=box];", q(cb));
                }
            }
            let _ = writeln!(out, "    }}");
            if let Some(prev) = previous.replace(id.clone()) {
                let _ = writeln!(
                    out,
                    "    {} -> {} [style=dashed, label=\"preempts\", dir=back];",
                    q(&prev),
                    q(&id)
                );
            }
        }
        let _ = writeln!(out, "  }}");
    }
    out.push_str("}\n");
    out
}

fn path_key(v: &Value) -> String {
    format!(
        "{}/{}",
        v["node"].as_str().unwrap_or("?"),
        v["callback"].as_str().unwrap_or("?")
    )
}

fn topic_graph(levels: &Levels) -> String {
    let mut out = String::new();
    header(&mut out, "topics", levels);
    for m in levels.tir["merges"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
    {
        let path = path_key(&m["callback"]);
        let _ = writeln!(out, "  {} [shape=box, style=rounded];", q(&path));
        for i in m["inputs"].as_array().map_or(&[][..], Vec::as_slice) {
            let topic = i["topic"].as_str().unwrap_or("?");
            let cb = i["callback"].as_str().unwrap_or("?");
            let _ = writeln!(out, "  {} [shape=ellipse];", q(topic));
            let _ = writeln!(out, "  {} [shape=box];", q(cb));
            for p in i["publishers"].as_array().map_or(&[][..], Vec::as_slice) {
                let _ = writeln!(out, "  {} -> {};", q(&path_key(p)), q(topic));
            }
            let style = if i["kind"].as_str() == Some("sampled") {
                " [style=dashed, label=\"sampled\"]"
            } else {
                ""
            };
            let _ = writeln!(out, "  {} -> {}{style};", q(topic), q(cb));
            let _ = writeln!(out, "  {} -> {};", q(cb), q(&path));
        }
    }
    out.push_str("}\n");
    out
}

fn chain_graph(levels: &Levels) -> String {
    let mut out = String::new();
    header(&mut out, "chains", levels);
    for (n, r) in levels.tir["routes"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .enumerate()
    {
        let chain = r["chain"].as_str().unwrap_or("?");
        let route = r["input_route_index"].as_u64().unwrap_or(0);
        let _ = writeln!(out, "  subgraph {} {{", q(&format!("cluster_route_{n}")));
        let latency = r["max_latency_us"]
            .as_u64()
            .map_or_else(String::new, |l| format!(", max_latency {l} us"));
        let _ = writeln!(
            out,
            "    label={};",
            q(&format!("{chain}, input route {route}{latency}"))
        );
        let steps = r["steps"].as_array().map_or(&[][..], Vec::as_slice);
        let hops = r["hops"].as_array().map_or(&[][..], Vec::as_slice);
        let id = |k: usize| format!("r{n}_s{k}");
        let start = format!("r{n}_in");
        let _ = writeln!(out, "    {} [shape=point];", q(&start));
        for (k, s) in steps.iter().enumerate() {
            let _ = writeln!(
                out,
                "    {} [shape=box, label={}];",
                q(&id(k)),
                q(&path_key(s))
            );
            let from = if k == 0 { start.clone() } else { id(k - 1) };
            let topic = hops.get(k).and_then(|h| h["topic"].as_str()).unwrap_or("?");
            let _ = writeln!(
                out,
                "    {} -> {} [label={}];",
                q(&from),
                q(&id(k)),
                q(topic)
            );
        }
        let _ = writeln!(out, "  }}");
    }
    out.push_str("}\n");
    out
}
