//! `nros test` -- build and run a project's test images on their targets,
//! grade each by its console, and say which failed.
// RFC-0146 D3/D4 (phase-578 W6.b).
//
// A test image is an image with an `[image.<id>.test]` table (D1). Each test
// is the image built, then its plan executed with the table's grading, exactly
// as `nros run` (a host process or an emulator) or `nros flash --monitor` (a
// board) would. Tests run one after another: two can need one port, router or
// emulator network.

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Instant,
};

use nros_extension::{exit, plan::Verb};
use nros_orchestration_ir::image_test::ImageTest;

use crate::{
    cmd::{
        build::ResolvedBuild,
        run_exec::{self, ConsoleSink, Execution, GradeArgs},
        run_plan,
    },
    orchestration::board_descriptor::BoardDescriptor,
    target_session::Outcome,
};

/// Seconds a test waits for its expectation, or for its target to end,
/// when its table states no `timeout`. A test must end: a target that never
/// prints what it should, or never exits, fails rather than hangs.
pub const DEFAULT_TIMEOUT_SECS: f64 = 60.0;

/// How many of a failed test's last console lines the summary shows.
const TAIL_LINES: usize = 10;

/// `nros test`.
#[derive(clap::Args, Debug, Clone)]
pub struct Args {
    /// The test images to run (`<image>` or `<bringup>:<image>`). Omitted:
    /// every test image whose board runs on this machine (the host, or an
    /// emulator).
    #[arg(add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::images))]
    pub images: Vec<String>,
    /// The test images built for this board, real hardware included: it is
    /// flashed and its console watched, as `nros flash --monitor` does. A
    /// board that is not attached fails its tests.
    #[arg(long, value_name = "BOARD", conflicts_with_all = ["all", "images"])]
    pub board: Option<String>,
    /// Every test image, real hardware included.
    #[arg(long, conflicts_with = "images")]
    pub all: bool,
    /// Print the results as one JSON document.
    #[arg(long)]
    pub json: bool,
    /// Workspace root (auto-detected from cwd if omitted).
    #[arg(long)]
    pub workspace: Option<PathBuf>,
    /// nano-ros checkout (auto-detected if omitted).
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,
    /// The Zephyr workspace the builds use, as `nros build --zephyr-workspace`
    /// takes it.
    #[arg(long, value_name = "DIR")]
    pub zephyr_workspace: Option<PathBuf>,
    /// Also print each build's detail and each run's console.
    #[arg(short, long)]
    pub verbose: bool,
}

/// Where a test image runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// This machine: a host process (`host`) or an emulator
    /// (`qemu:mps2-an385`).
    Local(String),
    /// A real board, flashed and watched through its port.
    Hardware,
    /// Neither: the board states no way to run or flash it.
    Nowhere,
}

/// Where an image on this board runs, from the descriptor's `[board.run]`
/// and `[board.flash]`, through the rule `nros run` and `nros flash` pick a
/// verb by.
#[must_use]
pub fn place(d: &BoardDescriptor) -> Place {
    match run_plan::start_verb(d) {
        Some(Verb::Run) => Place::Local(match d.run.as_ref() {
            Some(r) if r.host => "host".to_string(),
            Some(r) => r
                .emulator_parts()
                .map_or_else(|| "emulator".to_string(), |(k, m)| format!("{k}:{m}")),
            None => "host".to_string(),
        }),
        Some(_) => Place::Hardware,
        None => Place::Nowhere,
    }
}

/// One test image, selected.
#[derive(Debug, Clone)]
pub struct Selected {
    /// `<bringup>:<image>`.
    pub qualified: String,
    /// The board as the image names it.
    pub board: String,
    /// Where it runs.
    pub place: Place,
    /// Its `[image.<id>.test]`.
    pub test: ImageTest,
}

/// The image id of `<bringup>:<image>`.
fn image_id(qualified: &str) -> &str {
    qualified.rsplit_once(':').map_or(qualified, |(_, i)| i)
}

// RFC-0146 D3.
/// Which test images `args` selects from the project's images.
///
/// # Errors
///
/// A named image the project does not have, or that states no test; a
/// selection that names no test image.
pub fn select(images: &[ResolvedBuild], args: &Args) -> Result<Vec<Selected>, String> {
    let tests: Vec<Selected> = images
        .iter()
        .filter_map(|b| {
            let test = b.run_tables.test.clone()?;
            Some(Selected {
                qualified: b.qualified.clone(),
                board: b.board.clone(),
                place: b.descriptor.as_ref().map_or(Place::Nowhere, place),
                test,
            })
        })
        .collect();
    let known: Vec<String> = images.iter().map(|b| b.qualified.clone()).collect();
    pick(&tests, &known, args)
}

