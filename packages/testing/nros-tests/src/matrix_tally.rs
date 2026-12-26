//! The tally a consolidated matrix test keeps over its cells — issue 2171.
//!
//! Five tests run a whole matrix inside one `#[test]` (`entry_e2e`,
//! `multihost_e2e`, `realtime_sched_tasks_e2e`, `roundtrip_xprocess_e2e`,
//! `sched_dims_applied_e2e`) and each wrote its own count. Two of them counted
//! a row as RAN before it ran, so a lane skip raised inside the row was "ran"
//! and "skipped" at once: tier 2 printed `realtime_sched_tasks: 22 row(s) ran` for
//! four. And every one of them filed that skip under `skipped`, because their
//! `out of lane` column was filled only when the whole PLATFORM was out of
//! lane. Tier 1 and tier 2 narrow by COORDINATE, so an admitted platform's
//! out-of-lane row reaches the fixture resolver and comes back as a
//! `[SKIPPED:lane]` panic — the case that column exists for. Two others
//! printed nothing at all about the rows that skipped that way.
//!
//! One tally, so the classification has one spelling: a cell that returns
//! EXECUTED and passed; a `[SKIPPED:lane]` panic is OUT OF LANE, whether the
//! caller deselected the platform or the resolver deselected the row; any
//! other skip class is SKIPPED; anything else EXECUTED and FAILED.
//!
//! The summary is the only record of which cells a green covered, so it is
//! printed on stdout, and `.config/nextest.toml` shows these binaries' output
//! on success (issue 2004, gate `check-matrix-summary-visible`).
//!
//! GitHub #7907 -- a ROW of one of these tests can be quarantined: an entry
//! in `.config/flake-quarantine.toml` with this binary and a `row` naming the
//! row's label. Quarantine is per junit testcase, and these tests are one
//! testcase each, so quarantining `realtime_sched_tasks` for its
//! zephyr/rust-a53 row discarded every other row with it, the only C++ zenoh
//! mps3-an536 boot included. A quarantined row still runs and still records:
//! its failure is printed and does not fail the test, while any other row's
//! still does, and a quarantined row that passes says so. An entry naming a
//! label this test has no row of fails the test, so a renamed row cannot
//! quarantine nothing in silence.

use crate::skip_marker;

/// What happened to one cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    OutOfLane(String),
    Skipped(String),
    Failed(String),
}

impl Outcome {
    /// Classify a caught panic message.
    pub fn of_panic(msg: String) -> Self {
        match skip_marker::class_in(&msg) {
            Some("lane") => Outcome::OutOfLane(msg),
            Some(_) => Outcome::Skipped(msg),
            None => Outcome::Failed(msg),
        }
    }
}

/// GitHub #7907 -- one quarantined row: its label and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuarantinedRow {
    pub row: String,
    pub issue: String,
    pub expires: String,
}

impl QuarantinedRow {
    fn why(&self) -> String {
        format!("issue {}, expires {}", self.issue, self.expires)
    }
}

/// `nros-tests::<binary>` for the running test binary: cargo names it
/// `<binary>-<hash>`.
fn this_binary() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let stem = exe.file_stem()?.to_str()?;
    let name = match stem.rsplit_once('-') {
        Some((n, h)) if !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()) => n,
        _ => stem,
    };
    Some(format!("nros-tests::{name}"))
}

/// The `row` entries of `.config/flake-quarantine.toml` for `binary`. The
/// registry's other checks (an open issue, an unexpired date, a test that
/// exists) are `check-flake-quarantine`'s; this only reads the rows.
pub fn quarantined_rows(registry: &str, binary: &str) -> Vec<QuarantinedRow> {
    let Ok(doc) = registry.parse::<toml::Table>() else {
        return Vec::new();
    };
    let field = |e: &toml::Table, k: &str| {
        e.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    doc.get("quarantined")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|e| e.as_table())
        .filter(|e| field(e, "binary") == binary && !field(e, "row").is_empty())
        .map(|e| QuarantinedRow {
            row: field(e, "row"),
            issue: field(e, "issue"),
            expires: field(e, "expires"),
        })
        .collect()
}

