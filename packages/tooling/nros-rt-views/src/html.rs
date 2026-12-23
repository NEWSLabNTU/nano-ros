//! The self-contained HTML report: every view and the findings on one page,
//! with its styles inline and no script, so it opens offline and can be
//! attached to a pull request as it is.

use crate::{Cell, LevelMap, Levels, Share, Table, Utilisation, assumptions, findings};
use std::fmt::Write as _;

const STYLE: &str = "body{font-family:system-ui,sans-serif;margin:2em;color:#1b1b1b}\
h1{font-size:1.4em}h2{font-size:1.15em;margin-top:2em}\
table{border-collapse:collapse;margin:.5em 0}\
th,td{border:1px solid #c8c8c8;padding:.25em .6em;text-align:left;vertical-align:top}\
th{background:#f0f0f0}td.n{text-align:right;font-variant-numeric:tabular-nums}\
.refused{color:#8a5a00}.unstated{color:#777}.miss{color:#b00020;font-weight:600}\
.meet{color:#0a6b2e}.note{color:#555;font-size:.9em}";

/// Escape text for HTML.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn cell(c: &Cell) -> String {
    match c {
        Cell::Us(v) if *v < 0 => format!("<td class=\"n miss\">{v}</td>"),
        Cell::Us(v) => format!("<td class=\"n\">{v}</td>"),
        Cell::Unstated => "<td class=\"unstated\">unstated</td>".into(),
        Cell::Refused(why) => format!("<td class=\"refused\" title=\"{}\">refused</td>", esc(why)),
    }
}

fn share(s: &Share) -> String {
    match s {
        Share::Ppm(_) => format!("<td class=\"n\">{}</td>", s.text()),
        Share::Refused(why) => format!("<td class=\"refused\" title=\"{}\">refused</td>", esc(why)),
    }
}

fn opt<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map_or_else(|| "-".into(), |v| esc(&v.to_string()))
}