/// [`select`] over the project's test images (`tests`) and every image it
/// has (`known`).
///
/// # Errors
///
/// As [`select`].
pub fn pick(tests: &[Selected], known: &[String], args: &Args) -> Result<Vec<Selected>, String> {
    let picked: Vec<Selected> = if !args.images.is_empty() {
        let mut out = Vec::new();
        for word in &args.images {
            let matches = |q: &str| q == word || image_id(q) == word;
            let Some(s) = tests.iter().find(|s| matches(&s.qualified)) else {
                return Err(if known.iter().any(|q| matches(q)) {
                    format!(
                        "`{word}` is an image with no `[image.<id>.test]` table, so it is no \
                         test; add one stating what its console must show"
                    )
                } else {
                    format!(
                        "the project has no image `{word}`; its images: {}",
                        names(known.iter().map(String::as_str))
                    )
                });
            };
            out.push(s.clone());
        }
        out
    } else if let Some(board) = &args.board {
        tests
            .iter()
            .filter(|s| s.board.eq_ignore_ascii_case(board))
            .cloned()
            .collect()
    } else if args.all {
        tests.to_vec()
    } else {
        tests
            .iter()
            .filter(|s| matches!(s.place, Place::Local(_)))
            .cloned()
            .collect()
    };
    if picked.is_empty() {
        return Err(no_test_message(tests, args));
    }
    Ok(picked)
}

fn names<'a>(it: impl Iterator<Item = &'a str>) -> String {
    let v: Vec<&str> = it.collect();
    if v.is_empty() {
        "none".to_string()
    } else {
        v.join(", ")
    }
}

/// What `nros test` says when the selection holds no test: never a pass.
fn no_test_message(tests: &[Selected], args: &Args) -> String {
    if tests.is_empty() {
        return "the project has no test image: give an image an `[image.<id>.test]` table \
                stating what its console must show"
            .to_string();
    }
    match &args.board {
        Some(b) => format!(
            "no test image is built for board `{b}`; the test images' boards: {}",
            names(tests.iter().map(|t| t.board.as_str()))
        ),
        None => format!(
            "no test image runs on this machine; the test images ({}) need real hardware: \
             run them with `nros test --board <board>` or `nros test --all`",
            names(tests.iter().map(|t| t.qualified.as_str()))
        ),
    }
}

/// A test's verdict.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    Fail,
}

/// One finished test.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Finished {
    pub image: String,
    pub board: String,
    /// `host`, `qemu:<machine>`, or `board <name>`.
    #[serde(rename = "where")]
    pub place: String,
    pub verdict: Verdict,
    pub seconds: f64,
    /// Why it failed, or how it passed.
    pub detail: String,
    /// Its console log, when the run got that far.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log: Option<PathBuf>,
    /// Why the run shared a router it did not start, when it did: a
    /// cross-talk red is then explainable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_isolated: Option<String>,
}

// RFC-0146 D2.
/// The verdict on a run's outcome against its test: the
/// expectation, then the exit code where the target reported one.
#[must_use]
pub fn judge(test: &ImageTest, report: &run_exec::Report) -> (Verdict, String) {
    let Some(outcome) = &report.outcome else {
        return (Verdict::Fail, report.detail.clone());
    };
    let exited = match outcome {
        Outcome::Exited(c) => Some(*c),
        _ => None,
    };
    if let (Some(want), Some(got)) = (test.exit, exited) {
        if got != Some(want) {
            let got = got.map_or_else(|| "a signal".to_string(), |c| format!("code {c}"));
            return (
                Verdict::Fail,
                format!("the target ended with {got}, and the test wants exit code {want}"),
            );
        }
        if !test.has_expectation() {
            return (
                Verdict::Pass,
                format!("the target ended with exit code {want}"),
            );
        }
    }
    if !test.has_expectation() {
        // `exit` alone, and the target never reported one.
        let why = match outcome {
            Outcome::TimedOut => format!(
                "the target did not end within {:.0} s, and the test wants exit code {}",
                test.timeout.unwrap_or(DEFAULT_TIMEOUT_SECS),
                test.exit.unwrap_or_default()
            ),
            _ => report.detail.clone(),
        };
        return (Verdict::Fail, why);
    }
    if report.code == exit::SUCCESS {
        (Verdict::Pass, report.detail.clone())
    } else {
        (Verdict::Fail, report.detail.clone())
    }
}

