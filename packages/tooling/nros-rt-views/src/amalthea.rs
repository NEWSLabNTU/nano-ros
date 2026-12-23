//! `nros rt export --format amalthea`: an Eclipse APP4MC AMALTHEA model of
//! the image, so a third-party timing tool can check our bounds.
//!
//! The model is the XMI form APP4MC reads (`.amxmi`), for the AMALTHEA
//! version [`AMALTHEA_NS`] names. What it holds:
//!
//! - **hardware**: one processing unit per core the dispatch level names
//!   (one, `core0`, when no core is stated), in a frequency domain of
//!   1 MHz, so one tick is one microsecond and an execution time in ticks
//!   is the record's C in µs;
//! - **software**: a runnable per callback, its execution need `exec_us`
//!   ticks when the record states one, and a task per callback that calls
//!   it, at its level's kernel priority. The executor runs the callbacks of
//!   one level on one worker, without preempting each other; AMALTHEA's
//!   task is the unit a tool schedules, so each callback is its own task
//!   and the level is a tag on it, which a tool that does not read the tag
//!   analyses as preemptive inside a level (an under-estimate of blocking
//!   for the lower callbacks of the level, never of interference);
//! - **stimuli**: a periodic stimulus per periodic or sporadic callback
//!   (sporadic at its minimum distance, as `recurrence` with no jitter
//!   model of its own), with its stated jitter;
//! - **OS and mapping**: one fixed-priority scheduler per core, each task
//!   allocated to its level's core with its `priority`;
//! - **constraints**: an event chain per chain input route, from the start
//!   of its first callback to the end of its last, with a reaction
//!   constraint at its `max_latency`.
//!
//! A fact a record does not state is left out, never written as 0.

// GitHub #6330 (RFC-0151 M6, D10).

use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write as _};

use crate::Levels;

/// The AMALTHEA metamodel version the export writes (APP4MC 3.3).
pub const AMALTHEA_NS: &str = "http://app4mc.eclipse.org/amalthea/3.3.0";

/// `s` escaped for an XML attribute.
fn attr(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            _ => o.push(c),
        }
    }
    o
}

/// A reference to the element named `name` of type `ty`, as AMALTHEA's
/// resource spells it: the name URL-encoded, then `?type=<Type>`.
fn reference(name: &str, ty: &str) -> String {
    let mut o = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.') {
            o.push(b as char);
        } else {
            let _ = write!(o, "%{b:02X}");
        }
    }
    format!("{o}?type={ty}")
}