/// Counts and notes for one matrix test.
#[derive(Debug)]
pub struct Tally {
    name: &'static str,
    unit: &'static str,
    passed: usize,
    out_of_lane: Vec<String>,
    skipped: Vec<String>,
    failed: Vec<String>,
    /// GitHub #7907 -- this binary's quarantined rows, every label the test
    /// has (run or deselected), and what the quarantined rows did.
    rows: Vec<QuarantinedRow>,
    labels: std::collections::BTreeSet<String>,
    quarantined: Vec<String>,
    quarantine_passed: Vec<String>,
}

impl Tally {
    /// `name` prefixes every line (`realtime_sched_tasks`); `unit` is what a cell is
    /// called in the summary (`row`, `cell`).
    ///
    /// Reads this binary's quarantined rows from `.config/flake-quarantine.toml`.
    pub fn new(name: &'static str, unit: &'static str) -> Self {
        let rows = match (
            this_binary(),
            std::fs::read_to_string(crate::project_root().join(".config/flake-quarantine.toml")),
        ) {
            (Some(bin), Ok(text)) => quarantined_rows(&text, &bin),
            _ => Vec::new(),
        };
        Self::with_rows(name, unit, rows)
    }

    /// [`Tally::new`] with the quarantined rows given.
    pub fn with_rows(name: &'static str, unit: &'static str, rows: Vec<QuarantinedRow>) -> Self {
        Self {
            name,
            unit,
            passed: 0,
            out_of_lane: Vec::new(),
            skipped: Vec::new(),
            failed: Vec::new(),
            rows,
            labels: std::collections::BTreeSet::new(),
            quarantined: Vec::new(),
            quarantine_passed: Vec::new(),
        }
    }

    /// The cell `label`, which the caller deselected without running it --
    /// `note` is a `lane_scope::skip_note`. The label counts as one of this
    /// test's rows for a quarantine entry to name.
    pub fn out_of_lane(&mut self, label: &str, note: String) {
        self.labels.insert(label.to_string());
        self.out_of_lane.push(note);
    }

