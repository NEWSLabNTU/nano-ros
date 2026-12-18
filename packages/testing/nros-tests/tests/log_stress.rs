//! Concurrent loggers lose no record on the Zephyr sink (issue 2762).
//!
//! nros_log used to deliver one record at a time behind a dispatch guard, and a
//! record that found the guard held waited in a hold queue of 4, so on an SMP
//! image most records from concurrent loggers were lost. A sink that declares
//! itself re-entrant now gets each record directly, in the context that raised
//! it; the Zephyr console sink does. Its recursion bound
//! (`nros_log::REENTRANT_DEPTH`) is counted per task, so concurrent loggers
//! never spend it: counted process-wide, 16 loggers lost about two thirds of
//! their records here.
//!
//! The image (`bins/log-stress-zephyr-smp`, `qemu_cortex_a53/smp`) releases 32
//! logger threads at once, 200 records each (four times the bound), while a
//! timer interrupt logs 100 more: well above the sink's buffer pool (2 per
//! CPU). In ONE boot:
//!
//! - the console (re-entrant) must get every record. A record that met a full
//!   pool takes the truncating fallback, which delivers it marked and is
//!   counted (`fallbacks`); that is not a loss;
//! - the NEGATIVE CONTROL, a serialised C sink installed with
//!   `rclc_log_add_sink`, holds the guard briefly per record and must get
//!   FEWER than all of them. If it got every one the run never contended, and
//!   the console's full count would prove nothing.
//!
//! Zephyr's own deferred buffer is sized for the whole run, but it can still
//! drop the odd message (an interrupt's record cannot wait for room), and it
//! says how many (`--- N messages dropped ---`). Those are Zephyr's; a console
//! record missing beyond them is nros_log's, and fails the cell.
//!
//! ## Prerequisites
//!
//! - `NROS_ZEPHYR_FIXTURE_FILTER=log-stress just zephyr build-fixtures`
//!
//! Run with: `cargo nextest run -p nros-tests --test log_stress`

use nros_tests::{
    fixtures::{RequireFixture, build_log_stress_smp},
    output::{
        LOG_STRESS_DONE, LOG_STRESS_ISR_RECORD, LOG_STRESS_START, LOG_STRESS_THREAD_RECORD,
        ZEPHYR_LOG_MESSAGES_DROPPED,
    },
    zephyr::{ZephyrPlatform, ZephyrProcess},
};
use std::{collections::BTreeSet, time::Duration};

const BOOT: Duration = Duration::from_secs(120);

/// `<key> <n>` out of a `, `-separated summary line.
fn field(line: &str, key: &str) -> Option<usize> {
    line.split(", ")
        .find_map(|part| part.trim().strip_prefix(key)?.trim().parse().ok())
}

/// The line starting with `marker`, from `marker` on.
fn line_from<'a>(out: &'a str, marker: &str) -> Option<&'a str> {
    out.lines()
        .find_map(|l| l.find(marker).map(|i| &l[i + marker.len()..]))
}

/// The messages Zephyr's deferred log core says it dropped: the sum of every
/// `--- N messages dropped ---` line.
fn zephyr_dropped(out: &str) -> usize {
    out.lines()
        .filter(|l| l.contains(ZEPHYR_LOG_MESSAGES_DROPPED))
        .filter_map(|l| {
            let head = l.split(ZEPHYR_LOG_MESSAGES_DROPPED).next()?;
            head.split_whitespace().last()?.parse::<usize>().ok()
        })
        .sum()
}

/// The distinct `(thread, record)` pairs and interrupt records the console got.
fn delivered(out: &str) -> (BTreeSet<(usize, usize)>, BTreeSet<usize>) {
    let mut threads = BTreeSet::new();
    let mut isr = BTreeSet::new();
    for line in out.lines() {
        if let Some(rest) = line_from(line, LOG_STRESS_THREAD_RECORD) {
            // `NN rNNNN`
            let mut it = rest.split_whitespace();
            let t = it.next().and_then(|t| t.parse().ok());
            let r = it
                .next()
                .and_then(|r| r.strip_prefix('r'))
                .and_then(|r| r.get(..4))
                .and_then(|r| r.parse().ok());
            if let (Some(t), Some(r)) = (t, r) {
                threads.insert((t, r));
            }
        } else if let Some(rest) = line_from(line, LOG_STRESS_ISR_RECORD)
            && let Some(r) = rest.get(..4).and_then(|r| r.parse().ok())
        {
            isr.insert(r);
        }
    }
    (threads, isr)
}