/// `nros test`.
///
/// # Errors
///
/// Never returns an error past the selection: every failure is a test's, and
/// the process exits 0 only when every test passed.
pub fn run(args: Args) -> eyre::Result<()> {
    crate::build_notes::enter_driver(args.verbose);
    let images = match query_images(&args) {
        Ok(i) => i,
        Err(e) => refuse(&e),
    };
    let selected = match select(&images, &args) {
        Ok(s) => s,
        Err(e) => refuse(&e),
    };
    let ws = workspace(&args);
    let keep = kept_logs_dir(&ws);
    let mut done = Vec::new();
    for s in &selected {
        let mut f = run_one(&args, &ws, s);
        f.log = keep_logs(&ws, &keep, &s.qualified, f.log.take());
        if let Some(kept) = f.log.as_ref().and_then(|l| l.parent()) {
            f.detail = point_at_kept(&f.detail, &run_exec::run_dir(&ws, &s.qualified), kept);
        }
        if !args.json {
            println!("{}", line(&f));
            let _ = std::io::stdout().flush();
        }
        done.push(f);
    }
    let failed = done.iter().filter(|f| f.verdict == Verdict::Fail).count();
    if args.json {
        let doc = serde_json::json!({
            "tests": done,
            "passed": done.len() - failed,
            "failed": failed,
        });
        println!("{}", serde_json::to_string_pretty(&doc)?);
    } else {
        print!("{}", summary(&done));
    }
    let _ = std::io::stdout().flush();
    std::process::exit(if failed == 0 {
        i32::from(exit::SUCCESS)
    } else {
        i32::from(exit::TARGET_FAILED)
    });
}

fn refuse(msg: &str) -> ! {
    eprintln!("nros test: {msg}");
    std::process::exit(i32::from(exit::PLAN_UNRESOLVED));
}

fn workspace(args: &Args) -> PathBuf {
    let ws = args
        .workspace
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    ws.canonicalize().unwrap_or(ws)
}

/// Every image of the project, planned as `nros build --all --dry-run`
/// plans them, after the implicit configure `nros run` runs too: a plan
/// carries the image's board descriptor and its `[image.<id>.test]`.
fn query_images(args: &Args) -> Result<Vec<ResolvedBuild>, String> {
    let mut argv = vec![
        "build".to_string(),
        "--dry-run".to_string(),
        "--all".to_string(),
    ];
    argv.extend(common_args(args));
    let mut bargs = <crate::cmd::build::Args as clap::Parser>::try_parse_from(argv)
        .map_err(|e| e.to_string())?;
    // The configure is real, as `nros run`'s is; only the planning is dry.
    bargs.dry_run = false;
    // stdout is the results (one JSON document under `--json`); what the
    // configure and the planning print goes to stderr, as a build's does.
    let (_, stale) = stdout_on_stderr(|| crate::cmd::build::configure_implicitly(&bargs, "test"))
        .map_err(|e| format!("{e:#}"))?;
    bargs.dry_run = true;
    stdout_on_stderr(|| crate::cmd::build::plan_builds_with(&bargs, stale))
        .map_err(|e| format!("{e:#}"))
}

/// Run `f` with this process's stdout pointed at its stderr, then restore it.
fn stdout_on_stderr<T>(f: impl FnOnce() -> T) -> T {
    let _ = std::io::stdout().flush();
    // SAFETY: `dup`/`dup2`/`close` on the process's own standard descriptors;
    // the saved copy is closed once it is restored, and a failed `dup` leaves
    // stdout where it was.
    let saved = unsafe { libc::dup(libc::STDOUT_FILENO) };
    if saved >= 0 {
        unsafe { libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) };
    }
    let out = f();
    let _ = std::io::stdout().flush();
    if saved >= 0 {
        unsafe {
            libc::dup2(saved, libc::STDOUT_FILENO);
            libc::close(saved);
        }
    }
    out
}

/// `--workspace`, `--nano-ros-path` and `--zephyr-workspace`, as every verb
/// a test reaches takes them.
fn common_args(args: &Args) -> Vec<String> {
    let mut v = Vec::new();
    if let Some(w) = &args.workspace {
        v.extend(["--workspace".into(), w.display().to_string()]);
    }
    if let Some(n) = &args.nano_ros_path {
        v.extend(["--nano-ros-path".into(), n.display().to_string()]);
    }
    if let Some(z) = &args.zephyr_workspace {
        v.extend(["--zephyr-workspace".into(), z.display().to_string()]);
    }
    v
}