    /// Run one cell, catching its panic, and record what it did.
    pub fn run(&mut self, label: &str, cell: impl FnOnce()) {
        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(cell));
        std::panic::set_hook(prev_hook);
        let outcome = match res {
            Ok(()) => Outcome::Passed,
            Err(p) => Outcome::of_panic(
                p.downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "<non-string panic>".to_string()),
            ),
        };
        self.record(label, outcome);
    }

    /// Record a cell's outcome under `label`.
    pub fn record(&mut self, label: &str, outcome: Outcome) {
        self.labels.insert(label.to_string());
        if let Some(q) = self.rows.iter().find(|q| q.row == label) {
            match outcome {
                Outcome::Failed(msg) => {
                    self.quarantined.push(format!(
                        "{label}: QUARANTINED ({}), not blocking: {msg}",
                        q.why()
                    ));
                    return;
                }
                Outcome::Passed => self
                    .quarantine_passed
                    .push(format!("{label}: passed while quarantined ({})", q.why())),
                _ => {}
            }
        }
        match outcome {
            Outcome::Passed => self.passed += 1,
            Outcome::OutOfLane(msg) => self.out_of_lane.push(format!("{label}: {msg}")),
            Outcome::Skipped(msg) => self.skipped.push(format!("{label}: {msg}")),
            Outcome::Failed(msg) => self.failed.push(format!("{label}: {msg}")),
        }
    }

    /// Cells that actually ran: passed or failed. Never a deselected one.
    pub fn executed(&self) -> usize {
        self.passed + self.failed.len() + self.quarantined.len()
    }

    /// The summary line plus one line per cell that did not pass.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "{}: {} {}(s) executed ({} passed, {} failed), {} out of lane, {} skipped",
            self.name,
            self.executed(),
            self.unit,
            self.passed,
            self.failed.len(),
            self.out_of_lane.len(),
            self.skipped.len(),
        );
        if !self.rows.is_empty() {
            s.push_str(&format!(
                ", {} quarantined row(s) failed, {} passed",
                self.quarantined.len(),
                self.quarantine_passed.len()
            ));
        }
        for note in self
            .out_of_lane
            .iter()
            .chain(self.skipped.iter())
            .chain(self.quarantined.iter())
            .chain(self.quarantine_passed.iter())
        {
            s.push_str("\n  - ");
            s.push_str(note);
        }
        s
    }

    /// Print the summary, then fail on any failed cell, and lane-skip the test
    /// when no cell executed (issue 1758: every unmet precondition inside a
    /// cell is a FAILURE, so what is left unexecuted is deselection).
    pub fn finish(self) {
        println!("{}", self.summary());
        let unknown: Vec<&str> = self
            .rows
            .iter()
            .map(|q| q.row.as_str())
            .filter(|r| !self.labels.contains(*r))
            .collect();
        assert!(
            unknown.is_empty(),
            "{}: `.config/flake-quarantine.toml` quarantines {} {:?}, which this test has \
             no {} of (its {}s: {:?}). A row entry that names nothing quarantines nothing: \
             fix the label or delete the entry.",
            self.name,
            self.unit,
            unknown,
            self.unit,
            self.unit,
            self.labels
        );
        assert!(
            self.failed.is_empty(),
            "{}: {} of {} {}(s) FAILED:\n  {}",
            self.name,
            self.failed.len(),
            self.executed(),
            self.unit,
            self.failed.join("\n  ")
        );
        if self.executed() == 0 {
            crate::lane_skip!(
                "no {} {} executed ({} out of lane, {} skipped):\n  {}",
                self.name,
                self.unit,
                self.out_of_lane.len(),
                self.skipped.len(),
                self.out_of_lane
                    .iter()
                    .chain(self.skipped.iter())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n  ")
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panic_msg(f: impl FnOnce() + std::panic::UnwindSafe) -> String {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let p = std::panic::catch_unwind(f).expect_err("must panic");
        std::panic::set_hook(prev);
        p.downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
            .expect("a string panic payload")
    }

    /// Issue 2171 itself: an admitted platform's row that the resolver
    /// deselects is OUT OF LANE and was never executed.
    #[test]
    fn a_lane_skip_inside_a_cell_is_out_of_lane_not_executed() {
        let mut t = Tally::new("m", "row");
        t.run("a/c", || {});
        t.run("b/cpp", || {
            crate::lane_skip!("out of lane: x is at coordinate b,cpp,zenoh")
        });
        t.out_of_lane("c/rust", "c/rust: out of lane".into());
        assert_eq!(t.executed(), 1);
        assert_eq!(t.out_of_lane.len(), 2);
        assert!(t.skipped.is_empty() && t.failed.is_empty());
        assert!(
            t.summary()
                .starts_with("m: 1 row(s) executed (1 passed, 0 failed), 2 out of lane, 0 skipped"),
            "{}",
            t.summary()
        );
    }

    #[test]
    fn an_unmet_precondition_is_a_failure_that_executed() {
        let mut t = Tally::new("m", "cell");
        t.run("a", || crate::unmet!("no aarch64 QEMU"));
        assert_eq!(t.executed(), 1);
        assert_eq!(t.failed.len(), 1);
        let msg = panic_msg(move || t.finish());
        assert!(msg.contains("m: 1 of 1 cell(s) FAILED"), "{msg}");
    }

    #[test]
    fn another_skip_class_is_skipped_not_out_of_lane() {
        // Spelled from the prefix: `lane_skip!` is the only producer of a
        // marker (issue 1900), and a second class has no producer at all.
        let other = format!("{}:resource] no port", skip_marker::PREFIX);
        assert_eq!(Outcome::of_panic(other.clone()), Outcome::Skipped(other));
        let lane = panic_msg(|| crate::lane_skip!("out"));
        assert_eq!(Outcome::of_panic(lane.clone()), Outcome::OutOfLane(lane));
        assert_eq!(
            Outcome::of_panic("boom".into()),
            Outcome::Failed("boom".into())
        );
    }

    #[test]
    fn nothing_executed_is_a_lane_skip() {
        let mut t = Tally::new("m", "row");
        t.run("a", || crate::lane_skip!("out of lane: a"));
        let msg = panic_msg(move || t.finish());
        assert!(skip_marker::starts_with_skip(&msg), "{msg}");
        assert!(
            msg.contains("no m row executed (1 out of lane, 0 skipped)"),
            "{msg}"
        );
    }

    fn row(label: &str) -> QuarantinedRow {
        QuarantinedRow {
            row: label.into(),
            issue: "#7100".into(),
            expires: "2027-01-01".into(),
        }
    }

    /// GitHub #7907 -- a quarantined row's failure is recorded and does not
    /// fail the test; another row's failure still does.
    #[test]
    fn a_quarantined_row_fails_without_failing_the_test_and_others_still_do() {
        let mut t = Tally::with_rows("m", "row", vec![row("zephyr/rust-a53")]);
        t.run("zephyr/rust-a53", || {
            panic!("missing 'sched task high is dispatching'")
        });
        t.run("freertos/cpp-an536", || {});
        let s = t.summary();
        assert!(s.contains("1 quarantined row(s) failed, 0 passed"), "{s}");
        assert!(
            s.contains("zephyr/rust-a53: QUARANTINED (issue #7100, expires 2027-01-01)")
                && s.contains("sched task high is dispatching"),
            "the failure is still recorded: {s}"
        );
        t.finish();

        let mut t = Tally::with_rows("m", "row", vec![row("zephyr/rust-a53")]);
        t.run("zephyr/rust-a53", || panic!("flake"));
        t.run("freertos/cpp-an536", || panic!("pvPortMalloc assert"));
        let msg = panic_msg(move || t.finish());
        assert!(
            msg.contains("1 of 2 row(s) FAILED") && msg.contains("freertos/cpp-an536"),
            "{msg}"
        );
    }

    /// GitHub #7907 -- a quarantined row that passes says so, and an entry
    /// naming a label the test has no row of fails it; a deselected row's
    /// label counts.
    #[test]
    fn a_passing_quarantined_row_says_so_and_an_unknown_row_fails() {
        let mut t = Tally::with_rows("m", "row", vec![row("a"), row("c")]);
        t.run("a", || {});
        t.out_of_lane("c", "c: out of lane".into());
        assert!(
            t.summary()
                .contains("a: passed while quarantined (issue #7100"),
            "{}",
            t.summary()
        );
        t.finish();

        let mut t = Tally::with_rows("m", "row", vec![row("renamed/row")]);
        t.run("a", || {});
        let msg = panic_msg(move || t.finish());
        assert!(
            msg.contains("quarantines row [\"renamed/row\"], which this test has no row of"),
            "{msg}"
        );
    }

    /// GitHub #7907 -- only `row` entries of THIS binary are read.
    #[test]
    fn only_this_binarys_row_entries_are_read() {
        let reg = r##"
[[quarantined]]
test = "realtime_sched_tasks"
binary = "nros-tests::realtime_sched_tasks_e2e"
row = "zephyr/rust-a53"
issue = "#7100"
expires = "2027-01-01"

[[quarantined]]
test = "whole"
binary = "nros-tests::realtime_sched_tasks_e2e"
issue = "#1"
expires = "2027-01-01"

[[quarantined]]
test = "other"
binary = "nros-tests::other_e2e"
row = "x/y"
issue = "#2"
expires = "2027-01-01"
"##;
        assert_eq!(
            quarantined_rows(reg, "nros-tests::realtime_sched_tasks_e2e"),
            vec![row("zephyr/rust-a53")]
        );
        assert!(quarantined_rows(reg, "nros-tests::none").is_empty());
    }

    #[test]
    fn one_passing_cell_finishes_green() {
        let mut t = Tally::new("m", "row");
        t.run("a", || {});
        t.run("b", || crate::lane_skip!("out of lane: b"));
        t.finish();
    }
}
