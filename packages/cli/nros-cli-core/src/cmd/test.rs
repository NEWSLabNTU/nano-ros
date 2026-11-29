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
    let mut done = Vec::new();
    for s in &selected {
        let f = run_one(&args, &ws, s);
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
    let (verdict, detail, log, place) = match &s.place {
        Place::Local(w) => {
            let (v, d, l) = run_local(args, ws, s);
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
    }
}

/// A host process or an emulator: `nros run`'s own planning and execution,
/// in this process, graded by the test's table.
fn run_local(args: &Args, ws: &Path, s: &Selected) -> (Verdict, String, Option<PathBuf>) {
    // `nros run`'s arguments, parsed by its own definition.
    #[derive(clap::Parser)]
    struct RunCli {
        #[command(flatten)]
        args: run_plan::Args,
    }
    let mut argv = vec!["nros run".to_string(), s.qualified.clone()];
    argv.extend(common_args(args));
    if args.verbose {
        argv.push("--verbose".into());
    }
    let mut rargs = match <RunCli as clap::Parser>::try_parse_from(argv) {
        Ok(a) => a.args,
        Err(e) => return (Verdict::Fail, e.to_string(), None),
    };
    rargs.exec.grade = match GradeArgs::from_test(image_id(&s.qualified), &s.test) {
        Ok(g) => g,
        Err(e) => return (Verdict::Fail, e, None),
    };
    rargs.exec.timeout = Some(timeout_of(&s.test));
    let planned = match stdout_on_stderr(|| run_plan::prepare(&rargs)) {
        Ok(Ok(p)) => p,
        Ok(Err(u)) => return (Verdict::Fail, u.message, None),
        Err(e) => return (Verdict::Fail, format!("{e:#}"), None),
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
    (v, d, report.log)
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
    let last = run_exec_last_line(&log);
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

/// The last non-empty line a verb wrote, for a one-line reason.
fn run_exec_last_line(log: &Path) -> String {
    tail(log, 50)
        .into_iter()
        .rev()
        .find(|l| l.starts_with("nros "))
        .or_else(|| tail(log, 1).pop())
        .unwrap_or_else(|| "nros flash failed".to_string())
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
            seconds: 3.14,
            detail: "matched".into(),
            log: None,
        };
        let l = line(&f);
        assert!(l.starts_with("PASS  talker_bringup:linux"), "{l}");
        assert!(
            l.contains("host") && l.contains("3.1 s") && !l.contains("matched"),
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
}