/// The test's timeout, its table's or the default.
fn timeout_of(test: &ImageTest) -> f64 {
    test.timeout.unwrap_or(DEFAULT_TIMEOUT_SECS)
}

fn run_one(args: &Args, ws: &Path, s: &Selected) -> Finished {
    let started = Instant::now();
    let mut not_isolated = None;
    let (verdict, detail, log, place) = match &s.place {
        Place::Local(w) => {
            let (v, d, l, n) = run_local(args, ws, s);
            not_isolated = n;
            (v, d, l, w.clone())
        }
        Place::Hardware => {
            let (v, d, l) = run_hardware(args, ws, s);
            (v, d, l, format!("board {}", s.board))
        }
        Place::Nowhere => (
            Verdict::Fail,
            format!(
                "board `{}` states no way to run or flash an image ([board.run] or \
                 [board.flash])",
                s.board
            ),
            None,
            format!("board {}", s.board),
        ),
    };
    Finished {
        image: s.qualified.clone(),
        board: s.board.clone(),
        place,
        verdict,
        seconds: started.elapsed().as_secs_f64(),
        detail,
        log,
        not_isolated,
    }
}

/// A host process or an emulator: `nros run`'s own planning and execution,
/// in this process, graded by the test's table.
fn run_local(
    args: &Args,
    ws: &Path,
    s: &Selected,
) -> (Verdict, String, Option<PathBuf>, Option<String>) {
    // `nros run`'s arguments, parsed by its own definition.
    #[derive(clap::Parser)]
    struct RunCli {
        #[command(flatten)]
        args: run_plan::Args,
    }
    let mut argv = vec!["nros run".to_string(), s.qualified.clone()];
    argv.extend(common_args(args));
    // Issue 3045: a test never joins a router it did not start, so nothing
    // else on this host reaches its graph and its grade sees only its own
    // traffic.
    argv.extend(["--router".into(), "own".into()]);
    if args.verbose {
        argv.push("--verbose".into());
    }
    let mut rargs = match <RunCli as clap::Parser>::try_parse_from(argv) {
        Ok(a) => a.args,
        Err(e) => return (Verdict::Fail, e.to_string(), None, None),
    };
    rargs.exec.grade = match GradeArgs::from_test(image_id(&s.qualified), &s.test) {
        Ok(g) => g,
        Err(e) => return (Verdict::Fail, e, None, None),
    };
    rargs.exec.timeout = Some(timeout_of(&s.test));
    // Issue 3045: `own` is this verb's choice, not the user's, so a test
    // that cannot be isolated runs as `auto` would and says so.
    rargs.exec.own_is_default = true;
    let planned = match stdout_on_stderr(|| run_plan::prepare(&rargs)) {
        Ok(Ok(p)) => p,
        Ok(Err(u)) => return (Verdict::Fail, u.message, None, None),
        Err(e) => return (Verdict::Fail, format!("{e:#}"), None, None),
    };
    let sink = if args.verbose {
        ConsoleSink::Terminal
    } else {
        ConsoleSink::LogOnly
    };
    let report = run_exec::execute_report(
        &planned.plan,
        &Execution {
            ws,
            nano_ros_root: planned.root.as_deref(),
            exec: &rargs.exec,
            runner: None,
        },
        sink,
    );
    let (v, d) = judge(&s.test, &report);
    (v, d, report.log, report.not_isolated)
}