/// Several references, space-separated, as one attribute holds them.
fn references<'a>(names: impl IntoIterator<Item = &'a str>, ty: &str) -> String {
    names
        .into_iter()
        .map(|n| reference(n, ty))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Per callback, the core and kernel priority of the level it runs at, and
/// the level's index.
struct Placed {
    core: u64,
    level: u64,
    priority: Option<i64>,
}

fn placement(levels: &Levels) -> BTreeMap<String, Placed> {
    let mut by_node: BTreeMap<String, Placed> = BTreeMap::new();
    for plan in levels.plans() {
        let core = plan["core"].as_u64().unwrap_or(0);
        for level in plan["levels"].as_array().map_or(&[][..], Vec::as_slice) {
            for m in level["members"].as_array().map_or(&[][..], Vec::as_slice) {
                let Some(node) = m["node"].as_str() else {
                    continue;
                };
                by_node.entry(node.to_string()).or_insert(Placed {
                    core,
                    level: level["index"].as_u64().unwrap_or(0),
                    priority: level["priority"].as_i64(),
                });
            }
        }
    }
    let mut out = BTreeMap::new();
    for r in levels.records() {
        let (Some(cb), Some(node)) = (r["callback"].as_str(), r["node"].as_str()) else {
            continue;
        };
        if let Some(p) = by_node.get(node) {
            out.insert(
                cb.to_string(),
                Placed {
                    core: p.core,
                    level: p.level,
                    priority: p.priority,
                },
            );
        }
    }
    out
}

/// The image as an AMALTHEA model, XMI.
#[must_use]
pub fn export_amalthea(levels: &Levels) -> String {
    let records: Vec<&Value> = levels
        .records()
        .iter()
        .filter(|r| r["callback"].as_str().is_some())
        .collect();
    let placed = placement(levels);
    let mut cores: Vec<u64> = placed.values().map(|p| p.core).collect();
    cores.sort_unstable();
    cores.dedup();
    if cores.is_empty() {
        cores.push(0);
    }
    let core_name = |c: u64| format!("core{c}");
    let sched_name = |c: u64| format!("fixed priority on core{c}");
    let task_name = |cb: &str| format!("task {cb}");
    let stim_name = |cb: &str| format!("release of {cb}");
    let mut levels_used: Vec<(u64, u64)> = placed.values().map(|p| (p.core, p.level)).collect();
    levels_used.sort_unstable();
    levels_used.dedup();
    let level_tag = |core: u64, level: u64| format!("core{core} level {level}");

    let mut o = String::new();
    o.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        o,
        "<am:Amalthea xmlns:am=\"{AMALTHEA_NS}\" xmlns:xmi=\"http://www.omg.org/XMI\" \
         xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xmi:version=\"2.0\">"
    );

    // Common: one tag per level.
    o.push_str("  <commonElements>\n");
    for &(c, l) in &levels_used {
        let _ = writeln!(
            o,
            "    <tags name=\"{}\" tagType=\"nros-level\" description=\"{}\"/>",
            attr(&level_tag(c, l)),
            attr("the callbacks of one executor level: one worker, never preempting each other")
        );
    }
    o.push_str("  </commonElements>\n");

    // Software.
    o.push_str("  <swModel>\n");
    for r in &records {
        let cb = r["callback"].as_str().unwrap_or_default();
        let Some(p) = placed.get(cb) else { continue };
        let stimulus = matches!(r["release"].as_str(), Some("periodic" | "sporadic"))
            && r["period_us"].as_u64().is_some();
        let _ = write!(
            o,
            "    <tasks name=\"{}\" tags=\"{}\" preemption=\"preemptive\" multipleTaskActivationLimit=\"1\"",
            attr(&task_name(cb)),
            attr(&reference(&level_tag(p.core, p.level), "Tag"))
        );
        if stimulus {
            let _ = write!(
                o,
                " stimuli=\"{}\"",
                attr(&reference(&stim_name(cb), "PeriodicStimulus"))
            );
        }
        o.push_str(">\n      <activityGraph>\n");
        let _ = writeln!(
            o,
            "        <items xsi:type=\"am:RunnableCall\" runnable=\"{}\"/>",
            attr(&reference(cb, "Runnable"))
        );
        o.push_str("      </activityGraph>\n    </tasks>\n");
    }
    for r in &records {
        let cb = r["callback"].as_str().unwrap_or_default();
        let _ = writeln!(o, "    <runnables name=\"{}\" callback=\"true\">", attr(cb));
        if let Some(c) = r["exec_us"].as_u64() {
            o.push_str("      <activityGraph>\n");
            o.push_str("        <items xsi:type=\"am:Ticks\">\n");
            let _ = writeln!(
                o,
                "          <default xsi:type=\"am:DiscreteValueConstant\" value=\"{c}\"/>"
            );
            o.push_str("        </items>\n      </activityGraph>\n");
        }
        o.push_str("    </runnables>\n");
    }
    o.push_str("  </swModel>\n");

    // Hardware: one processing unit per core, at 1 MHz.
    o.push_str("  <hwModel>\n");
    o.push_str("    <definitions xsi:type=\"am:ProcessingUnitDefinition\" name=\"core\" puType=\"CPU\"/>\n");
    o.push_str("    <structures name=\"system\" structureType=\"System\">\n");
    for &c in &cores {
        let _ = writeln!(
            o,
            "      <modules xsi:type=\"am:ProcessingUnit\" name=\"{}\" frequencyDomain=\"{}\" definition=\"{}\"/>",
            core_name(c),
            reference("one tick a microsecond", "FrequencyDomain"),
            reference("core", "ProcessingUnitDefinition")
        );
    }
    o.push_str("    </structures>\n");
    o.push_str("    <domains xsi:type=\"am:FrequencyDomain\" name=\"one tick a microsecond\">\n");
    o.push_str("      <defaultValue value=\"1.0\" unit=\"MHz\"/>\n");
    o.push_str("    </domains>\n");
    o.push_str("  </hwModel>\n");

    // OS: a fixed-priority scheduler per core, with a priority parameter.
    o.push_str("  <osModel>\n");
    o.push_str("    <operatingSystems name=\"nros executor\">\n");
    for &c in &cores {
        let _ = writeln!(
            o,
            "      <taskSchedulers name=\"{}\" definition=\"{}\"/>",
            attr(&sched_name(c)),
            reference("FixedPriorityPreemptive", "SchedulerDefinition")
        );
    }
    o.push_str("    </operatingSystems>\n");
    let _ = writeln!(
        o,
        "    <schedulerDefinitions name=\"FixedPriorityPreemptive\" processParameters=\"{}\"/>",
        reference("priority", "SchedulingParameterDefinition")
    );
    o.push_str(
        "    <schedulingParameterDefinitions name=\"priority\" type=\"Integer\" many=\"false\" mandatory=\"true\"/>\n",
    );
    o.push_str("  </osModel>\n");

    // Stimuli.
    o.push_str("  <stimuliModel>\n");
    for r in &records {
        let cb = r["callback"].as_str().unwrap_or_default();
        if !placed.contains_key(cb)
            || !matches!(r["release"].as_str(), Some("periodic" | "sporadic"))
        {
            continue;
        }
        let Some(t) = r["period_us"].as_u64() else {
            continue;
        };
        let _ = writeln!(
            o,
            "    <stimuli xsi:type=\"am:PeriodicStimulus\" name=\"{}\">",
            attr(&stim_name(cb))
        );
        let _ = writeln!(o, "      <recurrence value=\"{t}\" unit=\"us\"/>");
        if let Some(j) = r["jitter_us"].as_u64().filter(|j| *j > 0) {
            o.push_str("      <jitter xsi:type=\"am:TimeConstant\">\n");
            let _ = writeln!(o, "        <value value=\"{j}\" unit=\"us\"/>");
            o.push_str("      </jitter>\n");
        }
        o.push_str("    </stimuli>\n");
    }
    o.push_str("  </stimuliModel>\n");

    // Chains: events at the start of the first step and the end of the last.
    let routes = levels.tir["routes"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let step_cb = |s: &Value| {
        format!(
            "{}/{}",
            s["node"].as_str().unwrap_or("?"),
            s["callback"].as_str().unwrap_or("?")
        )
    };
    let chain_name = |r: &Value| {
        format!(
            "{} route {}",
            r["chain"].as_str().unwrap_or("?"),
            r["input_route_index"].as_u64().unwrap_or(0)
        )
    };
    let mut events = String::new();
    let mut chains = String::new();
    let mut constraints = String::new();
    for r in routes {
        let steps = r["steps"].as_array().map_or(&[][..], Vec::as_slice);
        let (Some(first), Some(last)) = (steps.first(), steps.last()) else {
            continue;
        };
        let name = chain_name(r);
        let start = format!("{name}: start");
        let end = format!("{name}: end");
        for (ev, cb, ty) in [
            (&start, step_cb(first), "start"),
            (&end, step_cb(last), "terminate"),
        ] {
            let _ = writeln!(
                events,
                "    <events xsi:type=\"am:RunnableEvent\" name=\"{}\" eventType=\"{ty}\" entity=\"{}\"/>",
                attr(ev),
                attr(&reference(&cb, "Runnable"))
            );
        }
        let _ = writeln!(
            chains,
            "    <eventChains name=\"{}\" stimulus=\"{}\" response=\"{}\"/>",
            attr(&name),
            attr(&reference(&start, "RunnableEvent")),
            attr(&reference(&end, "RunnableEvent"))
        );
        if let Some(l) = r["max_latency_us"].as_u64() {
            let _ = writeln!(
                constraints,
                "    <timingConstraints xsi:type=\"am:EventChainLatencyConstraint\" name=\"{}\" type=\"Reaction\" scope=\"{}\">\n      <maximum value=\"{l}\" unit=\"us\"/>\n    </timingConstraints>",
                attr(&format!("{name}: max_latency")),
                attr(&reference(&name, "EventChain"))
            );
        }
    }
    let _ = writeln!(o, "  <eventModel>\n{events}  </eventModel>");
    let _ = writeln!(
        o,
        "  <constraintsModel>\n{chains}{constraints}  </constraintsModel>"
    );

    // Mapping: each scheduler on its core, each task on its scheduler.
    o.push_str("  <mappingModel>\n");
    for &c in &cores {
        let _ = writeln!(
            o,
            "    <schedulerAllocation scheduler=\"{}\" responsibility=\"{}\" executingPU=\"{}\"/>",
            attr(&reference(&sched_name(c), "TaskScheduler")),
            reference(&core_name(c), "ProcessingUnit"),
            reference(&core_name(c), "ProcessingUnit")
        );
    }
    for r in &records {
        let cb = r["callback"].as_str().unwrap_or_default();
        let Some(p) = placed.get(cb) else { continue };
        let _ = writeln!(
            o,
            "    <taskAllocation task=\"{}\" scheduler=\"{}\" affinity=\"{}\">",
            attr(&reference(&task_name(cb), "Task")),
            attr(&reference(&sched_name(p.core), "TaskScheduler")),
            references([core_name(p.core).as_str()], "ProcessingUnit")
        );
        if let Some(prio) = p.priority {
            let _ = writeln!(
                o,
                "      <schedulingParameters key=\"{}\">\n        <value xsi:type=\"am:IntegerObject\" value=\"{prio}\"/>\n      </schedulingParameters>",
                reference("priority", "SchedulingParameterDefinition")
            );
        }
        o.push_str("    </taskAllocation>\n");
    }
    o.push_str("  </mappingModel>\n");
    o.push_str("</am:Amalthea>\n");
    o
}
