//! The one log sink nros-node's tests capture records with (issue 3068).
//!
//! A test that asserts a record ARRIVED needs its sink to be re-entrant.
//! Since issue 2762, a record that meets a busy dispatcher goes straight to
//! the re-entrant sinks and waits in `nros_log`'s hold queue only for the
//! others; that queue holds `NROS_LOG_EARLY_RECORDS` (4). Under a loaded
//! parallel run other tests' threads fill it, and a non-re-entrant capture
//! sink loses the very record its test is waiting for:
//! `t4_an_overrun_after_arming_is_the_one_stored_violation` read `[]` with 2
//! records lost.
//!
//! So every test sink is a [`CaptureSink`], which says `reentrant() == true`
//! once, and the test supplies only what it keeps. `a_test_sink_is_a_capture_sink`
//! refuses a hand-written `LogSink` impl anywhere else in this crate's
//! sources, so the next test cannot forget.

extern crate std;

use nros_log::{LogSink, Record};

/// A capture sink: every record goes to `on_record`.
///
/// `on_record` must be safe to call from several threads at once (push into
/// a `std::sync::Mutex`, as every caller here does) and must never log
/// through `nros_log` itself. That is the contract a re-entrant sink states.
pub(crate) struct CaptureSink {
    on_record: fn(&Record<'_>),
}

impl CaptureSink {
    pub(crate) const fn new(on_record: fn(&Record<'_>)) -> Self {
        Self { on_record }
    }
}

impl LogSink for CaptureSink {
    fn log(&self, record: &Record<'_>) {
        (self.on_record)(record);
    }

    fn reentrant(&self) -> bool {
        true
    }
}

#[test]
fn a_capture_sink_is_reentrant() {
    fn keep_nothing(_: &Record<'_>) {}
    assert!(
        CaptureSink::new(keep_nothing).reentrant(),
        "a capture sink that waits in the hold queue loses records under load (issue 3068)"
    );
}

/// Every `LogSink` implementation in this crate's sources is either this
/// file's or one the image ships. A test that writes its own sink gets the
/// non-re-entrant default, which is issue 3068.
#[test]
fn a_test_sink_is_a_capture_sink() {
    use std::{path::Path, string::String, vec::Vec};
    // The sinks an image ships: not test captures, and not this rule's.
    const SHIPPED: &[(&str, &str)] = &[("boot_report.rs", "ErrorLogRecorder")];
    fn walk(dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).expect("read src") {
            let p = e.expect("dir entry").path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let file = p.file_name().unwrap().to_string_lossy().into_owned();
                let text = std::fs::read_to_string(&p).expect("read source");
                for (i, line) in text.lines().enumerate() {
                    let Some(at) = line.find("LogSink for ") else {
                        continue;
                    };
                    if !line.trim_start().starts_with("impl") {
                        continue;
                    }
                    let ty = line[at + "LogSink for ".len()..]
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .next()
                        .unwrap_or("");
                    let ok = (file == "test_log_capture.rs" && ty == "CaptureSink")
                        || SHIPPED.iter().any(|(f, t)| *f == file && *t == ty);
                    if !ok {
                        out.push(std::format!("{}:{}: {}", p.display(), i + 1, line.trim()));
                    }
                }
            }
        }
    }
    let mut bad = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut bad);
    assert!(
        bad.is_empty(),
        "a test captures with its own LogSink, which is not re-entrant and loses records \
         to nros_log's hold queue under load (issue 3068). Use \
         `crate::test_log_capture::CaptureSink::new(<fn>)` instead:\n{}",
        bad.join("\n")
    );
}