/// A board: `nros flash --monitor`, graded by the test's table. A board that
/// is not attached fails here, named, never skipped.
fn run_hardware(args: &Args, ws: &Path, s: &Selected) -> (Verdict, String, Option<PathBuf>) {
    if !s.test.has_expectation() {
        return (
            Verdict::Fail,
            format!(
                "board `{}` reports no exit code, and the test states only `exit`: add the \
                 console line the image must print",
                s.board
            ),
            None,
        );
    }
    let dir = run_exec::run_dir(ws, &s.qualified);
    let _ = std::fs::create_dir_all(&dir);
    let log = dir.join("test-flash.log");
    let Ok(me) = std::env::current_exe() else {
        return (Verdict::Fail, "cannot locate the nros binary".into(), None);
    };
    let mut cmd = Command::new(me);
    cmd.args(["flash", &s.qualified, "--monitor", "--no-prompt"])
        .args(common_args(args))
        .arg("--timeout")
        .arg(timeout_of(&s.test).to_string());
    for e in &s.test.expect {
        cmd.arg("--expect").arg(e);
    }
    for e in &s.test.expect_regex {
        cmd.arg("--expect-regex").arg(e);
    }
    for f in &s.test.forbid {
        cmd.arg("--forbid").arg(f);
    }
    for f in &s.test.forbid_regex {
        cmd.arg("--forbid-regex").arg(f);
    }
    if let Some(t) = s.test.settle {
        cmd.arg("--settle").arg(t.to_string());
    }
    let out = match std::fs::File::create(&log).and_then(|f| Ok((f.try_clone()?, f))) {
        Ok((a, b)) => (Stdio::from(a), Stdio::from(b)),
        Err(e) => {
            return (
                Verdict::Fail,
                format!("creating {}: {e}", log.display()),
                None,
            );
        }
    };
    cmd.stdin(Stdio::null()).stdout(out.0).stderr(out.1);
    let status = match cmd.status() {
        Ok(s) => s,
        Err(e) => return (Verdict::Fail, format!("running nros flash: {e}"), Some(log)),
    };
    if status.success() {
        return (Verdict::Pass, "matched".to_string(), Some(log));
    }
    let last = failure_reason(&log);
    let detail = if status.code() == Some(i32::from(exit::TARGET_FAILED)) {
        last
    } else {
        format!(
            "{last} (is board `{}` attached? `nros bench scan` records which port it is on)",
            s.board
        )
    };
    (Verdict::Fail, detail, Some(log))
}

// Issue 3048 -- the row's reason was the header of the console tail
// ("nros monitor: the console's last lines:"), which the verb prints after
// the line that says why.
/// The line a verb wrote saying why it failed, for a one-line reason: the
/// last `nros …` line that is not a header introducing more lines (one that
/// ends in `:`), else the last line.
fn failure_reason(log: &Path) -> String {
    let lines = tail(log, 50);
    lines
        .iter()
        .rev()
        .find(|l| l.starts_with("nros ") && !l.trim_end().ends_with(':'))
        .or_else(|| lines.iter().rev().find(|l| l.starts_with("nros ")))
        .or_else(|| lines.last())
        .cloned()
        .unwrap_or_else(|| "nros flash failed".to_string())
}

// Issue 3048 -- every run of an image writes `build/nros/run/<image>/`,
// which `nros run`, `nros flash` and `nros monitor` share, so the next run
// overwrote this one's logs. A test run keeps its own copy.
/// This invocation's directory for the logs it keeps:
/// `<ws>/build/nros/test/run-<unix seconds>-<pid>/`.
fn kept_logs_dir(ws: &Path) -> PathBuf {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    ws.join("build/nros/test")
        .join(format!("run-{secs}-{}", std::process::id()))
}

/// Copy the logs of `image`'s run directory into `keep`, and return where
/// `log` is in the copy. A copy that fails leaves the log where it was: the
/// run's result never depends on keeping its logs.
fn keep_logs(ws: &Path, keep: &Path, image: &str, log: Option<PathBuf>) -> Option<PathBuf> {
    let kept = copy_run_logs(&run_exec::run_dir(ws, image), keep);
    let log = log?;
    let copied = kept.zip(log.file_name()).map(|(d, n)| d.join(n));
    Some(copied.filter(|c| c.is_file()).unwrap_or(log))
}

// Issue 3048, found on the board -- the row's `console.log:` named the
// shared run directory, which the next run overwrites.
/// `detail` with every mention of the shared run directory `shared` (as
/// written, or canonical) naming the run's own copy `kept` instead.
fn point_at_kept(detail: &str, shared: &Path, kept: &Path) -> String {
    if kept == shared {
        return detail.to_string();
    }
    let to = kept.display().to_string();
    let mut out = detail.to_string();
    let canon = std::fs::canonicalize(shared).ok();
    for from in [Some(shared.to_path_buf()), canon].into_iter().flatten() {
        out = out.replace(&format!("{}/", from.display()), &format!("{to}/"));
    }
    out
}

/// Copy every `*.log` in `from` into `keep/<from's name>/`; the copy's
/// directory, or `None` when there was nothing to copy into.
fn copy_run_logs(from: &Path, keep: &Path) -> Option<PathBuf> {
    let to = keep.join(from.file_name()?);
    let entries = std::fs::read_dir(from).ok()?;
    std::fs::create_dir_all(&to).ok()?;
    for e in entries.flatten() {
        let p = e.path();
        if p.is_file() && p.extension().is_some_and(|x| x == "log") {
            let _ = std::fs::copy(&p, to.join(e.file_name()));
        }
    }
    Some(to)
}

