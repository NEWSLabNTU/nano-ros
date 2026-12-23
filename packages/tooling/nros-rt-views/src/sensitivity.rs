//! The sensitivity view: per callback with a stated C, how far that C can
//! grow before a verdict that holds today is lost.
//!
//! Most execution times are stated by hand, the weakest evidence, so a
//! "meets" says little until a reviewer knows how close it is. Each row is
//! the callback's C with its evidence, the largest C that keeps every
//! verdict that holds, the headroom between them, and the callback whose
//! verdict is lost first above it. The report level carries the rows
//! (`sensitivity`, one entry per core), computed on the task set the
//! verdicts were analysed on; a row is only for a callback whose own verdict
//! holds.

// GitHub #6330 (RFC-0151 M6), on #6310's analysis (RFC-0150 S7.R10).

use serde::Serialize;
use std::fmt::Write as _;

use crate::{Levels, VIEWS_VERSION};

/// A headroom below this share of C is tight: an execution time stated by
/// hand is routinely wrong by more than that. The `rt-headroom` lint's
/// threshold (`nros_orchestration_ir::sensitivity::TIGHT_HEADROOM_PERCENT`).
pub const TIGHT_PERCENT: u64 = 20;

/// One callback's row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SensitivityRow {
    /// The callback.
    pub callback: String,
    /// Its core, or `None` on an image whose work is not placed on a core.
    pub core: Option<u64>,
    /// Its C as stated, µs.
    pub c_us: u64,
    /// The evidence its C rests on (`declared`, `measured`, ...), when the
    /// record states it.
    pub evidence: Option<String>,
    /// The largest C that keeps every verdict that holds, µs; `None` when no
    /// verdict depends on it below the search's one-hour limit.
    pub max_c_us: Option<u64>,
    /// `max_c_us - c_us`.
    pub headroom_us: Option<u64>,
    /// The headroom as a share of C, in percent (rounded down).
    pub headroom_percent: Option<u64>,
    /// The callback whose verdict is lost first above `max_c_us`.
    pub limited_by: Option<String>,
    /// Whether the headroom is under [`TIGHT_PERCENT`] of C.
    pub tight: bool,
}

/// The sensitivity view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Sensitivity {
    /// `nros-rt-view-sensitivity`.
    pub schema: &'static str,
    /// [`VIEWS_VERSION`].
    pub version: u32,
    /// The image.
    pub image: String,
    /// Whether the analysis ran: `false` when a level above it stopped, so
    /// there are no rows to show, which is not the same as none.
    pub analysed: bool,
    /// One row per callback with a stated C whose verdict holds, per core in
    /// the order the cores list them.
    pub rows: Vec<SensitivityRow>,
}

impl Sensitivity {
    /// The view of `levels`.
    #[must_use]
    pub fn of(levels: &Levels) -> Sensitivity {
        let mut rows = Vec::new();
        let cores = levels.report["sensitivity"].as_array();
        for core in cores.map_or(&[][..], Vec::as_slice) {
            for h in core["rows"].as_array().map_or(&[][..], Vec::as_slice) {
                let Some(callback) = h["callback"].as_str() else {
                    continue;
                };
                let c_us = h["c_us"].as_u64().unwrap_or(0);
                let max_c_us = h["max_c_us"].as_u64();
                let headroom_us = max_c_us.map(|m| m.saturating_sub(c_us));
                let headroom_percent = headroom_us
                    .filter(|_| c_us > 0)
                    .map(|h| h.saturating_mul(100) / c_us);
                let evidence = levels
                    .records()
                    .iter()
                    .find(|r| r["callback"].as_str() == Some(callback))
                    .and_then(|r| r["exec_evidence"].as_str())
                    .map(str::to_string);
                rows.push(SensitivityRow {
                    callback: callback.to_string(),
                    core: core["core"].as_u64(),
                    c_us,
                    evidence,
                    max_c_us,
                    headroom_us,
                    headroom_percent,
                    limited_by: h["limited_by"].as_str().map(str::to_string),
                    tight: headroom_us.is_some_and(|h| {
                        h.saturating_mul(100) < c_us.saturating_mul(TIGHT_PERCENT)
                    }),
                });
            }
        }
        Sensitivity {
            schema: "nros-rt-view-sensitivity",
            version: VIEWS_VERSION,
            image: levels.image.clone(),
            analysed: cores.is_some(),
            rows,
        }
    }

    /// The view as text: one line per callback.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = format!(
            "# sensitivity: {} (how far each stated C can grow before a verdict that holds is \
             lost; times in us)\n",
            self.image
        );
        if !self.analysed {
            out.push_str("not analysed: the response-time analysis did not run for this image\n");
            return out;
        }
        if self.rows.is_empty() {
            out.push_str("no callback with a stated C has a verdict that holds\n");
            return out;
        }
        for r in &self.rows {
            let evidence = r
                .evidence
                .as_deref()
                .map_or_else(String::new, |e| format!(" ({e})"));
            match (r.max_c_us, r.headroom_us) {
                (Some(max), Some(h)) => {
                    let _ = writeln!(
                        out,
                        "{}: C {}{evidence} can grow to {max} (+{h}, {}%) before `{}` is not shown to meet its deadline{}",
                        r.callback,
                        r.c_us,
                        r.headroom_percent.unwrap_or(0),
                        r.limited_by.as_deref().unwrap_or("?"),
                        if r.tight {
                            format!(": tight, under {TIGHT_PERCENT}% of C")
                        } else {
                            String::new()
                        }
                    );
                }
                _ => {
                    let _ = writeln!(
                        out,
                        "{}: C {}{evidence}: no verdict depends on it below one hour",
                        r.callback, r.c_us
                    );
                }
            }
        }
        out
    }
}