/// The report page for one image's levels. The same levels always give the
/// same bytes.
#[must_use]
pub fn report_html(levels: &Levels) -> String {
    let table = Table::of(levels);
    let map = LevelMap::of(levels);
    let util = Utilisation::of(levels);
    let mut h = String::new();
    let _ = write!(
        h,
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>Real-time report: {img}</title><style>{STYLE}</style></head><body>\n\
         <h1>Real-time report: {img}{safety}</h1>\n\
         <p class=\"note\">Drawn from the levels the real-time compiler wrote for this image; \
         every number is the compiler's own. Times are in microseconds. A refused cell's \
         reason is its tooltip and is listed under its table.</p>\n",
        img = esc(&levels.image),
        safety = if levels.safety { " (safety image)" } else { "" },
    );

    // The response-time table.
    h.push_str("<h2>Response-time table</h2>\n<table><tr>");
    for th in [
        "callback", "core", "level", "prio", "C", "evidence", "T", "J", "D", "B", "R", "slack",
        "rule", "verdict", "gaps",
    ] {
        let _ = write!(h, "<th>{th}</th>");
    }
    h.push_str("</tr>\n");
    for r in &table.rows {
        let class = match r.verdict.as_str() {
            "meets" | "meets-weakly-hard" => "meet",
            "misses" => "miss",
            _ => "refused",
        };
        let [core, level, prio] = r.placement.columns();
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>\
             {}<td>{}</td>{}{}{}{}{}{}<td>{}</td><td class=\"{class}\">{}</td><td>{}</td></tr>",
            esc(&r.callback),
            esc(&core),
            esc(&level),
            esc(&prio),
            cell(&r.c),
            opt(r.c_evidence.as_deref()),
            cell(&r.t),
            cell(&r.j),
            cell(&r.d),
            cell(&r.b),
            cell(&r.r),
            cell(&r.slack),
            opt(r.rule.as_deref()),
            esc(&r.verdict),
            esc(&r.gaps.join(", ")),
        );
    }
    h.push_str("</table>\n");
    let mut reasons: Vec<String> = Vec::new();
    for r in &table.rows {
        if let crate::Placement::Refused(why) = &r.placement {
            let line = format!("placement of {} refused: {why}", r.node);
            if !reasons.contains(&line) {
                reasons.push(line);
            }
        }
        for (col, c) in [("B", &r.b), ("R", &r.r), ("slack", &r.slack)] {
            if let Cell::Refused(why) = c {
                let line = format!("{col} refused: {why}");
                if !reasons.contains(&line) {
                    reasons.push(line);
                }
            }
        }
    }
    if !reasons.is_empty() {
        h.push_str("<ul class=\"note\">");
        for line in &reasons {
            let _ = write!(h, "<li>{}</li>", esc(line));
        }
        h.push_str("</ul>\n");
    }

    // The priority and level map.
    h.push_str("<h2>Priority and level map</h2>\n");
    if let Some(why) = &map.refused {
        let _ = writeln!(h, "<p class=\"refused\">Refused: {}</p>", esc(why));
    }
    for c in &map.cores {
        let _ = writeln!(
            h,
            "<p>Core {}: {} levels of at most {} ({}), method {}.</p>",
            opt(c.core),
            c.levels.len(),
            opt(c.max_levels),
            opt(c.cap_source.as_deref()),
            opt(c.method.as_deref()),
        );
        h.push_str(
            "<table><tr><th>level</th><th>prio</th><th>class</th><th>nodes</th>\
             <th>callbacks</th></tr>\n",
        );
        for l in &c.levels {
            let _ = writeln!(
                h,
                "<tr><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td><td>{}</td>\
                 <td>{}</td></tr>",
                l.index,
                opt(l.priority),
                esc(&l.classes.join(", ")),
                esc(&l.nodes.join(", ")),
                esc(&l.callbacks.join(", ")),
            );
        }
        h.push_str("</table>\n");
        if let Cell::Refused(why) = &c.reserved {
            let _ = writeln!(
                h,
                "<p class=\"note\">Reserved bands refused: {}</p>",
                esc(why)
            );
        }
    }

    // Utilisation.
    h.push_str("<h2>Utilisation</h2>\n");
    if let Some(why) = &util.refused {
        let _ = writeln!(h, "<p class=\"refused\">Refused: {}</p>", esc(why));
    }
    for c in &util.cores {
        h.push_str(
            "<table><tr><th>core</th><th>level</th><th>U</th><th>bound</th>\
             <th>headroom</th></tr>\n",
        );
        for l in &c.levels {
            let _ = writeln!(
                h,
                "<tr><td class=\"n\">{}</td><td class=\"n\">{}</td>{}<td></td><td></td></tr>",
                opt(c.core),
                l.index,
                share(&l.u),
            );
        }
        let _ = writeln!(
            h,
            "<tr><th>{}</th><th>all</th>{}{}{}</tr>",
            opt(c.core),
            share(&c.u),
            share(&c.bound),
            share(&c.headroom),
        );
        h.push_str("</table>\n");
        let _ = writeln!(h, "<p class=\"note\">Bound: {}.</p>", esc(&c.bound_rule));
        let mut seen: Vec<&str> = Vec::new();
        for s in c.levels.iter().map(|l| &l.u).chain([&c.u]) {
            if let Share::Refused(why) = s
                && !seen.contains(&why.as_str())
            {
                seen.push(why);
                let _ = writeln!(h, "<p class=\"note\">U refused: {}</p>", esc(why));
            }
        }
    }

    // GitHub #6329: the chain waterfall.
    let chains = crate::Chains::of(levels);
    h.push_str("<h2>Chain waterfall</h2>\n");
    if !chains.analysed {
        h.push_str("<p>Not analysed: a level above the chain analysis stopped.</p>\n");
    } else if chains.routes.is_empty() {
        h.push_str("<p>The image's contract states no event chain.</p>\n");
    }
    for r in &chains.routes {
        let _ = writeln!(
            h,
            "<h3>{} (input route {}): {}</h3>\n<table><tr><th>step</th><th>topic</th>\
             <th>term</th><th>us</th><th>evidence</th></tr>",
            esc(&r.chain),
            r.input_route,
            esc(&r.verdict)
        );
        for s in &r.steps {
            for t in &s.terms {
                let us = t.us.map_or_else(
                    || {
                        format!(
                            "<span title=\"{0}\">-</span>",
                            esc(t.gap.as_deref().unwrap_or(""))
                        )
                    },
                    |n| n.to_string(),
                );
                let _ = writeln!(
                    h,
                    "<tr><td>{}</td><td>{}</td><td>{}</td><td>{us}</td><td>{}</td></tr>",
                    esc(&s.callback),
                    esc(&s.topic),
                    esc(&t.name),
                    esc(t.evidence.as_deref().unwrap_or("-"))
                );
            }
        }
        h.push_str("</table>\n");
        let _ = writeln!(
            h,
            "<p>bound {}, max_latency {}: reaction time and data age alike</p>",
            opt(r.bound_us),
            opt(r.max_latency_us)
        );
        for why in &r.reasons {
            let _ = writeln!(h, "<p class=\"note\">{}</p>", esc(why));
        }
    }

    // GitHub #6330: the sensitivity view.
    let sens = crate::Sensitivity::of(levels);
    h.push_str("<h2>Sensitivity</h2>\n");
    if !sens.analysed {
        h.push_str("<p>Not analysed: the response-time analysis did not run.</p>\n");
    } else if sens.rows.is_empty() {
        h.push_str("<p>No callback with a stated C has a verdict that holds.</p>\n");
    } else {
        h.push_str(
            "<table><tr><th>callback</th><th>C</th><th>evidence</th><th>max C</th>\
             <th>headroom</th><th>first not shown to meet</th></tr>\n",
        );
        for r in &sens.rows {
            let head = match (r.headroom_us, r.headroom_percent) {
                (Some(h), Some(p)) => format!("{h} ({p}%){}", if r.tight { ", tight" } else { "" }),
                _ => "none depends on it".into(),
            };
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(&r.callback),
                r.c_us,
                esc(r.evidence.as_deref().unwrap_or("-")),
                opt(r.max_c_us),
                esc(&head),
                esc(r.limited_by.as_deref().unwrap_or("-"))
            );
        }
        h.push_str("</table>\n");
    }

    // What the evidence rests on and nothing checks.
    let assumed = assumptions(levels);
    if !assumed.is_empty() {
        h.push_str("<h2>Unchecked assumptions</h2>\n<ul>\n");
        for a in &assumed {
            let _ = writeln!(h, "<li>{}</li>", esc(a));
        }
        h.push_str("</ul>\n");
    }

    // The findings.
    let found = findings(levels);
    h.push_str("<h2>Findings</h2>\n");
    if found.is_empty() {
        h.push_str("<p>None.</p>\n");
    } else {
        h.push_str("<table><tr><th>code</th><th>level</th><th>subject</th><th>message</th></tr>\n");
        for (code, level, subject, message) in &found {
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(code),
                esc(level),
                esc(subject),
                esc(message)
            );
        }
        h.push_str("</table>\n");
    }
    h.push_str("</body></html>\n");
    h
}