/// The last `n` lines of a file, oldest first.
fn tail(path: &Path, n: usize) -> Vec<String> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|l| l.trim_end_matches('\r').to_string())
        .collect()
}

// RFC-0146 D4.
/// A test's line, as it finishes.
#[must_use]
pub fn line(f: &Finished) -> String {
    let word = match f.verdict {
        Verdict::Pass => "PASS",
        Verdict::Fail => "FAIL",
    };
    let mut s = format!(
        "{word}  {:<32} {:<16} {:>6.1} s",
        f.image, f.place, f.seconds
    );
    if f.verdict == Verdict::Fail {
        s.push_str("  ");
        s.push_str(&f.detail);
    }
    if let Some(why) = &f.not_isolated {
        s.push_str(&format!("\n      NOT isolated: {why}"));
    }
    s
}

/// The summary after the last test: the counts, then each failure with its
/// reason, its last console lines and its log.
#[must_use]
pub fn summary(done: &[Finished]) -> String {
    let failed: Vec<&Finished> = done.iter().filter(|f| f.verdict == Verdict::Fail).collect();
    let mut s = format!(
        "\n{} test(s): {} passed, {} failed\n",
        done.len(),
        done.len() - failed.len(),
        failed.len()
    );
    for f in failed {
        s.push_str(&format!("\nFAIL {}: {}\n", f.image, f.detail));
        if let Some(why) = &f.not_isolated {
            s.push_str(&format!("  NOT isolated: {why}\n"));
        }
        if let Some(log) = &f.log {
            for l in tail(log, TAIL_LINES) {
                s.push_str(&format!("  | {l}\n"));
            }
            s.push_str(&format!("  log: {}\n", log.display()));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn test_of(text: &str) -> ImageTest {
        let t: ImageTest = toml::from_str(text).expect("table");
        t.validate("a").expect("valid");
        t
    }

    fn report(code: u8, outcome: Option<Outcome>) -> run_exec::Report {
        run_exec::Report {
            code,
            outcome,
            expect: None,
            elapsed: Duration::from_secs(1),
            log: None,
            detail: "the verb's line".into(),
            not_isolated: None,
        }
    }

    fn args(extra: &[&str]) -> Args {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }
        <Cli as clap::Parser>::try_parse_from(
            std::iter::once("nros test").chain(extra.iter().copied()),
        )
        .expect("args")
        .args
    }

    fn sel(q: &str, board: &str, place: Place) -> Selected {
        Selected {
            qualified: q.into(),
            board: board.into(),
            place,
            test: test_of("expect = [\"x\"]\n"),
        }
    }

    fn fleet() -> (Vec<Selected>, Vec<String>) {
        let tests = vec![
            sel("b:linux", "linux", Place::Local("host".into())),
            sel(
                "b:freertos",
                "mps2-an385-freertos",
                Place::Local("qemu:mps2-an385".into()),
            ),
            sel("b:board", "s32z270-freertos", Place::Hardware),
        ];
        let mut known: Vec<String> = tests.iter().map(|t| t.qualified.clone()).collect();
        known.push("b:plain".into());
        (tests, known)
    }

    fn chosen(r: Result<Vec<Selected>, String>) -> Vec<String> {
        r.expect("a selection")
            .into_iter()
            .map(|s| s.qualified)
            .collect()
    }

    #[test]
    fn the_default_runs_only_what_runs_on_this_machine() {
        let (t, k) = fleet();
        assert_eq!(chosen(pick(&t, &k, &args(&[]))), ["b:linux", "b:freertos"]);
    }

    #[test]
    fn hardware_runs_only_when_named_by_board_or_all() {
        let (t, k) = fleet();
        assert_eq!(
            chosen(pick(&t, &k, &args(&["--board", "s32z270-freertos"]))),
            ["b:board"]
        );
        assert_eq!(chosen(pick(&t, &k, &args(&["--all"]))).len(), 3);
        assert_eq!(chosen(pick(&t, &k, &args(&["board"]))), ["b:board"]);
    }

    #[test]
    fn a_named_image_that_is_no_test_or_unknown_is_refused() {
        let (t, k) = fleet();
        let e = pick(&t, &k, &args(&["plain"])).unwrap_err();
        assert!(e.contains("no `[image.<id>.test]` table"), "{e}");
        let e = pick(&t, &k, &args(&["nope"])).unwrap_err();
        assert!(
            e.contains("no image `nope`") && e.contains("b:plain"),
            "{e}"
        );
    }

    #[test]
    fn a_selection_with_no_test_is_an_error_never_a_pass() {
        let (t, k) = fleet();
        let e = pick(&t, &k, &args(&["--board", "linux-aarch64-musl"])).unwrap_err();
        assert!(e.contains("no test image is built for board"), "{e}");
        let only_hw = vec![sel("b:board", "s32z270-freertos", Place::Hardware)];
        let e = pick(&only_hw, &k, &args(&[])).unwrap_err();
        assert!(
            e.contains("need real hardware") && e.contains("--all"),
            "{e}"
        );
        let e = pick(&[], &k, &args(&[])).unwrap_err();
        assert!(e.contains("has no test image"), "{e}");
    }

    #[test]
    fn an_expectation_met_passes_and_one_unmet_fails() {
        let t = test_of("expect = [\"Publishing:\"]\n");
        let ok = report(
            exit::SUCCESS,
            Some(Outcome::Matched("Publishing: 1".into())),
        );
        assert_eq!(judge(&t, &ok).0, Verdict::Pass);
        let late = report(exit::TARGET_FAILED, Some(Outcome::TimedOut));
        assert_eq!(judge(&t, &late).0, Verdict::Fail);
    }

    #[test]
    fn exit_alone_passes_on_that_code_and_fails_on_another_or_none() {
        let t = test_of("exit = 0\n");
        assert_eq!(
            judge(&t, &report(exit::SUCCESS, Some(Outcome::Exited(Some(0))))).0,
            Verdict::Pass
        );
        let (v, why) = judge(
            &t,
            &report(exit::TARGET_FAILED, Some(Outcome::Exited(Some(3)))),
        );
        assert_eq!(v, Verdict::Fail);
        assert!(
            why.contains("code 3") && why.contains("exit code 0"),
            "{why}"
        );
        let (v, why) = judge(&t, &report(exit::SUCCESS, Some(Outcome::TimedOut)));
        assert_eq!(v, Verdict::Fail, "a target that never ends reports no code");
        assert!(why.contains("did not end"), "{why}");
        let (v, _) = judge(
            &t,
            &report(exit::TARGET_FAILED, Some(Outcome::Exited(None))),
        );
        assert_eq!(v, Verdict::Fail, "killed by a signal is no exit code 0");
    }

    #[test]
    fn an_expectation_and_exit_both_hold_where_the_target_ends() {
        let t = test_of("expect = [\"done\"]\nexit = 0\n");
        // The target ended before the expectation: an unmet expectation.
        let (v, _) = judge(
            &t,
            &report(exit::TARGET_FAILED, Some(Outcome::Exited(Some(0)))),
        );
        assert_eq!(v, Verdict::Fail);
        // It ended with the wrong code: named as that.
        let (v, why) = judge(
            &t,
            &report(exit::TARGET_FAILED, Some(Outcome::Exited(Some(1)))),
        );
        assert_eq!(v, Verdict::Fail);
        assert!(why.contains("code 1"), "{why}");
        // Matched, the target still running: nothing reported, so the
        // expectation decides.
        let (v, _) = judge(
            &t,
            &report(exit::SUCCESS, Some(Outcome::Matched("done".into()))),
        );
        assert_eq!(v, Verdict::Pass);
    }

    #[test]
    fn a_run_that_never_started_fails_with_its_reason() {
        let t = test_of("expect = [\"x\"]\n");
        let (v, why) = judge(&t, &report(exit::RUNNER_FAILED, None));
        assert_eq!(v, Verdict::Fail);
        assert_eq!(why, "the verb's line");
    }

    #[test]
    fn a_line_names_the_verdict_image_place_time_and_a_failure_s_reason() {
        let mut f = Finished {
            image: "talker_bringup:linux".into(),
            board: "linux".into(),
            place: "host".into(),
            verdict: Verdict::Pass,
            seconds: 2.94,
            detail: "matched".into(),
            log: None,
            not_isolated: None,
        };
        let l = line(&f);
        assert!(l.starts_with("PASS  talker_bringup:linux"), "{l}");
        assert!(
            l.contains("host") && l.contains("2.9 s") && !l.contains("matched"),
            "{l}"
        );
        f.verdict = Verdict::Fail;
        f.detail = "timed out".into();
        assert!(line(&f).ends_with("timed out"));
        let s = summary(&[f]);
        assert!(
            s.contains("1 test(s): 0 passed, 1 failed")
                && s.contains("FAIL talker_bringup:linux: timed out"),
            "{s}"
        );
    }

    // Issue 3045: a test that shared a router it did not start says so on its
    // line and in the summary, pass or fail, so a cross-talk red is
    // explainable.
    #[test]
    fn a_test_that_was_not_isolated_says_so() {
        let mut f = Finished {
            image: "pubsub_bringup:zephyr".into(),
            board: "mps2-an385-zephyr".into(),
            place: "qemu:mps2-an385".into(),
            verdict: Verdict::Pass,
            seconds: 9.0,
            detail: "matched".into(),
            log: None,
            not_isolated: Some("the image also dials 10.0.2.2".into()),
        };
        assert!(line(&f).contains("NOT isolated: the image also dials 10.0.2.2"));
        f.verdict = Verdict::Fail;
        assert!(summary(&[f]).contains("NOT isolated: the image also dials 10.0.2.2"));
    }

    /// Issue 3048 -- the reason, not the header of the console tail after
    /// it. These are the lines a board run printed on an MR-CANHUBK344.
    #[test]
    fn a_failed_board_run_reports_its_reason_not_the_tail_header() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("test-flash.log");
        std::fs::write(
            &log,
            "nros flash: the target exited with code 0 after 8.2 s (flash.log: x)\n\
             \n\
             nros: heap peak 1872 of 115200 bytes\n\
             nros monitor: timed out after 30.0 s without `this line is never printed` \
             (console.log: y)\n\
             nros monitor: the console's last lines:\n\
             \x20 |\n\
             \x20 | nros: heap peak 1872 of 115200 bytes\n",
        )
        .unwrap();
        let r = failure_reason(&log);
        assert!(
            r.starts_with("nros monitor: timed out after 30.0 s without"),
            "{r}"
        );
        // A log that is only a header still says something.
        std::fs::write(&log, "nros monitor: the console's last lines:\n").unwrap();
        assert_eq!(
            failure_reason(&log),
            "nros monitor: the console's last lines:"
        );
    }

    /// Issue 3048 -- each test run keeps its own copy of the image's logs,
    /// so the next run, which rewrites the shared run directory, leaves it.
    /// The row names the run's own copy of the console log, never the
    /// shared run directory the next run overwrites.
    #[test]
    fn the_row_points_at_the_kept_log() {
        let shared = Path::new("/ws/build/nros/run/talker_zephyr");
        let kept = Path::new("/ws/build/nros/test/run-1-2/talker_zephyr");
        let d = "nros monitor: timed out after 10.0 s without `x` (console.log: \
                 /ws/build/nros/run/talker_zephyr/console.log)";
        let out = point_at_kept(d, shared, kept);
        assert!(
            out.contains("/ws/build/nros/test/run-1-2/talker_zephyr/console.log"),
            "{out}"
        );
        assert!(!out.contains("build/nros/run/"), "{out}");
        assert_eq!(point_at_kept(d, shared, shared), d);
    }

    #[test]
    fn each_test_run_keeps_its_own_logs() {
        let ws = tempfile::tempdir().unwrap();
        let image = "talker_bringup:linux";
        let run = run_exec::run_dir(ws.path(), image);
        std::fs::create_dir_all(&run).unwrap();
        let console = run.join("console.log");
        std::fs::write(&console, "first\n").unwrap();
        std::fs::write(run.join("plan.json"), "{}").unwrap();
        let k1 = ws.path().join("build/nros/test/run-1-1");
        let kept1 = keep_logs(ws.path(), &k1, image, Some(console.clone())).unwrap();
        assert!(kept1.starts_with(&k1), "{}", kept1.display());
        std::fs::write(&console, "second\n").unwrap();
        let k2 = ws.path().join("build/nros/test/run-2-1");
        let kept2 = keep_logs(ws.path(), &k2, image, Some(console.clone())).unwrap();
        assert_eq!(std::fs::read_to_string(&kept1).unwrap(), "first\n");
        assert_eq!(std::fs::read_to_string(&kept2).unwrap(), "second\n");
        // Only logs are kept.
        assert!(!kept1.with_file_name("plan.json").exists());
        // Nothing to copy: the log stays where it was.
        let elsewhere = ws.path().join("other.log");
        assert_eq!(
            keep_logs(ws.path(), &k1, "never_ran:linux", Some(elsewhere.clone())),
            Some(elsewhere)
        );
    }
}