/// GitHub #7078 -- console lines that carry a record marker but do not parse
/// as a record: a garbled line is a record the console printed and the parser
/// lost, which is not nros_log's loss.
fn unparsed_record_lines(out: &str) -> Vec<(usize, &str)> {
    out.lines()
        .enumerate()
        .filter(|(_, l)| {
            (l.contains(LOG_STRESS_THREAD_RECORD) || l.contains(LOG_STRESS_ISR_RECORD))
                && delivered(l) == Default::default()
        })
        .map(|(i, l)| (i + 1, l))
        .collect()
}

/// GitHub #7078 -- where a missing thread record should have been: the lines
/// from its thread's previous record to its next one, drop notices included.
/// Bounded, because one record's neighbours can be far apart under load.
fn neighbourhood(out: &str, (t, r): (usize, usize)) -> String {
    const MAX_LINES: usize = 40;
    let lines: Vec<&str> = out.lines().collect();
    let at = |rec: usize| {
        let want = format!("{LOG_STRESS_THREAD_RECORD}{t:02} r{rec:04}");
        lines.iter().position(|l| l.contains(&want))
    };
    let from = r.checked_sub(1).and_then(at).unwrap_or(0);
    let to = at(r + 1).unwrap_or(lines.len().saturating_sub(1));
    let (from, to) = if from <= to { (from, to) } else { (to, from) };
    let mut shown: Vec<String> = lines[from..=to.min(lines.len().saturating_sub(1))]
        .iter()
        .enumerate()
        .filter(|(i, l)| {
            *i == 0
                || l.contains(ZEPHYR_LOG_MESSAGES_DROPPED)
                || l.contains(&format!("{LOG_STRESS_THREAD_RECORD}{t:02} "))
                || *i + from == to
        })
        .map(|(i, l)| format!("  {:>6}: {l}", from + i + 1))
        .collect();
    if shown.len() > MAX_LINES {
        let tail = shown.split_off(shown.len() - MAX_LINES / 2);
        shown.truncate(MAX_LINES / 2);
        shown.push("  ...".into());
        shown.extend(tail);
    }
    format!(
        "lines {}..{} of the console:\n{}",
        from + 1,
        to + 1,
        shown.join("\n")
    )
}

/// GitHub #7078 -- on a loss beyond Zephyr's count, keep the WHOLE console
/// (the run harness keeps only a log's last 256 KiB, and the records are
/// missing across the whole run) and say where each missing record should
/// have been.
fn keep_loss_evidence(out: &str, missing_threads: &[(usize, usize)], missing_isr: &[usize]) {
    let dir = nros_tests::build_dir(nros_tests::kind::FAILED_RUN_LOGS, &[]);
    let path = dir.join("log_stress--full-console.log");
    match std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, out)) {
        Ok(()) => eprintln!("log stress: the full console is kept at {}", path.display()),
        Err(e) => eprintln!("log stress: could not keep the full console: {e}"),
    }
    let garbled = unparsed_record_lines(out);
    eprintln!(
        "log stress: {} line(s) carry a record marker but do not parse{}",
        garbled.len(),
        if garbled.is_empty() { "" } else { ":" }
    );
    for (n, l) in garbled.iter().take(8) {
        eprintln!("  {n:>6}: {l}");
    }
    for pair in missing_threads.iter().take(4) {
        eprintln!(
            "log stress: missing thread record {pair:?}, {}",
            neighbourhood(out, *pair)
        );
    }
    if !missing_isr.is_empty() {
        eprintln!(
            "log stress: missing interrupt record(s) {:?}",
            missing_isr.iter().take(16).collect::<Vec<_>>()
        );
    }
}

#[test]
fn concurrent_loggers_and_an_interrupt_lose_no_record() {
    let binary = build_log_stress_smp().require("the log stress image");
    let proc = ZephyrProcess::start(binary, ZephyrPlatform::QemuCortexA53Smp)
        .expect("qemu_cortex_a53/smp boots");
    let out = proc.wait_for_pattern(LOG_STRESS_DONE, BOOT);

    let start = line_from(&out, LOG_STRESS_START)
        .unwrap_or_else(|| panic!("no `{LOG_STRESS_START}` line:\n{out}"));
    let shape = |key: &str| {
        field(start, key).unwrap_or_else(|| panic!("no `{key}` in the start line `{start}`"))
    };
    let (loggers, records, isr_records) =
        (shape("loggers"), shape("records"), shape("isr records"));
    let (buffers, cpus) = (shape("sink buffers"), shape("cpus"));
    assert!(cpus >= 2, "an SMP cell booted {cpus} CPU(s):\n{out}");
    assert!(
        loggers > buffers,
        "{loggers} loggers do not outnumber the {buffers}-buffer pool, so this is no stress"
    );

    let done = line_from(&out, LOG_STRESS_DONE)
        .unwrap_or_else(|| panic!("the image never finished:\n{out}"));
    let total = field(done, "records").expect("records in the summary");
    let serial = field(done, "serialised sink got").expect("the serialised sink's count");
    let fallbacks = field(done, "fallbacks").expect("fallbacks in the summary");
    assert_eq!(total, loggers * records + isr_records, "summary: `{done}`");
    // The figures, on a pass too, so a run records how hard it contended.
    eprintln!(
        "log stress: {total} records, serialised sink got {serial}, console fallbacks {fallbacks}"
    );

    // Zephyr's own deferred buffer can still drop a message now and then (an
    // interrupt's record cannot wait for room), and says how many. Those are
    // Zephyr's; a console record missing beyond them is nros_log's.
    let zephyr_dropped = zephyr_dropped(&out);

    let (threads, isr) = delivered(&out);
    let missing_threads: Vec<(usize, usize)> = (0..loggers)
        .flat_map(|t| (0..records).map(move |r| (t, r)))
        .filter(|pair| !threads.contains(pair))
        .collect();
    let missing_isr: Vec<usize> = (0..isr_records).filter(|r| !isr.contains(r)).collect();
    let missing = missing_threads.len() + missing_isr.len();
    eprintln!("log stress: console missing {missing}, Zephyr reported {zephyr_dropped} dropped");
    if missing > zephyr_dropped {
        keep_loss_evidence(&out, &missing_threads, &missing_isr);
    }
    assert!(
        missing <= zephyr_dropped,
        "the re-entrant console sink lost {} thread record(s) (first {:?}) and {} interrupt \
         record(s) (first {:?}) of {total}; Zephyr's own buffer reported only \
         {zephyr_dropped} dropped, so nros_log lost the rest",
        missing_threads.len(),
        missing_threads.iter().take(8).collect::<Vec<_>>(),
        missing_isr.len(),
        missing_isr.iter().take(8).collect::<Vec<_>>(),
    );

    // The negative control: the serialised path, in the same run, must lose.
    assert!(
        serial < total,
        "the serialised sink got all {total} records, so the run never contended and the \
         console's full count proves nothing: raise the loggers or the sink's hold time"
    );
}

// GitHub #7078 -- the evidence helpers, on a console written by hand.
#[test]
fn a_garbled_record_line_is_named_and_a_missing_record_shows_its_neighbours() {
    let out = "[0.1] <inf> nros: stress: stress t03 r0010\n\
               --- 2 messages dropped ---\n\
               [0.2] <inf> nros: stress: stress t05 r0001\n\
               [0.3] <inf> nros: stress: stress t03 rX\n\
               [0.4] <inf> nros: stress: stress t03 r0012\n";
    let garbled = unparsed_record_lines(out);
    assert_eq!(garbled.len(), 1, "{garbled:?}");
    assert_eq!(garbled[0].0, 4);

    let near = neighbourhood(out, (3, 11));
    assert!(near.starts_with("lines 1..5"), "{near}");
    assert!(near.contains("messages dropped"), "{near}");
    assert!(near.contains("t03 r0012"), "{near}");
    assert!(
        !near.contains("t05"),
        "another thread's record is noise here: {near}"
    );
}
